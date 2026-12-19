# Sound Bar Remote

![The Sound Bar Remote window, connected to an SR-B40A](docs/screenshot.png)

A Linux desktop remote (GTK 4, libadwaita) for Yamaha sound bars that work
with the Yamaha "Sound Bar Remote" phone app: SR-B20A, SR-B30A, SR-B40A,
SR-C20A, SR-C30A, YAS-108 and the ATS models. Tested with an SR-B40A.

It controls power, input, volume, mute, sound mode, 3D surround, clear voice,
bass extension, subwoofer level, bass, treble and the LED brightness, and
shows the state of the bar live.

## Requirements

- Linux with BlueZ and a Bluetooth adapter that supports Bluetooth LE.
- GTK 4.12 or later and libadwaita 1.7 or later.
- Rust 1.85 or later (to build).

On Ubuntu or Debian, install the build packages:

    sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev

Install Rust with your package manager (`sudo apt install cargo`) or from
<https://rustup.rs>.

The program does not need root and has no other run-time dependencies.

## Build

    cargo build --release

The binary is `target/release/soundbar-remote` (about 490 KB). You can
start it from there without an install.

To run the tests:

    cargo test --release

## Install

    ./install.sh

The script builds the program and installs these files for the current
user:

- `~/.local/bin/soundbar-remote`: the program
- `~/.local/share/applications/com.anydoby.SoundbarRemote.desktop`: the
  menu entry "Sound Bar Remote"
- `~/.local/share/icons/hicolor/*/apps/com.anydoby.SoundbarRemote.*`: the
  icon

Run `./install.sh` again after each change to install the new version.

To remove the program:

    rm ~/.local/bin/soundbar-remote \
       ~/.local/share/applications/com.anydoby.SoundbarRemote.desktop
    find ~/.local/share/icons/hicolor -name 'com.anydoby.SoundbarRemote.*' -delete

## Before the first use

1. Turn on the sound bar.
2. Close the Yamaha "Sound Bar Remote" app on your phone, or turn off
   Bluetooth on the phone. The bar accepts only one controller at a time.
3. Make sure that Bluetooth is on (`bluetoothctl show` shows
   `Powered: yes`).

You do not have to pair the control channel. The program finds the bar by
itself. To play audio on the bar, pair and connect it as usual in the
Bluetooth settings. Audio and control are two different Bluetooth devices
of the bar, and they work independently.

## Use the window

Start "Sound Bar Remote" from the menu, or run:

    soundbar-remote

The line under the window title shows the connection: searching,
connecting, connected.
The first connection can take up to 20 seconds. When the link stops, the
program connects again automatically.

The window has these controls:

- **Power** switch in the title bar
- **Volume** slider with a mute button
- **Input**: TV (HDMI ARC), optical, Bluetooth (and analog or HDMI on
  models that have them)
- **Sound mode**: stereo, standard, movie, game (more programs on YAS
  models)
- **Display**: LED brightness (bright, dim, off)
- **3D surround**, **clear voice** and **bass extension** switches.
  3D surround is available only in the surround modes, not in stereo.
- **Subwoofer**, **bass** and **treble** levels

When you change a setting with the infrared remote or the phone app, the
window shows the change within one second.

## Use the command line

With an argument, `soundbar-remote` is a command line tool. It connects,
does the action, shows the state of the bar and stops.

    soundbar-remote status            # show the state
    soundbar-remote watch             # show each change until Ctrl+C
    soundbar-remote volume 15         # set the volume (0-50)
    soundbar-remote input_tv          # send a command
    soundbar-remote raw 03 05         # send a payload in hex
    soundbar-remote -v status         # also show the connection steps
    soundbar-remote --help            # list all commands

Commands:

| Group | Commands |
|---|---|
| Power | `power_on`, `power_standby` |
| Input | `input_tv`, `input_optical`, `input_bluetooth`, `input_analog`, `input_hdmi` |
| Volume | `volume_up`, `volume_down`, `mute_on`, `mute_off` |
| Sound mode | `mode_stereo`, `mode_surround`, `mode_3d_surround`, `program_standard`, `program_movie`, `program_game`, `program_tv`, `program_music`, `program_sports` |
| Sound | `clear_voice_on`, `clear_voice_off`, `bass_ext_on`, `bass_ext_off` |
| Levels | `subwoofer_up`, `subwoofer_down`, `bass_up`, `bass_down`, `treble_up`, `treble_down` |
| Display | `led_bright`, `led_dim`, `led_off` |

Example output:

    model=SR-B40A firmware=1.02 power=true input=bluetooth mute=false volume=17 subwoofer=0 bass=0 treble=0 program=stereo 3d=false bass_ext=true clear_voice=false led=bright

The exit code is 0 on success, 1 when the bar does not answer, and 2 for
a wrong argument.

The command line tool cannot connect while the window is open, because the
bar accepts only one controller. Close the window first.

## Troubleshooting

- **"Sound bar not found"**: the bar is off, out of range, or another
  device (the phone, or an open window of this program) is connected to
  its control channel.
- **The connection stops again and again**: close the phone app. Then make
  sure that no other program on the computer uses the bar's control
  channel.
- **The bar plays the audio, but the program does not find it**: the
  program looks for a BLE device with a name that starts with `SR-`,
  `YAS-` or `ATS-`. Run `bluetoothctl scan le` and look for it.
- **A setting is greyed out**: the bar is off, or the setting is not
  available in the current mode (for example, 3D surround in stereo).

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
