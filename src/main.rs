// SPDX-License-Identifier: AGPL-3.0-or-later
//! GTK 4 / libadwaita remote for Yamaha sound bars.

mod cli;
mod link;
mod protocol;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;

use link::{Event, Link};
use protocol::State;

const APP_ID: &str = "com.anydoby.SoundbarRemote";
/// After the user moves a control, ignore reports from the bar for this
/// long, so that the old value does not jump back.
const USER_HOLD: Duration = Duration::from_millis(1500);

fn label(name: &str) -> &str {
    match name {
        "tv" => "TV",
        "hdmi" => "HDMI",
        "optical" => "Optical",
        "bluetooth" => "Bluetooth",
        "analog" => "Analog",
        "stereo" => "Stereo",
        "standard" => "Standard",
        "movie" => "Movie",
        "music" => "Music",
        "sports" => "Sports",
        "game" => "Game",
        "bright" => "Bright",
        "dim" => "Dim",
        "off" => "Off",
        other => other,
    }
}

struct Ui {
    link: RefCell<Link>,
    updating: Cell<bool>,
    hold: RefCell<HashMap<&'static str, Instant>>,
    volume_timer: RefCell<Option<glib::SourceId>>,
    inputs_shown: Cell<&'static [&'static str]>,
    programs_shown: Cell<&'static [&'static str]>,
    window: adw::ApplicationWindow,
    title: adw::WindowTitle,
    power: gtk::Switch,
    content: gtk::Box,
    mute: gtk::ToggleButton,
    volume: gtk::Scale,
    inputs: adw::ToggleGroup,
    programs: adw::ToggleGroup,
    surround_3d: adw::SwitchRow,
    clear_voice: adw::SwitchRow,
    bass_ext: adw::SwitchRow,
    subwoofer: gtk::Label,
    bass: gtk::Label,
    treble: gtk::Label,
    leds: adw::ToggleGroup,
}

impl Ui {
    /// Mark a user change. Return false if the change came from the bar.
    fn user(&self, key: &'static str) -> bool {
        if self.updating.get() {
            return false;
        }
        self.hold.borrow_mut().insert(key, Instant::now() + USER_HOLD);
        true
    }

    fn held(&self, key: &str) -> bool {
        self.hold.borrow().get(key).is_some_and(|t| Instant::now() < *t)
    }

    fn command(&self, name: &str) {
        self.link.borrow().command(name);
    }

    fn set_connected(&self, on: bool) {
        self.power.set_sensitive(on);
        self.content.set_sensitive(on);
    }

    fn show_status(&self, kind: &str, text: &str) {
        self.title.set_subtitle(if text.is_empty() { kind } else { text });
        self.set_connected(kind == "connected");
    }

    fn set_features(&self, s: &State) {
        if self.inputs_shown.get() != s.features.inputs {
            self.inputs_shown.set(s.features.inputs);
            self.inputs.remove_all();
            for n in s.features.inputs {
                self.inputs.add(adw::Toggle::builder().name(*n).label(label(n)).build());
            }
        }
        if self.programs_shown.get() != s.features.programs {
            self.programs_shown.set(s.features.programs);
            self.programs.remove_all();
            for n in s.features.programs {
                self.programs.add(adw::Toggle::builder().name(*n).label(label(n)).build());
            }
        }
    }

    fn show_state(&self, s: &State) {
        self.updating.set(true);
        self.set_features(s);
        if let Some(m) = &s.model {
            let t = format!("Yamaha {m}");
            self.title.set_title(&t);
            self.window.set_title(Some(&t));
        }
        if let (Some(v), false) = (s.power, self.held("power")) {
            self.power.set_active(v);
        }
        if let (Some(v), false) = (s.mute, self.held("mute")) {
            self.mute.set_active(v);
        }
        if let (Some(v), false) = (s.volume, self.held("volume")) {
            if self.volume_timer.borrow().is_none() {
                self.volume.set_value(v as f64);
            }
        }
        if let (Some(i), false) = (s.input, self.held("input")) {
            if s.features.inputs.contains(&i) {
                self.inputs.set_active_name(Some(i));
            }
        }
        if let (Some(p), false) = (s.program, self.held("program")) {
            if s.features.programs.contains(&p) {
                self.programs.set_active_name(Some(p));
            }
        }
        if let Some(p) = s.program {
            self.surround_3d.set_sensitive(p != "stereo");
        }
        for (row, key, v) in [
            (&self.surround_3d, "surround_3d", s.surround_3d),
            (&self.clear_voice, "clear_voice", s.clear_voice),
            (&self.bass_ext, "bass_ext", s.bass_ext),
        ] {
            if let (Some(v), false) = (v, self.held(key)) {
                row.set_active(v);
            }
        }
        for (l, v) in [(&self.subwoofer, s.subwoofer), (&self.bass, s.bass), (&self.treble, s.treble)] {
            if let Some(v) = v {
                l.set_label(&if v == 0 { "0".to_string() } else { format!("{v:+}") });
            }
        }
        if let (Some(l), false) = (s.led, self.held("led")) {
            self.leds.set_active_name(Some(l));
        }
        self.updating.set(false);
    }
}

