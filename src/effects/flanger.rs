use super::{Effect, EffectSpec};
use crate::dsp::{fast_tanh, DelayLine, Lfo, Smoother};
use crate::params::{lin, log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    log("rate", "Rate", 0.02, 5.0, 0.25, Unit::Hz),
    pct("depth", "Depth", 70.0),
    log("manual", "Manual", 0.2, 6.0, 1.0, Unit::Ms),
    lin("feedback", "Feedback", -95.0, 95.0, 55.0, Unit::Percent),
    pct("mix", "Mix", 50.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "flanger",
    name: "Flanger",
    description: "Jet-plane swoosh: short swept delay with feedback.",
    params: PARAMS,
    meter: None,
};

const SWEEP_MS: f32 = 4.0;

pub struct Flanger {
    sr: f32,
    lines: [DelayLine; 2],
    fb_state: [f32; 2],
    lfo: Lfo,
    depth: Smoother,
    manual: Smoother,
    fb: Smoother,
    mix: Smoother,
}

impl Flanger {
    pub fn new(sr: f32) -> Self {
        let max = ((6.0 + SWEEP_MS + 2.0) * 0.001 * sr) as usize;
        Self {
            sr,
            lines: [DelayLine::new(max), DelayLine::new(max)],
            fb_state: [0.0; 2],
            lfo: Lfo::default(),
            depth: Smoother::new(0.0, 30.0, sr),
            manual: Smoother::new(1.0, 50.0, sr),
            fb: Smoother::new(0.0, 30.0, sr),
            mix: Smoother::new(0.0, 30.0, sr),
        }
    }
}

impl Effect for Flanger {
    fn set_params(&mut self, p: &[f32]) {
        self.lfo.set_rate(p[0], self.sr);
        self.depth.set(p[1] / 100.0);
        self.manual.set(p[2]);
        self.fb.set(p[3] / 100.0);
        self.mix.set(p[4] / 100.0);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        if !stereo {
            r.copy_from_slice(l);
        }
        let ms = 0.001 * self.sr;
        for i in 0..l.len() {
            self.lfo.advance();
            let depth = self.depth.next();
            let manual = self.manual.next();
            let fb = self.fb.next();
            let mix = self.mix.next();
            for (c, buf) in [&mut *l, &mut *r].into_iter().enumerate() {
                // Triangle sweep, right channel a quarter cycle behind.
                let sweep = 0.5 + 0.5 * self.lfo.tri_at(0.25 * c as f32);
                let d = ((manual + SWEEP_MS * depth * sweep) * ms).max(2.0);
                let x = buf[i];
                self.lines[c].write(fast_tanh(x + fb * self.fb_state[c]));
                let y = self.lines[c].read_cubic(d);
                self.fb_state[c] = y;
                buf[i] = x * (1.0 - 0.5 * mix) + y * 0.5 * mix * 1.4;
            }
        }
        true
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::reset);
        self.fb_state = [0.0; 2];
        self.depth.snap();
        self.manual.snap();
        self.fb.snap();
        self.mix.snap();
    }
}
