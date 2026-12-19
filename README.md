# Sound Bar Remote

A Linux desktop remote (GTK 4, libadwaita) for Yamaha sound bars that work
with the Yamaha "Sound Bar Remote" phone app: SR-B20A, SR-B30A, SR-B40A,
SR-C20A, SR-C30A, YAS-108 and the ATS models. Tested with an SR-B40A.

It controls power, input, volume, mute, sound mode, 3D surround, clear voice,
bass extension, subwoofer level, bass, treble and the LED brightness, and
shows the state of the bar live.

## Install and run

There are two versions with the same window and behaviour:

- **Python** (`yamaha_soundbar/`): needs Python 3.14 or later (for BLE
  L2CAP sockets), PyGObject, GTK 4, libadwaita 1.7 or later and BlueZ.
- **Rust** (`rust/`): one binary of about 470 KB. To build it you need
  cargo and `libgtk-4-dev libadwaita-1-dev`.

Neither needs root.

    ./install.sh          # Python version: menu entry, icon, ~/.local/bin/soundbar-remote
    ./install.sh rust     # the same with the Rust binary
    soundbar-remote

Command line, for scripts and testing:

    python3 -m yamaha_soundbar.cli status
    python3 -m yamaha_soundbar.cli volume 15
    python3 -m yamaha_soundbar.cli input_tv
    python3 -m yamaha_soundbar.cli watch

The bar accepts one controller at a time. Close the phone app (or turn off
Bluetooth on the phone) when you use this program.

## How it works

The bar has two Bluetooth devices. The classic device plays audio. The BLE
device (a random address, named like the model) is the control channel:
service `945ca2b0-…`, commands go to `0c50e7fa-…` (write without response),
replies come from `5cafe9de-…` (notify).

Messages are framed `CC AA <len> <payload> <checksum>`, as on the YAS-207.
After it connects, the controller sends `01 "HTS Cont"` every second until
the bar answers with its device id, then asks for status (`03 05`) every
second. The bar drops the link after about 5 seconds without a request.

BlueZ's own GATT client writes the "Client Supported Features"
characteristic on connect. The bar never answers that write, so all later
requests wait and the bar drops the link. This program therefore opens its
own ATT channel (L2CAP channel 4): then bluetoothd does not attach its GATT
client to the link. BlueZ D-Bus is used only to find the adapter and to scan.

## Credits

- Michal Jirku, [yamaha-yas-207](https://github.com/wejn/yamaha-yas-207):
  framing and commands of the YAS-207 (AGPL-3.0).
- Michael Obst, [yamaha-sr-c20a](https://github.com/MichaelObst/yamaha-sr-c20a):
  BLE service and status layout of the SR-C20A (AGPL-3.0).
- Model table, sound block and keep-alive taken from the behaviour of the
  official Android app.

## License

GNU Affero General Public License v3.0 or later. See `LICENSE`.
