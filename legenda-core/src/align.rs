//! Automatic synchronisation against a correctly timed reference subtitle or
//! against the speech in a media file.
//!
//! Both inputs are reduced to "speech present" intervals. For every candidate
//! frame-rate ratio the target intervals are scaled, and the offset that
//! maximises the overlap with the reference is found within
//! [`MAX_OFFSET_MS`]: first on a 10 ms grid, then refined to 1 ms. The
//! correction is `corrected = target * ratio + offset`.
//!
//! The overlap of two sets of intervals, as a function of the offset, is a sum
//! of trapezoids (one per pair of intervals). It is computed for every grid
//! offset at once with a second-order difference array, so the search costs
//! `O(pairs + grid)` instead of `O(grid * signal length)`.

use std::path::Path;
use std::process::Command as StdCommand;

use crate::error::{Error, Result};
use crate::model::Subtitle;
use crate::ops;
use crate::time::{Rational, Time};

/// The largest offset searched, in either direction: 60 s.
pub const MAX_OFFSET_MS: i64 = 60_000;

/// Grid of the coarse search, in milliseconds.
const GRID_MS: i64 = 10;

/// Below this [`Alignment::score`] the alignment is not trusted.
pub const MIN_SCORE: f64 = 0.25;

/// A non-ratio-1 candidate must beat ratio 1 by this much to be chosen, so
/// noise never introduces a spurious frame-rate change.
const RATIO_MARGIN: f64 = 0.01;

/// A half-open interval `[start, end)` in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Interval {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl Interval {
    pub fn new(start_ms: i64, end_ms: i64) -> Self {
        Self { start_ms, end_ms }
    }

    fn length(self) -> i64 {
        (self.end_ms - self.start_ms).max(0)
    }
}

/// The frame-rate ratios tried, as exact rationals: 1, 25/23.976,
/// 23.976/25, 25/24 and 24/25 (23.976 is exactly 24000/1001).
pub fn candidate_ratios() -> Vec<Rational> {
    let ratio = |num: i64, den: u64| Rational::new(num, den).expect("non-zero denominator");
    vec![ratio(1, 1), ratio(25_025, 24_000), ratio(24_000, 25_025), ratio(25, 24), ratio(24, 25)]
}

/// The correction that best aligns a target with a reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alignment {
    /// Multiply every target time by this first.
    pub ratio: Rational,
    /// Then add this many milliseconds.
    pub offset_ms: i64,
    /// How much better than chance the overlap is: 1 when the corrected
    /// target covers the reference exactly, about 0 for an unrelated pair.
    /// It is `(overlap - expected) / (max - expected)`, where `expected` is
    /// the overlap two independent signals of the same density would have
    /// and `max` is the shorter total length.
    pub score: f64,
}

/// Speech intervals of a subtitle: one per cue, empty cues ignored, sorted.
pub fn cue_intervals(subtitle: &Subtitle) -> Result<Vec<Interval>> {
    let mut intervals: Vec<Interval> = subtitle
        .plain_cues()?
        .iter()
        .filter(|cue| !cue.text.trim().is_empty())
        .map(|cue| Interval::new(cue.start.as_millis().round(), cue.end.as_millis().round()))
        .filter(|interval| interval.length() > 0)
        .collect();
    intervals.sort();
    Ok(intervals)
}

fn scale_ms(value: i64, ratio: Rational) -> Result<i64> {
    Ok(Rational::from_int(value).checked_mul(ratio)?.round())
}

fn scaled(intervals: &[Interval], ratio: Rational) -> Result<Vec<Interval>> {
    intervals
        .iter()
        .map(|interval| {
            Ok(Interval::new(
                scale_ms(interval.start_ms, ratio)?,
                scale_ms(interval.end_ms, ratio)?,
            ))
        })
        .collect()
}

fn total(intervals: &[Interval]) -> i64 {
    intervals.iter().map(|interval| interval.length()).sum()
}

