# SPDX-License-Identifier: AGPL-3.0-or-later
"""Yamaha sound bar control protocol (SR-B40A, SR-C20A and similar).

Packets are framed as ``CC AA <len> <payload> <checksum>``, where the checksum
is the two's complement of ``len + sum(payload)``. The same framing is used by
the YAS-207 (see wejn/yamaha-yas-207) and the SR-C20A
(see MichaelObst/yamaha-sr-c20a).
"""

from __future__ import annotations

from dataclasses import dataclass, field

SYNC = b"\xcc\xaa"

# Sent by the official app, repeated every second until the bar answers
# with a device id packet (first payload byte 0x04).
HANDSHAKE = b"\x01" + b"HTS Cont"

# Ask for a full status report (answer: first payload byte 0x05).
# The official app sends this every second; the bar drops the link otherwise.
STATUS_REQUEST = b"\x03\x05"

# Commands, as listed by the official app.
COMMANDS: dict[str, bytes] = {
    "power_on": bytes([0x40, 0x78, 0x7E]),
    "power_standby": bytes([0x40, 0x78, 0x7F]),
    "input_tv": bytes([0x40, 0x78, 0xDF]),
    "input_optical": bytes([0x40, 0x78, 0x49]),
    "input_bluetooth": bytes([0x40, 0x78, 0x29]),
    "input_analog": bytes([0x40, 0x78, 0xD1]),
    "input_hdmi": bytes([0x40, 0x78, 0x4A]),
    "mute_on": bytes([0x40, 0x7E, 0xA2]),
    "mute_off": bytes([0x40, 0x7E, 0xA3]),
    "volume_up": bytes([0x40, 0x78, 0x1E]),
    "volume_down": bytes([0x40, 0x78, 0x1F]),
    "mode_3d_surround": bytes([0x40, 0x78, 0xC9]),
    "mode_surround": bytes([0x40, 0x78, 0xB4]),
    "mode_stereo": bytes([0x40, 0x78, 0x50]),
    "program_movie": bytes([0x40, 0x78, 0xD9]),
    "program_game": bytes([0x40, 0x78, 0xDC]),
    "program_standard": bytes([0x40, 0x7E, 0xF1]),
    "program_tv": bytes([0x40, 0x7E, 0xF1]),
    "program_sports": bytes([0x40, 0x7E, 0xDB]),
    "program_music": bytes([0x40, 0x78, 0xDA]),
    "clear_voice_on": bytes([0x40, 0x7E, 0x80]),
    "clear_voice_off": bytes([0x40, 0x7E, 0x82]),
    "bass_ext_on": bytes([0x40, 0x78, 0x6E]),
    "bass_ext_off": bytes([0x40, 0x78, 0x6F]),
    "subwoofer_up": bytes([0x40, 0x78, 0x4C]),
    "subwoofer_down": bytes([0x40, 0x78, 0x4D]),
    "bass_up": bytes([0x40, 0x78, 0x53]),
    "bass_down": bytes([0x40, 0x78, 0x54]),
    "treble_up": bytes([0x40, 0x78, 0x55]),
    "treble_down": bytes([0x40, 0x78, 0x56]),
    "led_bright": bytes([0x51, 0x00]),
    "led_dim": bytes([0x51, 0x01]),
    "led_off": bytes([0x51, 0x02]),
}

VOLUME_MAX = 50


def set_volume(level: int) -> bytes:
    """Payload that sets the volume to an absolute level."""
    return bytes([0x41, max(0, min(VOLUME_MAX, int(level)))])


def checksum(payload: bytes) -> int:
    return -(len(payload) + sum(payload)) & 0xFF


def encode(payload: bytes) -> bytes:
    if not 0 < len(payload) < 256:
        raise ValueError("payload length must be 1..255")
    return SYNC + bytes([len(payload)]) + payload + bytes([checksum(payload)])


class Decoder:
    """Stream decoder: feed bytes, get complete, checked payloads."""

    def __init__(self) -> None:
        self._buf = bytearray()

    def feed(self, data: bytes) -> list[bytes]:
        self._buf += data
        out: list[bytes] = []
        while True:
            start = self._buf.find(SYNC)
            if start < 0:
                # Keep a trailing 0xCC: it can start the next packet.
                keep = 1 if self._buf.endswith(b"\xcc") else 0
                del self._buf[: len(self._buf) - keep]
                return out
            del self._buf[:start]
            if len(self._buf) < 3:
                return out
            length = self._buf[2]
            end = 3 + length + 1
            if len(self._buf) < end:
                return out
            payload = bytes(self._buf[3 : 3 + length])
            if self._buf[end - 1] == checksum(payload):
                out.append(payload)
                del self._buf[:end]
            else:
                # Bad packet: skip this sync and look for the next one.
                del self._buf[:2]


INPUTS = {0x00: "hdmi", 0x05: "bluetooth", 0x07: "tv", 0x0A: "optical", 0x0C: "analog"}
PROGRAMS = {0x03: "movie", 0x08: "music", 0x09: "sports", 0x0A: "standard", 0x0C: "game"}
LEDS = {0: "bright", 1: "dim", 2: "off"}

