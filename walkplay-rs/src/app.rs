use crate::device::{self, Connection, DeviceEntry, Dir, Event, LogEntry};
use crate::presets::{self, Preset, Settings};
use crate::protocol::{self as p, cmd, Biquad, FilterType, Response, DSP_FS};
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(0x2E, 0xC4, 0xB6);
const WARN: Color32 = Color32::from_rgb(0xF2, 0xB3, 0x4A);
const BAD: Color32 = Color32::from_rgb(0xE5, 0x5B, 0x5B);
const BAND_COLORS: [Color32; 8] = [
    Color32::from_rgb(0xFF, 0x6B, 0x6B),
    Color32::from_rgb(0xFF, 0xA9, 0x4D),
    Color32::from_rgb(0xF7, 0xD9, 0x4C),
    Color32::from_rgb(0x8C, 0xE9, 0x6B),
    Color32::from_rgb(0x4C, 0xD7, 0xE6),
    Color32::from_rgb(0x5B, 0x9C, 0xFF),
    Color32::from_rgb(0xA7, 0x7B, 0xFF),
    Color32::from_rgb(0xF0, 0x6E, 0xD0),
];
const PLOT_DB: f64 = 15.0;
const LOG_MAX: usize = 3000;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Eq,
    Dac,
    Log,
    About,
}

#[derive(Default)]
struct DeviceState {
    version: Option<String>,
    tag: Option<u8>,
    filter: Option<u8>,
    work_mode: Option<u8>,
    gain_mode: Option<u8>,
    balance: i32,
    enc: Option<bool>,
}

enum Dialog {
    SavePreset(String),
    ConfirmReset,
    Message(String, String),
}

pub struct WalkPlayApp {
    settings: Settings,
    builtin: Vec<Preset>,
    devices: Vec<DeviceEntry>,
    selected: usize,
    last_scan: Option<Instant>,
    conn: Option<Connection>,
    dev: DeviceState,
    status: (String, Color32),
    log: VecDeque<LogEntry>,
    tab: Tab,
    eq_dirty: Option<Instant>,
    offset_dirty: Option<Instant>,
    flash_at: Option<Instant>,
    synced: bool,
    unsaved_flash: bool,
    sel_band: Option<usize>,
    drag_band: Option<usize>,
    preset_pick: String,
    dialog: Option<Dialog>,
    settings_dirty: Option<Instant>,
    scanner: device::Scanner,
    scan_done: bool,
    ctx: egui::Context,
    started: Instant,
}