/// Exact overlap, in milliseconds, of `reference` with `target` shifted by
/// `offset_ms`. Both lists must be sorted and non-overlapping within
/// themselves for the sweep; overlapping cues are merged first by callers.
fn overlap_at(reference: &[Interval], target: &[Interval], offset_ms: i64) -> i64 {
    let (mut i, mut j, mut sum) = (0, 0, 0);
    while i < reference.len() && j < target.len() {
        let a = reference[i];
        let b = Interval::new(target[j].start_ms + offset_ms, target[j].end_ms + offset_ms);
        sum += (a.end_ms.min(b.end_ms) - a.start_ms.max(b.start_ms)).max(0);
        if a.end_ms < b.end_ms {
            i += 1;
        } else {
            j += 1;
        }
    }
    sum
}

/// Merges overlapping or touching intervals so each instant counts once.
fn merged(mut intervals: Vec<Interval>) -> Vec<Interval> {
    intervals.sort();
    let mut result: Vec<Interval> = Vec::with_capacity(intervals.len());
    for interval in intervals.into_iter().filter(|interval| interval.length() > 0) {
        match result.last_mut() {
            Some(last) if interval.start_ms <= last.end_ms => {
                last.end_ms = last.end_ms.max(interval.end_ms);
            }
            _ => result.push(interval),
        }
    }
    result
}

/// Overlap for every offset `k * GRID_MS`, `k` in `-K..=K`, using the
/// trapezoid decomposition on the grid (times rounded to the grid).
// Grid indices are bounded by 2 * MAX_OFFSET_MS / GRID_MS + 3, a small
// constant, and are clamped to >= 0 before every signed-to-unsigned cast.
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn grid_overlaps(reference: &[Interval], target: &[Interval]) -> Vec<i64> {
    let to_grid = |ms: i64| ms.div_euclid(GRID_MS);
    let reach = MAX_OFFSET_MS / GRID_MS;
    let reference: Vec<(i64, i64)> =
        reference.iter().map(|i| (to_grid(i.start_ms), to_grid(i.end_ms))).collect();
    let target: Vec<(i64, i64)> =
        target.iter().map(|i| (to_grid(i.start_ms), to_grid(i.end_ms))).collect();

    // f(o) = |A ∩ (B + o)| rises from 0 at o = a1 - b2 with slope 1 for
    // min(|A|, |B|) steps, stays flat until max(|A|, |B|), then falls back to 0
    // at a2 - b1. Its second difference is +1, -1, -1, +1 at those corners.
    let low = -reach - 1;
    let size = (2 * reach + 3) as usize;
    let mut second = vec![0i64; size + 1];
    let mut add = |position: i64, value: i64| {
        // Corners left of the window still shape the window: fold them onto
        // the first cell, where their slope contribution is felt.
        let index = (position - low).clamp(0, size as i64) as usize;
        second[index] += value;
    };
    let mut before_window_value = 0i64;
    let mut before_window_slope = 0i64;
    for &(a1, a2) in &reference {
        // Only pairs whose trapezoid can reach the window matter.
        for &(b1, b2) in &target {
            let rise = a1 - b2;
            let end = a2 - b1;
            if end < low || rise > low + size as i64 {
                continue;
            }
            let (short, long) = {
                let (x, y) = (a2 - a1, b2 - b1);
                (x.min(y), x.max(y))
            };
            for (corner, value) in
                [(rise, 1), (rise + short, -1), (rise + long, -1), (rise + short + long, 1)]
            {
                if corner < low {
                    // Integrate this corner's effect up to `low` analytically.
                    before_window_slope += value;
                    before_window_value += value * (low - corner);
                } else {
                    add(corner, value);
                }
            }
        }
    }
    let mut values = Vec::with_capacity(size);
    let mut slope = before_window_slope;
    let mut value = before_window_value;
    for cell in second.iter().take(size) {
        // value(o) = sum of slopes at positions < o; slope(o) includes o.
        values.push(value);
        slope += cell;
        value += slope;
    }
    // values[k] is the overlap, in grid cells, at offset (low + k) cells.
    values[1..size - 1].iter().map(|cells| cells * GRID_MS).collect()
}

