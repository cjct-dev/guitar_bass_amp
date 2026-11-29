use std::sync::atomic::Ordering::Relaxed;

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use ratatui::Frame;

use guitar_bass_amp::effects::{EffectKind, MeterKind};
use guitar_bass_amp::params::{Kind, IN_GAIN, OUT_LIMITER, OUT_VOLUME};
use guitar_bass_amp::tuner::tunings::{midi_to_freq, nearest_note, nearest_string, note_name, note_parts, TUNINGS};

use super::{bigtext, App, Focus, Prompt, Row, View};

const ACCENT: Color = Color::Rgb(255, 170, 40);
const ON: Color = Color::Rgb(90, 220, 120);
const DIM: Color = Color::DarkGray;
const WARN: Color = Color::Rgb(255, 200, 60);
const BAD: Color = Color::Rgb(255, 80, 80);

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let [header, body, meters, footer] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(10), Constraint::Length(4), Constraint::Length(1)]).areas(area);
    draw_header(f, app, header);
    match app.view {
        View::Rig => draw_rig(f, app, body),
        View::Tuner => draw_tuner(f, app, body),
    }
    draw_meters(f, app, meters);
    draw_footer(f, app, footer);
    if app.show_help {
        draw_help(f, area);
    }
    if let Some(p) = &app.prompt {
        draw_prompt(f, p, area);
    }
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let lat = app.latency;
    let mut spans = vec![
        Span::styled(" ♪ GUITAR/BASS AMP ", Style::new().fg(Color::Black).bg(ACCENT).bold()),
        Span::raw("  Preset: "),
        Span::styled(app.preset_name(), Style::new().fg(ACCENT).bold()),
    ];
    if app.modified {
        spans.push(Span::styled(" (edited)", Style::new().fg(DIM)));
    }
    spans.push(Span::raw("   "));
    if app.shared.running.load(Relaxed) {
        let sr = app.shared.sample_rate.load(Relaxed);
        let buf = app.shared.buffer_size.load(Relaxed);
        spans.push(Span::raw(format!("{:.1} kHz · {} frames ({:.1} ms)", sr as f32 / 1000.0, buf, buf as f32 * 1000.0 / sr.max(1) as f32)));
        if lat.round_trip_ms() > 0.0 {
            let rt = lat.round_trip_ms();
            let c = if rt < 10.0 { ON } else if rt < 20.0 { WARN } else { BAD };
            spans.push(Span::raw(" · latency "));
            spans.push(Span::styled(format!("{rt:.1} ms"), Style::new().fg(c).bold()));
        }
        let load = app.dsp_load * 100.0;
        let c = if load < 50.0 { ON } else if load < 80.0 { WARN } else { BAD };
        spans.push(Span::raw(" · DSP "));
        spans.push(Span::styled(format!("{load:.0}%"), Style::new().fg(c)));
        let xr = app.shared.xruns.load(Relaxed);
        spans.push(Span::raw(" · xruns "));
        spans.push(Span::styled(xr.to_string(), Style::new().fg(if xr == 0 { ON } else { WARN })));
    } else {
        spans.push(Span::styled("NO AUDIO", Style::new().fg(BAD).bold()));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn panel(title: &str, focused: bool) -> Block<'static> {
    let style = if focused { Style::new().fg(ACCENT) } else { Style::new().fg(DIM) };
    Block::bordered().border_type(BorderType::Rounded).border_style(style).title(Span::styled(format!(" {title} "), Style::new().bold()))
}

fn draw_rig(f: &mut Frame, app: &App, area: Rect) {
    let [chain_area, param_area] = Layout::horizontal([Constraint::Length(34), Constraint::Min(30)]).areas(area);
    draw_chain(f, app, chain_area);
    draw_params(f, app, param_area);
}

