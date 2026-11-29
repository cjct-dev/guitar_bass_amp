//! Low-latency IIR oversampler for the nonlinear stages.
//!
//! Linear-phase FIR oversamplers add a few hundred microseconds of latency
//! per stage. An 8th-order Butterworth anti-imaging / anti-aliasing filter
//! running at the oversampled rate has a group delay of only ~0.05 ms in the
//! guitar band, which is why it is used here: latency matters more than
//! perfectly linear phase above 10 kHz (which the cab sim removes anyway).

use super::biquad::{butterworth_qs, Biquad, BiquadCoefs};

pub const MAX_FACTOR: usize = 4;
const SECTIONS: usize = 4; // 8th order

#[derive(Clone, Debug)]
pub struct Oversampler {
    factor: usize,
    up: [Biquad; SECTIONS],
    down: [Biquad; SECTIONS],
}

impl Oversampler {
    /// `factor` is 2 or 4. `base_sr` is the host sample rate.
    pub fn new(factor: usize, base_sr: f32) -> Self {
        assert!(factor == 2 || factor == 4);
        let os_sr = base_sr * factor as f32;
        // Cutoff just below the base Nyquist frequency.
        let cutoff = (base_sr * 0.45).min(20_000.0);
        let qs = butterworth_qs(SECTIONS * 2);
        let mk = |i: usize| Biquad::new(BiquadCoefs::lowpass(os_sr, cutoff, qs[i]));
        Self {
            factor,
            up: std::array::from_fn(mk),
            down: std::array::from_fn(mk),
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Upsample one input sample, run `f` on each oversampled sample, and
    /// return the decimated result.
    #[inline]
    pub fn process(&mut self, x: f32, mut f: impl FnMut(f32) -> f32) -> f32 {
        let mut out = 0.0;
        for k in 0..self.factor {
            // Zero-stuffing, gain compensated.
            let mut s = if k == 0 { x * self.factor as f32 } else { 0.0 };
            for b in &mut self.up {
                s = b.process(s);
            }
            let mut y = f(s);
            for b in &mut self.down {
                y = b.process(y);
            }
            if k == 0 {
                out = y;
            }
        }
        out
    }

    pub fn reset(&mut self) {
        self.up.iter_mut().chain(self.down.iter_mut()).for_each(Biquad::reset);
    }
}
