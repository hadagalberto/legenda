//! Regression tests for the 2026-12-24 audit (`docs/AUDIT-2026-12-24.md`).
//!
//! Every expected value was worked out by hand from the input, a format
//! specification or ffmpeg's behaviour, never copied from the library.

use legenda_core::reflow::{reflow, ReflowOptions};
use legenda_core::{FrameRate, PlainCue, Rational, ReflowPreset, Time};

fn cue(start_ms: i64, end_ms: i64, text: &str) -> PlainCue {
    PlainCue::new(Time::from_millis(start_ms), Time::from_millis(end_ms), text)
}

fn interval(cue: &PlainCue) -> (Time, Time) {
    (cue.start, cue.end)
}

#[test]
fn reflow_never_accumulates_drift_over_simultaneous_cues() {
    // Dialogue and an on-screen sign share the same two seconds, 50 times.
    // Neither can be shortened to make room for the other, so both keep
    // their times and `lint` reports the overlap. Each pair used to push
    // every later cue 85 ms further and cut the dialogue to 1 ms.
    let mut cues: Vec<PlainCue> = (0..50)
        .flat_map(|k| {
            [cue(k * 4_000, k * 4_000 + 2_000, "Fala"), cue(k * 4_000, k * 4_000 + 2_000, "Placa")]
        })
        .collect();
    let original = cues.clone();
    let options = ReflowOptions::new(ReflowPreset::NetflixPtBr, FrameRate::FPS_24).unwrap();
    reflow(&mut cues, &options).unwrap();
    assert_eq!(cues, original);
}

#[test]
fn reflow_handles_overlapping_cues_with_fractional_milliseconds() {
    // Frames 1000-1048 and 1001-1049 at 24000/1001 fps. By hand:
    // 1000 * 1001 / 24000 = 41.70833 s, 1048 -> 43.71033, 1001 -> 41.75004,
    // 1049 -> 43.75204. Rounded up to milliseconds: 41.709-43.711 and
    // 41.751-43.753. The first cue used to end at 125.126 s: the numerator
    // of 125125/3 ms was read as a whole number of milliseconds.
    let frame = |n: i64| Time::from_rational_seconds(Rational::new(n * 1_001, 24_000).unwrap());
    let mut cues = vec![
        PlainCue::new(frame(1_000), frame(1_048), "um"),
        PlainCue::new(frame(1_001), frame(1_049), "dois"),
    ];
    let options = ReflowOptions::new(ReflowPreset::NetflixPtBr, FrameRate::FPS_24).unwrap();
    reflow(&mut cues, &options).unwrap();
    assert_eq!(interval(&cues[0]), (Time::from_millis(41_709), Time::from_millis(43_711)));
    assert_eq!(interval(&cues[1]), (Time::from_millis(41_751), Time::from_millis(43_753)));
}

#[test]
fn reflow_still_trims_an_overlap_that_has_room() {
    // 1.0-3.5 s overlaps 3.0 s; the gap is 84 ms (two frames at 24 fps,
    // rounded up), so the first cue ends at 2.916 s and nothing else moves.
    let mut cues = vec![cue(1_000, 3_500, "um"), cue(3_000, 5_000, "dois")];
    let options = ReflowOptions::new(ReflowPreset::NetflixPtBr, FrameRate::FPS_24).unwrap();
    reflow(&mut cues, &options).unwrap();
    assert_eq!(interval(&cues[0]), (Time::from_millis(1_000), Time::from_millis(2_916)));
    assert_eq!(interval(&cues[1]), (Time::from_millis(3_000), Time::from_millis(5_000)));
}
