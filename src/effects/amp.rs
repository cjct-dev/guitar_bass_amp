use super::{Effect, EffectSpec, ParamCache};
use crate::dsp::{asym_sat, db_to_lin, fast_tanh, knob_db, Biquad, BiquadCoefs, DcBlocker, OnePole, Oversampler, Smoother};
use crate::params::{choice, knob, lin, ParamSpec, Unit};

pub const MODELS: &[&str] = &["Clean", "Crunch", "Lead", "Metal", "Bass"];

pub const PARAMS: &[ParamSpec] = &[
    choice("model", "Model", MODELS, 1),
    knob("gain", "Gain", 5.0),
    knob("bass", "Bass", 5.0),
    knob("mid", "Mid", 5.0),
    knob("treble", "Treble", 5.0),
    knob("presence", "Presence", 5.0),
    knob("power", "Power Amp", 4.0),
    lin("level", "Level", -30.0, 12.0, 0.0, Unit::Db),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "amp",
    name: "Amp",
    description: "Tube-style preamp, tone stack and power amp. Models: Clean, Crunch, Lead, Metal, Bass.",
    params: PARAMS,
    meter: None,
};

struct Voicing {
    in_hp: f32,
    bright_db: f32,
    pre_mid_f: f32,
    pre_mid_db: f32,
    gain_lo_db: f32,
    gain_hi_db: f32,
    two_stage: bool,
    stage2_db: f32,
    bias1: f32,
    bias2: f32,
    inter_lp: f32,
    inter_hp: f32,
    bass_f: f32,
    mid_f: f32,
    mid_q: f32,
    treble_f: f32,
    power_db: f32,
    trim_db: f32,
}

const VOICINGS: [Voicing; 5] = [
    // Clean: American-style, lots of headroom, scooped mids.
    Voicing {
        in_hp: 40.0, bright_db: 3.0, pre_mid_f: 700.0, pre_mid_db: 0.0,
        gain_lo_db: -6.0, gain_hi_db: 20.0, two_stage: false, stage2_db: 0.0,
        bias1: 0.12, bias2: 0.0, inter_lp: 10_000.0, inter_hp: 25.0,
        bass_f: 120.0, mid_f: 500.0, mid_q: 0.6, treble_f: 2800.0,
        power_db: 12.0, trim_db: 0.0,
    },
    // Crunch: British, mid-forward, two gain stages.
    Voicing {
        in_hp: 70.0, bright_db: 2.0, pre_mid_f: 800.0, pre_mid_db: 4.0,
        gain_lo_db: 2.0, gain_hi_db: 30.0, two_stage: true, stage2_db: 10.0,
        bias1: 0.2, bias2: -0.15, inter_lp: 7_500.0, inter_hp: 60.0,
        bass_f: 100.0, mid_f: 700.0, mid_q: 0.7, treble_f: 2500.0,
        power_db: 18.0, trim_db: -2.0,
    },
    // Lead: high gain with a tight low end.
    Voicing {
        in_hp: 110.0, bright_db: 1.0, pre_mid_f: 900.0, pre_mid_db: 6.0,
        gain_lo_db: 12.0, gain_hi_db: 42.0, two_stage: true, stage2_db: 16.0,
        bias1: 0.25, bias2: -0.2, inter_lp: 6_500.0, inter_hp: 90.0,
        bass_f: 90.0, mid_f: 650.0, mid_q: 0.7, treble_f: 2500.0,
        power_db: 18.0, trim_db: -4.0,
    },
    // Metal: very high gain, extra tight, upper-mid focus.
    Voicing {
        in_hp: 140.0, bright_db: 0.0, pre_mid_f: 1200.0, pre_mid_db: 7.0,
        gain_lo_db: 18.0, gain_hi_db: 50.0, two_stage: true, stage2_db: 20.0,
        bias1: 0.3, bias2: -0.25, inter_lp: 5_500.0, inter_hp: 120.0,
        bass_f: 85.0, mid_f: 600.0, mid_q: 0.8, treble_f: 2700.0,
        power_db: 18.0, trim_db: -5.0,
    },
    // Bass: full low end, high headroom, gentle grind when pushed.
    Voicing {
        in_hp: 22.0, bright_db: 0.0, pre_mid_f: 500.0, pre_mid_db: 0.0,
        gain_lo_db: -6.0, gain_hi_db: 26.0, two_stage: false, stage2_db: 0.0,
        bias1: 0.1, bias2: 0.0, inter_lp: 10_000.0, inter_hp: 15.0,
        bass_f: 70.0, mid_f: 500.0, mid_q: 0.7, treble_f: 3000.0,
        power_db: 12.0, trim_db: 1.0,
    },
];

#[derive(Clone)]
struct Channel {
    in_hp: Biquad,
    bright: Biquad,
    pre_mid: Biquad,
    os: Oversampler,
    // Everything below runs at the oversampled rate.
    inter_lp1: OnePole,
    inter_hp1: DcBlocker,
    inter_lp2: OnePole,
    inter_hp2: DcBlocker,
    bass: Biquad,
    mid: Biquad,
    treble: Biquad,
    // Base rate again.
    presence: Biquad,
    out_dc: DcBlocker,
}

pub struct Amp {
    sr: f32,
    os_sr: f32,
    ch: [Channel; 2],
    model: usize,
    gain1: Smoother,
    power: Smoother,
    level: Smoother,
    cache: ParamCache<8>,
}

