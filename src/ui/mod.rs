//! Terminal user interface: pedalboard view, parameter editing, meters,
//! presets and the tuner.

mod bigtext;
mod draw;

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;

use guitar_bass_amp::audio::{Audio, LatencyInfo};
use guitar_bass_amp::dsp::lin_to_db;
use guitar_bass_amp::effects::{delay, EffectKind, NUM_FX};
use guitar_bass_amp::params::{ParamSpec, Shared, SlotShared, Step, INPUT_PARAMS, OUTPUT_PARAMS, OUT_VOLUME};
use guitar_bass_amp::presets::{Preset, PresetBank};
use guitar_bass_amp::tuner::tunings::TUNINGS;
use guitar_bass_amp::tuner::TunerShared;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Rig,
    Tuner,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Chain,
    Params,
}

/// A row in the signal-chain list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Input,
    Fx(EffectKind),
    Output,
}

pub enum Prompt {
    SavePreset(String),
    ConfirmDelete(usize),
}

/// Smoothed level meter for display.
#[derive(Default)]
pub struct Meter {
    pub db: f32,
    pub hold_db: f32,
    hold_time: f32,
}

impl Meter {
    fn update(&mut self, peak: f32, dt: f32) {
        let db = lin_to_db(peak).max(-90.0);
        self.db = if db > self.db { db } else { (self.db - 25.0 * dt).max(db) };
        self.hold_time += dt;
        if db >= self.hold_db || self.hold_time > 1.5 {
            self.hold_db = db.max(self.db);
            self.hold_time = 0.0;
        }
    }
}

pub struct App {
    pub shared: Arc<Shared>,
    pub tuner: Arc<TunerShared>,
    pub bank: PresetBank,
    pub preset_idx: Option<usize>,
    pub modified: bool,
    pub view: View,
    pub focus: Focus,
    pub chain_sel: usize,
    pub param_sel: usize,
    pub tuning: usize,
    pub meter_in: Meter,
    pub meter_out: Meter,
    pub dsp_load: f32,
    pub status: Option<(String, Instant)>,
    pub prompt: Option<Prompt>,
    pub show_help: bool,
    pub quit: bool,
    pub latency: LatencyInfo,
    pub input_name: Option<String>,
    pub output_names: Vec<String>,
    pub clip_until: Option<Instant>,
    /// System mixer source that is muted (silencing our input), if any.
    pub muted_source: Option<String>,
    taps: Vec<Instant>,
    last_tick: Instant,
    last_latency: Instant,
}

