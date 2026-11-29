//! Low-level, allocation-free DSP building blocks used by the effects.
//!
//! Everything here is zero-latency (IIR based) except the explicit delay
//! lines, so the processing chain adds no algorithmic delay beyond a few
//! samples of filter group delay.

pub mod biquad;
pub mod delay;
pub mod oversample;

pub use biquad::{Biquad, BiquadCoefs};
pub use delay::DelayLine;
pub use oversample::Oversampler;

use std::f32::consts::PI;

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db * 0.05)
}

#[inline]
pub fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-12).log10()
}

/// Rational tanh approximation, exact at the clamp points with zero slope
/// there, so it is a smooth saturator that is much cheaper than `tanh`.
#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

/// Asymmetric "tube-ish" saturation. `bias` shifts the operating point to
/// produce even harmonics; the DC offset is removed so silence stays silent.
#[inline]
pub fn asym_sat(x: f32, bias: f32) -> f32 {
    fast_tanh(x + bias) - fast_tanh(bias)
}

/// Coefficient for a one-pole smoother reaching ~63% in `time_ms`.
#[inline]
pub fn time_coef(time_ms: f32, sr: f32) -> f32 {
    if time_ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (time_ms * 0.001 * sr)).exp()
    }
}

/// Per-sample exponential parameter smoother (avoids zipper noise).
#[derive(Clone, Copy, Debug)]
pub struct Smoother {
    pub cur: f32,
    pub target: f32,
    coef: f32,
}

impl Smoother {
    pub fn new(value: f32, time_ms: f32, sr: f32) -> Self {
        Self { cur: value, target: value, coef: time_coef(time_ms, sr) }
    }
    #[inline]
    pub fn set(&mut self, target: f32) {
        self.target = target;
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        self.cur = self.target + (self.cur - self.target) * self.coef;
        self.cur
    }
    pub fn snap(&mut self) {
        self.cur = self.target;
    }
}

/// One-pole low-pass filter.
#[derive(Clone, Copy, Debug, Default)]
pub struct OnePole {
    a: f32,
    z: f32,
}

impl OnePole {
    pub fn new(freq: f32, sr: f32) -> Self {
        let mut s = Self::default();
        s.set_freq(freq, sr);
        s
    }
    pub fn set_freq(&mut self, freq: f32, sr: f32) {
        let f = freq.clamp(1.0, sr * 0.49);
        self.a = 1.0 - (-2.0 * PI * f / sr).exp();
    }
    #[inline]
    pub fn lp(&mut self, x: f32) -> f32 {
        self.z += self.a * (x - self.z);
        self.z
    }
    #[inline]
    pub fn hp(&mut self, x: f32) -> f32 {
        x - self.lp(x)
    }
    pub fn reset(&mut self) {
        self.z = 0.0;
    }
}

/// DC blocking filter (first-order high-pass with a very low corner).
#[derive(Clone, Copy, Debug)]
pub struct DcBlocker {
    r: f64,
    x1: f64,
    y1: f64,
}

impl DcBlocker {
    pub fn new(freq: f32, sr: f32) -> Self {
        Self { r: 1.0 - (2.0 * std::f64::consts::PI * freq as f64 / sr as f64), x1: 0.0, y1: 0.0 }
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let y = x - self.x1 + self.r * self.y1;
        self.x1 = x;
        self.y1 = y;
        y as f32
    }
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }
}

/// Envelope follower with separate attack and release times.
#[derive(Clone, Copy, Debug)]
pub struct Envelope {
    att: f32,
    rel: f32,
    pub value: f32,
}

impl Envelope {
    pub fn new(attack_ms: f32, release_ms: f32, sr: f32) -> Self {
        Self { att: time_coef(attack_ms, sr), rel: time_coef(release_ms, sr), value: 0.0 }
    }
    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32, sr: f32) {
        self.att = time_coef(attack_ms, sr);
        self.rel = time_coef(release_ms, sr);
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x.abs();
        let c = if x > self.value { self.att } else { self.rel };
        self.value = x + (self.value - x) * c;
        self.value
    }
}

/// Phase-accumulator LFO producing values in [-1, 1].
#[derive(Clone, Copy, Debug, Default)]
pub struct Lfo {
    pub phase: f32,
    inc: f32,
}

impl Lfo {
    pub fn set_rate(&mut self, hz: f32, sr: f32) {
        self.inc = hz / sr;
    }
    #[inline]
    pub fn advance(&mut self) {
        self.phase += self.inc;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
    }
    #[inline]
    pub fn sine_at(&self, offset: f32) -> f32 {
        (2.0 * PI * (self.phase + offset)).sin()
    }
    #[inline]
    pub fn tri_at(&self, offset: f32) -> f32 {
        let p = (self.phase + offset).fract();
        4.0 * (p - 0.5).abs() - 1.0
    }
}

/// Fast xorshift noise source (used for tests and tape "wow" jitter).
#[derive(Clone, Copy, Debug)]
pub struct Noise(u32);

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Map a 0..10 knob to a +-`range_db` gain around its centre.
#[inline]
pub fn knob_db(knob: f32, range_db: f32) -> f32 {
    (knob - 5.0) / 5.0 * range_db
}

/// Map a 0..10 knob exponentially between `lo` and `hi`.
#[inline]
pub fn knob_exp(knob: f32, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf((knob / 10.0).clamp(0.0, 1.0))
}

/// Peak absolute value of a buffer.
#[inline]
pub fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |m, &x| m.max(x.abs()))
}
