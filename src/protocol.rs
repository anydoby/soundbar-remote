// SPDX-License-Identifier: AGPL-3.0-or-later
//! Yamaha sound bar control protocol (SR-B40A, SR-C20A and similar).
//!
//! Packets are framed as `CC AA <len> <payload> <checksum>`; the checksum is
//! the two's complement of `len + sum(payload)`.

use std::collections::HashMap;

const SYNC: [u8; 2] = [0xCC, 0xAA];

/// Sent every second until the bar answers with its device id (0x04).
pub const HANDSHAKE: &[u8] = b"\x01HTS Cont";
/// Full status request. Must be sent every second, or the bar drops the link.
pub const STATUS_REQUEST: &[u8] = &[0x03, 0x05];

pub const VOLUME_MAX: u8 = 50;

/// The names that [`command`] knows, for help texts.
pub const COMMAND_NAMES: &[&str] = &[
    "power_on", "power_standby", "input_tv", "input_optical", "input_bluetooth",
    "input_analog", "input_hdmi", "mute_on", "mute_off", "volume_up", "volume_down",
    "mode_3d_surround", "mode_surround", "mode_stereo", "program_movie", "program_game",
    "program_standard", "program_tv", "program_sports", "program_music", "clear_voice_on",
    "clear_voice_off", "bass_ext_on", "bass_ext_off", "subwoofer_up", "subwoofer_down",
    "bass_up", "bass_down", "treble_up", "treble_down", "led_bright", "led_dim", "led_off",
];

pub fn command(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "power_on" => &[0x40, 0x78, 0x7E],
        "power_standby" => &[0x40, 0x78, 0x7F],
        "input_tv" => &[0x40, 0x78, 0xDF],
        "input_optical" => &[0x40, 0x78, 0x49],
        "input_bluetooth" => &[0x40, 0x78, 0x29],
        "input_analog" => &[0x40, 0x78, 0xD1],
        "input_hdmi" => &[0x40, 0x78, 0x4A],
        "mute_on" => &[0x40, 0x7E, 0xA2],
        "mute_off" => &[0x40, 0x7E, 0xA3],
        "volume_up" => &[0x40, 0x78, 0x1E],
        "volume_down" => &[0x40, 0x78, 0x1F],
        "mode_3d_surround" => &[0x40, 0x78, 0xC9],
        "mode_surround" => &[0x40, 0x78, 0xB4],
        "mode_stereo" => &[0x40, 0x78, 0x50],
        "program_movie" => &[0x40, 0x78, 0xD9],
        "program_game" => &[0x40, 0x78, 0xDC],
        "program_standard" | "program_tv" => &[0x40, 0x7E, 0xF1],
        "program_sports" => &[0x40, 0x7E, 0xDB],
        "program_music" => &[0x40, 0x78, 0xDA],
        "clear_voice_on" => &[0x40, 0x7E, 0x80],
        "clear_voice_off" => &[0x40, 0x7E, 0x82],
        "bass_ext_on" => &[0x40, 0x78, 0x6E],
        "bass_ext_off" => &[0x40, 0x78, 0x6F],
        "subwoofer_up" => &[0x40, 0x78, 0x4C],
        "subwoofer_down" => &[0x40, 0x78, 0x4D],
        "bass_up" => &[0x40, 0x78, 0x53],
        "bass_down" => &[0x40, 0x78, 0x54],
        "treble_up" => &[0x40, 0x78, 0x55],
        "treble_down" => &[0x40, 0x78, 0x56],
        "led_bright" => &[0x51, 0x00],
        "led_dim" => &[0x51, 0x01],
        "led_off" => &[0x51, 0x02],
        _ => return None,
    })
}

pub fn set_volume(level: i32) -> Vec<u8> {
    vec![0x41, level.clamp(0, VOLUME_MAX as i32) as u8]
}

pub fn checksum(payload: &[u8]) -> u8 {
    let sum = payload.iter().fold(payload.len() as u8, |a, b| a.wrapping_add(*b));
    sum.wrapping_neg()
}

