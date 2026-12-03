//! Item 8 (2026-12 plan): automatic synchronisation against a reference.

use legenda_core::align::{self, Interval, MIN_SCORE};
use legenda_core::Rational;

/// Deterministic pseudo-random numbers (64-bit LCG, Knuth's MMIX constants),
/// so the test does not depend on a random-number crate or a seed file.
struct Lcg(u64);

impl Lcg {
    fn next_in(&mut self, low: i64, high: i64) -> i64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        low + ((self.0 >> 33) % (high - low) as u64) as i64
    }
}

/// 200 cues: gaps of 0.3-3 s, durations of 0.8-4 s, starting at 5 s.
fn random_reference(seed: u64) -> Vec<Interval> {
    let mut random = Lcg(seed);
    let mut cursor = 5_000;
    (0..200)
        .map(|_| {
            cursor += random.next_in(300, 3_000);
            let start = cursor;
            cursor += random.next_in(800, 4_000);
            Interval::new(start, cursor)
        })
        .collect()
}

/// `t * num / den + offset`, rounded to the millisecond like a subtitle file.
fn distort(intervals: &[Interval], num: i64, den: i64, offset_ms: i64) -> Vec<Interval> {
    let map = |ms: i64| (ms * num + den / 2).div_euclid(den) + offset_ms;
    intervals.iter().map(|i| Interval::new(map(i.start_ms), map(i.end_ms))).collect()
}

#[test]
fn sync_reference_recovers_known_offset_and_ratio() {
    let reference = random_reference(42);
    // The target runs at 25/23.976 the speed of the reference and is 2.345 s
    // late: target = reference * 25025/24000 + 2345 ms (23.976 = 24000/1001,
    // so 25/23.976 = 25025/24000).
    let target = distort(&reference, 25_025, 24_000, 2_345);

    let alignment = align::align(&reference, &target).unwrap();
    // The correction inverts that map: ratio 24000/25025, exactly, and
    // offset -2345 * 24000/25025 = -2248.95 ms.
    assert_eq!(alignment.ratio, Rational::new(24_000, 25_025).unwrap());
    assert!((alignment.offset_ms - -2_249).abs() <= 10, "{alignment:?}");
    assert!(alignment.score > 0.95, "{alignment:?}");

    // Applying it puts every cue back within 10 ms of the reference.
    for (original, distorted) in reference.iter().zip(&target) {
        let corrected =
            (distorted.start_ms * 24_000 + 25_025 / 2).div_euclid(25_025) + alignment.offset_ms;
        assert!((corrected - original.start_ms).abs() <= 10, "{original:?} -> {corrected}");
    }
}

#[test]
fn sync_reference_recovers_a_pure_negative_offset_with_ratio_one() {
    let reference = random_reference(7);
    let target = distort(&reference, 1, 1, -11_000);
    let alignment = align::align(&reference, &target).unwrap();
    assert_eq!(alignment.ratio, Rational::from_int(1));
    assert_eq!(alignment.offset_ms, 11_000);
}

#[test]
fn unrelated_subtitles_score_below_the_threshold() {
    // Two independent random timelines: whatever offset is best, the overlap
    // is close to what chance gives, so the alignment must not be trusted.
    let alignment = align::align(&random_reference(1), &random_reference(2)).unwrap();
    assert!(alignment.score < MIN_SCORE, "{alignment:?}");
}
