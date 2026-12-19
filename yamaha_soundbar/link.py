# SPDX-License-Identifier: AGPL-3.0-or-later
"""BLE link to the sound bar.

BlueZ's own GATT client writes the "Client Supported Features" characteristic
right after it connects. The SR-B40A never answers that write, so every later
request waits and the bar drops the link after about 7 seconds. To avoid this,
this module opens its own ATT channel (L2CAP fixed channel 4). When a program
owns that channel, bluetoothd does not attach its GATT client to the link.

BlueZ (over D-Bus) is used only to find the adapter and to scan, so that the
kernel sees the bar's advertising.
"""

from __future__ import annotations

import logging
import queue
import select
import socket
import threading
import time
import uuid
from dataclasses import dataclass
from typing import Callable

from gi.repository import Gio, GLib

from . import protocol

log = logging.getLogger(__name__)

SERVICE_UUID = "945ca2b0-852c-4ab8-b654-354df41c2795"
WRITE_UUID = "0c50e7fa-594c-408b-ae0d-b53b884b7c08"
NOTIFY_UUID = "5cafe9de-e7b0-4e0b-8fb9-2da91a7ae3ed"
CCCD_UUID16 = 0x2902
CHARACTERISTIC_UUID16 = 0x2803

ATT_CID = 4
ATT_MTU = 64

# ATT opcodes
ERROR_RSP = 0x01
MTU_REQ, MTU_RSP = 0x02, 0x03
FIND_INFO_REQ, FIND_INFO_RSP = 0x04, 0x05
READ_BY_TYPE_REQ, READ_BY_TYPE_RSP = 0x08, 0x09
WRITE_REQ, WRITE_RSP = 0x12, 0x13
WRITE_CMD = 0x52
NOTIFY = 0x1B
INDICATE, CONFIRM = 0x1D, 0x1E
ERR_REQUEST_NOT_SUPPORTED = 0x06
ERR_ATTRIBUTE_NOT_FOUND = 0x0A

POLL_INTERVAL = 1.0
HANDSHAKE_TIMEOUT = 12.0
SILENCE_TIMEOUT = 5.0  # same as the official app


class LinkError(Exception):
    pass


@dataclass
class Target:
    adapter_path: str
    adapter_address: str
    address: str
    address_type: str  # "public" or "random"
    name: str


def _uuid128(raw: bytes) -> str:
    return str(uuid.UUID(bytes=raw[::-1]))


NAME_PREFIXES = ("SR-", "YAS-", "ATS-")


def _looks_like_bar(d: dict) -> bool:
    if SERVICE_UUID in [u.lower() for u in d.get("UUIDs", [])]:
        return True
    # Only BLE (random address) entries carry the control service.
    return (d.get("AddressType") == "random"
            and str(d.get("Name", "")).upper().startswith(NAME_PREFIXES))


def _uuid16_of(raw: bytes) -> int | None:
    if len(raw) == 2:
        return int.from_bytes(raw, "little")
    return None


