# SPDX-License-Identifier: AGPL-3.0-or-later
"""GTK 4 / libadwaita remote for Yamaha sound bars."""

from __future__ import annotations

import logging
import os
import sys
import time

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gio, GLib, Gtk  # noqa: E402

from . import protocol  # noqa: E402
from .link import SoundbarLink  # noqa: E402

APP_ID = "com.anydoby.SoundbarRemote"

LABELS = {"tv": "TV", "hdmi": "HDMI", "optical": "Optical", "bluetooth": "Bluetooth",
          "analog": "Analog", "stereo": "Stereo", "standard": "Standard",
          "movie": "Movie", "music": "Music", "sports": "Sports", "game": "Game"}
LEDS = [("bright", "Bright"), ("dim", "Dim"), ("off", "Off")]

# After the user moves a control, ignore reports from the bar for this long,
# so that the old value does not jump back while the bar is still busy.
USER_HOLD = 1.5


class Window(Adw.ApplicationWindow):
    def __init__(self, app: Adw.Application, link: SoundbarLink) -> None:
        super().__init__(application=app, title="Sound Bar")
        self.link = link
        # Open at the natural size of the content, so that nothing scrolls.
        self.set_resizable(False)
        self._updating = False
        self._hold: dict[str, float] = {}
        self._volume_timer = 0

        self.title = Adw.WindowTitle(title="Sound Bar", subtitle="Starting")
        header = Adw.HeaderBar(title_widget=self.title)
        self.power = Gtk.Switch(valign=Gtk.Align.CENTER, tooltip_text="Power")
        self.power.connect("notify::active", self._on_power)
        header.pack_end(self.power)

        # No scrolled page: volume across the full width, then two columns
        # (input and display on the left, sound settings on the right).
        page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18,
                       margin_top=12, margin_bottom=18, margin_start=18, margin_end=18)
        columns = Gtk.Box(spacing=24, homogeneous=True)
        left = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18)
        right = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18)
        columns.append(left)
        columns.append(right)

        # Volume --------------------------------------------------------
        vol_group = Adw.PreferencesGroup(title="Volume")
        box = Gtk.Box(spacing=12, margin_top=12, margin_bottom=12,
                      margin_start=12, margin_end=12)
        self.mute = Gtk.ToggleButton(icon_name="audio-volume-high-symbolic",
                                     valign=Gtk.Align.CENTER, tooltip_text="Mute")
        self.mute.add_css_class("flat")
        self.mute.connect("toggled", self._on_mute)
        self.volume = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0,
                                               protocol.VOLUME_MAX, 1)
        self.volume.set_hexpand(True)
        self.volume.set_digits(0)
        self.volume.set_draw_value(True)
        self.volume.set_value_pos(Gtk.PositionType.RIGHT)
        self.volume.connect("value-changed", self._on_volume)
        down = Gtk.Button(icon_name="list-remove-symbolic", valign=Gtk.Align.CENTER,
                          tooltip_text="Volume down")
        down.add_css_class("flat")
        down.connect("clicked", lambda *_: self._step_volume(-1))
        up = Gtk.Button(icon_name="list-add-symbolic", valign=Gtk.Align.CENTER,
                        tooltip_text="Volume up")
        up.add_css_class("flat")
        up.connect("clicked", lambda *_: self._step_volume(+1))
        for w in (self.mute, down, self.volume, up):
            box.append(w)
        card = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        card.add_css_class("boxed-list")
        card.append(box)
        vol_group.add(card)
        page.append(vol_group)
        page.append(columns)

        # Input ---------------------------------------------------------
        in_group = Adw.PreferencesGroup(title="Input")
        self._input_names: tuple[str, ...] = ()
        self.inputs = Adw.ToggleGroup(homogeneous=True)
        self.inputs.connect("notify::active-name", self._on_input)
        in_group.add(self.inputs)
        left.append(in_group)

        # Sound mode ----------------------------------------------------
        mode_group = Adw.PreferencesGroup(title="Sound mode")
        self._program_names: tuple[str, ...] = ()
        self.program = Adw.ToggleGroup(homogeneous=True)
        self.program.connect("notify::active-name", self._on_program)
        mode_group.add(self.program)
        left.append(mode_group)

        # Sound ---------------------------------------------------------
        snd = Adw.PreferencesGroup(title="Sound")
        self.surround_3d = Adw.SwitchRow(title="3D surround",
                                         subtitle="Adds height to surround modes")
        self.surround_3d.connect("notify::active", self._on_switch,
                                 "surround_3d", "mode_3d_surround", "mode_surround")
        snd.add(self.surround_3d)
        self.clear_voice = Adw.SwitchRow(title="Clear voice",
                                         subtitle="Makes dialogue easier to hear")
        self.clear_voice.connect("notify::active", self._on_switch,
                                 "clear_voice", "clear_voice_on", "clear_voice_off")
        snd.add(self.clear_voice)
        self.bass_ext = Adw.SwitchRow(title="Bass extension")
        self.bass_ext.connect("notify::active", self._on_switch,
                              "bass_ext", "bass_ext_on", "bass_ext_off")
        snd.add(self.bass_ext)
        self.subwoofer = self._stepper_row(snd, "Subwoofer", "subwoofer_down", "subwoofer_up")
        self.bass = self._stepper_row(snd, "Bass", "bass_down", "bass_up")
        self.treble = self._stepper_row(snd, "Treble", "treble_down", "treble_up")
        right.append(snd)

        # Display -------------------------------------------------------
        disp = Adw.PreferencesGroup(title="Display")
        self.leds = self._toggle_group(LEDS, self._on_led)
        disp.add(self.leds)
        left.append(disp)

        self.toast = Adw.ToastOverlay(child=page)
        view = Adw.ToolbarView(content=self.toast)
        view.add_top_bar(header)
        self.set_content(view)
        self._set_sensitive(False)

    # helpers -----------------------------------------------------------
    def _toggle_group(self, items, handler) -> Adw.ToggleGroup:
        g = Adw.ToggleGroup(homogeneous=True)
        for name, label in items:
            g.add(Adw.Toggle(name=name, label=label))
        g.connect("notify::active-name", handler)
        return g

    def _set_features(self, s: protocol.State) -> None:
        """Show the inputs and sound modes of the detected model."""
        if s.inputs != self._input_names:
            self._input_names = s.inputs
            self.inputs.remove_all()
            for name in s.inputs:
                self.inputs.add(Adw.Toggle(name=name, label=LABELS.get(name, name)))
        if s.programs != self._program_names:
            self._program_names = s.programs
            self.program.remove_all()
            for name in s.programs:
                self.program.add(Adw.Toggle(name=name, label=LABELS.get(name, name)))

    def _stepper_row(self, group, title, down_cmd, up_cmd, show_value=True):
        row = Adw.ActionRow(title=title)
        box = Gtk.Box(spacing=6, valign=Gtk.Align.CENTER)
        box.add_css_class("linked")
        value = Gtk.Label(width_chars=3, xalign=1) if show_value else None
        down = Gtk.Button(icon_name="list-remove-symbolic", tooltip_text=f"{title} down")
        down.connect("clicked", lambda *_: self.link.command(down_cmd))
        up = Gtk.Button(icon_name="list-add-symbolic", tooltip_text=f"{title} up")
        up.connect("clicked", lambda *_: self.link.command(up_cmd))
        box.append(down)
        box.append(up)
        if value:
            row.add_suffix(value)
        row.add_suffix(box)
        group.add(row)
        return value

    def _user(self, key: str) -> bool:
        """Mark a user change. Return False if the change came from the bar."""
        if self._updating:
            return False
        self._hold[key] = time.monotonic() + USER_HOLD
        return True

    def _held(self, key: str) -> bool:
        return time.monotonic() < self._hold.get(key, 0)

    def _set_sensitive(self, on: bool) -> None:
        for w in (self.power, self.toast):
            w.set_sensitive(on)

    # handlers from widgets ---------------------------------------------
    def _on_power(self, sw, _p):
        if self._user("power"):
            self.link.command("power_on" if sw.get_active() else "power_standby")

    def _on_mute(self, b):
        b.set_icon_name("audio-volume-muted-symbolic" if b.get_active()
                        else "audio-volume-high-symbolic")
        if self._user("mute"):
            self.link.command("mute_on" if b.get_active() else "mute_off")

    def _on_volume(self, scale):
        if not self._user("volume"):
            return
        if self._volume_timer:
            GLib.source_remove(self._volume_timer)
        self._volume_timer = GLib.timeout_add(120, self._send_volume)

    def _send_volume(self):
        self._volume_timer = 0
        self.link.set_volume(int(round(self.volume.get_value())))
        self._hold["volume"] = time.monotonic() + USER_HOLD
        return False

    def _step_volume(self, delta):
        self.volume.set_value(self.volume.get_value() + delta)

    def _on_input(self, g, _p):
        if self._user("input") and g.get_active_name():
            self.link.command("input_" + g.get_active_name())

    def _on_program(self, g, _p):
        name = g.get_active_name()
        if not name or not self._user("program"):
            return
        self.link.command("mode_stereo" if name == "stereo" else "program_" + name)

    def _on_switch(self, row, _p, key, on_cmd, off_cmd):
        if self._user(key):
            self.link.command(on_cmd if row.get_active() else off_cmd)

    def _on_led(self, g, _p):
        if self._user("led") and g.get_active_name():
            self.link.command("led_" + g.get_active_name())

    # updates from the bar (main thread) ---------------------------------
    def show_status(self, kind: str, text: str) -> bool:
        self.title.set_subtitle(text or kind.capitalize())
        self._set_sensitive(kind == "connected")
        return False

    def show_state(self, s: protocol.State) -> bool:
        self._updating = True
        try:
            self._set_features(s)
            if s.model:
                self.title.set_title(f"Yamaha {s.model}")
                self.set_title(f"Yamaha {s.model}")
            if s.power is not None and not self._held("power"):
                self.power.set_active(s.power)
            if s.mute is not None and not self._held("mute"):
                self.mute.set_active(s.mute)
            if s.volume is not None and not self._held("volume") and not self._volume_timer:
                self.volume.set_value(s.volume)
            if s.input in self._input_names and not self._held("input"):
                self.inputs.set_active_name(s.input)
            if s.program in self._program_names and not self._held("program"):
                self.program.set_active_name(s.program)
            if s.program is not None:
                self.surround_3d.set_sensitive(s.program != "stereo")
            if s.surround_3d is not None and not self._held("surround_3d"):
                self.surround_3d.set_active(s.surround_3d)
            if s.clear_voice is not None and not self._held("clear_voice"):
                self.clear_voice.set_active(s.clear_voice)
            if s.bass_ext is not None and not self._held("bass_ext"):
                self.bass_ext.set_active(s.bass_ext)
            for label, value in ((self.subwoofer, s.subwoofer), (self.bass, s.bass),
                                 (self.treble, s.treble)):
                if value is not None:
                    label.set_label(f"{value:+d}" if value else "0")
            if s.led and not self._held("led"):
                self.leds.set_active_name(s.led)
        finally:
            self._updating = False
        return False


