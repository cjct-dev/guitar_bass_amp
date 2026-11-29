use super::{Effect, EffectSpec};
use crate::dsp::{fast_tanh, Lfo, OnePole, Smoother, DelayLine};
use crate::params::{choice, log, pct, ParamSpec, Unit};

pub const MAX_TIME_MS: f32 = 2000.0;

pub const PARAMS: &[ParamSpec] = &[
    log("time", "Time", 20.0, MAX_TIME_MS, 380.0, Unit::Ms),
    pct("feedback", "Feedback", 35.0),
    pct("mix", "Mix", 30.0),
    log("tone", "Tone", 500.0, 12000.0, 4000.0, Unit::Hz),
    choice("mode", "Mode", &["Mono", "Ping-Pong"], 0),
    pct("mod", "Tape Wobble", 10.0),
];
pub const TIME: usize = 0;

pub static SPEC: EffectSpec = EffectSpec {
    id: "delay",
    name: "Delay",
    description: "Echo with tone-darkened repeats, ping-pong and tape wobble. 'T' = tap tempo.",
    params: PARAMS,
    meter: None,
};

pub struct Delay {
    sr: f32,
    lines: [DelayLine; 2],
    tone: [OnePole; 2],
    low_cut: [OnePole; 2],
    time: Smoother,
    fb: Smoother,
    mix: Smoother,
    mod_depth: Smoother,
    ping_pong: bool,
    lfo: Lfo,
}

impl Delay {
    pub fn new(sr: f32) -> Self {
        let max = ((MAX_TIME_MS + 50.0) * 0.001 * sr) as usize;
        let mut lfo = Lfo::default();
        lfo.set_rate(0.6, sr);
        Self {
            sr,
            lines: [DelayLine::new(max), DelayLine::new(max)],
            tone: [OnePole::new(4000.0, sr); 2],
            low_cut: [OnePole::new(80.0, sr); 2],
            // Slow time smoothing gives a tape-like pitch glide on changes.
            time: Smoother::new(380.0 * 0.001 * sr, 120.0, sr),
            fb: Smoother::new(0.0, 30.0, sr),
            mix: Smoother::new(0.0, 30.0, sr),
            mod_depth: Smoother::new(0.0, 30.0, sr),
            ping_pong: false,
            lfo,
        }
    }
}

impl Effect for Delay {
    fn set_params(&mut self, p: &[f32]) {
        self.time.set(p[0] * 0.001 * self.sr);
        self.fb.set(p[1] / 100.0 * 0.98);
        self.mix.set(p[2] / 100.0);
        for t in &mut self.tone {
            t.set_freq(p[3], self.sr);
        }
        self.ping_pong = p[4] > 0.5;
        // Up to +-1.5 ms of slow wow.
        self.mod_depth.set(p[5] / 100.0 * 0.0015 * self.sr);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        if !stereo {
            r.copy_from_slice(l);
        }
        for i in 0..l.len() {
            self.lfo.advance();
            let wob = self.mod_depth.next() * self.lfo.sine_at(0.0);
            let d = self.time.next() + wob;
            let fb = self.fb.next();
            let mix = self.mix.next();
            let yl = self.lines[0].read_linear(d);
            let yr = self.lines[1].read_linear(d + 0.37 * wob);
            // Darken + thin out each repeat, soft-limit the loop.
            let yl = self.tone[0].lp(yl - self.low_cut[0].lp(yl));
            let yr = self.tone[1].lp(yr - self.low_cut[1].lp(yr));
            let (inl, inr) = (l[i], r[i]);
            if self.ping_pong {
                let mono = 0.5 * (inl + inr);
                self.lines[0].write(fast_tanh(mono + fb * yr));
                self.lines[1].write(fast_tanh(fb * yl));
            } else {
                self.lines[0].write(fast_tanh(inl + fb * yl));
                self.lines[1].write(fast_tanh(inr + fb * yr));
            }
            l[i] = inl + yl * mix;
            r[i] = inr + yr * mix;
        }
        true
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::reset);
        self.tone.iter_mut().chain(self.low_cut.iter_mut()).for_each(OnePole::reset);
        self.time.snap();
        self.fb.snap();
        self.mix.snap();
        self.mod_depth.snap();
    }
}
