//! Tuner thread: receives input samples from the audio thread through a
//! lock-free ring buffer, decimates them and runs pitch detection.

pub mod pitch;
pub mod tunings;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::dsp::{lin_to_db, Biquad, BiquadCoefs};
use crate::params::AtomicF32;
use pitch::PitchDetector;

#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    /// Smoothed frequency in Hz; 0 when no pitch is detected.
    pub freq: f32,
    pub clarity: f32,
    pub level_db: f32,
    /// Seconds since a pitch was last detected.
    pub age: f32,
}

pub struct TunerShared {
    pub reading: Mutex<Reading>,
    pub a4: AtomicF32,
    stop: AtomicBool,
}

impl TunerShared {
    pub fn new() -> Self {
        Self { reading: Mutex::new(Reading::default()), a4: AtomicF32::new(440.0), stop: AtomicBool::new(false) }
    }
    pub fn reading(&self) -> Reading {
        *self.reading.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for TunerShared {
    fn default() -> Self {
        Self::new()
    }
}

/// Analysis window at the decimated rate (~85 ms at 24 kHz): long enough for
/// two periods of a low B on a 5-string bass, short enough to feel instant.
const WINDOW: usize = 2048;
const HOP: usize = 512;
const MIN_LEVEL_DB: f32 = -60.0;
const MIN_CLARITY: f32 = 0.8;

/// Turns raw detections into a stable display value.
pub struct Smoother {
    hist: [f32; 3],
    n: usize,
    value: f32,
}

impl Smoother {
    pub fn new() -> Self {
        Self { hist: [0.0; 3], n: 0, value: 0.0 }
    }
    pub fn push(&mut self, f: f32) -> f32 {
        // A jump of more than ~a semitone means a new note: start over.
        if self.value > 0.0 && (1200.0 * (f / self.value).log2()).abs() > 80.0 {
            self.n = 0;
        }
        self.hist.rotate_right(1);
        self.hist[0] = f;
        self.n = (self.n + 1).min(3);
        let med = if self.n < 3 {
            f
        } else {
            let mut h = self.hist;
            h.sort_by(f32::total_cmp);
            h[1]
        };
        self.value = if self.n == 1 { med } else { (self.value.ln() * 0.6 + med.ln() * 0.4).exp() };
        self.value
    }
}

impl Default for Smoother {
    fn default() -> Self {
        Self::new()
    }
}

/// Decimation + windowing + detection + smoothing, independent of threads
/// so it can be unit-tested.
pub struct TunerCore {
    factor: usize,
    aa: [Biquad; 2],
    det: PitchDetector,
    ring: Vec<f32>,
    wpos: usize,
    frame: Vec<f32>,
    phase: usize,
    fresh: usize,
    smooth: Smoother,
    reading: Reading,
    since_hit: f32,
    dsr: f32,
}

impl TunerCore {
    pub fn new(sr: f32) -> Self {
        let factor = ((sr / 20_000.0).floor() as usize).max(1);
        let dsr = sr / factor as f32;
        let cutoff = (0.35 * dsr).min(4000.0);
        Self {
            factor,
            aa: [
                Biquad::new(BiquadCoefs::lowpass(sr, cutoff, 0.541)),
                Biquad::new(BiquadCoefs::lowpass(sr, cutoff, 1.307)),
            ],
            det: PitchDetector::new(dsr, WINDOW),
            ring: vec![0.0; WINDOW],
            wpos: 0,
            frame: vec![0.0; WINDOW],
            phase: 0,
            fresh: 0,
            smooth: Smoother::new(),
            reading: Reading { age: 99.0, ..Default::default() },
            since_hit: 99.0,
            dsr,
        }
    }

    /// Feed input samples; returns a new reading each time an analysis ran.
    pub fn feed(&mut self, samples: &[f32]) -> Option<Reading> {
        let mut out = None;
        for &x in samples {
            let t = self.aa[0].process(x);
            let y = self.aa[1].process(t);
            self.phase += 1;
            if self.phase < self.factor {
                continue;
            }
            self.phase = 0;
            self.ring[self.wpos] = y;
            self.wpos = (self.wpos + 1) % WINDOW;
            self.fresh += 1;
            if self.fresh >= HOP {
                self.fresh = 0;
                out = Some(self.analyse());
            }
        }
        out
    }

    fn analyse(&mut self) -> Reading {
        let w = self.wpos;
        self.frame[..WINDOW - w].copy_from_slice(&self.ring[w..]);
        self.frame[WINDOW - w..].copy_from_slice(&self.ring[..w]);
        let rms = (self.frame.iter().map(|v| v * v).sum::<f32>() / WINDOW as f32).sqrt();
        let level_db = lin_to_db(rms);
        self.reading.level_db = level_db;
        self.since_hit += HOP as f32 / self.dsr;
        let hit = if level_db > MIN_LEVEL_DB { self.det.detect(&self.frame) } else { None };
        if let Some(p) = hit.filter(|p| p.clarity >= MIN_CLARITY) {
            self.reading.freq = self.smooth.push(p.freq);
            self.reading.clarity = p.clarity;
            self.since_hit = 0.0;
        }
        self.reading.age = self.since_hit;
        self.reading
    }
}

pub struct TunerThread {
    shared: Arc<TunerShared>,
    handle: Option<JoinHandle<()>>,
}

impl TunerThread {
    pub fn spawn(sr: f32, mut rx: rtrb::Consumer<f32>, shared: Arc<TunerShared>) -> Self {
        let sh = shared.clone();
        let handle = std::thread::Builder::new()
            .name("tuner".into())
            .spawn(move || {
                let mut core = TunerCore::new(sr);
                let mut tmp = vec![0.0f32; 8192];
                while !sh.stop.load(Relaxed) {
                    let avail = rx.slots().min(tmp.len());
                    if avail == 0 {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    let (got, _) = rx.pop_partial_slice(&mut tmp[..avail]);
                    let n = got.len();
                    if let Some(r) = core.feed(&tmp[..n]) {
                        *sh.reading.lock().unwrap_or_else(|e| e.into_inner()) = r;
                    }
                }
            })
            .expect("spawn tuner thread");
        Self { shared, handle: Some(handle) }
    }
}

impl Drop for TunerThread {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
