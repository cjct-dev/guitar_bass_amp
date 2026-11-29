use super::{Effect, EffectSpec, ParamCache};
use crate::dsp::{Biquad, BiquadCoefs, DcBlocker, Envelope, OnePole};
use crate::params::{log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    pct("dry", "Dry", 100.0),
    pct("sub1", "Octave -1", 70.0),
    pct("sub2", "Octave -2", 0.0),
    pct("up", "Octave +1", 0.0),
    log("tone", "Sub Tone", 150.0, 3000.0, 700.0, Unit::Hz),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "octaver",
    name: "Octaver",
    description: "Analog-style sub octaves (-1/-2) and octave-up. Play single notes.",
    params: PARAMS,
    meter: None,
};

/// Classic flip-flop octave divider: the input is low-passed to isolate the
/// fundamental, a Schmitt trigger squares it, and flip-flops divide by 2/4.
/// Multiplying the filtered input by the divided square keeps the note's
/// dynamics and timbre an octave down, with zero latency.
#[derive(Clone)]
struct Channel {
    track: [Biquad; 2],
    env: Envelope,
    high: bool,
    ff1: bool,
    ff2: bool,
    tone1: [OnePole; 2],
    tone2: [OnePole; 2],
    up_dc: DcBlocker,
    up_lp: OnePole,
}

impl Channel {
    fn new(sr: f32) -> Self {
        let lp = BiquadCoefs::lowpass(sr, 700.0, 0.707);
        Self {
            track: [Biquad::new(lp); 2],
            env: Envelope::new(1.0, 60.0, sr),
            high: false,
            ff1: false,
            ff2: false,
            tone1: [OnePole::new(700.0, sr); 2],
            tone2: [OnePole::new(700.0, sr); 2],
            up_dc: DcBlocker::new(40.0, sr),
            up_lp: OnePole::new(4000.0, sr),
        }
    }
}

pub struct Octaver {
    sr: f32,
    ch: [Channel; 2],
    cache: ParamCache<5>,
    dry: f32,
    s1: f32,
    s2: f32,
    up: f32,
}

impl Octaver {
    pub fn new(sr: f32) -> Self {
        Self { sr, ch: [Channel::new(sr), Channel::new(sr)], cache: Default::default(), dry: 1.0, s1: 0.0, s2: 0.0, up: 0.0 }
    }

    fn run(ch: &mut Channel, buf: &mut [f32], dry: f32, s1: f32, s2: f32, up: f32) {
        for x in buf.iter_mut() {
            let input = *x;
            let t = ch.track[0].process(input);
            let f = ch.track[1].process(t);
            let e = ch.env.process(f);
            let hyst = 0.15 * e + 1e-4;
            if !ch.high && f > hyst {
                ch.high = true;
                ch.ff1 = !ch.ff1;
                if ch.ff1 {
                    ch.ff2 = !ch.ff2;
                }
            } else if ch.high && f < -hyst {
                ch.high = false;
            }
            let sq1 = if ch.ff1 { 1.0 } else { -1.0 };
            let sq2 = if ch.ff2 { 1.0 } else { -1.0 };
            let t1 = ch.tone1[0].lp(f * sq1);
            let sub1 = ch.tone1[1].lp(t1);
            let t2 = ch.tone2[0].lp(f * sq2);
            let sub2 = ch.tone2[1].lp(t2);
            let oct_up = ch.up_lp.lp(ch.up_dc.process(input.abs()));
            *x = input * dry + (sub1 * s1 + sub2 * s2) * 1.6 + oct_up * up * 2.0;
        }
    }
}

impl Effect for Octaver {
    fn set_params(&mut self, p: &[f32]) {
        self.dry = p[0] / 100.0;
        self.s1 = p[1] / 100.0;
        self.s2 = p[2] / 100.0;
        self.up = p[3] / 100.0;
        if self.cache.changed(p) {
            for ch in &mut self.ch {
                for f in ch.tone1.iter_mut().chain(ch.tone2.iter_mut()) {
                    f.set_freq(p[4], self.sr);
                }
            }
        }
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        let (dry, s1, s2, up) = (self.dry, self.s1, self.s2, self.up);
        Self::run(&mut self.ch[0], l, dry, s1, s2, up);
        if stereo {
            Self::run(&mut self.ch[1], r, dry, s1, s2, up);
        }
        stereo
    }

    fn reset(&mut self) {
        self.ch = [Channel::new(self.sr), Channel::new(self.sr)];
        self.cache.invalidate();
    }
}