fn fx_meter(kind: EffectKind, app: &App) -> Option<Span<'static>> {
    let slot = app.shared.slot(kind);
    if !slot.is_enabled() {
        return None;
    }
    let v = slot.meter.load();
    match kind.spec().meter? {
        MeterKind::GainReduction => Some(Span::styled(format!("{v:>5.1}dB"), Style::new().fg(if v < -0.5 { WARN } else { DIM }))),
        MeterKind::GateOpen => Some(if v > 0.5 { Span::styled(" open", Style::new().fg(ON)) } else { Span::styled(" shut", Style::new().fg(DIM)) }),
    }
}

fn draw_chain(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Chain && app.view == View::Rig;
    let bypass = app.shared.bypass.load(Relaxed);
    let title = if bypass { "Signal chain [BYPASSED]" } else { "Signal chain" };
    let block = panel(title, focused);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let rows = app.rows();
    let mut lines = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let sel = i == app.chain_sel;
        let mut spans = match row {
            Row::Input => vec![
                Span::styled(" IN  ", Style::new().fg(ACCENT)),
                Span::raw(format!("{:<16}", "Input")),
                Span::styled(format!("{:+.1} dB", app.shared.input.get(IN_GAIN)), Style::new().fg(DIM)),
            ],
            Row::Output => vec![
                Span::styled(" OUT ", Style::new().fg(ACCENT)),
                Span::raw(format!("{:<16}", "Output")),
                Span::styled(format!("{:+.1} dB", app.shared.output.get(OUT_VOLUME)), Style::new().fg(DIM)),
            ],
            Row::Fx(k) => {
                let on = app.shared.slot(*k).is_enabled();
                let mut v = vec![
                    Span::styled(if on { " ● " } else { " ○ " }, Style::new().fg(if on { ON } else { DIM })),
                    Span::styled(format!("{:>2} ", i), Style::new().fg(DIM)),
                    Span::styled(format!("{:<16}", k.spec().name), if on { Style::new() } else { Style::new().fg(DIM) }),
                ];
                if let Some(m) = fx_meter(*k, app) {
                    v.push(m);
                }
                v
            }
        };
        if sel {
            let style = if focused { Style::new().bg(Color::Rgb(70, 55, 20)).add_modifier(Modifier::BOLD) } else { Style::new().add_modifier(Modifier::BOLD) };
            spans.insert(0, Span::styled("▶", Style::new().fg(ACCENT)));
            lines.push(Line::from(spans).style(style));
        } else {
            spans.insert(0, Span::raw(" "));
            lines.push(Line::from(spans));
        }
    }
    // Keep the selection visible on short terminals.
    let h = inner.height as usize;
    let scroll = app.chain_sel.saturating_sub(h.saturating_sub(1)) as u16;
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
}

fn bar(frac: f32, width: usize) -> (String, String) {
    let w = width.max(1);
    let filled = frac.clamp(0.0, 1.0) * w as f32;
    let full = filled.floor() as usize;
    let parts = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let rem = ((filled - full as f32) * 8.0).floor() as usize;
    let mut s = "█".repeat(full);
    if full < w {
        s.push_str(parts[rem.min(7)]);
    }
    let used = full + usize::from(full < w && rem > 0);
    (s, " ".repeat(w.saturating_sub(used)))
}

