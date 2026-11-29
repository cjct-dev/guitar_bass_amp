//! Parameter descriptions and the lock-free state shared between the UI
//! thread and the real-time audio thread.
//!
//! The UI writes parameter values into atomics; the audio thread reads them
//! once per block. No locks or allocations are involved on the audio side.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::effects::{EffectKind, NUM_FX};

/// `f32` stored in an `AtomicU32`.
#[derive(Debug, Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    #[inline]
    pub fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    #[inline]
    pub fn store(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
}

/// Peak meter: non-negative floats order the same as their bit patterns, so
/// `fetch_max` on the bits gives a lock-free running maximum.
#[derive(Debug, Default)]
pub struct PeakMeter(AtomicU32);

impl PeakMeter {
    #[inline]
    pub fn update(&self, v: f32) {
        self.0.fetch_max(v.abs().to_bits(), Relaxed);
    }
    /// Returns the peak since the last call and resets it.
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    None,
    Db,
    Hz,
    Ms,
    Percent,
    Ratio,
    Knob,
    Octaves,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Linear,
    /// Logarithmic taper (frequencies, times). `min` must be > 0.
    Log,
    Choice(&'static [&'static str]),
    Toggle,
}

#[derive(Clone, Copy, Debug)]
pub struct ParamSpec {
    /// Stable identifier used in preset files.
    pub id: &'static str,
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub kind: Kind,
    pub unit: Unit,
}

pub const fn lin(id: &'static str, name: &'static str, min: f32, max: f32, default: f32, unit: Unit) -> ParamSpec {
    ParamSpec { id, name, min, max, default, kind: Kind::Linear, unit }
}

pub const fn log(id: &'static str, name: &'static str, min: f32, max: f32, default: f32, unit: Unit) -> ParamSpec {
    ParamSpec { id, name, min, max, default, kind: Kind::Log, unit }
}

pub const fn knob(id: &'static str, name: &'static str, default: f32) -> ParamSpec {
    lin(id, name, 0.0, 10.0, default, Unit::Knob)
}

pub const fn pct(id: &'static str, name: &'static str, default: f32) -> ParamSpec {
    lin(id, name, 0.0, 100.0, default, Unit::Percent)
}

pub const fn choice(id: &'static str, name: &'static str, options: &'static [&'static str], default: usize) -> ParamSpec {
    ParamSpec {
        id,
        name,
        min: 0.0,
        max: (options.len() - 1) as f32,
        default: default as f32,
        kind: Kind::Choice(options),
        unit: Unit::None,
    }
}

pub const fn toggle(id: &'static str, name: &'static str, default: bool) -> ParamSpec {
    ParamSpec {
        id,
        name,
        min: 0.0,
        max: 1.0,
        default: if default { 1.0 } else { 0.0 },
        kind: Kind::Toggle,
        unit: Unit::None,
    }
}

/// How large an adjustment step should be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Fine,
    Normal,
    Coarse,
}

impl ParamSpec {
    pub fn clamp(&self, v: f32) -> f32 {
        let v = v.clamp(self.min, self.max);
        match self.kind {
            Kind::Choice(_) | Kind::Toggle => v.round(),
            _ => v,
        }
    }

    /// Position in 0..1 for drawing a bar.
    pub fn normalized(&self, v: f32) -> f32 {
        match self.kind {
            Kind::Log => ((v / self.min).ln() / (self.max / self.min).ln()).clamp(0.0, 1.0),
            _ => ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0),
        }
    }

    pub fn from_normalized(&self, n: f32) -> f32 {
        let n = n.clamp(0.0, 1.0);
        let v = match self.kind {
            Kind::Log => self.min * (self.max / self.min).powf(n),
            _ => self.min + n * (self.max - self.min),
        };
        self.clamp(v)
    }

    /// Value after moving `dir` steps (+1 / -1) of the given size.
    pub fn stepped(&self, v: f32, dir: f32, step: Step) -> f32 {
        match self.kind {
            Kind::Choice(_) => self.clamp(v + dir),
            Kind::Toggle => {
                if v > 0.5 {
                    0.0
                } else {
                    1.0
                }
            }
            Kind::Log | Kind::Linear => {
                let frac = match step {
                    Step::Fine => 0.002,
                    Step::Normal => 0.02,
                    Step::Coarse => 0.1,
                };
                let n = self.normalized(v) + dir * frac;
                let mut nv = self.from_normalized(n);
                // Snap to a sensible resolution so values read cleanly.
                let res = self.resolution(step);
                if res > 0.0 {
                    nv = (nv / res).round() * res;
                }
                // Ensure we always move at least one unit.
                if (nv - v).abs() < f32::EPSILON && res > 0.0 {
                    nv = v + dir * res;
                }
                self.clamp(nv)
            }
        }
    }

    fn resolution(&self, step: Step) -> f32 {
        let fine = step == Step::Fine;
        match self.unit {
            Unit::Knob => if fine { 0.01 } else { 0.1 },
            Unit::Db => if fine { 0.1 } else { 0.5 },
            Unit::Percent => if fine { 0.1 } else { 1.0 },
            Unit::Ratio | Unit::Octaves => 0.1,
            Unit::Ms => {
                if fine { 0.1 } else { 1.0 }
            }
            Unit::Hz | Unit::None => 0.0,
        }
    }

    /// Human readable value.
    pub fn format(&self, v: f32) -> String {
        match self.kind {
            Kind::Choice(opts) => return opts.get(v.round() as usize).copied().unwrap_or("?").to_string(),
            Kind::Toggle => return if v > 0.5 { "On".into() } else { "Off".into() },
            _ => {}
        }
        match self.unit {
            Unit::Db => format!("{v:+.1} dB"),
            Unit::Hz => {
                if v >= 1000.0 {
                    format!("{:.2} kHz", v / 1000.0)
                } else if v >= 100.0 {
                    format!("{v:.0} Hz")
                } else {
                    format!("{v:.2} Hz")
                }
            }
            Unit::Ms => {
                if v < 10.0 {
                    format!("{v:.2} ms")
                } else {
                    format!("{v:.0} ms")
                }
            }
            Unit::Percent => format!("{v:.0}%"),
            Unit::Ratio => format!("{v:.1}:1"),
            Unit::Knob => format!("{v:.1}"),
            Unit::Octaves => format!("{v:.1} oct"),
            Unit::None => format!("{v:.2}"),
        }
    }
}