impl Amp {
    pub fn new(sr: f32) -> Self {
        let os = Oversampler::new(4, sr);
        let os_sr = sr * os.factor() as f32;
        let ch = Channel {
            in_hp: Biquad::default(),
            bright: Biquad::default(),
            pre_mid: Biquad::default(),
            os,
            inter_lp1: OnePole::default(),
            inter_hp1: DcBlocker::new(25.0, os_sr),
            inter_lp2: OnePole::default(),
            inter_hp2: DcBlocker::new(25.0, os_sr),
            bass: Biquad::default(),
            mid: Biquad::default(),
            treble: Biquad::default(),
            presence: Biquad::default(),
            out_dc: DcBlocker::new(10.0, sr),
        };
        Self {
            sr,
            os_sr,
            ch: [ch.clone(), ch],
            model: usize::MAX,
            gain1: Smoother::new(1.0, 30.0, sr),
            power: Smoother::new(1.0, 30.0, sr),
            level: Smoother::new(1.0, 30.0, sr),
            cache: Default::default(),
        }
    }

    fn run(ch: &mut Channel, v: &Voicing, buf: &mut [f32], gain1: &mut Smoother, power: &mut Smoother, level: &mut Smoother) {
        let g2 = db_to_lin(v.stage2_db);
        let (b1, b2) = (v.bias1, v.bias2);
        let two = v.two_stage;
        for x in buf.iter_mut() {
            let g1 = gain1.next();
            let pd = power.next();
            let lv = level.next();
            let pre = ch.pre_mid.process(ch.bright.process(ch.in_hp.process(*x)));
            let Channel { os, inter_lp1, inter_hp1, inter_lp2, inter_hp2, bass, mid, treble, .. } = ch;
            let pnorm = 1.0 / fast_tanh(pd).max(0.05);
            let y = os.process(pre, |s| {
                let mut s = asym_sat(s * g1, b1);
                s = inter_hp1.process(inter_lp1.lp(s));
                if two {
                    s = asym_sat(s * g2, b2);
                    s = inter_hp2.process(inter_lp2.lp(s));
                }
                s = treble.process(mid.process(bass.process(s)));
                fast_tanh(s * pd) * pnorm
            });
            *x = ch.out_dc.process(ch.presence.process(y)) * lv;
        }
    }
}

impl Effect for Amp {
    fn set_params(&mut self, p: &[f32]) {
        if !self.cache.changed(p) {
            return;
        }
        let model = (p[0] as usize).min(VOICINGS.len() - 1);
        let v = &VOICINGS[model];
        let (sr, os_sr) = (self.sr, self.os_sr);
        let model_changed = model != self.model;
        self.model = model;
        self.gain1.set(db_to_lin(v.gain_lo_db + (v.gain_hi_db - v.gain_lo_db) * p[1] / 10.0));
        self.power.set(db_to_lin(-8.0 + v.power_db * p[6] / 10.0));
        self.level.set(db_to_lin(p[7] + v.trim_db));
        for ch in &mut self.ch {
            if model_changed {
                ch.in_hp.set(BiquadCoefs::highpass(sr, v.in_hp, 0.707));
                ch.bright.set(BiquadCoefs::high_shelf(sr, 3000.0, 0.707, v.bright_db));
                ch.pre_mid.set(BiquadCoefs::peaking(sr, v.pre_mid_f, 0.7, v.pre_mid_db));
                ch.inter_lp1.set_freq(v.inter_lp, os_sr);
                ch.inter_lp2.set_freq(v.inter_lp * 0.8, os_sr);
                ch.inter_hp1 = DcBlocker::new(v.inter_hp, os_sr);
                ch.inter_hp2 = DcBlocker::new(v.inter_hp, os_sr);
            }
            ch.bass.set(BiquadCoefs::low_shelf(os_sr, v.bass_f, 0.6, knob_db(p[2], 12.0)));
            ch.mid.set(BiquadCoefs::peaking(os_sr, v.mid_f, v.mid_q, knob_db(p[3], 10.0)));
            ch.treble.set(BiquadCoefs::high_shelf(os_sr, v.treble_f, 0.6, knob_db(p[4], 12.0)));
            ch.presence.set(BiquadCoefs::high_shelf(sr, 4000.0, 0.7, knob_db(p[5], 6.0)));
        }
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        let v = &VOICINGS[self.model.min(VOICINGS.len() - 1)];
        let (mut g, mut pw, mut lv) = (self.gain1, self.power, self.level);
        Self::run(&mut self.ch[0], v, l, &mut g, &mut pw, &mut lv);
        if stereo {
            let (mut g2, mut pw2, mut lv2) = (self.gain1, self.power, self.level);
            Self::run(&mut self.ch[1], v, r, &mut g2, &mut pw2, &mut lv2);
        }
        self.gain1 = g;
        self.power = pw;
        self.level = lv;
        stereo
    }

    fn reset(&mut self) {
        for ch in &mut self.ch {
            for b in [&mut ch.in_hp, &mut ch.bright, &mut ch.pre_mid, &mut ch.bass, &mut ch.mid, &mut ch.treble, &mut ch.presence] {
                b.reset();
            }
            ch.os.reset();
            ch.inter_lp1.reset();
            ch.inter_lp2.reset();
            ch.inter_hp1.reset();
            ch.inter_hp2.reset();
            ch.out_dc.reset();
        }
        self.gain1.snap();
        self.power.snap();
        self.level.snap();
    }
}
