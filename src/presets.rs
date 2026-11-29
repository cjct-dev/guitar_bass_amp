//! Presets (factory + user) and session persistence.
//!
//! Presets store effect settings and chain order only. Input gain and master
//! volume are global so changing presets never changes your listening level
//! unexpectedly.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::effects::EffectKind::{self, *};
use crate::params::{Shared, INPUT_PARAMS, OUTPUT_PARAMS};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FxState {
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, f32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub effects: BTreeMap<String, FxState>,
}

impl Preset {
    /// Snapshot the current chain.
    pub fn capture(name: &str, category: &str, shared: &Shared) -> Self {
        let order = shared.order().iter().map(|k| k.spec().id.to_string()).collect();
        let effects = EffectKind::ALL
            .iter()
            .map(|&k| {
                let spec = k.spec();
                let slot = shared.slot(k);
                let params = spec.params.iter().enumerate().map(|(i, p)| (p.id.to_string(), slot.get(i))).collect();
                (spec.id.to_string(), FxState { enabled: slot.is_enabled(), params })
            })
            .collect();
        Self { name: name.to_string(), category: category.to_string(), order, effects }
    }

    /// Load into the live chain. Unknown ids are ignored; missing values fall
    /// back to defaults, so old preset files keep working.
    pub fn apply(&self, shared: &Shared) {
        let mut order: Vec<EffectKind> = self.order.iter().filter_map(|id| EffectKind::from_id(id)).collect();
        order.dedup();
        for k in EffectKind::ALL {
            if !order.contains(&k) {
                order.push(k);
            }
        }
        // Guard against duplicate ids in a hand-edited file.
        let mut seen = [false; crate::effects::NUM_FX];
        order.retain(|k| !std::mem::replace(&mut seen[*k as usize], true));
        shared.set_order(&order);

        for k in EffectKind::ALL {
            let spec = k.spec();
            let slot = shared.slot(k);
            let st = self.effects.get(spec.id);
            for (i, p) in spec.params.iter().enumerate() {
                let v = st.and_then(|s| s.params.get(p.id)).copied().unwrap_or(p.default);
                slot.set(i, p.clamp(v));
            }
            slot.set_enabled(st.is_some_and(|s| s.enabled));
        }
    }
}

/// Builder for factory presets: listed effects are enabled with the given
/// overrides; everything else is off at defaults.
fn fp(name: &str, category: &str, fx: &[(EffectKind, &[(&str, f32)])]) -> Preset {
    let order = EffectKind::ALL.iter().map(|k| k.spec().id.to_string()).collect();
    let effects = fx
        .iter()
        .map(|(k, params)| {
            for (id, _) in params.iter() {
                k.param(id); // panics on typos (caught by tests)
            }
            let params = params.iter().map(|(id, v)| (id.to_string(), *v)).collect();
            (k.spec().id.to_string(), FxState { enabled: true, params })
        })
        .collect();
    Preset { name: name.to_string(), category: category.to_string(), order, effects }
}

fn with_order(mut p: Preset, order: &[EffectKind]) -> Preset {
    p.order = order.iter().map(|k| k.spec().id.to_string()).collect();
    p
}

// Amp / cab model indices, for readability.
const CLEAN: f32 = 0.0;
const CRUNCH: f32 = 1.0;
const LEAD: f32 = 2.0;
const METAL: f32 = 3.0;
const BASS: f32 = 4.0;
const CAB_1X12: f32 = 0.0;
const CAB_2X12: f32 = 1.0;
const CAB_4X12: f32 = 2.0;
const CAB_4X10: f32 = 3.0;
const CAB_1X15: f32 = 4.0;
const CAB_8X10: f32 = 5.0;
const OD: f32 = 0.0;
const DIST: f32 = 1.0;
const FUZZ: f32 = 2.0;

