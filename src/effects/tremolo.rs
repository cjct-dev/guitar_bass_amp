use super::{Effect, EffectSpec};
use crate::dsp::{fast_tanh, Lfo, Smoother};
use crate::params::{log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    log("rate", "Rate", 0.5, 16.0, 5.0, Unit::Hz),
    pct("depth", "Depth", 60.0),
    pct("shape", "Shape (sine->square)", 20.0),
    pct("stereo", "Stereo / Pan", 0.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "tremolo",
    name: "Tremolo",
    description: "Volume modulation; turn up Stereo for an auto-panner.",
    params: PARAMS,
    meter: None,
};

pub struct Tremolo {
    sr: f32,
    lfo: Lfo,
    depth: Smoother,
    shape: Smoother,
    stereo: Smoother,
}

impl Tremolo {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            lfo: Lfo::default(),
            depth: Smoother::new(0.0, 20.0, sr),
            shape: Smoother::new(0.0, 20.0, sr),
            stereo: Smoother::new(0.0, 20.0, sr),
        }
    }

    #[inline]
    fn wave(&self, offset: f32, shape: f32) -> f32 {
        let s = self.lfo.sine_at(offset);
        // Blend toward a soft square as shape increases.
        let k = 1.0 + shape * 8.0;
        let sq = fast_tanh(s * k) / fast_tanh(k);
        s + (sq - s) * shape
    }
}

impl Effect for Tremolo {
    fn set_params(&mut self, p: &[f32]) {
        self.lfo.set_rate(p[0], self.sr);
        self.depth.set(p[1] / 100.0);
        self.shape.set(p[2] / 100.0);
        self.stereo.set(p[3] / 100.0);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        if !stereo {
            r.copy_from_slice(l);
        }
        for i in 0..l.len() {
            self.lfo.advance();
            let depth = self.depth.next();
            let shape = self.shape.next();
            let st = self.stereo.next();
            let wl = self.wave(0.0, shape);
            // Stereo amount rotates the right channel up to 180 degrees.
            let wr = self.wave(0.5 * st, shape);
            l[i] *= 1.0 - depth * (0.5 + 0.5 * wl);
            r[i] *= 1.0 - depth * (0.5 + 0.5 * wr);
        }
        true
    }

    fn reset(&mut self) {
        self.depth.snap();
        self.shape.snap();
        self.stereo.snap();
    }
}
