// SPDX-License-Identifier: AGPL-3.0-or-later
//! BLE link to the sound bar.
//!
//! BlueZ's own GATT client writes the "Client Supported Features"
//! characteristic right after it connects. The SR-B40A never answers that
//! write, so every later request waits and the bar drops the link. This
//! module opens its own ATT channel (L2CAP fixed channel 4) instead; then
//! bluetoothd does not attach its GATT client to the link. BlueZ (D-Bus) is
//! used only to find the adapter and to scan.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gtk::gio;
use gtk::glib::{self, prelude::*};

use crate::protocol::{self, Decoder, State};

const SERVICE_UUID: &str = "945ca2b0-852c-4ab8-b654-354df41c2795";
const WRITE_UUID: &str = "0c50e7fa-594c-408b-ae0d-b53b884b7c08";
const NOTIFY_UUID: &str = "5cafe9de-e7b0-4e0b-8fb9-2da91a7ae3ed";
const NAME_PREFIXES: [&str; 3] = ["SR-", "YAS-", "ATS-"];

const ATT_CID: u16 = 4;
const ATT_MTU: u16 = 64;
const ERROR_RSP: u8 = 0x01;
const MTU_REQ: u8 = 0x02;
const MTU_RSP: u8 = 0x03;
const FIND_INFO_REQ: u8 = 0x04;
const FIND_INFO_RSP: u8 = 0x05;
const READ_BY_TYPE_REQ: u8 = 0x08;
const READ_BY_TYPE_RSP: u8 = 0x09;
const WRITE_REQ: u8 = 0x12;
const WRITE_RSP: u8 = 0x13;
const WRITE_CMD: u8 = 0x52;
const NOTIFY: u8 = 0x1B;
const INDICATE: u8 = 0x1D;
const CONFIRM: u8 = 0x1E;

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);
const SILENCE_TIMEOUT: Duration = Duration::from_secs(5); // as the official app

pub enum Event {
    Status(&'static str, String),
    State(Box<State>),
}

type Result<T> = std::result::Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[derive(Clone)]
struct Target {
    adapter_address: String,
    address: String,
    random: bool,
    name: String,
}

// --- BlueZ over D-Bus ---------------------------------------------------

struct Bluez {
    bus: gio::DBusConnection,
    discovering: Option<String>,
}

fn dict_str(d: &glib::VariantDict, key: &str) -> Option<String> {
    d.lookup_value(key, None)?.get::<String>()
}

impl Bluez {
    fn new() -> Result<Self> {
        let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).map_err(err)?;
        Ok(Bluez { bus, discovering: None })
    }

    fn call(&self, path: &str, iface: &str, method: &str, args: Option<&glib::Variant>) -> Result<glib::Variant> {
        self.bus
            .call_sync(Some("org.bluez"), path, iface, method, args, None,
                       gio::DBusCallFlags::NONE, 10_000, gio::Cancellable::NONE)
            .map_err(err)
    }

    /// (path, interface map) for every BlueZ object.
    fn objects(&self) -> Result<Vec<(String, glib::Variant)>> {
        let reply = self.call("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", None)?;
        let all = reply.child_value(0);
        Ok(all
            .iter()
            .map(|e| (e.child_value(0).str().unwrap_or_default().to_string(), e.child_value(1)))
            .collect())
    }

    fn iface(ifaces: &glib::Variant, name: &str) -> Option<glib::VariantDict> {
        // ifaces is a{sa{sv}}: find the entry for this interface.
        ifaces
            .iter()
            .find(|e| e.child_value(0).str() == Some(name))
            .map(|e| glib::VariantDict::new(Some(&e.child_value(1))))
    }

    fn adapter(&self) -> Result<(String, String)> {
        let mut objs = self.objects()?;
        objs.sort_by(|a, b| a.0.cmp(&b.0));
        for (path, ifaces) in objs {
            if let Some(a) = Self::iface(&ifaces, "org.bluez.Adapter1") {
                let powered = a.lookup_value("Powered", None).and_then(|v| v.get::<bool>()).unwrap_or(false);
                if powered {
                    return Ok((path, dict_str(&a, "Address").unwrap_or_default()));
                }
            }
        }
        Err("No powered Bluetooth adapter".into())
    }

