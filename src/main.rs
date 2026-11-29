mod ui;

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::Parser;

use guitar_bass_amp::audio::{self, Audio, AudioOptions};
use guitar_bass_amp::dsp::lin_to_db;
use guitar_bass_amp::params::Shared;
use guitar_bass_amp::presets::{self, PresetBank, Session};
use guitar_bass_amp::tuner::tunings::{nearest_note, note_name};
use guitar_bass_amp::tuner::{TunerShared, TunerThread};

/// Low-latency terminal guitar & bass amp with effects and a tuner.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Buffer size in frames requested from PipeWire/JACK. Smaller = lower
    /// latency. 128 (~6.7 ms round trip) is glitch-free with the Rocksmith
    /// adapter; 64 halves the latency but its USB timing causes crackles.
    #[arg(short, long, default_value_t = 128)]
    buffer: u32,

    /// Start with the output muted (press m to unmute).
    #[arg(long)]
    mute: bool,

    /// Capture port to use (case-insensitive substring). Default: the
    /// Rocksmith adapter, else the first physical input.
    #[arg(short, long)]
    input: Option<String>,

    /// Playback port(s) to use (substring). Default: the system default
    /// output device.
    #[arg(short, long)]
    output: Option<String>,

    /// Cabinet impulse response (WAV). Select "User IR" in the Cabinet.
    #[arg(long)]
    ir: Option<PathBuf>,

    /// Start with this preset (name, case-insensitive).
    #[arg(short, long)]
    preset: Option<String>,

    /// Don't connect ports automatically (wire them yourself, e.g. qpwgraph).
    #[arg(long)]
    no_connect: bool,

    /// List audio ports and exit.
    #[arg(long)]
    list_ports: bool,

    /// List factory presets and exit.
    #[arg(long)]
    list_presets: bool,

    /// Run without the TUI for N seconds, printing status (diagnostics).
    /// Output is muted in this mode.
    #[arg(long, value_name = "SECONDS")]
    headless: Option<f32>,
}