# Model byte in the device id reply, with the inputs and sound programs that
# the official app offers for it.
_B = (("tv", "optical", "bluetooth"), ("stereo", "standard", "movie", "game"))
_C = (("tv", "optical", "bluetooth", "analog"), ("stereo", "standard", "movie", "game"))
_Y = (("hdmi", "tv", "analog", "bluetooth"),
      ("stereo", "tv", "movie", "music", "sports", "game"))
MODELS: dict[int, tuple[str, tuple[tuple[str, ...], tuple[str, ...]]]] = {
    0x20: ("YAS-108", _Y), 0x21: ("ATS-1080", _Y), 0x22: ("ESB-1080", _Y),
    0x23: ("SR-B20A", _B), 0x24: ("ATS-B200", _B),
    0x25: ("SR-C20A", _C), 0x26: ("ATS-C200", _C),
    0x27: ("SR-C30A", _C), 0x28: ("ATS-C300", _C),
    0x29: ("SR-B30A", _B), 0x2A: ("ATS-B300", _B),
    0x2B: ("SR-B40A", _B), 0x2C: ("ATS-B400", _B),
    0x2D: ("B200A", _C),
}
DEFAULT_FEATURES = _C

SUBWOOFER_MIN, SUBWOOFER_MAX = -4, 4
TONE_MIN, TONE_MAX = -6, 6


def _name(table: dict[int, str], value: int) -> str:
    return table.get(value, f"0x{value:02x}")


def _signed(b: int) -> int:
    return b - 256 if b > 127 else b


@dataclass
class State:
    """Last known state of the bar. ``None`` means not reported yet."""

    power: bool | None = None
    input: str | None = None
    mute: bool | None = None
    volume: int | None = None
    subwoofer: int | None = None  # -4..4
    bass: int | None = None  # -6..6
    treble: int | None = None  # -6..6
    program: str | None = None  # "stereo" or a surround program
    surround_3d: bool | None = None
    bass_ext: bool | None = None
    clear_voice: bool | None = None
    led: str | None = None
    model: str | None = None
    region: int | None = None
    firmware: str | None = None
    features: tuple[tuple[str, ...], tuple[str, ...]] = DEFAULT_FEATURES
    raw: dict[int, bytes] = field(default_factory=dict)
    last_kind: int | None = None  # id of the last payload applied

    @property
    def inputs(self) -> tuple[str, ...]:
        return self.features[0]

    @property
    def programs(self) -> tuple[str, ...]:
        return self.features[1]

    def _sound(self, b: bytes) -> None:
        # b[0] unused, b[1]: 1 = stereo, b[2]: program, b[3]: effect flags
        if b[1] == 1:
            self.program = "stereo"
        elif b[2] == 0x0A and "standard" not in self.programs:
            self.program = "tv"
        else:
            self.program = PROGRAMS.get(b[2], "stereo")
        self.clear_voice = bool(b[3] & 0x04)
        self.bass_ext = bool(b[3] & 0x20)
        self.surround_3d = bool(b[3] & 0x40)

    def _subwoofer(self, raw: int) -> None:
        if 0 <= raw <= 32:
            self.subwoofer = (raw - 16) // 4

    def _tone(self, treble: int, bass: int) -> None:
        # The bar sends treble first, then bass.
        treble, bass = _signed(treble), _signed(bass)
        if TONE_MIN <= bass <= TONE_MAX:
            self.bass = bass
        if TONE_MIN <= treble <= TONE_MAX:
            self.treble = treble

    def _volume(self, mute: int, volume: int) -> None:
        self.mute = bool(mute)
        if 0 <= volume <= VOLUME_MAX:
            self.volume = volume

    def apply(self, p: bytes) -> bool:
        """Update from one payload. Return True if the payload was known."""
        if not p:
            return False
        kind = p[0]
        self.raw[kind] = p
        self.last_kind = kind
        if kind == 0x04 and len(p) >= 7:
            name, self.features = MODELS.get(p[4], (f"0x{p[4]:02x}", DEFAULT_FEATURES))
            self.model = name
            self.region = p[5]
            self.firmware = f"{p[6]}.{p[7]:02d}" if len(p) >= 8 else str(p[6])
        elif kind == 0x05 and len(p) >= 13:
            self.power = bool(p[2] & 0x01)
            if p[3] in INPUTS:
                self.input = INPUTS[p[3]]
            self._volume(p[4], p[5])
            self._subwoofer(p[6])
            self._tone(p[7], p[8])
            self._sound(p[9:13])
            if len(p) >= 14:
                self.led = LEDS.get(p[13], "off")
        elif kind == 0x10 and len(p) >= 2:
            self.power = bool(p[1] & 0x01)
        elif kind == 0x11 and len(p) >= 2:
            if p[1] in INPUTS:
                self.input = INPUTS[p[1]]
        elif kind == 0x12 and len(p) >= 3:
            self._volume(p[1], p[2])
        elif kind == 0x13 and len(p) >= 2:
            self._subwoofer(p[1])
        elif kind == 0x14 and len(p) >= 3:
            self._tone(p[1], p[2])
        elif kind == 0x15 and len(p) >= 5:
            self._sound(p[1:5])
        elif kind == 0x24 and len(p) >= 2:
            self.led = LEDS.get(p[1], "off")
        else:
            return False
        return True