    fn find(&self) -> Result<Option<Target>> {
        let (adapter_path, adapter_address) = self.adapter()?;
        for (path, ifaces) in self.objects()? {
            if !path.starts_with(&format!("{adapter_path}/")) {
                continue;
            }
            let Some(d) = Self::iface(&ifaces, "org.bluez.Device1") else { continue };
            let random = dict_str(&d, "AddressType").as_deref() == Some("random");
            let name = dict_str(&d, "Name").unwrap_or_default();
            let uuids: Vec<String> = d
                .lookup_value("UUIDs", None)
                .and_then(|v| v.get::<Vec<String>>())
                .unwrap_or_default();
            let has_service = uuids.iter().any(|u| u.eq_ignore_ascii_case(SERVICE_UUID));
            let named = random && NAME_PREFIXES.iter().any(|p| name.to_uppercase().starts_with(p));
            if has_service || named {
                let address = dict_str(&d, "Address").unwrap_or_default();
                return Ok(Some(Target {
                    adapter_address,
                    name: if name.is_empty() { address.clone() } else { name },
                    address,
                    random,
                }));
            }
        }
        Ok(None)
    }

    fn start_scan(&mut self) -> Result<()> {
        let (path, _) = self.adapter()?;
        if self.discovering.as_deref() == Some(path.as_str()) {
            return Ok(());
        }
        let filter = glib::VariantDict::new(None);
        filter.insert_value("Transport", &"le".to_variant());
        filter.insert_value("DuplicateData", &false.to_variant());
        let args = glib::Variant::tuple_from_iter([filter.end()]);
        self.call(&path, "org.bluez.Adapter1", "SetDiscoveryFilter", Some(&args))?;
        if let Err(e) = self.call(&path, "org.bluez.Adapter1", "StartDiscovery", None) {
            if !e.contains("InProgress") {
                return Err(e);
            }
        }
        self.discovering = Some(path);
        Ok(())
    }

    fn stop_scan(&mut self) {
        if let Some(path) = self.discovering.take() {
            let _ = self.call(&path, "org.bluez.Adapter1", "StopDiscovery", None);
        }
    }
}

// --- raw ATT channel ------------------------------------------------------

#[repr(C)]
struct SockaddrL2 {
    family: libc::sa_family_t,
    psm: u16,
    bdaddr: [u8; 6],
    cid: u16,
    bdaddr_type: u8,
}

const BTPROTO_L2CAP: i32 = 0;
const BDADDR_LE_PUBLIC: u8 = 1;
const BDADDR_LE_RANDOM: u8 = 2;

fn parse_bdaddr(s: &str) -> Result<[u8; 6]> {
    let mut out = [0u8; 6];
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6 {
        return Err(format!("bad address {s}"));
    }
    for (i, p) in parts.iter().enumerate() {
        // bdaddr_t stores the bytes in reverse order.
        out[5 - i] = u8::from_str_radix(p, 16).map_err(err)?;
    }
    Ok(out)
}

fn sockaddr(addr: &str, addr_type: u8) -> Result<SockaddrL2> {
    Ok(SockaddrL2 {
        family: libc::AF_BLUETOOTH as libc::sa_family_t,
        psm: 0,
        bdaddr: parse_bdaddr(addr)?,
        cid: ATT_CID.to_le(),
        bdaddr_type: addr_type,
    })
}

type NotifyFn = Box<dyn FnMut(u16, &[u8])>;

struct Att {
    fd: OwnedFd,
    notify: NotifyFn,
}