/// Shared state for one effect slot.
#[derive(Debug)]
pub struct SlotShared {
    pub enabled: AtomicBool,
    pub params: Box<[AtomicF32]>,
    /// Optional readout written by the effect (e.g. gain reduction).
    pub meter: AtomicF32,
}

impl SlotShared {
    pub fn new(specs: &[ParamSpec], enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            params: specs.iter().map(|s| AtomicF32::new(s.default)).collect(),
            meter: AtomicF32::new(0.0),
        }
    }
    pub fn get(&self, i: usize) -> f32 {
        self.params[i].load()
    }
    pub fn set(&self, i: usize, v: f32) {
        self.params[i].store(v)
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Relaxed)
    }
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Relaxed)
    }
}

// Global input / output stages.
pub const INPUT_PARAMS: &[ParamSpec] = &[
    lin("gain", "Input Gain", -12.0, 30.0, 6.0, Unit::Db),
];
pub const IN_GAIN: usize = 0;

pub const OUTPUT_PARAMS: &[ParamSpec] = &[
    lin("volume", "Master Volume", -60.0, 6.0, -12.0, Unit::Db),
    toggle("limiter", "Safety Limiter", true),
];
pub const OUT_VOLUME: usize = 0;
pub const OUT_LIMITER: usize = 1;

/// Packs an effect order (a permutation of effect indices) into a u64,
/// 4 bits per slot, so it can be swapped atomically.
pub fn pack_order(order: &[EffectKind]) -> u64 {
    debug_assert_eq!(order.len(), NUM_FX);
    order.iter().enumerate().fold(0u64, |acc, (pos, k)| acc | ((*k as u64) << (pos * 4)))
}

pub fn unpack_order(packed: u64) -> [EffectKind; NUM_FX] {
    std::array::from_fn(|pos| EffectKind::from_index(((packed >> (pos * 4)) & 0xF) as usize))
}

#[derive(Debug)]
pub struct Shared {
    pub fx: Box<[SlotShared]>,
    pub input: SlotShared,
    pub output: SlotShared,
    pub order: AtomicU64,
    pub bypass: AtomicBool,
    pub mute: AtomicBool,
    pub meter_in: PeakMeter,
    pub meter_out: PeakMeter,
    /// Set by the audio thread when the raw adapter input hits full scale.
    pub input_clip: AtomicBool,
    pub out_limiting: AtomicF32,
    pub xruns: AtomicU32,
    pub sample_rate: AtomicU32,
    pub buffer_size: AtomicU32,
    /// Fraction of the block period spent processing (0..1), peak-held.
    pub dsp_load: PeakMeter,
    pub running: AtomicBool,
    pub shutdown: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            fx: EffectKind::ALL.iter().map(|k| SlotShared::new(k.spec().params, false)).collect(),
            input: SlotShared::new(INPUT_PARAMS, true),
            output: SlotShared::new(OUTPUT_PARAMS, true),
            order: AtomicU64::new(pack_order(&EffectKind::ALL)),
            bypass: AtomicBool::new(false),
            mute: AtomicBool::new(false),
            meter_in: PeakMeter::default(),
            meter_out: PeakMeter::default(),
            input_clip: AtomicBool::new(false),
            out_limiting: AtomicF32::new(0.0),
            xruns: AtomicU32::new(0),
            sample_rate: AtomicU32::new(48_000),
            buffer_size: AtomicU32::new(0),
            dsp_load: PeakMeter::default(),
            running: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
        }
    }

    pub fn slot(&self, k: EffectKind) -> &SlotShared {
        &self.fx[k as usize]
    }

    pub fn order(&self) -> [EffectKind; NUM_FX] {
        unpack_order(self.order.load(Relaxed))
    }

    pub fn set_order(&self, order: &[EffectKind]) {
        self.order.store(pack_order(order), Relaxed);
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}
