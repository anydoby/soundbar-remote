# SPDX-License-Identifier: AGPL-3.0-or-later
"""Command line access to the sound bar, mostly for testing.

  python3 -m yamaha_soundbar.cli status
  python3 -m yamaha_soundbar.cli volume 15
  python3 -m yamaha_soundbar.cli mute_on
  python3 -m yamaha_soundbar.cli watch
"""

from __future__ import annotations

import argparse
import logging
import threading

from . import protocol
from .link import SoundbarLink


def describe(s: protocol.State) -> str:
    return (f"model={s.model} firmware={s.firmware} power={s.power} input={s.input} "
            f"mute={s.mute} volume={s.volume} subwoofer={s.subwoofer} bass={s.bass} "
            f"treble={s.treble} program={s.program} 3d={s.surround_3d} "
            f"bass_ext={s.bass_ext} clear_voice={s.clear_voice} led={s.led}")


def main() -> int:
    ap = argparse.ArgumentParser(prog="yamaha-soundbar")
    ap.add_argument("--address", help="BLE address of the bar (default: find it)")
    ap.add_argument("-v", "--verbose", action="store_true")
    ap.add_argument("action", help="status, watch, volume N, raw HEX, or a command: "
                    + ", ".join(protocol.COMMANDS))
    ap.add_argument("value", nargs="?")
    a = ap.parse_args()
    logging.basicConfig(level=logging.DEBUG if a.verbose else logging.WARNING,
                        format="%(asctime)s %(name)s %(message)s")

    if a.action == "volume":
        payload = protocol.set_volume(int(a.value))
    elif a.action == "raw":
        payload = bytes.fromhex(a.value)
    elif a.action in ("status", "watch"):
        payload = None
    elif a.action in protocol.COMMANDS:
        payload = protocol.COMMANDS[a.action]
    else:
        ap.error(f"unknown action {a.action}")

    status_seen = threading.Event()
    reports = [0]
    done = threading.Event()
    need = [1]
    errors: list[str] = []

    def on_state(s: protocol.State) -> None:
        if a.action == "watch":
            print(describe(s), flush=True)
        if s.last_kind == 0x05:
            reports[0] += 1
            if reports[0] >= need[0]:
                status_seen.set()

    def on_status(kind: str, text: str) -> None:
        if a.action == "watch" or a.verbose:
            print(f"[{kind}] {text}", flush=True)
        if kind == "disconnected":
            errors.append(text)

    link = SoundbarLink(a.address, on_state, on_status)
    link.start()
    try:
        if a.action == "watch":
            done.wait()
            return 0
        if not status_seen.wait(60):
            print("No status from the sound bar:", "; ".join(errors) or "timeout")
            return 1
        if payload is not None:
            # The next report can be one that was asked for before the
            # command, so wait for the second one.
            status_seen.clear()
            reports[0] = 0
            need[0] = 2
            link.send(payload)
            status_seen.wait(5)
        print(describe(link.state))
        return 0
    except KeyboardInterrupt:
        return 130
    finally:
        link.stop()


if __name__ == "__main__":
    raise SystemExit(main())
