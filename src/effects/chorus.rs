use super::{Effect, EffectSpec};
use crate::dsp::{DelayLine, Lfo, Smoother};
use crate::params::{log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    log("rate", "Rate", 0.05, 6.0, 0.8, Unit::Hz),
    pct("depth", "Depth", 45.0),
    pct("mix", "Mix", 50.0),
    pct("width", "Stereo Width", 100.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "chorus",
    name: "Chorus",
    description: "Stereo chorus: shimmering doubled sound.",
    params: PARAMS,
    meter: None,
};

const BASE_MS: f32 = 9.0;
const DEPTH_MS: f32 = 5.0;

pub struct Chorus {
    sr: f32,
    lines: [DelayLine; 2],
    lfo: Lfo,
    depth: Smoother,
    mix: Smoother,
    width: f32,
}

impl Chorus {
    pub fn new(sr: f32) -> Self {
        let max = ((BASE_MS + DEPTH_MS + 2.0) * 0.001 * sr) as usize;
        Self {
            sr,
            lines: [DelayLine::new(max), DelayLine::new(max)],
            lfo: Lfo::default(),
            depth: Smoother::new(0.0, 30.0, sr),
            mix: Smoother::new(0.0, 30.0, sr),
            width: 1.0,
        }
    }
}

impl Effect for Chorus {
    fn set_params(&mut self, p: &[f32]) {
        self.lfo.set_rate(p[0], self.sr);
        self.depth.set(p[1] / 100.0);
        self.mix.set(p[2] / 100.0);
        self.width = p[3] / 100.0;
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        if !stereo {
            r.copy_from_slice(l);
        }
        let ms = 0.001 * self.sr;
        // Right channel LFO is up to 90 degrees out of phase.
        let off = 0.25 * self.width;
        for i in 0..l.len() {
            self.lfo.advance();
            let depth = self.depth.next();
            let mix = self.mix.next();
            let dl = (BASE_MS + DEPTH_MS * depth * self.lfo.sine_at(0.0)) * ms;
            let dr = (BASE_MS + DEPTH_MS * depth * self.lfo.sine_at(off)) * ms;
            self.lines[0].write(l[i]);
            self.lines[1].write(r[i]);
            let wl = self.lines[0].read_cubic(dl);
            let wr = self.lines[1].read_cubic(dr);
            // Equal-ish loudness blend: dry stays strong, wet is added.
            l[i] = l[i] * (1.0 - 0.5 * mix) + wl * mix * 0.7;
            r[i] = r[i] * (1.0 - 0.5 * mix) + wr * mix * 0.7;
        }
        true
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::reset);
        self.depth.snap();
        self.mix.snap();
    }
}