pub fn encode(payload: &[u8]) -> Vec<u8> {
    assert!(!payload.is_empty() && payload.len() < 256);
    let mut out = Vec::with_capacity(payload.len() + 4);
    out.extend_from_slice(&SYNC);
    out.push(payload.len() as u8);
    out.extend_from_slice(payload);
    out.push(checksum(payload));
    out
}

/// Stream decoder: feed bytes, get complete, checked payloads.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            let Some(start) = self.buf.windows(2).position(|w| w == SYNC) else {
                // Keep a trailing 0xCC: it can start the next packet.
                let keep = usize::from(self.buf.last() == Some(&0xCC));
                self.buf.drain(..self.buf.len() - keep);
                return out;
            };
            self.buf.drain(..start);
            if self.buf.len() < 3 {
                return out;
            }
            let len = self.buf[2] as usize;
            let end = 3 + len + 1;
            if self.buf.len() < end {
                return out;
            }
            let payload = self.buf[3..3 + len].to_vec();
            if self.buf[end - 1] == checksum(&payload) {
                out.push(payload);
                self.buf.drain(..end);
            } else {
                // Bad packet: skip this sync and look for the next one.
                self.buf.drain(..2);
            }
        }
    }
}

fn input_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => "hdmi",
        0x05 => "bluetooth",
        0x07 => "tv",
        0x0A => "optical",
        0x0C => "analog",
        _ => return None,
    })
}

fn program_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x03 => "movie",
        0x08 => "music",
        0x09 => "sports",
        0x0A => "standard",
        0x0C => "game",
        _ => return None,
    })
}

fn led_name(code: u8) -> &'static str {
    match code {
        0 => "bright",
        1 => "dim",
        _ => "off",
    }
}

/// Inputs and sound programs that the official app offers for a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Features {
    pub inputs: &'static [&'static str],
    pub programs: &'static [&'static str],
}

const B_SERIES: Features = Features {
    inputs: &["tv", "optical", "bluetooth"],
    programs: &["stereo", "standard", "movie", "game"],
};
const C_SERIES: Features = Features {
    inputs: &["tv", "optical", "bluetooth", "analog"],
    programs: &["stereo", "standard", "movie", "game"],
};
const YAS: Features = Features {
    inputs: &["hdmi", "tv", "analog", "bluetooth"],
    programs: &["stereo", "tv", "movie", "music", "sports", "game"],
};

fn model(code: u8) -> Option<(&'static str, Features)> {
    Some(match code {
        0x20 => ("YAS-108", YAS),
        0x21 => ("ATS-1080", YAS),
        0x22 => ("ESB-1080", YAS),
        0x23 => ("SR-B20A", B_SERIES),
        0x24 => ("ATS-B200", B_SERIES),
        0x25 => ("SR-C20A", C_SERIES),
        0x26 => ("ATS-C200", C_SERIES),
        0x27 => ("SR-C30A", C_SERIES),
        0x28 => ("ATS-C300", C_SERIES),
        0x29 => ("SR-B30A", B_SERIES),
        0x2A => ("ATS-B300", B_SERIES),
        0x2B => ("SR-B40A", B_SERIES),
        0x2C => ("ATS-B400", B_SERIES),
        0x2D => ("B200A", C_SERIES),
        _ => return None,
    })
}

/// Last known state of the bar. `None` means not reported yet.
#[derive(Clone, Debug)]
pub struct State {
    pub power: Option<bool>,
    pub input: Option<&'static str>,
    pub mute: Option<bool>,
    pub volume: Option<u8>,
    pub subwoofer: Option<i32>,
    pub bass: Option<i32>,
    pub treble: Option<i32>,
    pub program: Option<&'static str>,
    pub surround_3d: Option<bool>,
    pub bass_ext: Option<bool>,
    pub clear_voice: Option<bool>,
    pub led: Option<&'static str>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub features: Features,
    pub last_kind: Option<u8>,
    pub raw: HashMap<u8, Vec<u8>>,
}

