//! JACK client (served by PipeWire's JACK implementation on modern Linux).
//!
//! JACK gives a real-time thread with a small fixed buffer, and PipeWire
//! handles clock drift between the USB adapter and the laptop's headphone
//! output, which is exactly what a low-latency amp needs.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use jack::{AudioIn, AudioOut, Client, ClientOptions, Control, Frames, LatencyType, Port, PortFlags, ProcessScope, Unowned};

use crate::engine::Engine;
use crate::params::Shared;

pub const CLIENT_NAME: &str = "guitar-amp";
const AUDIO_TYPE: &str = "32 bit float mono audio";

#[derive(Clone, Debug, Default)]
pub struct AudioOptions {
    pub buffer: u32,
    pub input: Option<String>,
    pub output: Option<String>,
    pub connect: bool,
    /// Cabinet impulse response WAV to load at the host sample rate.
    pub ir: Option<std::path::PathBuf>,
}

struct Processor {
    inp: Port<AudioIn>,
    out_l: Port<AudioOut>,
    out_r: Port<AudioOut>,
    engine: Engine,
    shared: Arc<Shared>,
    sr: f32,
}

/// Flush denormals to zero: decaying reverb/filter tails otherwise produce
/// subnormal floats that are 100x slower to process and cause dropouts.
#[inline]
fn enable_ftz() {
    #[cfg(target_arch = "x86_64")]
    #[allow(deprecated)]
    unsafe {
        use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
        _mm_setcsr(_mm_getcsr() | 0x8040);
    }
}

impl jack::ProcessHandler for Processor {
    fn process(&mut self, _: &Client, ps: &ProcessScope) -> Control {
        enable_ftz();
        let t0 = Instant::now();
        let input = self.inp.as_slice(ps);
        let l = self.out_l.as_mut_slice(ps);
        let r = self.out_r.as_mut_slice(ps);
        self.engine.process(input, l, r);
        let period = ps.n_frames() as f32 / self.sr;
        self.shared.dsp_load.update(t0.elapsed().as_secs_f32() / period);
        Control::Continue
    }

    fn buffer_size(&mut self, _: &Client, size: Frames) -> Control {
        self.shared.buffer_size.store(size, Relaxed);
        Control::Continue
    }
}

struct Notifier {
    shared: Arc<Shared>,
}

impl jack::NotificationHandler for Notifier {
    unsafe fn shutdown(&mut self, _status: jack::ClientStatus, _reason: &str) {
        self.shared.shutdown.store(true, Relaxed);
        self.shared.running.store(false, Relaxed);
    }

    fn xrun(&mut self, _: &Client) -> Control {
        self.shared.xruns.fetch_add(1, Relaxed);
        Control::Continue
    }
}