class App(Adw.Application):
    def __init__(self) -> None:
        flags = Gio.ApplicationFlags.DEFAULT_FLAGS
        if os.environ.get("SOUNDBAR_SCREENSHOT"):
            flags |= Gio.ApplicationFlags.NON_UNIQUE  # test runs beside the app
        super().__init__(application_id=APP_ID, flags=flags)
        self.link: SoundbarLink | None = None
        self.win: Window | None = None

    def do_startup(self):
        Adw.Application.do_startup(self)
        # The window manager (Alt+Tab, task bar) shows the icon with this name.
        Gtk.Window.set_default_icon_name(APP_ID)

    def do_activate(self):
        if self.win:
            self.win.present()
            return
        self.link = SoundbarLink(
            on_state=lambda s: GLib.idle_add(self._state, s),
            on_status=lambda k, t: GLib.idle_add(self._status, k, t))
        self.win = Window(self, self.link)
        self.win.present()
        self.link.start()
        shot = os.environ.get("SOUNDBAR_SCREENSHOT")
        if shot:
            # Test aid: save the window as PNG a few seconds after it connects.
            GLib.timeout_add_seconds(int(os.environ.get("SOUNDBAR_SCREENSHOT_DELAY", "25")),
                                     self._screenshot, shot)

    def _state(self, s):
        if self.win:
            self.win.show_state(s)
        return False

    def _status(self, kind, text):
        if self.win:
            self.win.show_status(kind, text)
        return False

    def _screenshot(self, path):
        win = self.win
        paintable = Gtk.WidgetPaintable.new(win)
        w, h = win.get_width(), win.get_height()
        snap = Gtk.Snapshot()
        paintable.snapshot(snap, w, h)
        node = snap.to_node()
        texture = win.get_renderer().render_texture(node, None)
        texture.save_to_png(path)
        self.quit()
        return False

    def do_shutdown(self):
        if self.link:
            self.link.stop()
        Adw.Application.do_shutdown(self)


def main() -> int:
    logging.basicConfig(level=logging.INFO if "-v" in sys.argv else logging.WARNING)
    return App().run([a for a in sys.argv if a != "-v"])


if __name__ == "__main__":
    raise SystemExit(main())
