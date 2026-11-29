mod common;

use common::*;
use guitar_bass_amp::tuner::tunings::{midi_to_freq, nearest_note, nearest_string, note_name, TUNINGS};
use guitar_bass_amp::tuner::TunerCore;

/// Feed a signal and return the last reading.
fn measure(signal: &[f32]) -> f32 {
    let mut core = TunerCore::new(SR);
    let mut last = None;
    for chunk in signal.chunks(64) {
        if let Some(r) = core.feed(chunk) {
            if r.age == 0.0 {
                last = Some(r.freq);
            }
        }
    }
    last.expect("no pitch detected")
}

fn cents(a: f32, b: f32) -> f32 {
    1200.0 * (a / b).log2()
}

#[test]
fn every_open_string_of_every_tuning_is_accurate() {
    let mut worst: f32 = 0.0;
    for t in TUNINGS {
        for (i, &note) in t.notes.iter().enumerate() {
            // Slightly detuned so we test the measurement, not the snapping.
            let f = midi_to_freq(note as f32 + 0.137, 440.0);
            let got = measure(&pluck(f, 0.6, 0.4, 7 + i as u32));
            let err = cents(got, f);
            worst = worst.max(err.abs());
            assert!(err.abs() < 1.5, "{} string {} ({}): {f:.2} Hz measured {got:.2} Hz ({err:+.2} cents)", t.name, i, note_name(note));
        }
    }
    println!("worst pluck error: {worst:.3} cents");
}

#[test]
fn weak_fundamental_low_b_does_not_jump_an_octave() {
    // Low B on a 5-string bass, fundamental at 20% of the 2nd harmonic level.
    for &f in &[30.87f32, 41.2, 55.0] {
        let got = measure(&harmonic(f, 0.8, 0.07, 3));
        assert!(cents(got, f).abs() < 2.0, "{f} Hz measured as {got}");
    }
}

#[test]
fn high_notes_are_detected() {
    for &f in &[329.63f32, 659.25, 987.77, 1318.5] {
        let got = measure(&harmonic(f, 0.5, 1.0, 9));
        assert!(cents(got, f).abs() < 1.5, "{f} Hz measured as {got}");
    }
}

#[test]
fn silence_gives_no_pitch() {
    let mut core = TunerCore::new(SR);
    let r = core.feed(&vec![0.0; 48_000]).unwrap();
    assert!(r.age > 0.5);
}

#[test]
fn note_maths() {
    assert_eq!(note_name(40), "E2");
    assert_eq!(note_name(23), "B0");
    let (n, c) = nearest_note(445.0, 440.0);
    assert_eq!(n, 69);
    assert!((c - 19.56).abs() < 0.1);
    let std = &TUNINGS[1];
    let (s, c) = nearest_string(std, 112.0, 440.0).unwrap();
    assert_eq!(s, 1); // A string
    assert!(c > 0.0);
}