fn draw_params(f: &mut Frame, app: &App, area: Rect) {
    let row = app.selected_row();
    let (slot, params, name, desc) = app.row_info(row);
    let focused = app.focus == Focus::Params;
    let mut title = name.to_string();
    if let Row::Fx(k) = row {
        title = format!("{} [{}]", k.spec().name, if slot.is_enabled() { "ON" } else { "off" });
    }
    let block = panel(&title, focused);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines = vec![Line::styled(desc, Style::new().fg(DIM).italic()), Line::raw("")];
    let name_w = params.iter().map(|p| p.name.chars().count()).max().unwrap_or(8) + 2;
    let val_w = 12;
    let bar_w = (inner.width as usize).saturating_sub(name_w + val_w + 4).clamp(6, 40);
    for (i, p) in params.iter().enumerate() {
        let v = slot.get(i);
        let sel = i == app.param_sel;
        let marker = if sel { Span::styled("▶ ", Style::new().fg(ACCENT)) } else { Span::raw("  ") };
        let name_style = if sel && focused { Style::new().fg(ACCENT).bold() } else if sel { Style::new().bold() } else { Style::new() };
        let mut spans = vec![marker, Span::styled(format!("{:<name_w$}", p.name), name_style)];
        match p.kind {
            Kind::Choice(opts) => {
                let cur = v.round() as usize;
                for (j, o) in opts.iter().enumerate() {
                    if j == cur {
                        spans.push(Span::styled(format!("[{o}]"), Style::new().fg(Color::Black).bg(if sel && focused { ACCENT } else { ON })));
                    } else {
                        spans.push(Span::styled(format!(" {o} "), Style::new().fg(DIM)));
                    }
                }
            }
            Kind::Toggle => {
                let on = v > 0.5;
                spans.push(Span::styled(if on { "[ On ]" } else { "[ Off ]" }, Style::new().fg(if on { ON } else { DIM }).bold()));
            }
            _ => {
                let (fill, empty) = bar(p.normalized(v), bar_w);
                let c = if sel && focused { ACCENT } else { Color::Rgb(120, 160, 220) };
                spans.push(Span::styled(fill, Style::new().fg(c)));
                spans.push(Span::styled(empty, Style::new().bg(Color::Rgb(40, 40, 40))));
                spans.push(Span::raw(format!(" {:>val_w$}", p.format(v))));
            }
        }
        lines.push(Line::from(spans));
    }
    if let Row::Fx(k) = row {
        lines.push(Line::raw(""));
        let hint = if k == EffectKind::Delay { "  space: on/off · r/R: reset · T: tap tempo" } else { "  space: on/off · r: reset param · R: reset effect" };
        lines.push(Line::styled(hint, Style::new().fg(DIM)));
    }
    if matches!(row, Row::Output) && app.shared.output.get(OUT_LIMITER) < 0.5 {
        lines.push(Line::raw(""));
        lines.push(Line::styled("  ⚠ Limiter off: loud peaks will hard-clip.", Style::new().fg(WARN)));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn level_bar(label: &str, db: f32, hold: f32, width: usize) -> Vec<Span<'static>> {
    // -60..0 dBFS
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let w = width.max(4);
    let n = (frac * w as f32).round() as usize;
    let hold_pos = (((hold + 60.0) / 60.0).clamp(0.0, 1.0) * w as f32) as usize;
    let mut spans = vec![Span::styled(format!("{label:<4}"), Style::new().bold())];
    for i in 0..w {
        let seg_db = -60.0 + 60.0 * (i as f32 + 0.5) / w as f32;
        let c = if seg_db > -3.0 { BAD } else if seg_db > -12.0 { WARN } else { ON };
        if i < n {
            spans.push(Span::styled("■", Style::new().fg(c)));
        } else if i == hold_pos.min(w - 1) && hold > -60.0 {
            spans.push(Span::styled("|", Style::new().fg(c)));
        } else {
            spans.push(Span::styled("·", Style::new().fg(Color::Rgb(60, 60, 60))));
        }
    }
    let txt = if db <= -89.0 { "  -inf".to_string() } else { format!("{db:>6.1}") };
    spans.push(Span::raw(format!(" {txt} dB")));
    spans
}

fn tuner_summary(app: &App) -> Line<'static> {
    let r = app.tuner.reading();
    let a4 = app.tuner.a4.load();
    let mut spans = vec![Span::styled("Tuner ", Style::new().bold())];
    if r.freq <= 0.0 || r.age > 1.0 {
        spans.push(Span::styled("—  play a note", Style::new().fg(DIM)));
        return Line::from(spans);
    }
    let (midi, cents) = nearest_note(r.freq, a4);
    let c = cents_color(cents);
    spans.push(Span::styled(format!("{:<4}", note_name(midi)), Style::new().fg(c).bold()));
    spans.push(Span::styled(format!("{cents:+5.1}¢ "), Style::new().fg(c)));
    let w = 21;
    let pos = (((cents + 50.0) / 100.0) * (w - 1) as f32).round().clamp(0.0, (w - 1) as f32) as usize;
    let s: String = (0..w).map(|i| if i == pos { '●' } else if i == w / 2 { '┼' } else { '─' }).collect();
    spans.push(Span::styled(s, Style::new().fg(c)));
    spans.push(Span::raw(format!(" {:.2} Hz", r.freq)));
    Line::from(spans)
}