/// Finds the ratio and offset that best map `target` onto `reference`.
// Grid indices are bounded by 2 * MAX_OFFSET_MS / GRID_MS + 3, a small
// constant, and are clamped to >= 0 before every signed-to-unsigned cast.
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn align(reference: &[Interval], target: &[Interval]) -> Result<Alignment> {
    let reference = merged(reference.to_vec());
    if reference.is_empty() || target.is_empty() {
        return Err(Error::AlignmentFailed("both inputs need at least one timed cue".to_owned()));
    }
    let reach = MAX_OFFSET_MS / GRID_MS;
    let mut best: Option<Alignment> = None;
    let mut ratio_one_score = f64::NEG_INFINITY;
    for ratio in candidate_ratios() {
        let target = merged(scaled(target, ratio)?);
        let overlaps = grid_overlaps(&reference, &target);
        let (index, _) = overlaps
            .iter()
            .enumerate()
            .max_by_key(|(index, value)| (**value, -(*index as i64 - reach).abs()))
            .expect("non-empty grid");
        let coarse = (index as i64 - reach) * GRID_MS;
        // Refine to 1 ms with the exact sweep around the coarse optimum.
        let (offset_ms, overlap) = (coarse - 2 * GRID_MS..=coarse + 2 * GRID_MS)
            .map(|offset| (offset, overlap_at(&reference, &target, offset)))
            .max_by_key(|(offset, overlap)| (*overlap, -(offset - coarse).abs()))
            .expect("non-empty range");
        let score = score(&reference, &target, offset_ms, overlap);
        if ratio == Rational::from_int(1) {
            ratio_one_score = score;
        }
        let better = match best {
            None => true,
            Some(current) => {
                let margin =
                    if current.ratio == Rational::from_int(1) { RATIO_MARGIN } else { 0.0 };
                score > current.score + margin
            }
        };
        if better {
            best = Some(Alignment { ratio, offset_ms, score });
        }
    }
    let best = best.expect("at least one ratio");
    debug_assert!(best.score >= ratio_one_score);
    Ok(best)
}

fn score(reference: &[Interval], target: &[Interval], offset_ms: i64, overlap: i64) -> f64 {
    let first = reference[0].start_ms.min(target[0].start_ms + offset_ms);
    let last =
        reference[reference.len() - 1].end_ms.max(target[target.len() - 1].end_ms + offset_ms);
    let span = (last - first).max(1) as f64;
    let (reference_total, target_total) = (total(reference) as f64, total(target) as f64);
    let expected = reference_total * target_total / span;
    let maximum = reference_total.min(target_total);
    if maximum <= expected {
        return 0.0;
    }
    (overlap as f64 - expected) / (maximum - expected)
}

/// Applies `corrected = time * ratio + offset` to every cue in place,
/// dropping or clamping cues that end up before zero (with warnings).
pub fn apply(document: &mut Subtitle, alignment: &Alignment) -> Result<Vec<String>> {
    let ratio = alignment.ratio;
    let scale = |time: Time| -> Result<Time> {
        Ok(Time::from_rational_seconds(time.as_rational().checked_mul(ratio)?))
    };
    document.map_cue_times(
        |start, end| Ok(Some((scale(start)?, scale(end)?))),
        |time| Ok(Some(scale(time)?)),
    )?;
    ops::shift_document(document, Time::from_millis(alignment.offset_ms))
}

/// Speech intervals of a media file from ffmpeg's `silencedetect` filter:
/// everything between the detected silences. No extra dependency is needed.
pub fn speech_intervals(ffmpeg: &Path, media: &Path) -> Result<Vec<Interval>> {
    let output = StdCommand::new(ffmpeg)
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(media)
        .args(["-vn", "-af", "silencedetect=noise=-30dB:d=0.3", "-f", "null", "-"])
        .output()?;
    if !output.status.success() {
        return Err(Error::FfmpegFailed(format!(
            "silencedetect on {} exited with {}",
            media.display(),
            output.status
        )));
    }
    let intervals = parse_silencedetect(&String::from_utf8_lossy(&output.stderr));
    if intervals.is_empty() {
        return Err(Error::AlignmentFailed(format!("no speech detected in {}", media.display())));
    }
    Ok(intervals)
}