fn toggle_group() -> adw::ToggleGroup {
    adw::ToggleGroup::builder().homogeneous(true).build()
}

fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder().title(title).build()
}

/// A row with a value label and -/+ buttons.
fn stepper(title: &str) -> (adw::ActionRow, gtk::Label, gtk::Button, gtk::Button) {
    let row = adw::ActionRow::builder().title(title).build();
    let value = gtk::Label::builder().width_chars(3).xalign(1.0).build();
    let buttons = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).css_classes(["linked"]).build();
    let down = gtk::Button::builder().icon_name("list-remove-symbolic").tooltip_text(format!("{title} down")).build();
    let up = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(format!("{title} up")).build();
    buttons.append(&down);
    buttons.append(&up);
    row.add_suffix(&value);
    row.add_suffix(&buttons);
    (row, value, down, up)
}

fn build(app: &adw::Application) {
    let title = adw::WindowTitle::new("Sound Bar", "Starting");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let power = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Power").build();
    header.pack_end(&power);

    // Volume across the full width.
    let mute = gtk::ToggleButton::builder()
        .icon_name("audio-volume-high-symbolic").valign(gtk::Align::Center)
        .tooltip_text("Mute").css_classes(["flat"]).build();
    let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, protocol::VOLUME_MAX as f64, 1.0);
    volume.set_hexpand(true);
    volume.set_digits(0);
    volume.set_draw_value(true);
    volume.set_value_pos(gtk::PositionType::Right);
    let down = gtk::Button::builder().icon_name("list-remove-symbolic").valign(gtk::Align::Center)
        .tooltip_text("Volume down").css_classes(["flat"]).build();
    let up = gtk::Button::builder().icon_name("list-add-symbolic").valign(gtk::Align::Center)
        .tooltip_text("Volume up").css_classes(["flat"]).build();
    let vol_box = gtk::Box::builder().spacing(12).margin_top(12).margin_bottom(12)
        .margin_start(12).margin_end(12).build();
    vol_box.append(&mute);
    vol_box.append(&down);
    vol_box.append(&volume);
    vol_box.append(&up);
    let card = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    card.append(&vol_box);
    let vol_group = group("Volume");
    vol_group.add(&card);

    // Left column: input, sound mode, display.
    let inputs = toggle_group();
    let in_group = group("Input");
    in_group.add(&inputs);
    let programs = toggle_group();
    let mode_group = group("Sound mode");
    mode_group.add(&programs);
    let leds = toggle_group();
    for n in ["bright", "dim", "off"] {
        leds.add(adw::Toggle::builder().name(n).label(label(n)).build());
    }
    let disp_group = group("Display");
    disp_group.add(&leds);
    let left = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
    left.append(&in_group);
    left.append(&mode_group);
    left.append(&disp_group);

    // Right column: sound settings.
    let surround_3d = adw::SwitchRow::builder().title("3D surround").subtitle("Adds height to surround modes").build();
    let clear_voice = adw::SwitchRow::builder().title("Clear voice").subtitle("Makes dialogue easier to hear").build();
    let bass_ext = adw::SwitchRow::builder().title("Bass extension").build();
    let (sub_row, subwoofer, sub_down, sub_up) = stepper("Subwoofer");
    let (bass_row, bass, bass_down, bass_up) = stepper("Bass");
    let (treble_row, treble, treble_down, treble_up) = stepper("Treble");
    let snd_group = group("Sound");
    for r in [surround_3d.upcast_ref::<gtk::Widget>(), clear_voice.upcast_ref(), bass_ext.upcast_ref(),
              sub_row.upcast_ref(), bass_row.upcast_ref(), treble_row.upcast_ref()] {
        snd_group.add(r);
    }

    let columns = gtk::Box::builder().spacing(24).homogeneous(true).build();
    columns.append(&left);
    columns.append(&snd_group);
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18)
        .margin_top(12).margin_bottom(18).margin_start(18).margin_end(18).build();
    content.append(&vol_group);
    content.append(&columns);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));
    let window = adw::ApplicationWindow::builder()
        .application(app).title("Sound Bar").resizable(false).content(&view).build();

    let (tx, rx) = async_channel::unbounded();
    let ui = Rc::new(Ui {
        link: RefCell::new(Link::start(tx)),
        updating: Cell::new(false),
        hold: RefCell::new(HashMap::new()),
        volume_timer: RefCell::new(None),
        inputs_shown: Cell::new(&[]),
        programs_shown: Cell::new(&[]),
        window: window.clone(),
        title,
        power: power.clone(),
        content,
        mute: mute.clone(),
        volume: volume.clone(),
        inputs: inputs.clone(),
        programs: programs.clone(),
        surround_3d: surround_3d.clone(),
        clear_voice: clear_voice.clone(),
        bass_ext: bass_ext.clone(),
        subwoofer,
        bass,
        treble,
        leds: leds.clone(),
    });
    ui.set_connected(false);

    // Widgets -> bar.
    let u = ui.clone();
    power.connect_active_notify(move |sw| {
        if u.user("power") {
            u.command(if sw.is_active() { "power_on" } else { "power_standby" });
        }
    });
    let u = ui.clone();
    mute.connect_toggled(move |b| {
        b.set_icon_name(if b.is_active() { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" });
        if u.user("mute") {
            u.command(if b.is_active() { "mute_on" } else { "mute_off" });
        }
    });
    let u = ui.clone();
    volume.connect_value_changed(move |_| {
        if !u.user("volume") {
            return;
        }
        if let Some(id) = u.volume_timer.borrow_mut().take() {
            id.remove();
        }
        let u2 = u.clone();
        let id = glib::timeout_add_local_once(Duration::from_millis(120), move || {
            u2.volume_timer.borrow_mut().take();
            u2.link.borrow().send(protocol::set_volume(u2.volume.value().round() as i32));
            u2.hold.borrow_mut().insert("volume", Instant::now() + USER_HOLD);
        });
        *u.volume_timer.borrow_mut() = Some(id);
    });
    for (button, delta) in [(&down, -1.0), (&up, 1.0)] {
        let v = volume.clone();
        button.connect_clicked(move |_| v.set_value(v.value() + delta));
    }
    let u = ui.clone();
    inputs.connect_active_name_notify(move |g| {
        if let Some(n) = g.active_name() {
            if u.user("input") {
                u.command(&format!("input_{n}"));
            }
        }
    });
    let u = ui.clone();
    programs.connect_active_name_notify(move |g| {
        if let Some(n) = g.active_name() {
            if u.user("program") {
                u.command(&if n == "stereo" { "mode_stereo".to_string() } else { format!("program_{n}") });
            }
        }
    });
    let u = ui.clone();
    leds.connect_active_name_notify(move |g| {
        if let Some(n) = g.active_name() {
            if u.user("led") {
                u.command(&format!("led_{n}"));
            }
        }
    });
    for (row, key, on, off) in [
        (&surround_3d, "surround_3d", "mode_3d_surround", "mode_surround"),
        (&clear_voice, "clear_voice", "clear_voice_on", "clear_voice_off"),
        (&bass_ext, "bass_ext", "bass_ext_on", "bass_ext_off"),
    ] {
        let u = ui.clone();
        row.connect_active_notify(move |r| {
            if u.user(key) {
                u.command(if r.is_active() { on } else { off });
            }
        });
    }
    for (button, cmd) in [(&sub_down, "subwoofer_down"), (&sub_up, "subwoofer_up"),
                          (&bass_down, "bass_down"), (&bass_up, "bass_up"),
                          (&treble_down, "treble_down"), (&treble_up, "treble_up")] {
        let u = ui.clone();
        button.connect_clicked(move |_| u.command(cmd));
    }

    // Bar -> widgets.
    let u = ui.clone();
    glib::spawn_future_local(async move {
        while let Ok(ev) = rx.recv().await {
            match ev {
                Event::Status(kind, text) => u.show_status(kind, &text),
                Event::State(s) => u.show_state(&s),
            }
        }
    });

    let u = ui.clone();
    window.connect_close_request(move |_| {
        u.link.borrow_mut().stop();
        glib::Propagation::Proceed
    });

    // Test aid: save the window as PNG after a delay, then quit.
    if let Ok(path) = std::env::var("SOUNDBAR_SCREENSHOT") {
        let delay = std::env::var("SOUNDBAR_SCREENSHOT_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(25);
        let w = window.clone();
        let app = app.clone();
        glib::timeout_add_seconds_local_once(delay, move || {
            let paintable = gtk::WidgetPaintable::new(Some(&w));
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, w.width() as f64, w.height() as f64);
            if let (Some(node), Some(renderer)) = (snapshot.to_node(), w.renderer()) {
                let _ = renderer.render_texture(&node, None).save_to_png(&path);
            }
            app.quit();
        });
    }

    window.present();
}

fn main() -> glib::ExitCode {
    // With arguments it is the command line tool; without, the window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(cli::main(&args));
    }
    let mut flags = gtk::gio::ApplicationFlags::empty();
    if std::env::var_os("SOUNDBAR_SCREENSHOT").is_some() {
        flags |= gtk::gio::ApplicationFlags::NON_UNIQUE; // test runs beside the app
    }
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    app.connect_startup(|_| gtk::Window::set_default_icon_name(APP_ID));
    app.connect_activate(|app| {
        if let Some(w) = app.active_window() {
            w.present();
        } else {
            build(app);
        }
    });
    app.run()
}