pub fn factory_presets() -> Vec<Preset> {
    vec![
        fp("Clean Studio", "Guitar", &[
            (Gate, &[]),
            (Compressor, &[("threshold", -22.0), ("ratio", 3.0), ("makeup", 6.0)]),
            (Amp, &[("model", CLEAN), ("gain", 4.0), ("bass", 5.0), ("mid", 5.0), ("treble", 6.0), ("level", 5.5)]),
            (Cab, &[("model", CAB_2X12)]),
            (Reverb, &[("size", 50.0), ("mix", 20.0)]),
        ]),
        fp("Classic Rock", "Guitar", &[
            (Gate, &[("threshold", -60.0)]),
            (Drive, &[("mode", OD), ("drive", 3.0), ("tone", 6.0), ("level", 4.0)]),
            (Amp, &[("model", CRUNCH), ("gain", 6.5), ("bass", 5.5), ("mid", 6.5), ("treble", 6.0), ("presence", 6.0), ("power", 6.0), ("level", -1.0)]),
            (Cab, &[("model", CAB_4X12)]),
            (Delay, &[("time", 360.0), ("feedback", 20.0), ("mix", 14.0)]),
            (Reverb, &[("size", 45.0), ("mix", 16.0)]),
        ]),
        fp("Punk Rock", "Guitar", &[
            (Gate, &[("threshold", -55.0)]),
            (Drive, &[("mode", DIST), ("drive", 3.5), ("tone", 6.5), ("level", 0.0)]),
            (Amp, &[("model", CRUNCH), ("gain", 7.5), ("bass", 6.5), ("mid", 7.0), ("treble", 6.5), ("presence", 6.5), ("power", 7.0), ("level", -1.5)]),
            (Cab, &[("model", CAB_4X12)]),
            (Reverb, &[("size", 25.0), ("mix", 8.0)]),
        ]),
        fp("Pop Rock", "Guitar", &[
            (Gate, &[]),
            (Compressor, &[("threshold", -20.0), ("ratio", 3.0), ("attack", 12.0), ("makeup", 5.0)]),
            (Amp, &[("model", CRUNCH), ("gain", 4.0), ("bass", 5.0), ("mid", 5.5), ("treble", 6.0), ("presence", 6.0), ("level", -1.0)]),
            (Cab, &[("model", CAB_2X12)]),
            (Chorus, &[("rate", 0.6), ("depth", 30.0), ("mix", 25.0)]),
            (Delay, &[("time", 300.0), ("feedback", 22.0), ("mix", 16.0), ("mode", 1.0)]),
            (Reverb, &[("size", 55.0), ("mix", 22.0)]),
        ]),
        fp("Funk Rhythm", "Guitar", &[
            (Gate, &[]),
            (Compressor, &[("threshold", -30.0), ("ratio", 6.0), ("attack", 3.0), ("release", 120.0), ("makeup", 12.0)]),
            (Wah, &[("mode", 0.0), ("filter", 0.0), ("sens", 65.0), ("freq", 380.0), ("range", 2.6), ("q", 5.0)]),
            (Amp, &[("model", CLEAN), ("gain", 3.5), ("bass", 4.5), ("mid", 4.5), ("treble", 7.0), ("presence", 6.5), ("level", 8.5)]),
            (Cab, &[("model", CAB_1X12)]),
            (Reverb, &[("size", 30.0), ("mix", 10.0)]),
        ]),
        fp("Blues", "Guitar", &[
            (Gate, &[("threshold", -65.0)]),
            (Drive, &[("mode", OD), ("drive", 4.0), ("tone", 5.0), ("level", 2.0)]),
            (Amp, &[("model", CRUNCH), ("gain", 4.0), ("bass", 5.0), ("mid", 6.0), ("treble", 5.0), ("power", 6.0), ("level", -1.5)]),
            (Cab, &[("model", CAB_2X12)]),
            (Reverb, &[("size", 60.0), ("damping", 50.0), ("mix", 24.0)]),
        ]),
        fp("Hard Rock Lead", "Guitar", &[
            (Gate, &[("threshold", -55.0)]),
            (Drive, &[("mode", OD), ("drive", 2.0), ("tone", 6.0), ("level", 4.0)]),
            (Amp, &[("model", LEAD), ("gain", 7.0), ("bass", 5.5), ("mid", 6.0), ("treble", 6.0), ("presence", 6.0)]),
            (Cab, &[("model", CAB_4X12)]),
            (Delay, &[("time", 420.0), ("feedback", 30.0), ("mix", 20.0), ("mode", 1.0)]),
            (Reverb, &[("size", 55.0), ("mix", 18.0)]),
        ]),
        fp("Metal", "Guitar", &[
            (Gate, &[("threshold", -50.0), ("hold", 20.0), ("release", 60.0)]),
            (Drive, &[("mode", OD), ("drive", 0.5), ("tone", 6.0), ("level", 6.0)]),
            (Amp, &[("model", METAL), ("gain", 7.0), ("bass", 6.0), ("mid", 3.5), ("treble", 6.5), ("presence", 6.5), ("power", 5.0)]),
            (Cab, &[("model", CAB_4X12)]),
            (Reverb, &[("size", 30.0), ("mix", 8.0)]),
        ]),
        fp("Grunge", "Guitar", &[
            (Gate, &[("threshold", -55.0)]),
            (Drive, &[("mode", FUZZ), ("drive", 6.0), ("tone", 4.0), ("level", 0.0)]),
            (Amp, &[("model", CRUNCH), ("gain", 5.5), ("bass", 6.5), ("mid", 4.0), ("treble", 5.0)]),
            (Cab, &[("model", CAB_4X12)]),
            (Reverb, &[("size", 40.0), ("mix", 12.0)]),
        ]),
        fp("Surf", "Guitar", &[
            (Amp, &[("model", CLEAN), ("gain", 4.5), ("bass", 4.0), ("mid", 5.0), ("treble", 7.0), ("level", 5.5)]),
            (Cab, &[("model", CAB_2X12)]),
            (Tremolo, &[("rate", 6.0), ("depth", 50.0), ("shape", 10.0)]),
            (Reverb, &[("size", 75.0), ("damping", 20.0), ("predelay", 5.0), ("mix", 40.0)]),
        ]),
        fp("Country Twang", "Guitar", &[
            (Compressor, &[("threshold", -26.0), ("ratio", 5.0), ("attack", 2.0), ("release", 150.0), ("makeup", 9.0)]),
            (Amp, &[("model", CLEAN), ("gain", 4.0), ("bass", 4.5), ("mid", 4.5), ("treble", 7.5), ("presence", 6.0), ("level", 4.5)]),
            (Cab, &[("model", CAB_1X12)]),
            (Delay, &[("time", 110.0), ("feedback", 0.0), ("mix", 30.0)]),
            (Reverb, &[("size", 35.0), ("mix", 12.0)]),
        ]),
        fp("80s Chorus Clean", "Guitar", &[
            (Compressor, &[("threshold", -24.0), ("ratio", 4.0), ("makeup", 7.0)]),
            (Amp, &[("model", CLEAN), ("gain", 3.0), ("treble", 6.5), ("level", 8.5)]),
            (Cab, &[("model", CAB_2X12)]),
            (Chorus, &[("rate", 0.7), ("depth", 55.0), ("mix", 50.0)]),
            (Delay, &[("time", 440.0), ("feedback", 25.0), ("mix", 20.0), ("mode", 1.0)]),
            (Reverb, &[("size", 60.0), ("mix", 25.0)]),
        ]),
        fp("Ambient Swells", "Guitar", &[
            (Compressor, &[("threshold", -26.0), ("ratio", 4.0), ("makeup", 8.0)]),
            (Amp, &[("model", CLEAN), ("gain", 3.5), ("treble", 5.5), ("level", 6.0)]),
            (Cab, &[("model", CAB_2X12)]),
            (Chorus, &[("rate", 0.3), ("depth", 40.0), ("mix", 35.0)]),
            (Delay, &[("time", 620.0), ("feedback", 55.0), ("mix", 40.0), ("tone", 2500.0), ("mode", 1.0), ("mod", 25.0)]),
            (Reverb, &[("size", 92.0), ("damping", 30.0), ("predelay", 40.0), ("mix", 45.0)]),
        ]),
        fp("Jet Flanger", "Guitar", &[
            (Gate, &[("threshold", -58.0)]),
            (Drive, &[("mode", DIST), ("drive", 4.0), ("tone", 6.0)]),
            (Amp, &[("model", CRUNCH), ("gain", 5.5), ("mid", 6.0)]),
            (Cab, &[("model", CAB_4X12)]),
            (Flanger, &[("rate", 0.15), ("depth", 80.0), ("feedback", 70.0), ("mix", 50.0)]),
            (Reverb, &[("size", 40.0), ("mix", 12.0)]),
        ]),
        with_order(
            fp("Brown Phase", "Guitar", &[
                (Gate, &[("threshold", -58.0)]),
                (Phaser, &[("stages", 1.0), ("rate", 0.4), ("depth", 70.0), ("feedback", 20.0), ("mix", 45.0)]),
                (Amp, &[("model", LEAD), ("gain", 5.5), ("mid", 6.5), ("treble", 6.0)]),
                (Cab, &[("model", CAB_4X12)]),
                (Reverb, &[("size", 70.0), ("mix", 22.0)]),
            ]),
            &[Gate, Compressor, Wah, Octaver, Phaser, Drive, Amp, Eq, Cab, Chorus, Flanger, Tremolo, Delay, Reverb],
        ),
        fp("Bass - Clean", "Bass", &[
            (Compressor, &[("threshold", -22.0), ("ratio", 4.0), ("attack", 10.0), ("makeup", 6.0)]),
            (Amp, &[("model", BASS), ("gain", 3.0), ("bass", 5.5), ("mid", 5.0), ("treble", 5.0), ("level", 4.5)]),
            (Cab, &[("model", CAB_4X10)]),
        ]),
        fp("Bass - Rock Grit", "Bass", &[
            (Compressor, &[("threshold", -20.0), ("ratio", 4.0), ("makeup", 5.0)]),
            (Amp, &[("model", BASS), ("gain", 7.0), ("bass", 6.0), ("mid", 6.0), ("treble", 5.5), ("power", 7.0), ("level", -1.5)]),
            (Cab, &[("model", CAB_8X10)]),
        ]),
        fp("Bass - Punk Pick", "Bass", &[
            (Drive, &[("mode", OD), ("drive", 4.0), ("tone", 6.0), ("level", 0.0)]),
            (Amp, &[("model", BASS), ("gain", 6.0), ("bass", 5.5), ("mid", 6.0), ("treble", 6.5), ("power", 6.0), ("level", -3.0)]),
            (Cab, &[("model", CAB_4X10)]),
        ]),
        fp("Bass - Funk Slap", "Bass", &[
            (Compressor, &[("threshold", -28.0), ("ratio", 6.0), ("attack", 2.0), ("release", 120.0), ("makeup", 10.0)]),
            (Amp, &[("model", BASS), ("gain", 3.0), ("bass", 6.5), ("mid", 3.5), ("treble", 7.0), ("level", 5.5)]),
            (Cab, &[("model", CAB_4X10), ("treble", 3.0)]),
        ]),
        fp("Bass - Envelope Funk", "Bass", &[
            (Compressor, &[("threshold", -24.0), ("ratio", 4.0), ("makeup", 6.0)]),
            (Wah, &[("mode", 0.0), ("filter", 1.0), ("sens", 70.0), ("freq", 200.0), ("range", 3.0), ("q", 6.0)]),
            (Amp, &[("model", BASS), ("gain", 3.5), ("level", 4.5)]),
            (Cab, &[("model", CAB_4X10)]),
        ]),
        fp("Bass - Octave Dub", "Bass", &[
            (Octaver, &[("dry", 80.0), ("sub1", 70.0), ("tone", 500.0)]),
            (Compressor, &[("threshold", -24.0), ("ratio", 4.0), ("makeup", 6.0)]),
            (Amp, &[("model", BASS), ("gain", 2.5), ("bass", 6.0), ("treble", 4.0), ("level", 8.0)]),
            (Cab, &[("model", CAB_1X15)]),
        ]),
    ]
}