fn main() -> Result<()> {
    let args = Args::parse();

    // Ask PipeWire for a small quantum. Must happen before any threads start.
    if std::env::var_os("PIPEWIRE_LATENCY").is_none() {
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("PIPEWIRE_LATENCY", format!("{}/48000", args.buffer)) };
    }

    if args.list_ports {
        return audio::list_ports();
    }
    let bank = PresetBank::load();
    if args.list_presets {
        for i in 0..bank.len() {
            let p = bank.get(i).unwrap();
            println!("{:<8} {}", if bank.is_user(i) { "User" } else { &p.category }, p.name);
        }
        return Ok(());
    }

    let shared = Arc::new(Shared::new());
    let tuner_shared = Arc::new(TunerShared::new());
    let session = presets::load_session().unwrap_or_default();
    session.apply_globals(&shared);
    if let Some(a4) = session.a4 {
        tuner_shared.a4.store(a4.clamp(420.0, 460.0));
    }

    // Restore last session, or start from a preset.
    let (preset_idx, modified) = if let Some(name) = &args.preset {
        let idx = (0..bank.len()).find(|&i| bank.get(i).is_some_and(|p| p.name.eq_ignore_ascii_case(name)));
        let Some(i) = idx else { anyhow::bail!("unknown preset {name:?} (see --list-presets)") };
        bank.get(i).unwrap().apply(&shared);
        (Some(i), false)
    } else if let Some(cur) = &session.current {
        cur.apply(&shared);
        let idx = bank.index_of(&session.preset_name);
        // Compare what was saved against the preset as applied, so edits show.
        let modified = idx.and_then(|i| bank.get(i)).is_none_or(|p| {
            let probe = Shared::new();
            p.apply(&probe);
            let a = presets::Preset::capture("", "", &probe);
            let b = presets::Preset::capture("", "", &shared);
            a != b
        });
        (idx, modified)
    } else {
        let i = bank.index_of("Clean Studio").unwrap_or(0);
        bank.get(i).unwrap().apply(&shared);
        (Some(i), false)
    };

    if args.mute || args.headless.is_some() {
        shared.mute.store(true, Relaxed);
    }

    let (tx, rx) = rtrb::RingBuffer::new(48_000);
    let opts = AudioOptions { buffer: args.buffer, input: args.input.clone(), output: args.output.clone(), connect: !args.no_connect, ir: args.ir.clone() };
    let mut audio = Audio::start(shared.clone(), tx, &opts)?;
    let _tuner = TunerThread::spawn(audio.sample_rate as f32, rx, tuner_shared.clone());

    let mut warnings = vec![];
    if opts.connect && audio.input_source.is_none() {
        warnings.push("No input found: is the Rocksmith adapter plugged in? (see --list-ports)".to_string());
    }
    if opts.connect && audio.outputs.is_empty() {
        warnings.push("No output device found (see --list-ports)".to_string());
    }
    let muted_source = audio.input_source.as_deref().and_then(audio::muted_system_source);
    if muted_source.is_some() {
        warnings.push("Your input is MUTED in the system mixer (you'll hear nothing). Press U to unmute it.".to_string());
    }
    warnings.extend(audio.ir_status.clone());

    let tuning = session.tuning;
    if let Some(secs) = args.headless {
        run_headless(&shared, &tuner_shared, &audio, secs, &warnings);
        audio.stop();
        return Ok(());
    }

    let mut app = ui::App::new(shared.clone(), tuner_shared.clone(), bank, preset_idx, tuning);
    app.modified = modified;
    app.input_name = audio.input_source.clone();
    app.output_names = audio.outputs.clone();
    app.muted_source = muted_source;
    if let Some(w) = warnings.first() {
        app.set_status(w.clone());
    } else if let Some(src) = &audio.input_source {
        app.set_status(format!("Input: {src}  →  {}", audio.outputs.join(", ")));
    }

    let mut terminal = ratatui::init();
    let result = ui::run(&mut terminal, &mut app, Some(&audio));
    ratatui::restore();

    // Fade out before disconnecting to avoid a click.
    shared.mute.store(true, Relaxed);
    std::thread::sleep(Duration::from_millis(80));
    audio.stop();

    let mut s = Session {
        preset_name: app.preset_idx.and_then(|i| app.bank.get(i)).map(|p| p.name.clone()).unwrap_or_default(),
        current: Some(app.current_preset()),
        tuning: app.tuning,
        a4: Some(tuner_shared.a4.load()),
        ..Default::default()
    };
    s.capture_globals(&shared);
    if let Err(e) = presets::save_session(&s) {
        eprintln!("warning: could not save session: {e}");
    }
    result
}

fn run_headless(shared: &Shared, tuner: &TunerShared, audio: &Audio, secs: f32, warnings: &[String]) {
    println!("(headless diagnostics: output muted)");
    println!("input : {}", audio.input_source.as_deref().unwrap_or("(none)"));
    println!("output: {}", if audio.outputs.is_empty() { "(none)".into() } else { audio.outputs.join(", ") });
    for w in warnings {
        println!("warning: {w}");
    }
    let start = Instant::now();
    std::thread::sleep(Duration::from_millis(300));
    while start.elapsed().as_secs_f32() < secs {
        std::thread::sleep(Duration::from_millis(500));
        let lat = audio.latency();
        let r = tuner.reading();
        let note = if r.freq > 0.0 && r.age < 1.0 {
            let (m, c) = nearest_note(r.freq, tuner.a4.load());
            format!("{} {c:+.1}c ({:.2} Hz)", note_name(m), r.freq)
        } else {
            "-".into()
        };
        println!(
            "sr {} buf {:>4} ({:.2} ms) | latency cap {:.2} + play {:.2} = {:.2} ms | in {:>6.1} dB out {:>6.1} dB | dsp {:>4.1}% | xruns {} | tuner {}",
            lat.sample_rate,
            lat.buffer_frames,
            lat.buffer_ms(),
            lat.capture_ms,
            lat.playback_ms,
            lat.round_trip_ms(),
            lin_to_db(shared.meter_in.take()),
            lin_to_db(shared.meter_out.take()),
            shared.dsp_load.take() * 100.0,
            shared.xruns.load(Relaxed),
            note
        );
    }
}