/// Parses ffmpeg's stderr: the `Duration:` header and every
/// `silence_start: S` / `silence_end: E` pair. The speech intervals are the
/// gaps between silences, from 0 to the media duration.
pub fn parse_silencedetect(log: &str) -> Vec<Interval> {
    let seconds_after = |line: &str, key: &str| -> Option<i64> {
        let rest = &line[line.find(key)? + key.len()..];
        let number = rest.split(|c: char| c.is_whitespace() || c == '|').find(|s| !s.is_empty())?;
        let value: f64 = number.parse().ok()?;
        crate::time::float_to_i64((value * 1_000.0).round())
    };
    let mut duration = None;
    let mut silences = Vec::new();
    let mut open: Option<i64> = None;
    for line in log.lines() {
        if let Some(position) = line.find("Duration: ") {
            let clock = line[position + 10..].split(',').next().unwrap_or_default();
            duration = parse_clock_ms(clock.trim()).or(duration);
        }
        if let Some(start) = seconds_after(line, "silence_start: ") {
            open = Some(start.max(0));
        }
        if let Some(end) = seconds_after(line, "silence_end: ") {
            silences.push((open.take().unwrap_or(0), end));
        }
    }
    let end_of_media = duration.or_else(|| silences.iter().map(|(_, end)| *end).max()).unwrap_or(0);
    if let Some(start) = open {
        silences.push((start, end_of_media));
    }
    let mut speech = Vec::new();
    let mut cursor = 0;
    for (start, end) in silences {
        if start > cursor {
            speech.push(Interval::new(cursor, start));
        }
        cursor = cursor.max(end);
    }
    if end_of_media > cursor {
        speech.push(Interval::new(cursor, end_of_media));
    }
    speech
}

fn parse_clock_ms(clock: &str) -> Option<i64> {
    let mut parts = clock.split(':');
    let hours: i64 = parts.next()?.parse().ok()?;
    let minutes: i64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    let seconds_ms = crate::time::float_to_i64((seconds * 1_000.0).round())?;
    hours.checked_mul(60)?.checked_add(minutes)?.checked_mul(60_000)?.checked_add(seconds_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_overlaps_match_the_exact_sweep() {
        // Hand-checkable: A = [1000, 3000), B = [0, 500). Shifting B by
        // +1000 gives overlap 500, by +2500 gives 500, by +2700 gives 300,
        // by +900 gives 400 and by -100 gives 0.
        let reference = [Interval::new(1_000, 3_000)];
        let target = [Interval::new(0, 500)];
        let grid = grid_overlaps(&reference, &target);
        let reach = MAX_OFFSET_MS / GRID_MS;
        let at = |offset_ms: i64| grid[(offset_ms / GRID_MS + reach) as usize];
        assert_eq!(at(1_000), 500);
        assert_eq!(at(2_500), 500);
        assert_eq!(at(2_700), 300);
        assert_eq!(at(900), 400);
        assert_eq!(at(-100), 0);
        assert_eq!(overlap_at(&reference, &target, 2_700), 300);
        assert_eq!(overlap_at(&reference, &target, 900), 400);
    }

    #[test]
    fn silencedetect_log_becomes_speech_intervals() {
        // Shape of ffmpeg 6-9 output. Silence 0-0.98, 2.01-3.5, 4.2-end.
        let log = "  Duration: 00:00:06.00, bitrate: 256 kb/s\n\
                   [silencedetect @ 0x1] silence_start: 0\n\
                   [silencedetect @ 0x1] silence_end: 0.98 | silence_duration: 0.98\n\
                   [silencedetect @ 0x1] silence_start: 2.01\n\
                   [silencedetect @ 0x1] silence_end: 3.5 | silence_duration: 1.49\n\
                   [silencedetect @ 0x1] silence_start: 4.2\n";
        assert_eq!(
            parse_silencedetect(log),
            vec![Interval::new(980, 2_010), Interval::new(3_500, 4_200)]
        );
    }

    #[test]
    fn identical_signals_align_at_zero_with_ratio_one() {
        let cues = [Interval::new(1_000, 2_000), Interval::new(4_000, 4_500)];
        let alignment = align(&cues, &cues).unwrap();
        assert_eq!(alignment.ratio, Rational::from_int(1));
        assert_eq!(alignment.offset_ms, 0);
        assert!((alignment.score - 1.0).abs() < 1e-9, "{alignment:?}");
    }
}