impl WalkPlayApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.selection.bg_fill = ACCENT.linear_multiply(0.55);
        style.visuals.hyperlink_color = ACCENT;
        style.visuals.panel_fill = Color32::from_rgb(0x16, 0x19, 0x1F);
        style.visuals.window_fill = Color32::from_rgb(0x1C, 0x20, 0x27);
        style.visuals.extreme_bg_color = Color32::from_rgb(0x0F, 0x11, 0x15);
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 4.0);
        cc.egui_ctx.set_global_style(style);

        let settings = presets::load_settings();
        crate::diag::log(&format!(
            "settings loaded from {}",
            presets::config_path().display()
        ));
        let mut app = WalkPlayApp {
            preset_pick: settings.current.name.clone(),
            settings,
            builtin: presets::builtin(),
            devices: vec![],
            selected: 0,
            last_scan: None,
            conn: None,
            dev: DeviceState::default(),
            status: ("Scanning USB devices…".into(), WARN),
            log: VecDeque::new(),
            tab: Tab::Eq,
            eq_dirty: None,
            offset_dirty: None,
            flash_at: None,
            synced: false,
            unsaved_flash: false,
            sel_band: None,
            drag_band: None,
            dialog: None,
            settings_dirty: None,
            scanner: device::Scanner::default(),
            scan_done: false,
            ctx: cc.egui_ctx.clone(),
            started: Instant::now(),
        };
        app.scan();
        // handy for screenshots / testing: WALKPLAY_TAB=dac|log|about
        app.tab = match std::env::var("WALKPLAY_TAB").as_deref() {
            Ok("dac") => Tab::Dac,
            Ok("log") => Tab::Log,
            Ok("about") => Tab::About,
            _ => Tab::Eq,
        };
        app
    }

    // ---------------------------------------------------------------- device

    /// Kick off a background USB scan (never blocks the UI).
    fn scan(&mut self) {
        self.last_scan = Some(Instant::now());
        let c = self.ctx.clone();
        self.scanner
            .start(self.settings.show_all_devices, move || c.request_repaint());
    }

    fn poll_scan(&mut self) {
        match self.scanner.poll() {
            Some(Ok(list)) => {
                self.last_scan = Some(Instant::now());
                self.scan_done = true;
                let prev = self.devices.get(self.selected).map(|d| d.path.clone());
                self.devices = list;
                self.selected = prev
                    .and_then(|pp| self.devices.iter().position(|d| d.path == pp))
                    .unwrap_or(0);
                if self.status.0.starts_with("Scanning") {
                    self.set_status("Not connected", WARN);
                }
            }
            Some(Err(e)) => {
                self.last_scan = Some(Instant::now());
                self.scan_done = true;
                self.set_status(format!("USB scan failed: {e}"), BAD);
            }
            None => {
                if self
                    .scanner
                    .running_for()
                    .is_some_and(|d| d > Duration::from_secs(5))
                {
                    self.set_status(
                        "Scanning USB devices is taking a long time. A USB device may not be responding.",
                        WARN,
                    );
                }
            }
        }
    }

    fn set_status(&mut self, s: impl Into<String>, c: Color32) {
        self.status = (s.into(), c);
    }

    fn push_log(&mut self, dir: Dir, text: String) {
        self.log.push_back(LogEntry {
            at: Instant::now(),
            dir,
            text,
        });
        while self.log.len() > LOG_MAX {
            self.log.pop_front();
        }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let Some(entry) = self.devices.get(self.selected).cloned() else {
            return;
        };
        let c = ctx.clone();
        match Connection::open(&entry, move || c.request_repaint()) {
            Ok(conn) => {
                self.push_log(Dir::Info, format!("Opened {}", entry.label()));
                self.dev = DeviceState::default();
                conn.send(cmd::read_version());
                conn.send(cmd::read_eq_tag());
                conn.send(cmd::read_filter());
                conn.send(cmd::read_work_mode());
                conn.send(cmd::read_gain_mode());
                conn.send_all(cmd::read_balance());
                self.conn = Some(conn);
                self.synced = false;
                self.settings.last_device = Some((entry.vid, entry.pid));
                self.touch_settings();
                let name = if entry.product.is_empty() {
                    "device".to_string()
                } else {
                    entry.product.clone()
                };
                self.set_status(format!("Connected to {name}"), ACCENT);
            }
            Err(e) => {
                crate::diag::log(&format!("open failed: {e}"));
                self.push_log(Dir::Error, e.clone());
                self.set_status(e, BAD);
            }
        }
    }

    fn disconnect(&mut self, why: Option<String>) {
        if self.conn.take().is_some() {
            self.push_log(Dir::Info, "Closed".into());
        }
        self.dev = DeviceState::default();
        self.eq_dirty = None;
        self.offset_dirty = None;
        self.flash_at = None;
        match why {
            Some(w) => self.set_status(format!("Connection lost ({w}). If the device is still plugged in, pick another entry for it in the list."), BAD),
            None => self.set_status("Not connected", WARN),
        }
        self.scan();
    }

    fn send(&mut self, data: Vec<u8>) {
        if let Some(c) = &self.conn {
            c.send(data);
        }
    }

    fn send_eq(&mut self) {
        let Some(c) = &self.conn else { return };
        let tag = self.dev.tag.unwrap_or(0);
        let cur = &self.settings.current;
        for (i, b) in cur.bands.iter().enumerate() {
            c.send(p::eq_band_packet(i, b, cur.offset, tag).to_vec());
        }
        c.send(cmd::commit_ram());
        self.synced = true;
        self.unsaved_flash = true;
        self.eq_dirty = None;
    }

    fn save_to_device(&mut self) {
        if self.conn.is_none() {
            return;
        }
        self.send(cmd::set_offset(self.settings.current.offset));
        self.send_eq();
        // the original app waits a second before committing to flash
        self.flash_at = Some(Instant::now() + Duration::from_millis(1000));
        self.set_status("Saving to device flash…", ACCENT);
    }

    fn eq_changed(&mut self) {
        self.synced = false;
        self.touch_settings();
        if self.settings.live_preview && self.conn.is_some() {
            self.eq_dirty = Some(Instant::now());
        }
    }

    fn touch_settings(&mut self) {
        self.settings_dirty = Some(Instant::now());
    }

    fn pump(&mut self) {
        let mut events = vec![];
        if let Some(c) = &self.conn {
            while let Ok(e) = c.events.try_recv() {
                events.push(e);
            }
        }
        for e in events {
            match e {
                Event::Log(l) => {
                    self.log.push_back(l);
                    while self.log.len() > LOG_MAX {
                        self.log.pop_front();
                    }
                }
                Event::Response(r) => match r {
                    Response::Version(v) => self.dev.version = Some(v),
                    Response::EqTag(t) => self.dev.tag = Some(t),
                    Response::Filter(f) => self.dev.filter = Some(f),
                    Response::WorkMode(m) => self.dev.work_mode = Some(m),
                    Response::GainMode(m) => self.dev.gain_mode = Some(m),
                    Response::Balance(b) => self.dev.balance = b,
                    Response::Enc(on) => self.dev.enc = Some(on),
                    Response::MicGain(_) => {}
                },
                Event::Disconnected(why) => self.disconnect(Some(why)),
            }
        }
        let now = Instant::now();
        if self
            .eq_dirty
            .is_some_and(|t| now - t > Duration::from_millis(120))
        {
            self.send_eq();
        }
        if self
            .offset_dirty
            .is_some_and(|t| now - t > Duration::from_millis(120))
        {
            self.offset_dirty = None;
            self.send(cmd::set_offset(self.settings.current.offset));
            self.unsaved_flash = true;
        }
        if self.flash_at.is_some_and(|t| now >= t) {
            self.flash_at = None;
            self.send(cmd::save_flash());
            self.unsaved_flash = false;
            self.set_status("Saved to device flash", ACCENT);
        }
        if self
            .settings_dirty
            .is_some_and(|t| now - t > Duration::from_millis(800))
        {
            self.settings_dirty = None;
            if let Err(e) = presets::save_settings(&self.settings) {
                self.push_log(Dir::Error, format!("Could not save settings: {e}"));
            }
        }
        self.poll_scan();
        if self.conn.is_none()
            && self
                .last_scan
                .is_none_or(|t| now - t > Duration::from_secs(2))
        {
            self.scan();
        }
    }

    // --------------------------------------------------------------- presets

    fn all_presets(&self) -> Vec<(Preset, bool)> {
        self.builtin
            .iter()
            .cloned()
            .map(|p| (p, true))
            .chain(
                self.settings
                    .user_presets
                    .iter()
                    .cloned()
                    .map(|p| (p, false)),
            )
            .collect()
    }

    fn load_preset(&mut self, mut preset: Preset) {
        presets::normalise(&mut preset);
        self.preset_pick = preset.name.clone();
        self.settings.current = preset;
        self.offset_dirty = self.conn.as_ref().map(|_| Instant::now());
        self.eq_changed();
    }

    fn import(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import AutoEQ / Equalizer APO preset")
            .add_filter("Parametric EQ text", &["txt"])
            .add_filter("All files", &["*"])
            .pick_file()
        else {
            return;
        };
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or("Imported".into());
        let res = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| presets::import_text(&name, &t));
        match res {
            Ok(imp) => {
                let preset = imp.preset.clone();
                self.settings.user_presets.retain(|q| q.name != preset.name);
                self.settings.user_presets.push(preset.clone());
                self.load_preset(preset);
                if !imp.warnings.is_empty() {
                    self.dialog = Some(Dialog::Message(
                        "Imported with adjustments".into(),
                        imp.warnings.join("\n"),
                    ));
                } else {
                    self.set_status(format!("Imported \"{name}\""), ACCENT);
                }
            }
            Err(e) => self.dialog = Some(Dialog::Message("Import failed".into(), e)),
        }
    }

    fn export(&mut self) {
        let cur = self.settings.current.clone();
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Export preset")
            .set_file_name(format!("{} ParametricEQ.txt", cur.name))
            .add_filter("Parametric EQ text", &["txt"])
            .save_file()
        {
            match std::fs::write(&path, presets::export_text(&cur)) {
                Ok(_) => self.set_status(format!("Exported to {}", path.display()), ACCENT),
                Err(e) => {
                    self.dialog = Some(Dialog::Message("Export failed".into(), e.to_string()))
                }
            }
        }
    }

    // -------------------------------------------------------------------- UI

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("WalkPlay EQ")
                    .strong()
                    .size(18.0)
                    .color(ACCENT),
            );
            ui.separator();
            let connected = self.conn.is_some();
            ui.add_enabled_ui(!connected, |ui| {
                let text = self
                    .devices
                    .get(self.selected)
                    .map(|d| d.label())
                    .unwrap_or_else(|| {
                        if self.scan_done {
                            "No compatible device found".into()
                        } else {
                            "Scanning USB devices…".into()
                        }
                    });
                egui::ComboBox::from_id_salt("dev")
                    .width(360.0)
                    .selected_text(text)
                    .show_ui(ui, |ui| {
                        for (i, d) in self.devices.iter().enumerate() {
                            ui.selectable_value(&mut self.selected, i, d.label());
                        }
                    });
                if ui
                    .button("Rescan")
                    .on_hover_text("Rescan USB devices")
                    .clicked()
                {
                    self.scan();
                }
                if ui
                    .checkbox(&mut self.settings.show_all_devices, "All HID")
                    .on_hover_text("List every HID device, not just known WalkPlay vendor IDs")
                    .changed()
                {
                    self.touch_settings();
                    self.scan();
                }
            });
            if connected {
                if ui.button("Disconnect").clicked() {
                    self.disconnect(None);
                }
            } else if ui
                .add_enabled(
                    !self.devices.is_empty(),
                    egui::Button::new(RichText::new("Connect").strong())
                        .fill(ACCENT.linear_multiply(0.35)),
                )
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.connect(&ctx);
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (s, c) = self.status.clone();
            let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 5.0, c);
            ui.label(s);
            if let Some(v) = &self.dev.version {
                ui.separator();
                ui.label(format!("Firmware {v}"));
            }
            if self.conn.is_some() {
                ui.separator();
                if !self.synced {
                    ui.colored_label(WARN, "EQ not sent yet — press Apply");
                } else if self.unsaved_flash {
                    ui.colored_label(WARN, "Active until unplugged — Save to keep it");
                } else {
                    ui.colored_label(ACCENT, "Saved on device");
                }
            }
        });
    }

    fn eq_tab(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("eq_side")
            .resizable(false)
            .exact_size(250.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.side_panel(ui);
            });
        egui::CentralPanel::default().show(ui, |ui| {
            let h = (ui.available_height() - 300.0).clamp(220.0, 420.0);
            self.response_plot(ui, h);
            ui.add_space(8.0);
            self.band_table(ui);
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let connected = self.conn.is_some();
        ui.heading("Output");
        ui.horizontal(|ui| {
            ui.label("Pre-gain (DAC EQ volume)");
        });
        let mut off = self.settings.current.offset;
        let r = ui.add(egui::Slider::new(&mut off, p::OFFSET_MIN..=p::OFFSET_MAX).suffix(" dB"));
        if r.changed() {
            self.settings.current.offset = off;
            self.touch_settings();
            self.synced = false;
            if connected {
                self.offset_dirty = Some(Instant::now());
            }
        }
        let peak = self.peak_gain();
        if peak + off as f64 > 0.5 {
            ui.colored_label(
                WARN,
                format!(
                    "Peak +{:.1} dB may clip. Lower the pre-gain.",
                    peak + off as f64
                ),
            );
        }
        ui.add_space(6.0);
        if ui
            .checkbox(&mut self.settings.live_preview, "Live preview")
            .on_hover_text("Send changes to the device as you edit (RAM only)")
            .changed()
        {
            self.touch_settings();
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(connected, egui::Button::new("Apply"))
                .on_hover_text("Send EQ to the device (lost when unplugged)")
                .clicked()
            {
                self.send(cmd::set_offset(self.settings.current.offset));
                self.send_eq();
            }
            if ui
                .add_enabled(
                    connected,
                    egui::Button::new(RichText::new("Save to device").strong())
                        .fill(ACCENT.linear_multiply(0.35)),
                )
                .on_hover_text("Send EQ and store it in the dongle's flash")
                .clicked()
            {
                self.save_to_device();
            }
        });

        ui.add_space(10.0);
        ui.separator();
        ui.heading("Presets");
        let all = self.all_presets();
        egui::ComboBox::from_id_salt("presets")
            .width(225.0)
            .selected_text(self.preset_pick.clone())
            .show_ui(ui, |ui| {
                ui.label(RichText::new("Built-in").weak());
                for (pr, builtin) in &all {
                    if *builtin
                        && ui
                            .selectable_label(self.preset_pick == pr.name, &pr.name)
                            .clicked()
                    {
                        self.load_preset(pr.clone());
                    }
                }
                if all.iter().any(|(_, b)| !b) {
                    ui.separator();
                    ui.label(RichText::new("My presets").weak());
                }
                for (pr, builtin) in &all {
                    if !*builtin
                        && ui
                            .selectable_label(self.preset_pick == pr.name, &pr.name)
                            .clicked()
                    {
                        self.load_preset(pr.clone());
                    }
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save as…").clicked() {
                let n = if self.builtin.iter().any(|b| b.name == self.preset_pick) {
                    "My preset".into()
                } else {
                    self.preset_pick.clone()
                };
                self.dialog = Some(Dialog::SavePreset(n));
            }
            let is_user = self
                .settings
                .user_presets
                .iter()
                .any(|q| q.name == self.preset_pick);
            if ui
                .add_enabled(is_user, egui::Button::new("Delete"))
                .clicked()
            {
                let n = self.preset_pick.clone();
                self.settings.user_presets.retain(|q| q.name != n);
                self.preset_pick = "Custom".into();
                self.touch_settings();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Import AutoEQ…")
                .on_hover_text("Load a ParametricEQ.txt from AutoEQ or Equalizer APO")
                .clicked()
            {
                self.import();
            }
            if ui.button("Export…").clicked() {
                self.export();
            }
        });
        if ui.button("Reset EQ to flat").clicked() {
            self.load_preset(Preset::flat("Flat (PURE)"));
        }

        ui.add_space(10.0);
        ui.separator();
        ui.label(RichText::new("Tips").strong());
        ui.label(RichText::new("Drag the coloured dots on the graph to change frequency and gain. Scroll over a dot to change its Q.").weak().small());
    }

    fn peak_gain(&self) -> f64 {
        let bq: Vec<Biquad> = self
            .settings
            .current
            .bands
            .iter()
            .map(Biquad::for_band)
            .collect();
        (0..200)
            .map(|i| {
                let f = 20.0 * 1000f64.powf(i as f64 / 199.0);
                bq.iter().map(|b| b.magnitude_db(f, DSP_FS)).sum::<f64>()
            })
            .fold(f64::MIN, f64::max)
    }

    fn response_plot(&mut self, ui: &mut egui::Ui, height: f32) {
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, Color32::from_rgb(0x0F, 0x11, 0x15));
        let plot = Rect::from_min_max(
            rect.min + Vec2::new(44.0, 10.0),
            rect.max - Vec2::new(12.0, 26.0),
        );
        let (lmin, lmax) = (p::FREQ_MIN.log10(), p::FREQ_MAX.log10());
        let fx = |f: f64| plot.left() + ((f.log10() - lmin) / (lmax - lmin)) as f32 * plot.width();
        let xf =
            |x: f32| 10f64.powf(lmin + ((x - plot.left()) / plot.width()) as f64 * (lmax - lmin));
        let dy = |db: f64| plot.center().y - (db / PLOT_DB) as f32 * plot.height() / 2.0;
        let yd = |y: f32| -((y - plot.center().y) / (plot.height() / 2.0)) as f64 * PLOT_DB;
        let grid = Color32::from_gray(45);
        let txt = Color32::from_gray(140);
        let font = FontId::proportional(11.0);
        for &f in &[
            20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 20000.0,
        ] {
            let x = fx(f);
            painter.line_segment(
                [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                Stroke::new(1.0, grid),
            );
            let l = if f >= 1000.0 {
                format!("{}k", f / 1000.0)
            } else {
                format!("{f}")
            };
            painter.text(
                Pos2::new(x, plot.bottom() + 4.0),
                Align2::CENTER_TOP,
                l,
                font.clone(),
                txt,
            );
        }
        for db in (-15..=15).step_by(5) {
            let y = dy(db as f64);
            let c = if db == 0 {
                Color32::from_gray(80)
            } else {
                grid
            };
            painter.line_segment(
                [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                Stroke::new(1.0, c),
            );
            painter.text(
                Pos2::new(plot.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                format!("{db:+}"),
                font.clone(),
                txt,
            );
        }

        let bands = self.settings.current.bands.clone();
        let bq: Vec<Biquad> = bands.iter().map(Biquad::for_band).collect();
        let n = (plot.width() as usize).clamp(100, 600);
        let freqs: Vec<f64> = (0..n)
            .map(|i| xf(plot.left() + plot.width() * i as f32 / (n - 1) as f32))
            .collect();
        let painter = painter.with_clip_rect(plot.expand(2.0));
        for (i, b) in bq.iter().enumerate() {
            if !bands[i].enabled {
                continue;
            }
            let pts: Vec<Pos2> = freqs
                .iter()
                .map(|&f| Pos2::new(fx(f), dy(b.magnitude_db(f, DSP_FS).clamp(-40.0, 40.0))))
                .collect();
            let a = if self.sel_band == Some(i) { 0.9 } else { 0.3 };
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.0, BAND_COLORS[i].linear_multiply(a)),
            ));
        }
        let total: Vec<Pos2> = freqs
            .iter()
            .map(|&f| {
                Pos2::new(
                    fx(f),
                    dy(bq
                        .iter()
                        .map(|b| b.magnitude_db(f, DSP_FS))
                        .sum::<f64>()
                        .clamp(-40.0, 40.0)),
                )
            })
            .collect();
        painter.add(egui::Shape::line(total, Stroke::new(2.5, ACCENT)));

        // handles
        let handle_pos = |i: usize| -> Pos2 {
            let b = &bands[i];
            let db = if b.kind.has_gain() {
                b.gain
            } else {
                bq[i].magnitude_db(b.freq, DSP_FS)
            };
            Pos2::new(fx(b.freq), dy(db.clamp(-PLOT_DB, PLOT_DB)))
        };
        let hover = resp.hover_pos();
        let mut hovered = None;
        if let Some(hp) = hover {
            let mut best = 14.0f32;
            for i in 0..bands.len() {
                let d = handle_pos(i).distance(hp);
                if d < best {
                    best = d;
                    hovered = Some(i);
                }
            }
        }
        if resp.drag_started() {
            self.drag_band = hovered;
            if hovered.is_some() {
                self.sel_band = hovered;
            }
        }
        if resp.clicked() {
            self.sel_band = hovered;
        }
        let mut changed = false;
        if let (Some(i), Some(pos)) = (self.drag_band, resp.interact_pointer_pos()) {
            if resp.dragged() {
                let b = &mut self.settings.current.bands[i];
                b.freq = xf(pos.x.clamp(plot.left(), plot.right()))
                    .round()
                    .clamp(p::FREQ_MIN, p::FREQ_MAX);
                if b.kind.has_gain() {
                    b.gain = ((yd(pos.y) * 10.0).round() / 10.0).clamp(p::GAIN_MIN, p::GAIN_MAX);
                }
                b.enabled = true;
                changed = true;
            }
        }
        if resp.drag_stopped() {
            self.drag_band = None;
        }
        if let Some(i) = hovered.or(if resp.hovered() { self.sel_band } else { None }) {
            let scroll = ui.input(|inp| inp.smooth_scroll_delta.y);
            if scroll.abs() > 0.0 && resp.hovered() {
                let b = &mut self.settings.current.bands[i];
                b.q = (b.q * (1.0 + scroll as f64 * 0.004)).clamp(p::Q_MIN, p::Q_MAX);
                b.q = (b.q * 100.0).round() / 100.0;
                changed = true;
            }
        }
        for i in 0..bands.len() {
            let pos = handle_pos(i);
            let c = BAND_COLORS[i];
            let active = self.sel_band == Some(i) || hovered == Some(i);
            let r = if active { 8.0 } else { 6.0 };
            if bands[i].enabled {
                painter.circle(
                    pos,
                    r,
                    c.linear_multiply(0.85),
                    Stroke::new(if active { 2.0 } else { 1.0 }, Color32::WHITE),
                );
            } else {
                painter.circle(
                    pos,
                    r,
                    Color32::TRANSPARENT,
                    Stroke::new(1.0, c.linear_multiply(0.5)),
                );
            }
            painter.text(
                pos - Vec2::new(0.0, r + 2.0),
                Align2::CENTER_BOTTOM,
                format!("{}", i + 1),
                FontId::proportional(10.0),
                c,
            );
        }
        if let Some(i) = hovered.or(self.drag_band) {
            let b = &self.settings.current.bands[i];
            let tip = format!(
                "#{} {}  {:.0} Hz  Q {:.2}{}",
                i + 1,
                b.kind.name(),
                b.freq,
                b.q,
                if b.kind.has_gain() {
                    format!("  {:+.1} dB", b.gain)
                } else {
                    String::new()
                }
            );
            painter.text(
                Pos2::new(plot.right() - 6.0, plot.top() + 6.0),
                Align2::RIGHT_TOP,
                tip,
                FontId::proportional(12.0),
                Color32::WHITE,
            );
            ui.ctx().set_cursor_icon(if self.drag_band.is_some() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        if changed {
            self.eq_changed();
        }
    }

    fn band_table(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("bands")
                .num_columns(7)
                .spacing([14.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for h in ["", "On", "Type", "Frequency", "Q", "Gain", ""] {
                        ui.label(RichText::new(h).strong());
                    }
                    ui.end_row();
                    for i in 0..self.settings.current.bands.len() {
                        let sel = self.sel_band == Some(i);
                        let b = &mut self.settings.current.bands[i];
                        let label = RichText::new(format!("Band {}", i + 1))
                            .color(BAND_COLORS[i])
                            .strong();
                        if ui.selectable_label(sel, label).clicked() {
                            self.sel_band = if sel { None } else { Some(i) };
                        }
                        changed |= ui.checkbox(&mut b.enabled, "").changed();
                        egui::ComboBox::from_id_salt(("type", i))
                            .width(110.0)
                            .selected_text(b.kind.name())
                            .show_ui(ui, |ui| {
                                for k in FilterType::ALL {
                                    changed |=
                                        ui.selectable_value(&mut b.kind, k, k.name()).changed();
                                }
                            });
                        let fs = (b.freq * 0.005).max(0.5);
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut b.freq)
                                    .range(p::FREQ_MIN..=p::FREQ_MAX)
                                    .speed(fs)
                                    .fixed_decimals(0)
                                    .suffix(" Hz"),
                            )
                            .changed();
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut b.q)
                                    .range(p::Q_MIN..=p::Q_MAX)
                                    .speed(0.01)
                                    .fixed_decimals(2),
                            )
                            .changed();
                        ui.add_enabled_ui(b.kind.has_gain(), |ui| {
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut b.gain, p::GAIN_MIN..=p::GAIN_MAX)
                                        .step_by(0.1)
                                        .fixed_decimals(1)
                                        .suffix(" dB"),
                                )
                                .changed();
                        });
                        if ui
                            .small_button("Reset")
                            .on_hover_text("Reset this band")
                            .clicked()
                        {
                            *b = p::default_bands()[i];
                            changed = true;
                        }
                        ui.end_row();
                    }
                });
        });
        if changed {
            for b in &mut self.settings.current.bands {
                b.freq = b.freq.round();
            }
            self.eq_changed();
        }
    }

    fn dac_tab(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            let connected = self.conn.is_some();
            if !connected {
                ui.colored_label(WARN, "Connect a device to change these settings.");
                ui.add_space(6.0);
            }
            ui.add_enabled_ui(connected, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("Digital filter");
                    ui.label(RichText::new("The DAC chip's reconstruction filter.").weak());
                    for (i, (code, desc)) in p::DAC_FILTERS.iter().enumerate() {
                        let on = self.dev.filter == Some(i as u8);
                        if ui.radio(on, format!("{code}  —  {desc}")).clicked() {
                            self.dev.filter = Some(i as u8);
                            self.send(cmd::select_filter(i as u8));
                        }
                    }
                    ui.add_space(12.0);
                    ui.heading("DAC working mode");
                    ui.horizontal(|ui| {
                        for (m, l) in [(0u8, "Class-H"), (1u8, "Class-AB")] {
                            if ui.radio(self.dev.work_mode == Some(m), l).clicked() {
                                self.dev.work_mode = Some(m);
                                self.send(cmd::set_work_mode(m));
                            }
                        }
                    });
                    ui.add_space(12.0);
                    ui.heading("Output gain mode");
                    ui.horizontal(|ui| {
                        for (m, l) in [(1u8, "Low"), (2u8, "High")] {
                            if ui.radio(self.dev.gain_mode == Some(m), l).clicked() {
                                self.dev.gain_mode = Some(m);
                                self.send(cmd::set_gain_mode(m));
                            }
                        }
                    });
                    ui.add_space(12.0);
                    ui.heading("Channel balance");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().slider_width = 320.0;
                        ui.label("L");
                        let mut b = self.dev.balance;
                        let r = ui.add(
                            egui::Slider::new(&mut b, -p::BALANCE_MAX..=p::BALANCE_MAX)
                                .show_value(false),
                        );
                        ui.label("R");
                        ui.label(match b.cmp(&0) {
                            std::cmp::Ordering::Less => format!("Right -{} dB", -b),
                            std::cmp::Ordering::Greater => format!("Left -{b} dB"),
                            _ => "Centre".into(),
                        });
                        if r.changed() {
                            self.dev.balance = b;
                        }
                        if r.drag_stopped() || (r.changed() && !r.dragged()) {
                            for pkt in cmd::set_balance(self.dev.balance) {
                                self.send(pkt);
                            }
                        }
                        if ui.small_button("Centre").clicked() {
                            self.dev.balance = 0;
                            for pkt in cmd::set_balance(0) {
                                self.send(pkt);
                            }
                        }
                    });
                    ui.add_space(12.0);
                    if ui.button("Save settings to flash").clicked() {
                        self.send(cmd::save_flash());
                        self.set_status("Settings saved to device flash", ACCENT);
                    }
                    ui.add_space(16.0);
                    egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                        ui.label(
                            RichText::new("Only some dongles support microphone noise reduction.")
                                .weak(),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Read noise reduction").clicked() {
                                self.send(cmd::read_enc());
                            }
                            let mut on = self.dev.enc.unwrap_or(false);
                            if ui
                                .checkbox(&mut on, "Microphone noise reduction (ENC)")
                                .changed()
                            {
                                self.dev.enc = Some(on);
                                self.send(cmd::set_enc(on));
                                self.send(cmd::save_flash());
                            }
                        });
                        ui.add_space(8.0);
                        if ui
                            .button(RichText::new("Factory reset device…").color(BAD))
                            .clicked()
                        {
                            self.dialog = Some(Dialog::ConfirmReset);
                        }
                    });
                });
            });
        });
    }

    fn log_tab(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{} entries", self.log.len()));
                if ui.button("Clear").clicked() {
                    self.log.clear();
                }
                if ui.button("Copy all").clicked() {
                    let s: String = self.log.iter().map(|e| self.fmt_log(e) + "\n").collect();
                    ui.ctx().copy_text(s);
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for e in &self.log {
                        let c = match e.dir {
                            Dir::Tx => Color32::from_rgb(0x8E, 0xC5, 0xFF),
                            Dir::Rx => Color32::from_rgb(0x9C, 0xE8, 0x9C),
                            Dir::Info => Color32::from_gray(170),
                            Dir::Error => BAD,
                        };
                        ui.label(RichText::new(self.fmt_log(e)).monospace().color(c));
                    }
                });
        });
    }

    fn fmt_log(&self, e: &LogEntry) -> String {
        let t = e.at.duration_since(self.started).as_secs_f64();
        let d = match e.dir {
            Dir::Tx => "TX ",
            Dir::Rx => "RX ",
            Dir::Info => "-- ",
            Dir::Error => "ERR",
        };
        format!("{t:9.3}  {d}  {}", e.text)
    }

    fn about_tab(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("WalkPlay EQ");
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.add_space(6.0);
            ui.label("A native Windows controller for USB DAC dongles built on WalkPlay's CB chip family (for example the CB1200AU in the TTGK Hi-MAX).");
            ui.label("It talks to the dongle directly over USB HID, so no browser, WebHID or internet connection is needed.");
            ui.add_space(6.0);
            ui.label("Rust port of the WalkPlay PEQ web app vendored at:");
            ui.hyperlink("https://github.com/Ircama/walkplay");
            ui.add_space(6.0);
            ui.label(format!("Settings file: {}", presets::config_path().display()));
            ui.add_space(10.0);
            ui.label(RichText::new("Not affiliated with WalkPlay. Use at your own risk.").weak());
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialog.take() else { return };
        let mut keep = true;
        let mut next: Option<Dialog> = None;
        match d {
            Dialog::SavePreset(mut name) => {
                egui::Modal::new(egui::Id::unique("save_preset")).show(ctx, |ui| {
                    ui.heading("Save preset");
                    let r = ui.text_edit_singleline(&mut name);
                    r.request_focus();
                    ui.horizontal(|ui| {
                        let ok = !name.trim().is_empty()
                            && !self.builtin.iter().any(|b| b.name == name.trim());
                        if ui.add_enabled(ok, egui::Button::new("Save")).clicked()
                            || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            let mut pr = self.settings.current.clone();
                            pr.name = name.trim().to_string();
                            self.settings.user_presets.retain(|q| q.name != pr.name);
                            self.settings.user_presets.push(pr.clone());
                            self.settings.current.name = pr.name.clone();
                            self.preset_pick = pr.name;
                            self.touch_settings();
                            keep = false;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                });
                if keep {
                    next = Some(Dialog::SavePreset(name));
                }
            }
            Dialog::ConfirmReset => {
                egui::Modal::new(egui::Id::unique("reset")).show(ctx, |ui| {
                    ui.heading("Factory reset?");
                    ui.label("This restores the flat EQ, default DAC settings and pre-gain 0 dB, and writes them to flash.");
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new("Reset").color(BAD)).clicked() {
                            if let Some(c) = &self.conn {
                                c.send_all(cmd::factory_reset());
                            }
                            self.settings.current = Preset::flat("Flat (PURE)");
                            self.preset_pick = self.settings.current.name.clone();
                            self.synced = true;
                            self.unsaved_flash = false;
                            self.touch_settings();
                            self.set_status("Device reset to factory defaults", ACCENT);
                            keep = false;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                });
                if keep {
                    next = Some(Dialog::ConfirmReset);
                }
            }
            Dialog::Message(title, body) => {
                egui::Modal::new(egui::Id::unique("msg")).show(ctx, |ui| {
                    ui.set_max_width(420.0);
                    ui.heading(&title);
                    ui.label(&body);
                    if ui.button("OK").clicked() {
                        keep = false;
                    }
                });
                if keep {
                    next = Some(Dialog::Message(title, body));
                }
            }
        }
        if self.dialog.is_none() {
            self.dialog = next;
        }
    }
}

impl eframe::App for WalkPlayApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump();
        if self.eq_dirty.is_some()
            || self.offset_dirty.is_some()
            || self.flash_at.is_some()
            || self.settings_dirty.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(6.0);
            self.top_bar(ui);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (t, l) in [
                    (Tab::Eq, "Equalizer"),
                    (Tab::Dac, "DAC settings"),
                    (Tab::Log, "HID log"),
                    (Tab::About, "About"),
                ] {
                    ui.selectable_value(&mut self.tab, t, RichText::new(l).size(15.0));
                }
            });
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(3.0);
            self.status_bar(ui);
            ui.add_space(3.0);
        });
        match self.tab {
            Tab::Eq => self.eq_tab(ui),
            Tab::Dac => self.dac_tab(ui),
            Tab::Log => self.log_tab(ui),
            Tab::About => self.about_tab(ui),
        }
        let ctx = ui.ctx().clone();
        self.dialogs(&ctx);
    }
}

impl Drop for WalkPlayApp {
    fn drop(&mut self) {
        let _ = presets::save_settings(&self.settings);
    }
}