impl Default for State {
    fn default() -> Self {
        State {
            power: None,
            input: None,
            mute: None,
            volume: None,
            subwoofer: None,
            bass: None,
            treble: None,
            program: None,
            surround_3d: None,
            bass_ext: None,
            clear_voice: None,
            led: None,
            model: None,
            firmware: None,
            features: C_SERIES,
            last_kind: None,
            raw: HashMap::new(),
        }
    }
}

impl State {
    fn sound(&mut self, b: &[u8]) {
        // b[0] unused, b[1]: 1 = stereo, b[2]: program, b[3]: effect flags
        self.program = Some(if b[1] == 1 {
            "stereo"
        } else if b[2] == 0x0A && !self.features.programs.contains(&"standard") {
            "tv"
        } else {
            program_name(b[2]).unwrap_or("stereo")
        });
        self.clear_voice = Some(b[3] & 0x04 != 0);
        self.bass_ext = Some(b[3] & 0x20 != 0);
        self.surround_3d = Some(b[3] & 0x40 != 0);
    }

    fn subwoofer(&mut self, raw: u8) {
        if raw <= 32 {
            self.subwoofer = Some((raw as i32 - 16) / 4);
        }
    }

    /// The bar sends treble first, then bass.
    fn tone(&mut self, treble: u8, bass: u8) {
        let (treble, bass) = (treble as i8 as i32, bass as i8 as i32);
        if (-6..=6).contains(&bass) {
            self.bass = Some(bass);
        }
        if (-6..=6).contains(&treble) {
            self.treble = Some(treble);
        }
    }

    fn volume(&mut self, mute: u8, volume: u8) {
        self.mute = Some(mute != 0);
        if volume <= VOLUME_MAX {
            self.volume = Some(volume);
        }
    }