impl Att {
    fn connect(t: &Target) -> io::Result<Att> {
        let to_io = |e: String| io::Error::new(io::ErrorKind::InvalidInput, e);
        // SAFETY: plain socket syscalls with correctly sized arguments.
        unsafe {
            let raw = libc::socket(libc::AF_BLUETOOTH, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, BTPROTO_L2CAP);
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(raw);
            let len = std::mem::size_of::<SockaddrL2>() as libc::socklen_t;
            let local = sockaddr(&t.adapter_address, BDADDR_LE_PUBLIC).map_err(to_io)?;
            if libc::bind(raw, &local as *const _ as *const libc::sockaddr, len) < 0 {
                return Err(io::Error::last_os_error());
            }
            let tv = libc::timeval { tv_sec: 10, tv_usec: 0 };
            libc::setsockopt(raw, libc::SOL_SOCKET, libc::SO_SNDTIMEO, &tv as *const _ as *const libc::c_void,
                             std::mem::size_of::<libc::timeval>() as libc::socklen_t);
            let kind = if t.random { BDADDR_LE_RANDOM } else { BDADDR_LE_PUBLIC };
            let remote = sockaddr(&t.address, kind).map_err(to_io)?;
            if libc::connect(raw, &remote as *const _ as *const libc::sockaddr, len) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Att { fd, notify: Box::new(|_, _| {}) })
        }
    }

    fn send(&self, pdu: &[u8]) -> Result<()> {
        // SAFETY: valid fd and buffer.
        let n = unsafe { libc::send(self.fd.as_raw_fd(), pdu.as_ptr().cast(), pdu.len(), libc::MSG_NOSIGNAL) };
        if n < 0 { Err(io::Error::last_os_error().to_string()) } else { Ok(()) }
    }

    /// Wait up to `timeout` for one PDU; handle what the bar sends on its
    /// own. Return a response PDU (for our request), else None.
    fn pump(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let mut pfd = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut pfd, 1, timeout.as_millis() as i32) };
        if r < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        if r == 0 {
            return Ok(None);
        }
        let mut buf = [0u8; 1024];
        // SAFETY: valid fd and buffer.
        let n = unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        if n == 0 {
            return Err("link closed".into());
        }
        let pdu = &buf[..n as usize];
        let op = pdu[0];
        let handle = |p: &[u8]| u16::from_le_bytes([p[1], p[2]]);
        match op {
            NOTIFY if pdu.len() >= 3 => (self.notify)(handle(pdu), &pdu[3..]),
            INDICATE if pdu.len() >= 3 => {
                self.send(&[CONFIRM])?;
                (self.notify)(handle(pdu), &pdu[3..]);
            }
            MTU_REQ => {
                let m = ATT_MTU.to_le_bytes();
                self.send(&[MTU_RSP, m[0], m[1]])?;
            }
            _ if op & 0x40 != 0 => {} // a command from the bar: no answer
            0x04 | 0x06 | 0x08 | 0x0A | 0x0C | 0x0E | 0x10 | 0x12 | 0x16 | 0x18 | 0x20 => {
                // A request to our (empty) GATT server.
                let h = if pdu.len() >= 3 { [pdu[1], pdu[2]] } else { [0, 0] };
                let code = if matches!(op, 0x04 | 0x06 | 0x08 | 0x10) { 0x0A } else { 0x06 };
                self.send(&[ERROR_RSP, op, h[0], h[1], code])?;
            }
            _ => return Ok(Some(pdu.to_vec())),
        }
        Ok(None)
    }

    fn request(&mut self, pdu: &[u8]) -> Result<Vec<u8>> {
        self.send(pdu)?;
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("no answer to ATT request 0x{:02x}", pdu[0]));
            }
            if let Some(rsp) = self.pump(left)? {
                return Ok(rsp);
            }
        }
    }

    /// (declaration handle, value handle, uuid) of all characteristics.
    fn characteristics(&mut self) -> Result<Vec<(u16, u16, String)>> {
        let mut out = Vec::new();
        let mut start: u32 = 1;
        while start <= 0xFFFF {
            let s = (start as u16).to_le_bytes();
            let rsp = self.request(&[READ_BY_TYPE_REQ, s[0], s[1], 0xFF, 0xFF, 0x03, 0x28])?;
            if rsp[0] == ERROR_RSP {
                break;
            }
            if rsp[0] != READ_BY_TYPE_RSP || rsp.len() < 2 {
                return Err("unexpected ATT answer".into());
            }
            let size = rsp[1] as usize;
            let mut last = start as u16;
            for e in rsp[2..].chunks_exact(size) {
                let decl = u16::from_le_bytes([e[0], e[1]]);
                let value = u16::from_le_bytes([e[3], e[4]]);
                let raw = &e[5..];
                let uuid = if raw.len() == 16 {
                    let b: Vec<u8> = raw.iter().rev().copied().collect();
                    format!("{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15])
                } else {
                    format!("{:04x}", u16::from_le_bytes([raw[0], raw[1]]))
                };
                out.push((decl, value, uuid));
                last = decl;
            }
            start = last as u32 + 1;
        }
        Ok(out)
    }

    fn find_cccd(&mut self, value: u16, end: u16) -> Result<u16> {
        let mut start = value as u32 + 1;
        while start <= end as u32 {
            let (s, e) = ((start as u16).to_le_bytes(), end.to_le_bytes());
            let rsp = self.request(&[FIND_INFO_REQ, s[0], s[1], e[0], e[1]])?;
            if rsp[0] != FIND_INFO_RSP || rsp.len() < 2 {
                break;
            }
            let step = if rsp[1] == 1 { 4 } else { 18 };
            let mut last = start as u16;
            for item in rsp[2..].chunks_exact(step) {
                let h = u16::from_le_bytes([item[0], item[1]]);
                if step == 4 && u16::from_le_bytes([item[2], item[3]]) == 0x2902 {
                    return Ok(h);
                }
                last = h;
            }
            start = last as u32 + 1;
        }
        Ok(value + 1) // the usual layout
    }
}