impl App {
    pub fn new(shared: Arc<Shared>, tuner: Arc<TunerShared>, bank: PresetBank, preset_idx: Option<usize>, tuning: usize) -> Self {
        Self {
            shared,
            tuner,
            bank,
            preset_idx,
            modified: false,
            view: View::Rig,
            focus: Focus::Chain,
            chain_sel: 1,
            param_sel: 0,
            tuning: tuning.min(TUNINGS.len() - 1),
            meter_in: Meter { db: -90.0, hold_db: -90.0, hold_time: 0.0 },
            meter_out: Meter { db: -90.0, hold_db: -90.0, hold_time: 0.0 },
            dsp_load: 0.0,
            status: None,
            prompt: None,
            show_help: false,
            quit: false,
            latency: LatencyInfo::default(),
            input_name: None,
            output_names: vec![],
            clip_until: None,
            muted_source: None,
            taps: vec![],
            last_tick: Instant::now(),
            last_latency: Instant::now() - Duration::from_secs(10),
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut v = Vec::with_capacity(NUM_FX + 2);
        v.push(Row::Input);
        v.extend(self.shared.order().iter().map(|&k| Row::Fx(k)));
        v.push(Row::Output);
        v
    }

    pub fn selected_row(&self) -> Row {
        self.rows()[self.chain_sel.min(NUM_FX + 1)]
    }

    pub fn row_info(&self, row: Row) -> (&SlotShared, &'static [ParamSpec], &'static str, &'static str) {
        match row {
            Row::Input => (&self.shared.input, INPUT_PARAMS, "Input", "Input gain into the chain. Watch for CLIP: lower the guitar volume or this gain."),
            Row::Output => (&self.shared.output, OUTPUT_PARAMS, "Output", "Master volume to your headphones. The safety limiter keeps peaks below 0 dBFS."),
            Row::Fx(k) => {
                let s = k.spec();
                (self.shared.slot(k), s.params, s.name, s.description)
            }
        }
    }

    pub fn preset_name(&self) -> String {
        match self.preset_idx.and_then(|i| self.bank.get(i)) {
            Some(p) => p.name.clone(),
            None => "(unsaved)".into(),
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    fn load_preset(&mut self, idx: usize) {
        if let Some(p) = self.bank.get(idx) {
            p.apply(&self.shared);
            self.preset_idx = Some(idx);
            self.modified = false;
            self.param_sel = 0;
            let tag = if self.bank.is_user(idx) { "user" } else { &p.category };
            self.set_status(format!("Loaded preset: {} ({tag})", p.name));
        }
    }

    pub fn current_preset(&self) -> Preset {
        let (name, cat) = match self.preset_idx.and_then(|i| self.bank.get(i)) {
            Some(p) => (p.name.clone(), p.category.clone()),
            None => ("Unsaved".into(), "User".into()),
        };
        Preset::capture(&name, &cat, &self.shared)
    }

    fn cycle_preset(&mut self, dir: i32) {
        let n = self.bank.len() as i32;
        if n == 0 {
            return;
        }
        let cur = self.preset_idx.map(|i| i as i32).unwrap_or(-1);
        let next = (cur + dir).rem_euclid(n) as usize;
        self.load_preset(next);
    }

    fn adjust(&mut self, dir: f32, step: Step) {
        let row = self.selected_row();
        let (slot, params, _, _) = self.row_info(row);
        if let Some(p) = params.get(self.param_sel) {
            let v = slot.get(self.param_sel);
            let nv = p.stepped(v, dir, step);
            if nv != v {
                slot.set(self.param_sel, nv);
                if matches!(row, Row::Fx(_)) {
                    self.modified = true;
                }
            }
        }
    }

    fn toggle_selected(&mut self) {
        if let Row::Fx(k) = self.selected_row() {
            let s = self.shared.slot(k);
            s.set_enabled(!s.is_enabled());
            self.modified = true;
        }
    }

    fn move_selected(&mut self, dir: i32) {
        let Row::Fx(_) = self.selected_row() else { return };
        let pos = self.chain_sel - 1;
        let new = pos as i32 + dir;
        if new < 0 || new >= NUM_FX as i32 {
            return;
        }
        let mut order = self.shared.order();
        order.swap(pos, new as usize);
        self.shared.set_order(&order);
        self.chain_sel = new as usize + 1;
        self.modified = true;
    }

    fn reset_param(&mut self, all: bool) {
        let row = self.selected_row();
        let (slot, params, name, _) = self.row_info(row);
        if all {
            for (i, p) in params.iter().enumerate() {
                slot.set(i, p.default);
            }
            self.set_status(format!("{name}: all parameters reset"));
        } else if let Some(p) = params.get(self.param_sel) {
            slot.set(self.param_sel, p.default);
        }
        self.modified = true;
    }

    fn tap_tempo(&mut self) {
        let now = Instant::now();
        self.taps.retain(|t| now.duration_since(*t) < Duration::from_secs(3));
        self.taps.push(now);
        if self.taps.len() >= 2 {
            let n = self.taps.len();
            let span = now.duration_since(self.taps[0]).as_secs_f32() * 1000.0;
            let ms = (span / (n - 1) as f32).clamp(20.0, delay::MAX_TIME_MS);
            let slot = self.shared.slot(EffectKind::Delay);
            slot.set(delay::TIME, ms);
            slot.set_enabled(true);
            self.modified = true;
            self.set_status(format!("Tap tempo: delay {:.0} ms ({:.0} BPM)", ms, 60_000.0 / ms));
        } else {
            self.set_status("Tap tempo: tap again...");
        }
    }

    fn master_volume(&mut self, delta: f32) {
        let p = &OUTPUT_PARAMS[OUT_VOLUME];
        let v = p.clamp(self.shared.output.get(OUT_VOLUME) + delta);
        self.shared.output.set(OUT_VOLUME, v);
        self.set_status(format!("Master volume {}", p.format(v)));
    }

    fn save_preset(&mut self, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            self.set_status("Preset name cannot be empty");
            return;
        }
        let preset = Preset::capture(&name, "User", &self.shared);
        match self.bank.save_user(preset) {
            Ok(idx) => {
                self.preset_idx = Some(idx);
                self.modified = false;
                self.set_status(format!("Saved preset \"{name}\""));
            }
            Err(e) => self.set_status(format!("Could not save preset: {e}")),
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if let Some(prompt) = self.prompt.take() {
            self.on_prompt_key(prompt, key);
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if self.show_help {
            self.show_help = false;
            return;
        }

        // Global keys.
        match key.code {
            KeyCode::Char('c') if ctrl => self.quit = true,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') | KeyCode::F(1) => self.show_help = true,
            KeyCode::Char('t') => self.view = if self.view == View::Tuner { View::Rig } else { View::Tuner },
            KeyCode::Char('m') => {
                let m = !self.shared.mute.load(Relaxed);
                self.shared.mute.store(m, Relaxed);
                self.set_status(if m { "Output muted" } else { "Output unmuted" });
            }
            KeyCode::Char('b') => {
                let b = !self.shared.bypass.load(Relaxed);
                self.shared.bypass.store(b, Relaxed);
                self.set_status(if b { "Bypass: dry signal" } else { "Bypass off" });
            }
            KeyCode::Char('[') => self.cycle_preset(-1),
            KeyCode::Char(']') => self.cycle_preset(1),
            KeyCode::Char('s') => {
                let name = match self.preset_idx {
                    Some(i) if self.bank.is_user(i) => self.preset_name(),
                    Some(_) => format!("My {}", self.preset_name()),
                    None => "My Preset".into(),
                };
                self.prompt = Some(Prompt::SavePreset(name));
            }
            KeyCode::Char('D') => match self.preset_idx {
                Some(i) if self.bank.is_user(i) => self.prompt = Some(Prompt::ConfirmDelete(i)),
                _ => self.set_status("Only user presets can be deleted"),
            },
            KeyCode::Char('T') => self.tap_tempo(),
            KeyCode::Char('U') => match self.muted_source.take() {
                Some(src) => match guitar_bass_amp::audio::unmute_system_source(&src) {
                    Ok(()) => self.set_status("Input unmuted in the system mixer"),
                    Err(e) => {
                        self.set_status(format!("Could not unmute: {e}"));
                        self.muted_source = Some(src);
                    }
                },
                None => self.set_status("Input is not muted"),
            },
            KeyCode::Char('+') | KeyCode::Char('=') => self.master_volume(1.0),
            KeyCode::Char('-') | KeyCode::Char('_') => self.master_volume(-1.0),
            _ => match self.view {
                View::Tuner => self.on_tuner_key(key),
                View::Rig => self.on_rig_key(key, shift, ctrl, alt),
            },
        }
    }

    fn on_tuner_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.view = View::Rig,
            KeyCode::Left | KeyCode::Char('h') => self.tuning = (self.tuning + TUNINGS.len() - 1) % TUNINGS.len(),
            KeyCode::Right | KeyCode::Char('l') => self.tuning = (self.tuning + 1) % TUNINGS.len(),
            KeyCode::Up | KeyCode::Char('k') => self.tuner.a4.store((self.tuner.a4.load() + 1.0).min(460.0)),
            KeyCode::Down | KeyCode::Char('j') => self.tuner.a4.store((self.tuner.a4.load() - 1.0).max(420.0)),
            _ => {}
        }
    }

    fn on_rig_key(&mut self, key: KeyEvent, shift: bool, ctrl: bool, alt: bool) {
        let nrows = NUM_FX + 2;
        let nparams = self.row_info(self.selected_row()).1.len();
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::Chain { Focus::Params } else { Focus::Chain };
            }
            KeyCode::Char(' ') => self.toggle_selected(),
            KeyCode::Char('J') => self.move_selected(1),
            KeyCode::Char('K') => self.move_selected(-1),
            KeyCode::Down if shift && self.focus == Focus::Chain => self.move_selected(1),
            KeyCode::Up if shift && self.focus == Focus::Chain => self.move_selected(-1),
            KeyCode::Char('r') => self.reset_param(false),
            KeyCode::Char('R') => self.reset_param(true),
            _ => match self.focus {
                Focus::Chain => match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.chain_sel = (self.chain_sel + nrows - 1) % nrows;
                        self.param_sel = 0;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.chain_sel = (self.chain_sel + 1) % nrows;
                        self.param_sel = 0;
                    }
                    KeyCode::Home => self.chain_sel = 0,
                    KeyCode::End => self.chain_sel = nrows - 1,
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.focus = Focus::Params,
                    _ => {}
                },
                Focus::Params => {
                    let step = if shift || matches!(key.code, KeyCode::Char('H') | KeyCode::Char('L')) {
                        Step::Fine
                    } else if ctrl || alt {
                        Step::Coarse
                    } else {
                        Step::Normal
                    };
                    match key.code {
                        KeyCode::Up | KeyCode::Char('k') if nparams > 0 => self.param_sel = (self.param_sel + nparams - 1) % nparams,
                        KeyCode::Down | KeyCode::Char('j') if nparams > 0 => self.param_sel = (self.param_sel + 1) % nparams,
                        KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('H') => self.adjust(-1.0, step),
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('L') => self.adjust(1.0, step),
                        KeyCode::PageDown => self.adjust(-1.0, Step::Coarse),
                        KeyCode::PageUp => self.adjust(1.0, Step::Coarse),
                        KeyCode::Enter => self.adjust(1.0, Step::Normal),
                        KeyCode::Esc | KeyCode::Backspace => self.focus = Focus::Chain,
                        _ => {}
                    }
                }
            },
        }
    }

    fn on_prompt_key(&mut self, prompt: Prompt, key: KeyEvent) {
        match prompt {
            Prompt::SavePreset(mut name) => match key.code {
                KeyCode::Enter => self.save_preset(name),
                KeyCode::Esc => self.set_status("Save cancelled"),
                KeyCode::Backspace => {
                    name.pop();
                    self.prompt = Some(Prompt::SavePreset(name));
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if name.chars().count() < 40 {
                        name.push(c);
                    }
                    self.prompt = Some(Prompt::SavePreset(name));
                }
                _ => self.prompt = Some(Prompt::SavePreset(name)),
            },
            Prompt::ConfirmDelete(i) => {
                if matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                    let name = self.bank.get(i).map(|p| p.name.clone()).unwrap_or_default();
                    match self.bank.delete_user(i) {
                        Ok(()) => {
                            self.preset_idx = None;
                            self.modified = true;
                            self.set_status(format!("Deleted preset \"{name}\""));
                        }
                        Err(e) => self.set_status(format!("Delete failed: {e}")),
                    }
                } else {
                    self.set_status("Delete cancelled");
                }
            }
        }
    }

    /// Per-frame housekeeping: meters, load, latency.
    pub fn tick(&mut self, audio: Option<&Audio>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.5);
        self.last_tick = now;
        self.meter_in.update(self.shared.meter_in.take(), dt);
        self.meter_out.update(self.shared.meter_out.take(), dt);
        let load = self.shared.dsp_load.take();
        self.dsp_load = if load > self.dsp_load { load } else { self.dsp_load + (load - self.dsp_load) * (dt * 2.0).min(1.0) };
        if self.shared.input_clip.swap(false, Relaxed) {
            self.clip_until = Some(now + Duration::from_millis(1500));
        }
        if let Some(a) = audio {
            if now.duration_since(self.last_latency) > Duration::from_secs(1) {
                self.latency = a.latency();
                self.last_latency = now;
            }
        }
        if let Some((_, t)) = &self.status {
            if now.duration_since(*t) > Duration::from_secs(4) {
                self.status = None;
            }
        }
    }
}