/// Everything persisted between runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub preset_name: String,
    #[serde(default)]
    pub current: Option<Preset>,
    #[serde(default)]
    pub input: BTreeMap<String, f32>,
    #[serde(default)]
    pub output: BTreeMap<String, f32>,
    #[serde(default)]
    pub tuning: usize,
    #[serde(default)]
    pub a4: Option<f32>,
}

impl Session {
    pub fn capture_globals(&mut self, shared: &Shared) {
        self.input = INPUT_PARAMS.iter().enumerate().map(|(i, p)| (p.id.to_string(), shared.input.get(i))).collect();
        self.output = OUTPUT_PARAMS.iter().enumerate().map(|(i, p)| (p.id.to_string(), shared.output.get(i))).collect();
    }

    pub fn apply_globals(&self, shared: &Shared) {
        for (i, p) in INPUT_PARAMS.iter().enumerate() {
            if let Some(v) = self.input.get(p.id) {
                shared.input.set(i, p.clamp(*v));
            }
        }
        for (i, p) in OUTPUT_PARAMS.iter().enumerate() {
            if let Some(v) = self.output.get(p.id) {
                shared.output.set(i, p.clamp(*v));
            }
        }
    }
}

pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("guitar_bass_amp"))
}

fn read_json<T: for<'de> Deserialize<'de>>(name: &str) -> Option<T> {
    let path = config_dir()?.join(name);
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json<T: Serialize>(name: &str, value: &T) -> anyhow::Result<()> {
    let dir = config_dir().ok_or_else(|| anyhow::anyhow!("no config directory"))?;
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(value)?)?;
    std::fs::rename(tmp, dir.join(name))?;
    Ok(())
}