    /// Update from one payload. Return true if the payload was known.
    pub fn apply(&mut self, p: &[u8]) -> bool {
        let Some(&kind) = p.first() else { return false };
        self.raw.insert(kind, p.to_vec());
        self.last_kind = Some(kind);
        match (kind, p.len()) {
            (0x04, n) if n >= 7 => {
                let (name, features) = model(p[4])
                    .map(|(n, f)| (n.to_string(), f))
                    .unwrap_or((format!("0x{:02x}", p[4]), C_SERIES));
                self.model = Some(name);
                self.features = features;
                self.firmware = Some(if n >= 8 {
                    format!("{}.{:02}", p[6], p[7])
                } else {
                    p[6].to_string()
                });
            }
            (0x05, n) if n >= 13 => {
                self.power = Some(p[2] & 0x01 != 0);
                if let Some(i) = input_name(p[3]) {
                    self.input = Some(i);
                }
                self.volume(p[4], p[5]);
                self.subwoofer(p[6]);
                self.tone(p[7], p[8]);
                self.sound(&p[9..13]);
                if n >= 14 {
                    self.led = Some(led_name(p[13]));
                }
            }
            (0x10, n) if n >= 2 => self.power = Some(p[1] & 0x01 != 0),
            (0x11, n) if n >= 2 => {
                if let Some(i) = input_name(p[1]) {
                    self.input = Some(i);
                }
            }
            (0x12, n) if n >= 3 => self.volume(p[1], p[2]),
            (0x13, n) if n >= 2 => self.subwoofer(p[1]),
            (0x14, n) if n >= 3 => self.tone(p[1], p[2]),
            (0x15, n) if n >= 5 => self.sound(&p[1..5]),
            (0x24, n) if n >= 2 => self.led = Some(led_name(p[1])),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_name_is_known() {
        for name in COMMAND_NAMES {
            assert!(command(name).is_some(), "{name}");
        }
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn to_hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    // Packets recorded from an SR-B40A (firmware 1.02).
    const DEVICE_ID: &str = "ccaa08040001322b0701028c";
    const STATUS: &str = "ccaa0e05001105000d2000000000030001a6";
    const VOLUME_14: &str = "ccaa0312000edd";

    fn state(frames: &[&str]) -> State {
        let mut s = State::default();
        let mut d = Decoder::default();
        for f in frames {
            for p in d.feed(&hex(f)) {
                assert!(s.apply(&p));
            }
        }
        s
    }

    #[test]
    fn known_frames() {
        assert_eq!(to_hex(&encode(STATUS_REQUEST)), "ccaa020305f6");
        assert_eq!(to_hex(&encode(HANDSHAKE)), "ccaa090148545320436f6e7453");
        assert_eq!(to_hex(&encode(command("input_hdmi").unwrap())), "ccaa0340784afb");
        assert_eq!(to_hex(&encode(command("power_standby").unwrap())), "ccaa0340787fc6");
    }

    #[test]
    fn set_volume_is_clamped() {
        assert_eq!(set_volume(14), vec![0x41, 0x0E]);
        assert_eq!(set_volume(-3), vec![0x41, 0]);
        assert_eq!(set_volume(99), vec![0x41, VOLUME_MAX]);
    }

    #[test]
    fn split_and_joined_packets() {
        let data = hex(&format!("{DEVICE_ID}{STATUS}{VOLUME_14}"));
        let mut d = Decoder::default();
        let kinds: Vec<u8> = data.chunks(5).flat_map(|c| d.feed(c)).map(|p| p[0]).collect();
        assert_eq!(kinds, vec![0x04, 0x05, 0x12]);
    }

    #[test]
    fn bad_checksum_is_skipped() {
        let mut bad = hex(VOLUME_14);
        *bad.last_mut().unwrap() ^= 0xFF;
        bad.extend(hex(STATUS));
        let kinds: Vec<u8> = Decoder::default().feed(&bad).iter().map(|p| p[0]).collect();
        assert_eq!(kinds, vec![0x05]);
    }

    #[test]
    fn noise_before_sync() {
        let mut data = vec![0x00, 0xCC, 0x01];
        data.extend(hex(VOLUME_14));
        assert_eq!(Decoder::default().feed(&data).len(), 1);
    }

    #[test]
    fn device_id_and_status() {
        let s = state(&[DEVICE_ID, STATUS]);
        assert_eq!(s.model.as_deref(), Some("SR-B40A"));
        assert_eq!(s.firmware.as_deref(), Some("1.02"));
        assert_eq!(s.features.inputs, &["tv", "optical", "bluetooth"]);
        assert_eq!(s.power, Some(true));
        assert_eq!(s.input, Some("bluetooth"));
        assert_eq!(s.mute, Some(false));
        assert_eq!(s.volume, Some(13));
        assert_eq!(s.subwoofer, Some(4));
        assert_eq!((s.bass, s.treble), (Some(0), Some(0)));
        assert_eq!(s.program, Some("movie"));
        assert_eq!(s.surround_3d, Some(false));
        assert_eq!(s.led, Some("dim"));
    }

    #[test]
    fn events() {
        let mut s = state(&[STATUS, VOLUME_14]);
        assert_eq!(s.volume, Some(14));
        assert!(s.apply(&[0x10, 0x10]));
        assert_eq!(s.power, Some(false));
        assert!(s.apply(&[0x11, 0x0A]));
        assert_eq!(s.input, Some("optical"));
        assert!(s.apply(&[0x13, 0x08]));
        assert_eq!(s.subwoofer, Some(-2));
        assert!(s.apply(&[0x14, 0xFE, 0x03]));
        assert_eq!((s.treble, s.bass), (Some(-2), Some(3)));
        assert!(s.apply(&[0x15, 0x00, 0x01, 0x00, 0x00]));
        assert_eq!(s.program, Some("stereo"));
        assert!(s.apply(&[0x15, 0x00, 0x00, 0x0C, 0x64]));
        assert_eq!(s.program, Some("game"));
        assert_eq!((s.surround_3d, s.bass_ext, s.clear_voice), (Some(true), Some(true), Some(true)));
        assert!(s.apply(&[0x24, 0x02]));
        assert_eq!(s.led, Some("off"));
    }

    #[test]
    fn out_of_range_volume_is_ignored() {
        let mut s = state(&[STATUS]);
        s.apply(&[0x12, 0x00, 0x99]);
        assert_eq!(s.volume, Some(13));
    }
}