class BluezScanner:
    """Finds the adapter and the bar through BlueZ D-Bus."""

    def __init__(self) -> None:
        self.bus = Gio.bus_get_sync(Gio.BusType.SYSTEM)
        self._discovering_on: str | None = None

    def _call(self, path, iface, method, args=None, timeout=10000):
        return self.bus.call_sync(
            "org.bluez", path, iface, method, args, None,
            Gio.DBusCallFlags.NONE, timeout, None)

    def objects(self) -> dict:
        res = self._call("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects")
        return res.unpack()[0]

    def adapter(self) -> tuple[str, str]:
        for path, ifaces in sorted(self.objects().items()):
            a = ifaces.get("org.bluez.Adapter1")
            if a and a.get("Powered"):
                return path, a["Address"]
        raise LinkError("No powered Bluetooth adapter")

    def find(self, wanted_address: str | None) -> Target | None:
        adapter_path, adapter_address = self.adapter()
        for path, ifaces in self.objects().items():
            d = ifaces.get("org.bluez.Device1")
            if not d or not path.startswith(adapter_path + "/"):
                continue
            if wanted_address:
                if d.get("Address", "").upper() != wanted_address.upper():
                    continue
            elif not _looks_like_bar(d):
                continue
            return Target(adapter_path, adapter_address, d["Address"],
                          d.get("AddressType", "public"), d.get("Name", d["Address"]))
        return None

    def start_scan(self) -> None:
        adapter_path, _ = self.adapter()
        if self._discovering_on == adapter_path:
            return
        flt = {"Transport": GLib.Variant("s", "le"),
               "DuplicateData": GLib.Variant("b", False)}
        self._call(adapter_path, "org.bluez.Adapter1", "SetDiscoveryFilter",
                   GLib.Variant("(a{sv})", (flt,)))
        try:
            self._call(adapter_path, "org.bluez.Adapter1", "StartDiscovery")
        except GLib.Error as e:
            if "InProgress" not in str(e):
                raise
        self._discovering_on = adapter_path

    def stop_scan(self) -> None:
        if not self._discovering_on:
            return
        try:
            self._call(self._discovering_on, "org.bluez.Adapter1", "StopDiscovery")
        except GLib.Error:
            pass
        self._discovering_on = None


class AttChannel:
    """Minimal ATT client over a raw L2CAP socket."""

    def __init__(self, target: Target, on_notify: Callable[[int, bytes], None]) -> None:
        self.target = target
        self.on_notify = on_notify
        self.sock: socket.socket | None = None

    def connect(self, timeout: float = 10.0) -> None:
        s = socket.socket(socket.AF_BLUETOOTH, socket.SOCK_SEQPACKET, socket.BTPROTO_L2CAP)
        s.settimeout(timeout)
        try:
            s.bind((self.target.adapter_address, 0, ATT_CID, socket.BDADDR_LE_PUBLIC))
            addr_type = (socket.BDADDR_LE_RANDOM if self.target.address_type == "random"
                         else socket.BDADDR_LE_PUBLIC)
            s.connect((self.target.address, 0, ATT_CID, addr_type))
        except OSError:
            s.close()
            raise
        s.setblocking(False)
        self.sock = s

    def close(self) -> None:
        if self.sock:
            try:
                self.sock.close()
            except OSError:
                pass
            self.sock = None

    def send(self, pdu: bytes) -> None:
        if not self.sock:
            raise LinkError("not connected")
        self.sock.send(pdu)

    def pump(self, timeout: float) -> bytes | None:
        """Wait up to ``timeout`` for one PDU and handle what the bar sends
        on its own. Return a response PDU (for our request), else None."""
        if not self.sock:
            raise LinkError("not connected")
        r, _, _ = select.select([self.sock], [], [], max(0.0, timeout))
        if not r:
            return None
        pdu = self.sock.recv(1024)
        if not pdu:
            raise LinkError("link closed")
        op = pdu[0]
        if op == NOTIFY and len(pdu) >= 3:
            self.on_notify(int.from_bytes(pdu[1:3], "little"), pdu[3:])
            return None
        if op == INDICATE and len(pdu) >= 3:
            self.send(bytes([CONFIRM]))
            self.on_notify(int.from_bytes(pdu[1:3], "little"), pdu[3:])
            return None
        if op == MTU_REQ:
            self.send(bytes([MTU_RSP]) + ATT_MTU.to_bytes(2, "little"))
            return None
        if op & 0x40:  # a command from the bar: no answer needed
            return None
        if op in (0x04, 0x06, 0x08, 0x0A, 0x0C, 0x0E, 0x10, 0x12, 0x16, 0x18, 0x20):
            # A request to our (empty) GATT server.
            handle = pdu[1:3] if len(pdu) >= 3 else b"\x00\x00"
            err = ERR_ATTRIBUTE_NOT_FOUND if op in (0x04, 0x06, 0x08, 0x10) else ERR_REQUEST_NOT_SUPPORTED
            self.send(bytes([ERROR_RSP, op]) + handle + bytes([err]))
            return None
        return pdu

    def request(self, pdu: bytes, timeout: float = 3.0) -> bytes:
        self.send(pdu)
        end = time.monotonic() + timeout
        while True:
            left = end - time.monotonic()
            if left <= 0:
                raise LinkError(f"no answer to ATT request 0x{pdu[0]:02x}")
            rsp = self.pump(left)
            if rsp is not None:
                return rsp

    def characteristics(self) -> list[tuple[int, int, int, str]]:
        """Return (declaration handle, properties, value handle, uuid)."""
        out = []
        start = 0x0001
        while start <= 0xFFFF:
            rsp = self.request(bytes([READ_BY_TYPE_REQ]) + start.to_bytes(2, "little")
                               + b"\xff\xff" + CHARACTERISTIC_UUID16.to_bytes(2, "little"))
            if rsp[0] == ERROR_RSP:
                break
            if rsp[0] != READ_BY_TYPE_RSP:
                raise LinkError(f"unexpected PDU {rsp.hex()}")
            size = rsp[1]
            last = start
            for i in range(2, len(rsp) - size + 1, size):
                e = rsp[i:i + size]
                decl = int.from_bytes(e[0:2], "little")
                props = e[2]
                value = int.from_bytes(e[3:5], "little")
                raw = e[5:]
                u = _uuid128(raw) if len(raw) == 16 else f"{int.from_bytes(raw, 'little'):04x}"
                out.append((decl, props, value, u))
                last = decl
            start = last + 1
        return out

    def find_cccd(self, value_handle: int, end_handle: int) -> int:
        start = value_handle + 1
        while start <= end_handle:
            rsp = self.request(bytes([FIND_INFO_REQ]) + start.to_bytes(2, "little")
                               + end_handle.to_bytes(2, "little"))
            if rsp[0] != FIND_INFO_RSP:
                break
            step = 4 if rsp[1] == 1 else 18
            last = start
            for i in range(2, len(rsp) - step + 1, step):
                h = int.from_bytes(rsp[i:i + 2], "little")
                if _uuid16_of(rsp[i + 2:i + step]) == CCCD_UUID16:
                    return h
                last = h
            start = last + 1
        # Fall back to the usual layout.
        return value_handle + 1


