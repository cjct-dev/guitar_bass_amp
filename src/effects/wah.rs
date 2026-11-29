use std::f32::consts::PI;

use super::{Effect, EffectSpec};
use crate::dsp::{time_coef, Envelope, Lfo};
use crate::params::{choice, lin, log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    choice("mode", "Mode", &["Envelope", "LFO"], 0),
    choice("filter", "Filter", &["Bandpass", "Lowpass"], 0),
    pct("sens", "Sensitivity", 60.0),
    log("freq", "Base Freq", 150.0, 2000.0, 350.0, Unit::Hz),
    lin("range", "Range", 0.0, 4.0, 2.5, Unit::Octaves),
    log("q", "Resonance", 0.5, 12.0, 4.0, Unit::None),
    log("rate", "LFO Rate", 0.1, 10.0, 1.5, Unit::Hz),
    pct("mix", "Mix", 100.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "wah",
    name: "Auto-Wah",
    description: "Envelope- or LFO-swept resonant filter (funk 'quack' to slow sweeps).",
    params: PARAMS,
    meter: None,
};

/// Zavalishin topology-preserving-transform state variable filter.
#[derive(Clone, Copy, Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    /// Returns (lowpass, bandpass).
    #[inline]
    fn tick(&mut self, x: f32, g: f32, k: f32) -> (f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1)
    }
}

pub struct Wah {
    sr: f32,
    env: Envelope,
    lfo: Lfo,
    ctrl: f32,
    ctrl_coef: f32,
    svf: [Svf; 2],
    p: [f32; 8],
}

impl Wah {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            env: Envelope::new(2.0, 90.0, sr),
            lfo: Lfo::default(),
            ctrl: 0.0,
            ctrl_coef: time_coef(4.0, sr),
            svf: [Svf::default(); 2],
            p: [0.0; 8],
        }
    }
}

impl Effect for Wah {
    fn set_params(&mut self, p: &[f32]) {
        self.p.copy_from_slice(&p[..8]);
        self.lfo.set_rate(p[6], self.sr);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        let lfo_mode = self.p[0] > 0.5;
        let lowpass = self.p[1] > 0.5;
        // Sensitivity: 0..100% maps to an envelope gain of 1x..300x.
        let sens = 300f32.powf(self.p[2] / 100.0);
        let base = self.p[3];
        let range = self.p[4];
        let q = self.p[5];
        let k = 1.0 / q;
        let mix = self.p[7] / 100.0;
        let fmax = self.sr * 0.45;
        for i in 0..l.len() {
            let det = if stereo { 0.5 * (l[i] + r[i]) } else { l[i] };
            let target = if lfo_mode {
                self.lfo.advance();
                0.5 + 0.5 * self.lfo.sine_at(0.0)
            } else {
                (self.env.process(det) * sens).min(1.0)
            };
            self.ctrl = target + (self.ctrl - target) * self.ctrl_coef;
            let fc = (base * (range * self.ctrl).exp2()).min(fmax);
            let g = (PI * fc / self.sr).tan();
            // Band-pass is normalised to unity peak (k * bp); low-pass keeps
            // its resonant peak, so it is attenuated slightly with high Q.
            let lp_gain = 1.0 / (1.0 + 0.15 * q);
            let tick = |svf: &mut Svf, x: f32| {
                let (lp, bp) = svf.tick(x, g, k);
                let wet = if lowpass { lp * lp_gain } else { bp * k * 1.6 };
                x + (wet - x) * mix
            };
            l[i] = tick(&mut self.svf[0], l[i]);
            if stereo {
                r[i] = tick(&mut self.svf[1], r[i]);
            }
        }
        stereo
    }

    fn reset(&mut self) {
        self.svf = [Svf::default(); 2];
        self.ctrl = 0.0;
        self.env.value = 0.0;
    }
}
