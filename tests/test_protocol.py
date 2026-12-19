# SPDX-License-Identifier: AGPL-3.0-or-later
import unittest

from yamaha_soundbar import protocol as p

# Packets recorded from an SR-B40A (firmware 1.02).
DEVICE_ID = bytes.fromhex("ccaa08040001322b0701028c")
STATUS = bytes.fromhex("ccaa0e05001105000d2000000000030001a6")
VOLUME_14 = bytes.fromhex("ccaa0312000edd")


class EncodeTest(unittest.TestCase):
    def test_known_frames(self):
        self.assertEqual(p.encode(p.STATUS_REQUEST).hex(), "ccaa020305f6")
        self.assertEqual(p.encode(p.HANDSHAKE).hex(), "ccaa090148545320436f6e7453")
        self.assertEqual(p.encode(p.COMMANDS["input_hdmi"]).hex(), "ccaa0340784afb")
        self.assertEqual(p.encode(p.COMMANDS["power_standby"]).hex(), "ccaa0340787fc6")

    def test_set_volume_is_clamped(self):
        self.assertEqual(p.set_volume(14), b"\x41\x0e")
        self.assertEqual(p.set_volume(-3), b"\x41\x00")
        self.assertEqual(p.set_volume(99), bytes([0x41, p.VOLUME_MAX]))


class DecoderTest(unittest.TestCase):
    def test_split_and_joined_packets(self):
        d = p.Decoder()
        data = DEVICE_ID + STATUS + VOLUME_14
        out = []
        for i in range(0, len(data), 5):
            out += d.feed(data[i:i + 5])
        self.assertEqual([x[0] for x in out], [0x04, 0x05, 0x12])

    def test_bad_checksum_is_skipped(self):
        bad = bytearray(VOLUME_14)
        bad[-1] ^= 0xFF
        out = p.Decoder().feed(bytes(bad) + STATUS)
        self.assertEqual([x[0] for x in out], [0x05])

    def test_noise_before_sync(self):
        self.assertEqual(len(p.Decoder().feed(b"\x00\xcc\x01" + VOLUME_14)), 1)


class StateTest(unittest.TestCase):
    def state(self, *frames):
        s = p.State()
        d = p.Decoder()
        for f in frames:
            for payload in d.feed(f):
                self.assertTrue(s.apply(payload))
        return s

    def test_device_id(self):
        s = self.state(DEVICE_ID)
        self.assertEqual(s.model, "SR-B40A")
        self.assertEqual(s.firmware, "1.02")
        self.assertEqual(s.inputs, ("tv", "optical", "bluetooth"))

    def test_status(self):
        s = self.state(DEVICE_ID, STATUS)
        self.assertTrue(s.power)
        self.assertEqual(s.input, "bluetooth")
        self.assertFalse(s.mute)
        self.assertEqual(s.volume, 13)
        self.assertEqual(s.subwoofer, 4)
        self.assertEqual((s.bass, s.treble), (0, 0))
        self.assertEqual(s.program, "movie")
        self.assertFalse(s.surround_3d)
        self.assertFalse(s.clear_voice)
        self.assertFalse(s.bass_ext)
        self.assertEqual(s.led, "dim")

    def test_events(self):
        s = self.state(STATUS, VOLUME_14)
        self.assertEqual(s.volume, 14)
        for payload, check in [
            (b"\x10\x10", lambda: self.assertFalse(s.power)),
            (b"\x11\x0a", lambda: self.assertEqual(s.input, "optical")),
            (b"\x13\x08", lambda: self.assertEqual(s.subwoofer, -2)),
            (b"\x14\xfe\x03", lambda: self.assertEqual((s.bass, s.treble), (-2, 3))),
            (b"\x15\x00\x01\x00\x00", lambda: self.assertEqual(s.program, "stereo")),
            (b"\x15\x00\x00\x0c\x64", lambda: (
                self.assertEqual(s.program, "game"),
                self.assertTrue(s.surround_3d and s.bass_ext and s.clear_voice))),
            (b"\x24\x02", lambda: self.assertEqual(s.led, "off")),
        ]:
            self.assertTrue(s.apply(payload))
            check()

    def test_out_of_range_volume_is_ignored(self):
        s = self.state(STATUS)
        s.apply(b"\x12\x00\x99")
        self.assertEqual(s.volume, 13)


if __name__ == "__main__":
    unittest.main()