fn cents_color(c: f32) -> Color {
    let a = c.abs();
    if a < 2.0 {
        ON
    } else if a < 10.0 {
        WARN
    } else {
        BAD
    }
}

fn draw_meters(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(DIM));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let half = (inner.width as usize / 2).saturating_sub(18).max(8);
    let mut l1 = level_bar("IN", app.meter_in.db, app.meter_in.hold_db, half);
    if app.clip_until.is_some_and(|t| t > std::time::Instant::now()) {
        l1.push(Span::styled(" CLIP ", Style::new().fg(Color::White).bg(BAD).bold()));
    } else {
        l1.push(Span::raw("      "));
    }
    l1.push(Span::raw("  "));
    l1.extend(level_bar("OUT", app.meter_out.db, app.meter_out.hold_db, half));
    let lim = app.shared.out_limiting.load();
    if lim < -0.5 {
        l1.push(Span::styled(format!(" LIM {lim:.0}"), Style::new().fg(WARN)));
    }
    let mut l2 = tuner_summary(app).spans;
    if app.muted_source.is_some() {
        l2.push(Span::raw("   "));
        l2.push(Span::styled(" INPUT MUTED IN SYSTEM MIXER: press U ", Style::new().fg(Color::White).bg(BAD).bold()));
    }
    if app.shared.mute.load(Relaxed) {
        l2.push(Span::raw("   "));
        l2.push(Span::styled(" MUTED ", Style::new().fg(Color::White).bg(BAD).bold()));
    }
    if app.shared.bypass.load(Relaxed) {
        l2.push(Span::raw("   "));
        l2.push(Span::styled(" BYPASS ", Style::new().fg(Color::Black).bg(WARN).bold()));
    }
    f.render_widget(Paragraph::new(vec![Line::from(l1), Line::from(l2)]), inner);
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let line = if let Some((msg, _)) = &app.status {
        Line::from(Span::styled(format!(" {msg}"), Style::new().fg(ACCENT).bold()))
    } else {
        let k = |s: &'static str| Span::styled(s, Style::new().fg(ACCENT).bold());
        let d = |s: &'static str| Span::styled(s, Style::new().fg(DIM));
        let mut v = match app.view {
            View::Rig => vec![k(" ↑↓"), d(" select "), k("Tab"), d(" pane "), k("←→"), d(" adjust "), k("space"), d(" on/off "), k("J/K"), d(" move ")],
            View::Tuner => vec![k(" ←→"), d(" tuning "), k("↑↓"), d(" A4 ref ")],
        };
        v.extend([k("[ ]"), d(" preset "), k("s"), d(" save "), k("t"), d(" tuner "), k("m"), d(" mute "), k("+/-"), d(" vol "), k("?"), d(" help "), k("q"), d(" quit")]);
        Line::from(v)
    };
    f.render_widget(Paragraph::new(line), area);
}

