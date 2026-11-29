//! RBJ "Audio EQ Cookbook" biquads. Coefficients and state are f64 so the
//! filters stay accurate at low frequencies and high (oversampled) rates.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiquadCoefs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for BiquadCoefs {
    fn default() -> Self {
        Self::identity()
    }
}

struct Pre {
    cos: f64,
    alpha: f64,
}

fn pre(sr: f32, freq: f32, q: f32) -> Pre {
    let f = (freq as f64).clamp(1.0, sr as f64 * 0.49);
    let w0 = 2.0 * PI * f / sr as f64;
    let q = (q as f64).max(0.05);
    Pre { cos: w0.cos(), alpha: w0.sin() / (2.0 * q) }
}

impl BiquadCoefs {
    pub const fn identity() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 }
    }

    fn norm(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        let inv = 1.0 / a0;
        Self { b0: b0 * inv, b1: b1 * inv, b2: b2 * inv, a1: a1 * inv, a2: a2 * inv }
    }

    pub fn lowpass(sr: f32, freq: f32, q: f32) -> Self {
        let p = pre(sr, freq, q);
        let b = (1.0 - p.cos) * 0.5;
        Self::norm(b, 1.0 - p.cos, b, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha)
    }

    pub fn highpass(sr: f32, freq: f32, q: f32) -> Self {
        let p = pre(sr, freq, q);
        let b = (1.0 + p.cos) * 0.5;
        Self::norm(b, -(1.0 + p.cos), b, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha)
    }

    /// Band-pass with 0 dB peak gain.
    pub fn bandpass(sr: f32, freq: f32, q: f32) -> Self {
        let p = pre(sr, freq, q);
        Self::norm(p.alpha, 0.0, -p.alpha, 1.0 + p.alpha, -2.0 * p.cos, 1.0 - p.alpha)
    }

    pub fn peaking(sr: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let p = pre(sr, freq, q);
        let a = 10f64.powf(gain_db as f64 / 40.0);
        Self::norm(
            1.0 + p.alpha * a,
            -2.0 * p.cos,
            1.0 - p.alpha * a,
            1.0 + p.alpha / a,
            -2.0 * p.cos,
            1.0 - p.alpha / a,
        )
    }

    pub fn low_shelf(sr: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let p = pre(sr, freq, q);
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let sa = 2.0 * a.sqrt() * p.alpha;
        Self::norm(
            a * ((a + 1.0) - (a - 1.0) * p.cos + sa),
            2.0 * a * ((a - 1.0) - (a + 1.0) * p.cos),
            a * ((a + 1.0) - (a - 1.0) * p.cos - sa),
            (a + 1.0) + (a - 1.0) * p.cos + sa,
            -2.0 * ((a - 1.0) + (a + 1.0) * p.cos),
            (a + 1.0) + (a - 1.0) * p.cos - sa,
        )
    }

    pub fn high_shelf(sr: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let p = pre(sr, freq, q);
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let sa = 2.0 * a.sqrt() * p.alpha;
        Self::norm(
            a * ((a + 1.0) + (a - 1.0) * p.cos + sa),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * p.cos),
            a * ((a + 1.0) + (a - 1.0) * p.cos - sa),
            (a + 1.0) - (a - 1.0) * p.cos + sa,
            2.0 * ((a - 1.0) - (a + 1.0) * p.cos),
            (a + 1.0) - (a - 1.0) * p.cos - sa,
        )
    }

    /// Magnitude response at `freq` (used by tests).
    pub fn magnitude(&self, sr: f32, freq: f32) -> f64 {
        let w = 2.0 * PI * freq as f64 / sr as f64;
        let (c1, s1) = (w.cos(), -w.sin());
        let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = self.b1 * s1 + self.b2 * s2;
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = self.a1 * s1 + self.a2 * s2;
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }
}

/// Transposed direct form II biquad.
#[derive(Clone, Copy, Debug, Default)]
pub struct Biquad {
    pub c: BiquadCoefs,
    z1: f64,
    z2: f64,
}

impl Biquad {
    pub fn new(c: BiquadCoefs) -> Self {
        Self { c, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    pub fn set(&mut self, c: BiquadCoefs) {
        self.c = c;
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let c = &self.c;
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y as f32
    }
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Q values of the second-order sections of an even-order Butterworth filter.
pub fn butterworth_qs(order: usize) -> Vec<f32> {
    (1..=order / 2)
        .map(|k| {
            let theta = (2 * k - 1) as f64 * PI / (2 * order) as f64;
            (1.0 / (2.0 * theta.sin())) as f32
        })
        .collect()
}