pub fn load_user_presets() -> Vec<Preset> {
    read_json("presets.json").unwrap_or_default()
}

pub fn save_user_presets(p: &[Preset]) -> anyhow::Result<()> {
    write_json("presets.json", &p)
}

pub fn load_session() -> Option<Session> {
    read_json("session.json")
}

pub fn save_session(s: &Session) -> anyhow::Result<()> {
    write_json("session.json", s)
}

/// Factory presets followed by the user's own.
pub struct PresetBank {
    pub factory: Vec<Preset>,
    pub user: Vec<Preset>,
}

impl PresetBank {
    pub fn load() -> Self {
        Self { factory: factory_presets(), user: load_user_presets() }
    }

    pub fn len(&self) -> usize {
        self.factory.len() + self.user.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> Option<&Preset> {
        if i < self.factory.len() {
            self.factory.get(i)
        } else {
            self.user.get(i - self.factory.len())
        }
    }

    pub fn is_user(&self, i: usize) -> bool {
        i >= self.factory.len() && i < self.len()
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        // Prefer a user preset of the same name.
        self.user
            .iter()
            .position(|p| p.name == name)
            .map(|i| i + self.factory.len())
            .or_else(|| self.factory.iter().position(|p| p.name == name))
    }

    /// Save (or overwrite) a user preset; returns its index.
    pub fn save_user(&mut self, preset: Preset) -> anyhow::Result<usize> {
        let idx = match self.user.iter().position(|p| p.name == preset.name) {
            Some(i) => {
                self.user[i] = preset;
                i
            }
            None => {
                self.user.push(preset);
                self.user.len() - 1
            }
        };
        save_user_presets(&self.user)?;
        Ok(idx + self.factory.len())
    }

    pub fn delete_user(&mut self, i: usize) -> anyhow::Result<()> {
        if self.is_user(i) {
            self.user.remove(i - self.factory.len());
            save_user_presets(&self.user)?;
        }
        Ok(())
    }
}