fn draw_tuner(f: &mut Frame, app: &App, area: Rect) {
    let tuning = &TUNINGS[app.tuning];
    let a4 = app.tuner.a4.load();
    let block = panel(&format!("Tuner · {} · A4 = {a4:.0} Hz", tuning.name), true);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let r = app.tuner.reading();
    let active = r.freq > 0.0 && r.age < 1.0;
    let stale = r.freq > 0.0 && r.age < 4.0;
    let mut lines: Vec<Line> = vec![Line::raw("")];

    // Target: the nearest string (if a tuning is selected) or nearest note.
    let target = if !stale {
        None
    } else if tuning.notes.is_empty() {
        let (m, c) = nearest_note(r.freq, a4);
        Some((m, c, None))
    } else {
        nearest_string(tuning, r.freq, a4).map(|(s, c)| (tuning.notes[s], c, Some(s)))
    };

    let color = match target {
        Some((_, c, _)) if active => cents_color(c),
        _ => DIM,
    };
    let (label, cents) = match target {
        Some((m, c, _)) => {
            let (n, o) = note_parts(m);
            (format!("{n}{o}"), c)
        }
        None => ("--".to_string(), 0.0),
    };
    for row in bigtext::render(&label) {
        lines.push(Line::styled(row, Style::new().fg(color).bold()).centered());
    }
    lines.push(Line::raw(""));

    // Needle scale -50..+50 cents.
    let w = (inner.width as usize).saturating_sub(10).clamp(21, 81) | 1;
    let mut scale = String::new();
    let mut ticks = String::new();
    for i in 0..w {
        let c = -50.0 + 100.0 * i as f32 / (w - 1) as f32;
        let major = (c.round() as i32) % 25 == 0 && ((c - c.round()).abs() < 50.0 / (w - 1) as f32);
        scale.push(if i == w / 2 { '┼' } else if major { '┼' } else { '─' });
        ticks.push(' ');
    }
    // Labels under the major ticks.
    let mut label_line: Vec<char> = ticks.chars().collect();
    for (val, txt) in [(-50.0, "-50"), (-25.0, "-25"), (0.0, "0"), (25.0, "+25"), (50.0, "+50")] {
        let pos = (((val + 50.0) / 100.0) * (w - 1) as f32).round() as usize;
        let start = pos.saturating_sub(txt.len() / 2).min(w - txt.len());
        for (j, ch) in txt.chars().enumerate() {
            label_line[start + j] = ch;
        }
    }
    let needle_pos = (((cents.clamp(-50.0, 50.0) + 50.0) / 100.0) * (w - 1) as f32).round() as usize;
    let needle: String = (0..w).map(|i| if i == needle_pos && stale { '▼' } else { ' ' }).collect();
    let in_zone: String = (0..w)
        .map(|i| {
            let c = -50.0 + 100.0 * i as f32 / (w - 1) as f32;
            if c.abs() <= 2.0 { '▔' } else { ' ' }
        })
        .collect();
    lines.push(Line::styled(needle, Style::new().fg(color).bold()).centered());
    lines.push(Line::styled(scale, Style::new().fg(Color::Gray)).centered());
    lines.push(Line::styled(in_zone, Style::new().fg(ON)).centered());
    lines.push(Line::styled(label_line.into_iter().collect::<String>(), Style::new().fg(DIM)).centered());
    lines.push(Line::raw(""));

    // Readout + instruction.
    if let Some((m, c, _)) = target {
        let target_hz = midi_to_freq(m as f32, a4);
        let advice = if c.abs() < 2.0 {
            Span::styled("✔ IN TUNE", Style::new().fg(ON).bold())
        } else if c < 0.0 {
            Span::styled("▲ flat: tune UP (tighten)", Style::new().fg(color).bold())
        } else {
            Span::styled("▼ sharp: tune DOWN (loosen)", Style::new().fg(color).bold())
        };
        lines.push(
            Line::from(vec![
                Span::styled(format!("{c:+.1} cents   "), Style::new().fg(color).bold()),
                Span::raw(format!("{:.2} Hz → target {target_hz:.2} Hz   ", r.freq)),
                advice,
            ])
            .centered(),
        );
    } else {
        lines.push(Line::styled("Play a single open string and let it ring…", Style::new().fg(DIM)).centered());
    }
    lines.push(Line::raw(""));

    // String row.
    if !tuning.notes.is_empty() {
        let mut spans = vec![Span::styled("Strings: ", Style::new().fg(DIM))];
        let current = target.and_then(|t| t.2);
        for (i, &n) in tuning.notes.iter().enumerate() {
            let name = note_name(n);
            let style = if Some(i) == current && active {
                Style::new().fg(Color::Black).bg(color).bold()
            } else {
                Style::new().fg(Color::Gray)
            };
            spans.push(Span::styled(format!(" {name} "), style));
            spans.push(Span::raw(" "));
        }
        lines.push(Line::from(spans).centered());
    }
    lines.push(Line::raw(""));
    let lvl = if r.level_db > -90.0 { format!("signal {:.0} dBFS · clarity {:.2}", r.level_db, r.clarity) } else { "no signal".into() };
    lines.push(Line::styled(lvl, Style::new().fg(DIM)).centered());
    lines.push(Line::styled("←/→ change tuning · ↑/↓ A4 reference · m mute while tuning · t back to rig", Style::new().fg(DIM)).centered());
    f.render_widget(Paragraph::new(lines), inner);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

const HELP: &[(&str, &str)] = &[
    ("Rig view", ""),
    ("↑/↓  j/k", "select effect / parameter"),
    ("Tab, Enter, Esc", "switch between chain and parameters"),
    ("←/→  h/l", "adjust (Shift or H/L: fine · Ctrl or PgUp/PgDn: coarse)"),
    ("space", "turn the selected effect on/off"),
    ("J/K  Shift+↑/↓", "move the selected effect later/earlier in the chain"),
    ("r / R", "reset parameter / whole effect to defaults"),
    ("T", "tap tempo for the delay (tap 2+ times)"),
    ("Global", ""),
    ("[ / ]", "previous / next preset"),
    ("s", "save current sound as a user preset"),
    ("D", "delete the current user preset"),
    ("+ / -", "master volume up / down 1 dB"),
    ("m", "mute output        b  bypass all effects"),
    ("U", "unmute the input in the system mixer (if it is muted)"),
    ("t", "tuner view (←/→ tuning, ↑/↓ A4 reference)"),
    ("q / Ctrl-C", "quit (your settings are saved)"),
];

fn draw_help(f: &mut Frame, area: Rect) {
    let r = centered(area, 78, HELP.len() as u16 + 4);
    f.render_widget(Clear, r);
    let mut lines = vec![];
    for (k, d) in HELP {
        if d.is_empty() {
            lines.push(Line::styled(*k, Style::new().fg(ACCENT).bold().underlined()));
        } else {
            lines.push(Line::from(vec![Span::styled(format!("  {k:<18}"), Style::new().bold()), Span::raw(*d)]));
        }
    }
    lines.push(Line::styled("press any key to close", Style::new().fg(DIM)).centered());
    f.render_widget(Paragraph::new(lines).block(panel("Keys", true)), r);
}

fn draw_prompt(f: &mut Frame, p: &Prompt, area: Rect) {
    let r = centered(area, 56, 5);
    f.render_widget(Clear, r);
    let (title, lines) = match p {
        Prompt::SavePreset(name) => (
            "Save preset",
            vec![
                Line::from(vec![Span::raw("Name: "), Span::styled(format!("{name}▏"), Style::new().fg(ACCENT).bold())]),
                Line::styled("Enter to save · Esc to cancel", Style::new().fg(DIM)),
            ],
        ),
        Prompt::ConfirmDelete(_) => (
            "Delete preset",
            vec![Line::raw("Delete this user preset?"), Line::styled("y to delete · any other key to cancel", Style::new().fg(DIM))],
        ),
    };
    f.render_widget(Paragraph::new(lines).block(panel(title, true)), r);
}