// --- link thread ------------------------------------------------------------

pub struct Link {
    stop: Arc<AtomicBool>,
    commands: std::sync::mpsc::Sender<Vec<u8>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Link {
    pub fn start(events: async_channel::Sender<Event>) -> Link {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let s = stop.clone();
        let thread = thread::Builder::new()
            .name("soundbar-link".into())
            .spawn(move || run(events, rx, s))
            .expect("start link thread");
        Link { stop, commands: tx, thread: Some(thread) }
    }

    pub fn send(&self, payload: Vec<u8>) {
        let _ = self.commands.send(payload);
    }

    pub fn command(&self, name: &str) {
        if let Some(p) = protocol::command(name) {
            self.send(p.to_vec());
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn wait(stop: &AtomicBool, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    stop.load(Ordering::Relaxed)
}

fn run(events: async_channel::Sender<Event>, commands: Receiver<Vec<u8>>, stop: Arc<AtomicBool>) {
    let status = |k: &'static str, t: String| {
        let _ = events.send_blocking(Event::Status(k, t));
    };
    let mut bluez = match Bluez::new() {
        Ok(b) => b,
        Err(e) => return status("disconnected", e),
    };
    let mut delay = Duration::from_secs(1);
    while !stop.load(Ordering::Relaxed) {
        match session(&mut bluez, &events, &commands, &stop) {
            Ok(()) => delay = Duration::from_secs(1),
            Err(e) => status("disconnected", e),
        }
        if wait(&stop, delay) {
            break;
        }
        delay = (delay * 2).min(Duration::from_secs(10));
    }
    bluez.stop_scan();
    status("stopped", String::new());
}

fn session(
    bluez: &mut Bluez,
    events: &async_channel::Sender<Event>,
    commands: &Receiver<Vec<u8>>,
    stop: &AtomicBool,
) -> Result<()> {
    let status = |k: &'static str, t: String| {
        let _ = events.send_blocking(Event::Status(k, t));
    };
    status("searching", "Searching for the sound bar".into());
    bluez.start_scan()?;
    let end = Instant::now() + Duration::from_secs(20);
    let target = loop {
        if let Some(t) = bluez.find()? {
            break t;
        }
        if Instant::now() > end {
            return Err("Sound bar not found. Is it on and in range?".into());
        }
        if wait(stop, Duration::from_millis(500)) {
            return Ok(());
        }
    };
    // An active discovery delays the kernel's own connect scan.
    bluez.stop_scan();
    status("connecting", format!("Connecting to {}", target.name));

    // The kernel connect fails at times (ENOSYS, EBUSY) while it has not
    // seen the advertising yet: retry a few times.
    let mut attempt = 1;
    let mut att = loop {
        match Att::connect(&target) {
            Ok(a) => break a,
            Err(e) if attempt < 6 => {
                attempt += 1;
                if wait(stop, Duration::from_secs(1)) {
                    return Ok(());
                }
                let _ = e;
            }
            Err(e) => return Err(e.to_string()),
        }
    };

    // Shared between the notify callback and this loop:
    // decoder, state, notify handle, time of last reply, device id seen.
    let shared = Arc::new(std::sync::Mutex::new((Decoder::default(), State::default(), 0u16, Instant::now(), false)));
    let cb_shared = shared.clone();
    let cb_events = events.clone();
    att.notify = Box::new(move |handle, value| {
        let mut g = cb_shared.lock().unwrap();
        let (decoder, state, notify_handle, last_rx, got_id) = &mut *g;
        if handle != *notify_handle {
            return;
        }
        *last_rx = Instant::now();
        for p in decoder.feed(value) {
            if p[0] == 0x04 {
                *got_id = true;
            }
            if state.apply(&p) {
                let _ = cb_events.send_blocking(Event::State(Box::new(state.clone())));
            }
        }
    });

    let chars = att.characteristics()?;
    let write = chars.iter().find(|c| c.2 == WRITE_UUID).map(|c| c.1);
    let notify_idx = chars.iter().position(|c| c.2 == NOTIFY_UUID);
    let (Some(write), Some(i)) = (write, notify_idx) else {
        return Err("This device has no Yamaha control service".into());
    };
    let notify_value = chars[i].1;
    let notify_end = chars.get(i + 1).map(|c| c.0 - 1).unwrap_or(0xFFFF);
    let cccd = att.find_cccd(notify_value, notify_end)?.to_le_bytes();
    let rsp = att.request(&[WRITE_REQ, cccd[0], cccd[1], 0x01, 0x00])?;
    if rsp[0] != WRITE_RSP {
        return Err("Could not turn on notifications".into());
    }
    shared.lock().unwrap().2 = notify_value;

    let w = write.to_le_bytes();
    let send = |att: &Att, payload: &[u8]| -> Result<()> {
        let mut pdu = vec![WRITE_CMD, w[0], w[1]];
        pdu.extend(protocol::encode(payload));
        att.send(&pdu)
    };

    // Handshake: repeat until the bar sends its device id.
    let end = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut next = Instant::now();
    while !shared.lock().unwrap().4 {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if Instant::now() > end {
            return Err("The sound bar did not answer the handshake".into());
        }
        if Instant::now() >= next {
            send(&att, protocol::HANDSHAKE)?;
            next = Instant::now() + Duration::from_secs(1);
        }
        att.pump(Duration::from_millis(100))?;
    }

    status("connected", format!("Connected to {}", target.name));
    shared.lock().unwrap().3 = Instant::now();
    let mut next_poll = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if shared.lock().unwrap().3.elapsed() > SILENCE_TIMEOUT {
            return Err("The sound bar stopped answering".into());
        }
        loop {
            match commands.try_recv() {
                Ok(p) => send(&att, &p)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if Instant::now() >= next_poll {
            send(&att, protocol::STATUS_REQUEST)?;
            next_poll = Instant::now() + POLL_INTERVAL;
        }
        att.pump(Duration::from_millis(50))?;
    }
    Ok(())
}