class SoundbarLink:
    """Keeps a link to the bar in a worker thread.

    Callbacks run in the worker thread; GUI code must hand them over to its
    main loop (for example with GLib.idle_add).
    """

    def __init__(self, address: str | None = None,
                 on_state: Callable[[protocol.State], None] | None = None,
                 on_status: Callable[[str, str], None] | None = None) -> None:
        self.address = address
        self.on_state = on_state or (lambda s: None)
        self.on_status = on_status or (lambda kind, text: None)
        self.state = protocol.State()
        self._queue: queue.Queue[bytes] = queue.Queue()
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._decoder = protocol.Decoder()
        self._notify_handle = 0
        self._last_rx = 0.0
        self._got_id = False

    # public API -----------------------------------------------------------
    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._run, name="soundbar-link", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        if self._thread:
            self._thread.join(timeout=3)

    def send(self, payload: bytes) -> None:
        self._queue.put(payload)

    def command(self, name: str) -> None:
        self.send(protocol.COMMANDS[name])

    def set_volume(self, level: int) -> None:
        self.send(protocol.set_volume(level))

    # worker ---------------------------------------------------------------
    def _status(self, kind: str, text: str) -> None:
        log.info("%s: %s", kind, text)
        self.on_status(kind, text)

    def _run(self) -> None:
        scanner = BluezScanner()
        delay = 1.0
        while not self._stop.is_set():
            try:
                self._session(scanner)
                delay = 1.0
            except (OSError, LinkError, GLib.Error) as e:
                log.debug("session ended", exc_info=True)
                self._status("disconnected", str(e))
            if self._stop.wait(delay):
                break
            delay = min(delay * 2, 10.0)
        scanner.stop_scan()
        self._status("stopped", "")

    def _session(self, scanner: BluezScanner) -> None:
        self._status("searching", "Searching for the sound bar")
        scanner.start_scan()
        target = None
        end = time.monotonic() + 20
        while target is None and time.monotonic() < end and not self._stop.is_set():
            target = scanner.find(self.address)
            if target is None:
                self._stop.wait(0.5)
        if target is None:
            raise LinkError("Sound bar not found. Is it on and in range?")

        # An active discovery delays the kernel's own connect scan.
        scanner.stop_scan()
        self._status("connecting", f"Connecting to {target.name}")
        att = AttChannel(target, self._on_notify)
        # The kernel connect fails at times (ENOSYS, EBUSY) while it has not
        # seen the advertising yet. Retry a few times with the scan running.
        for attempt in range(6):
            try:
                t0 = time.monotonic()
                att.connect()
                log.debug("socket connected in %.2fs", time.monotonic() - t0)
                break
            except OSError as e:
                log.debug("connect attempt %d: %s", attempt + 1, e)
                if attempt == 5 or self._stop.wait(1.0):
                    raise
        try:
            self._serve(att, target)
        finally:
            att.close()

    def _serve(self, att: AttChannel, target: Target) -> None:
        t0 = time.monotonic()
        chars = att.characteristics()
        log.debug("characteristics found in %.2fs", time.monotonic() - t0)
        write_handle = notify_handle = None
        notify_end = 0xFFFF
        for i, (decl, props, value, u) in enumerate(chars):
            if u == WRITE_UUID:
                write_handle = value
            elif u == NOTIFY_UUID:
                notify_handle = value
                notify_end = chars[i + 1][0] - 1 if i + 1 < len(chars) else 0xFFFF
        if write_handle is None or notify_handle is None:
            raise LinkError("This device has no Yamaha control service")
        cccd = att.find_cccd(notify_handle, notify_end)
        rsp = att.request(bytes([WRITE_REQ]) + cccd.to_bytes(2, "little") + b"\x01\x00")
        if rsp[0] != WRITE_RSP:
            raise LinkError(f"Could not turn on notifications: {rsp.hex()}")
        self._notify_handle = notify_handle

        def write(payload: bytes) -> None:
            att.send(bytes([WRITE_CMD]) + write_handle.to_bytes(2, "little")
                     + protocol.encode(payload))

        # Handshake: repeat until the bar sends its device id.
        self._got_id = False
        self._decoder = protocol.Decoder()
        end = time.monotonic() + HANDSHAKE_TIMEOUT
        next_hs = 0.0
        while not self._got_id:
            if self._stop.is_set():
                return
            now = time.monotonic()
            if now > end:
                raise LinkError("The sound bar did not answer the handshake")
            if now >= next_hs:
                write(protocol.HANDSHAKE)
                next_hs = now + 1.0
            att.pump(0.1)

        log.debug("handshake done in %.2fs", time.monotonic() - t0)
        self._status("connected", f"Connected to {target.name}")
        self._last_rx = time.monotonic()
        next_poll = 0.0
        while not self._stop.is_set():
            now = time.monotonic()
            if now - self._last_rx > SILENCE_TIMEOUT:
                raise LinkError("The sound bar stopped answering")
            try:
                while True:
                    write(self._queue.get_nowait())
            except queue.Empty:
                pass
            if now >= next_poll:
                write(protocol.STATUS_REQUEST)
                next_poll = now + POLL_INTERVAL
            att.pump(0.05)

    def _on_notify(self, handle: int, value: bytes) -> None:
        if handle != self._notify_handle:
            return
        self._last_rx = time.monotonic()
        for payload in self._decoder.feed(value):
            log.debug("rx %s", payload.hex())
            if payload[0] == 0x04:
                self._got_id = True
            if self.state.apply(payload):
                self.on_state(self.state)