pub struct Audio {
    client: Option<jack::AsyncClient<Notifier, Processor>>,
    in_port: Port<Unowned>,
    out_port: Port<Unowned>,
    pub sample_rate: u32,
    pub input_source: Option<String>,
    pub outputs: Vec<String>,
    /// Result of loading the impulse response, if one was requested.
    pub ir_status: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LatencyInfo {
    pub capture_ms: f32,
    pub playback_ms: f32,
    pub buffer_frames: u32,
    pub sample_rate: u32,
}

impl LatencyInfo {
    pub fn round_trip_ms(&self) -> f32 {
        self.capture_ms + self.playback_ms
    }
    pub fn buffer_ms(&self) -> f32 {
        self.buffer_frames as f32 * 1000.0 / self.sample_rate.max(1) as f32
    }
}

/// Opens a JACK client without starting a server.
pub fn open_client(name: &str) -> Result<Client> {
    jack::set_logger(jack::LoggerType::None);
    let (client, _status) = Client::new(name, ClientOptions::NO_START_SERVER).map_err(|e| {
        anyhow!(
            "could not connect to JACK ({e:?}).\n\
             On PipeWire systems install `pipewire-jack` (Arch: `sudo pacman -S pipewire-jack`) \
             or run with `pw-jack {}`.",
            std::env::args().next().unwrap_or_default()
        )
    })?;
    Ok(client)
}

pub fn list_ports() -> Result<()> {
    let client = open_client("guitar-amp-list")?;
    println!("Capture sources (use with --input <substring>):");
    for p in client.ports(None, Some(AUDIO_TYPE), PortFlags::IS_OUTPUT) {
        println!("  {p}");
    }
    println!("\nPlayback destinations (use with --output <substring>):");
    for p in client.ports(None, Some(AUDIO_TYPE), PortFlags::IS_INPUT) {
        println!("  {p}");
    }
    Ok(())
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

fn find_input(client: &Client, pattern: Option<&str>) -> Option<String> {
    let own = format!("{}:", client.name());
    let all: Vec<String> = client
        .ports(None, Some(AUDIO_TYPE), PortFlags::IS_OUTPUT)
        .into_iter()
        .filter(|p| !p.starts_with(&own))
        .collect();
    if let Some(pat) = pattern {
        return all.into_iter().find(|p| contains_ci(p, pat));
    }
    if let Some(p) = all.iter().find(|p| contains_ci(p, "rocksmith")) {
        return Some(p.clone());
    }
    // Fall back to the first physical capture port that is not a monitor.
    client
        .ports(None, Some(AUDIO_TYPE), PortFlags::IS_OUTPUT | PortFlags::IS_PHYSICAL)
        .into_iter()
        .find(|p| !contains_ci(p, "monitor"))
}

fn find_outputs(client: &Client, pattern: Option<&str>) -> Vec<String> {
    let own = format!("{}:", client.name());
    let flags = if pattern.is_some() { PortFlags::IS_INPUT } else { PortFlags::IS_INPUT | PortFlags::IS_PHYSICAL };
    let mut all: Vec<String> = client
        .ports(None, Some(AUDIO_TYPE), flags)
        .into_iter()
        .filter(|p| !p.starts_with(&own))
        .filter(|p| pattern.is_none_or(|pat| contains_ci(p, pat)))
        .collect();
    if pattern.is_none() {
        // Prefer the system default sink when we can find out which one it is.
        if let Some(default) = default_sink_hint() {
            let matching: Vec<String> = all.iter().filter(|p| contains_ci(p, &default)).cloned().collect();
            if !matching.is_empty() {
                all = matching;
            }
        }
    }
    // Keep ports belonging to the first device only.
    let Some(first) = all.first() else { return vec![] };
    let device = first.split(':').next().unwrap_or("").to_string();
    all.into_iter().filter(|p| p.split(':').next() == Some(device.as_str())).take(2).collect()
}

/// Best-effort: ask PipeWire/Pulse for the default sink's description, which
/// PipeWire uses as the JACK client name of the device.
fn default_sink_hint() -> Option<String> {
    let out = std::process::Command::new("pactl").args(["--format=json", "list", "sinks"]).output().ok()?;
    let def = std::process::Command::new("pactl").arg("get-default-sink").output().ok()?;
    let def_name = String::from_utf8_lossy(&def.stdout).trim().to_string();
    let sinks: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let sink = sinks.as_array()?.iter().find(|s| s["name"].as_str() == Some(def_name.as_str()))?;
    sink["description"].as_str().map(str::to_string).or(Some(def_name))
}

/// If the PipeWire/Pulse source behind a JACK capture port is muted in the
/// system mixer, return its source name (JACK then delivers pure silence).
pub fn muted_system_source(jack_port: &str) -> Option<String> {
    let device = jack_port.split(':').next()?;
    let out = std::process::Command::new("pactl").args(["--format=json", "list", "sources"]).output().ok()?;
    let sources: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    sources
        .as_array()?
        .iter()
        .find(|s| s["description"].as_str() == Some(device) && s["mute"].as_bool() == Some(true))
        .and_then(|s| s["name"].as_str().map(str::to_string))
}

/// Unmute a PipeWire/Pulse source in the system mixer.
pub fn unmute_system_source(name: &str) -> Result<()> {
    let st = std::process::Command::new("pactl").args(["set-source-mute", name, "0"]).status()?;
    anyhow::ensure!(st.success(), "pactl failed");
    Ok(())
}

impl Audio {
    pub fn start(shared: Arc<Shared>, tuner_tx: rtrb::Producer<f32>, opts: &AudioOptions) -> Result<Self> {
        let client = open_client(CLIENT_NAME)?;
        let sample_rate = client.sample_rate() as u32;

        let mut engine_ctx = crate::effects::EffectContext::default();
        let mut ir_status = None;
        if let Some(path) = &opts.ir {
            // 2048 taps (~43 ms) keeps zero-latency direct convolution cheap.
            match crate::effects::cab::load_ir(path, sample_rate as f32, 2048) {
                Ok(ir) => {
                    ir_status = Some(format!("Loaded IR {} ({} taps)", path.display(), ir.len()));
                    engine_ctx.ir = Some(Arc::new(ir));
                }
                Err(e) => ir_status = Some(format!("Could not load IR {}: {e}", path.display())),
            }
        }
        shared.sample_rate.store(sample_rate, Relaxed);
        shared.buffer_size.store(client.buffer_size(), Relaxed);

        let inp = client.register_port("in", AudioIn::default()).context("register input port")?;
        let out_l = client.register_port("out_L", AudioOut::default()).context("register output port")?;
        let out_r = client.register_port("out_R", AudioOut::default()).context("register output port")?;
        let in_port = inp.clone_unowned();
        let out_port = out_l.clone_unowned();
        let in_name = inp.name()?;
        let out_names = [out_l.name()?, out_r.name()?];

        let engine = Engine::new(sample_rate as f32, shared.clone(), &engine_ctx, Some(tuner_tx));
        let processor = Processor { inp, out_l, out_r, engine, shared: shared.clone(), sr: sample_rate as f32 };
        let active = client
            .activate_async(Notifier { shared: shared.clone() }, processor)
            .context("activate JACK client")?;
        shared.running.store(true, Relaxed);
        let c = active.as_client();

        // PipeWire sizes the graph to the smallest requested latency; if
        // something else still forces a bigger buffer, ask for ours.
        if opts.buffer > 0 && c.buffer_size() > opts.buffer {
            let _ = c.set_buffer_size(opts.buffer);
        }
        shared.buffer_size.store(c.buffer_size(), Relaxed);

        let mut input_source = None;
        let mut outputs = vec![];
        if opts.connect {
            input_source = find_input(c, opts.input.as_deref());
            if let Some(src) = &input_source {
                c.connect_ports_by_name(src, &in_name).with_context(|| format!("connect {src} -> {in_name}"))?;
            }
            outputs = find_outputs(c, opts.output.as_deref());
            match outputs.as_slice() {
                [mono] => {
                    for o in &out_names {
                        let _ = c.connect_ports_by_name(o, mono);
                    }
                }
                [a, b, ..] => {
                    c.connect_ports_by_name(&out_names[0], a).with_context(|| format!("connect -> {a}"))?;
                    c.connect_ports_by_name(&out_names[1], b).with_context(|| format!("connect -> {b}"))?;
                }
                [] => {}
            }
        }

        Ok(Self { client: Some(active), in_port, out_port, sample_rate, input_source, outputs, ir_status })
    }

    pub fn latency(&self) -> LatencyInfo {
        let c = self.client.as_ref().map(|a| a.as_client());
        let sr = self.sample_rate.max(1) as f32;
        let cap = self.in_port.get_latency_range(LatencyType::Capture).map(|r| r.1).unwrap_or(0);
        let play = self.out_port.get_latency_range(LatencyType::Playback).map(|r| r.1).unwrap_or(0);
        LatencyInfo {
            capture_ms: cap as f32 * 1000.0 / sr,
            playback_ms: play as f32 * 1000.0 / sr,
            buffer_frames: c.map(|c| c.buffer_size()).unwrap_or(0),
            sample_rate: self.sample_rate,
        }
    }

    pub fn stop(&mut self) {
        if let Some(c) = self.client.take() {
            let _ = c.deactivate();
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop();
    }
}
