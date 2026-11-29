use super::{Effect, EffectSpec, ParamCache};
use crate::dsp::{asym_sat, db_to_lin, fast_tanh, knob_exp, Biquad, BiquadCoefs, OnePole, Oversampler, Smoother};
use crate::params::{choice, knob, lin, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    choice("mode", "Mode", &["Overdrive", "Distortion", "Fuzz"], 0),
    knob("drive", "Drive", 5.0),
    knob("tone", "Tone", 5.0),
    lin("level", "Level", -24.0, 12.0, 0.0, Unit::Db),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "drive",
    name: "Drive Pedal",
    description: "Overdrive (mid-hump screamer), Distortion (hard clip) or Fuzz. 4x oversampled.",
    params: PARAMS,
    meter: None,
};

#[derive(Clone)]
struct Channel {
    os: Oversampler,
    pre_hp: OnePole,
    tone_lp: Biquad,
    tone_hp: Biquad,
    post_lp: OnePole,
}

pub struct Drive {
    sr: f32,
    ch: [Channel; 2],
    mode: usize,
    gain: Smoother,
    level: Smoother,
    tone_mix: f32,
    cache: ParamCache<4>,
}

impl Drive {
    pub fn new(sr: f32) -> Self {
        let ch = Channel {
            os: Oversampler::new(4, sr),
            pre_hp: OnePole::new(720.0, sr),
            tone_lp: Biquad::default(),
            tone_hp: Biquad::default(),
            post_lp: OnePole::new(9000.0, sr),
        };
        Self {
            sr,
            ch: [ch.clone(), ch],
            mode: 0,
            gain: Smoother::new(1.0, 20.0, sr),
            level: Smoother::new(1.0, 20.0, sr),
            tone_mix: 0.5,
            cache: Default::default(),
        }
    }

    fn run(&mut self, c: usize, buf: &mut [f32], gain: &mut Smoother, level: &mut Smoother) {
        let mode = self.mode;
        let tone_mix = self.tone_mix;
        let ch = &mut self.ch[c];
        for x in buf.iter_mut() {
            let g = gain.next();
            let lv = level.next();
            let input = *x;
            let y = match mode {
                0 => {
                    // Tube-Screamer style: only content above ~720 Hz gets the
                    // gain and the soft clipping; the clean signal is added
                    // back, which produces the famous mid hump.
                    let hp = ch.pre_hp.hp(input);
                    let clipped = ch.os.process(hp, |s| fast_tanh(s * g));
                    input + clipped * 0.6
                }
                1 => {
                    let hp = ch.pre_hp.hp(input);
                    ch.os.process(hp, |s| {
                        // Hard-ish diode clipper.
                        let v = s * g;
                        let v2 = v * v;
                        v / (1.0 + v2 * v2).sqrt().sqrt()
                    })
                }
                _ => {
                    let hp = ch.pre_hp.hp(input);
                    ch.os.process(hp, |s| {
                        let v = asym_sat(s * g, 0.35);
                        fast_tanh(v * 3.0) * 0.9
                    })
                }
            };
            let toned = if mode == 2 {
                // Big-Muff style tone: blend low-pass and high-pass for a mid scoop.
                let lp = ch.tone_lp.process(y);
                let hp = ch.tone_hp.process(y);
                lp * (1.0 - tone_mix) + hp * tone_mix
            } else {
                ch.tone_lp.process(y)
            };
            *x = ch.post_lp.lp(toned) * lv;
        }
    }
}

impl Effect for Drive {
    fn set_params(&mut self, p: &[f32]) {
        if !self.cache.changed(p) {
            return;
        }
        let new_mode = p[0] as usize;
        if new_mode != self.mode {
            for ch in &mut self.ch {
                ch.os.reset();
            }
        }
        self.mode = new_mode;
        let d = p[1] / 10.0;
        let (gain_db, hp_freq, out_trim) = match self.mode {
            0 => (6.0 + d * 36.0, 720.0, -4.0),
            1 => (10.0 + d * 44.0, 80.0, -8.0),
            _ => (12.0 + d * 40.0, 60.0, -10.0),
        };
        self.gain.set(db_to_lin(gain_db));
        self.level.set(db_to_lin(p[3] + out_trim));
        self.tone_mix = p[2] / 10.0;
        let tone_freq = match self.mode {
            0 => knob_exp(p[2], 700.0, 7000.0),
            1 => knob_exp(p[2], 500.0, 9000.0),
            _ => 900.0,
        };
        for ch in &mut self.ch {
            ch.pre_hp.set_freq(hp_freq, self.sr);
            ch.tone_lp.set(BiquadCoefs::lowpass(self.sr, tone_freq, 0.707));
            ch.tone_hp.set(BiquadCoefs::highpass(self.sr, 1100.0, 0.707));
        }
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        let mut gain = self.gain;
        let mut level = self.level;
        self.run(0, l, &mut gain, &mut level);
        if stereo {
            let mut g2 = self.gain;
            let mut l2 = self.level;
            self.run(1, r, &mut g2, &mut l2);
        }
        self.gain = gain;
        self.level = level;
        stereo
    }

    fn reset(&mut self) {
        for ch in &mut self.ch {
            ch.os.reset();
            ch.pre_hp.reset();
            ch.tone_lp.reset();
            ch.tone_hp.reset();
            ch.post_lp.reset();
        }
        self.gain.snap();
        self.level.snap();
    }
}