pub fn run(terminal: &mut DefaultTerminal, app: &mut App, audio: Option<&Audio>) -> Result<()> {
    while !app.quit {
        app.tick(audio);
        terminal.draw(|f| draw::draw(f, app))?;
        if event::poll(Duration::from_millis(30))? {
            // Drain everything pending so held keys don't lag behind.
            loop {
                if let Event::Key(k) = event::read()? {
                    if matches!(k.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                        app.on_key(k);
                    }
                }
                if app.quit || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        if app.shared.shutdown.load(Relaxed) {
            app.set_status("Audio server shut down! Restart the amp.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use guitar_bass_amp::params::Shared;
    use guitar_bass_amp::tuner::Reading;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyEventState;
    use ratatui::Terminal;

    fn app() -> App {
        let shared = Arc::new(Shared::new());
        let bank = PresetBank { factory: guitar_bass_amp::presets::factory_presets(), user: vec![] };
        let idx = bank.index_of("Classic Rock");
        bank.get(idx.unwrap()).unwrap().apply(&shared);
        App::new(shared, Arc::new(TunerShared::new()), bank, idx, 1)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent { code, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Press, state: KeyEventState::NONE }
    }

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw::draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        let mut s = String::new();
        for y in 0..h {
            for x in 0..w {
                s.push_str(buf[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn navigation_and_editing() {
        let mut a = app();
        // Select the Amp row: Input, Gate, Comp, Wah, Octaver, Drive, Amp.
        for _ in 0..5 {
            a.on_key(key(KeyCode::Down));
        }
        assert_eq!(a.selected_row(), Row::Fx(EffectKind::Amp));
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.focus, Focus::Params);
        a.on_key(key(KeyCode::Down)); // Gain
        let before = a.shared.slot(EffectKind::Amp).get(1);
        a.on_key(key(KeyCode::Right));
        assert!(a.shared.slot(EffectKind::Amp).get(1) > before);
        assert!(a.modified);
        a.on_key(key(KeyCode::Char('r')));
        assert_eq!(a.shared.slot(EffectKind::Amp).get(1), 5.0);
        // Toggle and move.
        a.on_key(key(KeyCode::Esc));
        let on = a.shared.slot(EffectKind::Amp).is_enabled();
        a.on_key(key(KeyCode::Char(' ')));
        assert_ne!(on, a.shared.slot(EffectKind::Amp).is_enabled());
        a.on_key(key(KeyCode::Char('K')));
        assert_eq!(a.shared.order()[4], EffectKind::Amp);
        assert_eq!(a.selected_row(), Row::Fx(EffectKind::Amp));
        // Presets.
        a.on_key(key(KeyCode::Char(']')));
        assert_eq!(a.preset_name(), "Punk Rock");
        assert!(!a.modified);
        // Tuner view.
        a.on_key(key(KeyCode::Char('t')));
        assert_eq!(a.view, View::Tuner);
        a.on_key(key(KeyCode::Right));
        assert_eq!(a.tuning, 2);
    }

    #[test]
    fn snapshots() {
        let mut a = app();
        for _ in 0..5 {
            a.on_key(key(KeyCode::Down));
        }
        a.on_key(key(KeyCode::Tab));
        a.on_key(key(KeyCode::Down));
        *a.tuner.reading.lock().unwrap() = Reading { freq: 110.62, clarity: 0.97, level_db: -22.0, age: 0.0 };
        a.shared.running.store(true, Relaxed);
        a.shared.buffer_size.store(64, Relaxed);
        a.shared.meter_in.update(0.2);
        a.shared.meter_out.update(0.5);
        a.tick(None);
        let rig = render(&mut a, 110, 30);
        println!("{rig}");
        assert!(rig.contains("Amp [ON]"));
        assert!(rig.contains("Classic Rock"));
        a.on_key(key(KeyCode::Char('t')));
        let tuner = render(&mut a, 110, 30);
        println!("{tuner}");
        assert!(tuner.contains("A2") || tuner.contains("target 110.00 Hz"));
        a.on_key(key(KeyCode::Char('?')));
        println!("{}", render(&mut a, 110, 30));
        // Small terminal must not panic.
        let _ = render(&mut a, 40, 12);
        a.show_help = false;
        a.view = View::Rig;
        let _ = render(&mut a, 30, 8);
    }
}
