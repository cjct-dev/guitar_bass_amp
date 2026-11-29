//! Note maths and instrument tunings.

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub struct Tuning {
    pub name: &'static str,
    /// MIDI note numbers, lowest string first.
    pub notes: &'static [i32],
}

pub const TUNINGS: &[Tuning] = &[
    Tuning { name: "Chromatic", notes: &[] },
    Tuning { name: "Guitar - Standard (E A D G B E)", notes: &[40, 45, 50, 55, 59, 64] },
    Tuning { name: "Guitar - Drop D", notes: &[38, 45, 50, 55, 59, 64] },
    Tuning { name: "Guitar - Eb Standard (half step down)", notes: &[39, 44, 49, 54, 58, 63] },
    Tuning { name: "Guitar - D Standard (whole step down)", notes: &[38, 43, 48, 53, 57, 62] },
    Tuning { name: "Guitar - Drop C", notes: &[36, 43, 48, 53, 57, 62] },
    Tuning { name: "Guitar - DADGAD", notes: &[38, 45, 50, 55, 57, 62] },
    Tuning { name: "Guitar - Open G", notes: &[38, 43, 50, 55, 59, 62] },
    Tuning { name: "Guitar - Open D", notes: &[38, 45, 50, 54, 57, 62] },
    Tuning { name: "Guitar - Open E", notes: &[40, 47, 52, 56, 59, 64] },
    Tuning { name: "Guitar - 7-string (B E A D G B E)", notes: &[35, 40, 45, 50, 55, 59, 64] },
    Tuning { name: "Bass - 4-string Standard (E A D G)", notes: &[28, 33, 38, 43] },
    Tuning { name: "Bass - 4-string Drop D", notes: &[26, 33, 38, 43] },
    Tuning { name: "Bass - 4-string Eb (half step down)", notes: &[27, 32, 37, 42] },
    Tuning { name: "Bass - 5-string (B E A D G)", notes: &[23, 28, 33, 38, 43] },
    Tuning { name: "Bass - 6-string (B E A D G C)", notes: &[23, 28, 33, 38, 43, 48] },
];

pub fn midi_to_freq(midi: f32, a4: f32) -> f32 {
    a4 * ((midi - 69.0) / 12.0).exp2()
}

pub fn freq_to_midi(freq: f32, a4: f32) -> f32 {
    69.0 + 12.0 * (freq / a4).log2()
}

/// e.g. 40 -> "E2"
pub fn note_name(midi: i32) -> String {
    let (name, octave) = note_parts(midi);
    format!("{name}{octave}")
}

pub fn note_parts(midi: i32) -> (&'static str, i32) {
    (NOTE_NAMES[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
}

/// Nearest chromatic note and the deviation from it in cents.
pub fn nearest_note(freq: f32, a4: f32) -> (i32, f32) {
    let m = freq_to_midi(freq, a4);
    let n = m.round();
    (n as i32, (m - n) * 100.0)
}

/// The string of `tuning` closest to `freq`: (string index, cents off target).
pub fn nearest_string(tuning: &Tuning, freq: f32, a4: f32) -> Option<(usize, f32)> {
    let m = freq_to_midi(freq, a4);
    tuning
        .notes
        .iter()
        .enumerate()
        .map(|(i, &n)| (i, (m - n as f32) * 100.0))
        .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
}
