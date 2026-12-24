//! Timing and text operations shared by the library and the CLI.
//!
//! All timing math is performed on exact [`Rational`] values. Framerate
//! conversion multiplies every timestamp by `source_fps / target_fps`, so a
//! cue placed on a frame boundary in one rate lands on the same frame in the
//! other rate without accumulating floating-point error.

use std::fmt;

use crate::error::{invalid_time, Error, Result};
use crate::model::{Format, PlainCue, Subtitle};
use crate::text_util::{markup_length, tag_at};
use crate::time::{Rational, Time};

/// A frame rate expressed as an exact ratio of frames per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameRate {
    num: u64,
    den: u64,
}

impl FrameRate {
    /// 23.976 fps (24000/1001, NTSC film).
    pub const FPS_23_976: Self = Self { num: 24_000, den: 1_001 };
    pub const FPS_24: Self = Self { num: 24, den: 1 };
    pub const FPS_25: Self = Self { num: 25, den: 1 };
    /// 29.97 fps (30000/1001, NTSC video).
    pub const FPS_29_97: Self = Self { num: 30_000, den: 1_001 };
    pub const FPS_30: Self = Self { num: 30, den: 1 };
    pub const FPS_50: Self = Self { num: 50, den: 1 };
    pub const FPS_60: Self = Self { num: 60, den: 1 };

    /// Parses a common name (`23.976`, `pal`, `ntsc`, `25`, ...), a ratio
    /// (`24000/1001`) or a plain decimal/decimal-with-`fps` value.
    pub fn parse(input: &str) -> Result<Self> {
        let key = input.trim().to_ascii_lowercase().replace(' ', "");
        match key.as_str() {
            "23.976" | "23.976fps" | "24000/1001" | "ntsc-film" | "ntscfilm" => {
                Ok(Self::FPS_23_976)
            }
            "24" | "24fps" => Ok(Self::FPS_24),
            "25" | "25fps" | "pal" => Ok(Self::FPS_25),
            "29.97" | "29.97fps" | "30000/1001" | "ntsc" => Ok(Self::FPS_29_97),
            "30" | "30fps" => Ok(Self::FPS_30),
            "50" | "50fps" => Ok(Self::FPS_50),
            "60" | "60fps" => Ok(Self::FPS_60),
            _ => {
                let body = key.strip_suffix("fps").unwrap_or(&key);
                if let Some((num, den)) = body.split_once('/') {
                    // Item 11: both terms must fit in i64, because the
                    // frame rate is converted to a signed `Rational`.
                    match (num.parse::<i64>(), den.parse::<i64>()) {
                        (Ok(num), Ok(den)) if num > 0 && den > 0 => {
                            Ok(Self { num: num.unsigned_abs(), den: den.unsigned_abs() })
                        }
                        _ => Err(Error::InvalidFrameRate(input.to_owned())),
                    }
                } else {
                    parse_decimal_ratio(body)
                        .filter(|ratio| *ratio > Rational::ZERO)
                        .map(|ratio| Self { num: ratio.num().unsigned_abs(), den: ratio.den() })
                        .ok_or_else(|| Error::InvalidFrameRate(input.to_owned()))
                }
            }
        }
    }

    /// The frame rate as an exact rational number of frames per second.
    pub fn as_rational(self) -> Rational {
        // `parse` and the constants keep `num` within i64 (Item 11).
        let num = i64::try_from(self.num).expect("frame rate numerator fits in i64");
        Rational::new(num, self.den).expect("frame rate denominator is non-zero")
    }

    pub const fn numerator(self) -> u64 {
        self.num
    }

    pub const fn denominator(self) -> u64 {
        self.den
    }

    /// Canonical, human-readable name of the frame rate.
    pub fn name(self) -> String {
        self.to_string()
    }

    /// Exact duration of `frames` frames at this frame rate.
    pub fn frame_duration(self, frames: u32) -> Result<Time> {
        let num = i64::try_from(self.den).ok().and_then(|den| i64::from(frames).checked_mul(den));
        let num = num.ok_or(Error::ArithmeticOverflow)?;
        Ok(Time::from_rational_seconds(Rational::new(num, self.num)?))
    }
}

impl fmt::Display for FrameRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.num, self.den) {
            (24_000, 1_001) => f.write_str("23.976"),
            (30_000, 1_001) => f.write_str("29.97"),
            (num, 1) => write!(f, "{num}"),
            (num, den) => write!(f, "{num}/{den}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Exact time helpers
// ---------------------------------------------------------------------------

fn add(a: Time, b: Rational) -> Result<Time> {
    Ok(Time::from_rational_seconds(a.as_rational().checked_add(b)?))
}

fn mul(a: Time, b: Rational) -> Result<Time> {
    Ok(Time::from_rational_seconds(a.as_rational().checked_mul(b)?))
}

fn time_difference(a: Time, b: Time) -> Result<Rational> {
    a.as_rational().checked_sub(b.as_rational())
}

/// Records a recoverable timing adjustment both in the operation's return
/// value and in the thread-local diagnostic buffer used by the CLI.
fn record_warning(warnings: &mut Vec<String>, message: String) {
    crate::warnings::warn(&message);
    warnings.push(message);
}

fn map_times(cues: &mut [PlainCue], f: impl Fn(Time) -> Result<Time>) -> Result<()> {
    for cue in cues.iter_mut() {
        let start = f(cue.start)?;
        let end = f(cue.end)?;
        cue.start = start;
        cue.end = end;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Timing operations
// ---------------------------------------------------------------------------

/// Shifts one cue interval by `offset` seconds on a timeline that starts at
/// zero. Returns `None` when the cue ends before zero. A cue that straddles
/// zero has its start clamped. Every adjustment is reported through `warn`.
fn shift_interval(
    start: Time,
    end: Time,
    offset: Rational,
    label: &dyn Fn() -> String,
    warnings: &mut Vec<String>,
) -> Result<Option<(Time, Time)>> {
    let start = start.as_rational().checked_add(offset)?;
    let end = end.as_rational().checked_add(offset)?;
    // Strictly before zero: a cue ending exactly at zero is kept and
    // clamped to a minimal visible duration below.
    if end < Rational::ZERO {
        record_warning(
            warnings,
            format!("cue {} ends before 00:00:00,000 after shift and was dropped", label()),
        );
        return Ok(None);
    }
    if start < Rational::ZERO {
        record_warning(
            warnings,
            format!(
                "cue {} started before 00:00:00,000 after shift and was clamped to zero",
                label()
            ),
        );
        // An end exactly at zero has no visible duration; keep a
        // one-second minimum for the clamped edge.
        let end = if end <= Rational::ZERO { Time::from_millis(1_000).as_rational() } else { end };
        return Ok(Some((Time::ZERO, Time::from_rational_seconds(end))));
    }
    Ok(Some((Time::from_rational_seconds(start), Time::from_rational_seconds(end))))
}

/// Adds `delta` to every cue timestamp. A negative delta shifts earlier.
///
/// The timeline starts at zero: a cue that ends at or before zero is dropped
/// and one that straddles zero has its start clamped. Every such change is
/// reported in the returned warnings so the CLI can surface it.
pub fn shift(cues: &mut Vec<PlainCue>, delta: Time) -> Result<Vec<String>> {
    let offset = delta.as_rational();
    let mut warnings = Vec::new();
    let mut kept = Vec::with_capacity(cues.len());
    for mut cue in cues.drain(..) {
        let label = || format!("{:?}", cue.text);
        if let Some((start, end)) =
            shift_interval(cue.start, cue.end, offset, &label, &mut warnings)?
        {
            cue.start = start;
            cue.end = end;
            kept.push(cue);
        }
    }
    *cues = kept;
    Ok(warnings)
}

/// [`shift`] applied to a whole document in place, keeping every
/// format-specific detail (see [`Subtitle::map_times`]). WebVTT inline
/// timestamps move by the same amount, clamped at zero.
pub fn shift_document(document: &mut Subtitle, delta: Time) -> Result<Vec<String>> {
    let offset = delta.as_rational();
    let mut warnings = Vec::new();
    let mut number = 0usize;
    document.map_cue_times(
        |start, end| {
            number += 1;
            let label = || format!("#{number} at {start}");
            shift_interval(start, end, offset, &label, &mut warnings)
        },
        |time| {
            let moved = time.as_rational().checked_add(offset)?;
            Ok(Some(Time::from_rational_seconds(moved.max(Rational::ZERO))))
        },
    )?;
    Ok(warnings)
}

/// Converts timing from `source` to `target` frame rate: `t' = t * source/target`.
pub fn scale(cues: &mut [PlainCue], source: FrameRate, target: FrameRate) -> Result<()> {
    let factor = source.as_rational().checked_div(target.as_rational())?;
    map_times(cues, |time| mul(time, factor))
}

/// [`scale`] applied to a whole document in place (see [`Subtitle::map_times`]).
pub fn scale_document(document: &mut Subtitle, source: FrameRate, target: FrameRate) -> Result<()> {
    let factor = source.as_rational().checked_div(target.as_rational())?;
    document.map_cue_times(
        |start, end| Ok(Some((mul(start, factor)?, mul(end, factor)?))),
        |time| Ok(Some(mul(time, factor)?)),
    )
}

/// The affine map `t' = slope * t + intercept` through two reference pairs.
fn sync_line(from_a: Time, to_a: Time, from_b: Time, to_b: Time) -> Result<(Rational, Rational)> {
    let span = time_difference(from_b, from_a)?;
    if span == Rational::ZERO {
        return Err(Error::DegenerateSync);
    }
    let slope = time_difference(to_b, to_a)?.checked_div(span)?;
    let intercept = to_a.as_rational().checked_sub(slope.checked_mul(from_a.as_rational())?)?;
    Ok((slope, intercept))
}

fn affine(time: Time, slope: Rational, intercept: Rational) -> Result<Time> {
    Ok(Time::from_rational_seconds(slope.checked_mul(time.as_rational())?.checked_add(intercept)?))
}

/// Affine two-point sync. `(from_a, to_a)` and `(from_b, to_b)` are reference
/// pairs; all cues are mapped by the unique line through both points.
pub fn sync(
    cues: &mut Vec<PlainCue>,
    from_a: Time,
    to_a: Time,
    from_b: Time,
    to_b: Time,
) -> Result<Vec<String>> {
    let (slope, intercept) = sync_line(from_a, to_a, from_b, to_b)?;
    let mapped: Vec<PlainCue> = cues
        .iter()
        .map(|cue| {
            Ok(PlainCue {
                start: affine(cue.start, slope, intercept)?,
                end: affine(cue.end, slope, intercept)?,
                ..cue.clone()
            })
        })
        .collect::<Result<_>>()?;
    *cues = mapped;
    // `sync` is a pure affine map: reference points must land exactly where
    // requested, including when the target timeline runs backwards. Negative
    // results are clamped by the shared formatter at write time, so no writer
    // can emit an unparseable negative timestamp.
    Ok(Vec::new())
}

/// [`sync`] applied to a whole document in place (see [`Subtitle::map_times`]).
pub fn sync_document(
    document: &mut Subtitle,
    from_a: Time,
    to_a: Time,
    from_b: Time,
    to_b: Time,
) -> Result<()> {
    let (slope, intercept) = sync_line(from_a, to_a, from_b, to_b)?;
    document.map_cue_times(
        |start, end| Ok(Some((affine(start, slope, intercept)?, affine(end, slope, intercept)?))),
        |time| Ok(Some(affine(time, slope, intercept)?)),
    )
}

fn check_clamp_bounds(lower: Time, upper: Time) -> Result<()> {
    if lower > upper {
        return Err(Error::Parse {
            format: "ops",
            message: "clamp lower bound must not exceed the upper bound".to_owned(),
        });
    }
    Ok(())
}

/// Keeps only the part of each cue inside `[lower, upper]`; cues entirely
/// outside the range are discarded.
pub fn clamp(cues: &mut Vec<PlainCue>, lower: Time, upper: Time) -> Result<()> {
    check_clamp_bounds(lower, upper)?;
    cues.retain(|cue| cue.end > lower && cue.start < upper);
    for cue in cues.iter_mut() {
        if cue.start < lower {
            cue.start = lower;
        }
        if cue.end > upper {
            cue.end = upper;
        }
    }
    Ok(())
}

/// [`clamp`] applied to a whole document in place (see
/// [`Subtitle::map_times`]). WebVTT inline timestamps are clamped too.
pub fn clamp_document(document: &mut Subtitle, lower: Time, upper: Time) -> Result<()> {
    check_clamp_bounds(lower, upper)?;
    document.map_cue_times(
        |start, end| {
            if end > lower && start < upper {
                Ok(Some((start.max(lower), end.min(upper))))
            } else {
                Ok(None)
            }
        },
        |time| Ok(Some(time.clamp(lower, upper))),
    )
}

/// Sorts cues by start time and pushes overlapping cues forward so that at
/// least `min_gap` separates consecutive events. Cue durations are preserved.
pub fn sort_and_fix_gaps(cues: &mut [PlainCue], min_gap: Time) -> Result<()> {
    cues.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.end.cmp(&b.end)));
    let gap = min_gap.as_rational();
    for cue in cues.iter_mut() {
        if cue.end <= cue.start {
            cue.end = add(cue.start, gap)?;
        }
    }
    for index in 1..cues.len() {
        let required_start = add(cues[index - 1].end, gap)?;
        if cues[index].start < required_start {
            let offset = time_difference(required_start, cues[index].start)?;
            cues[index].start = required_start;
            cues[index].end = add(cues[index].end, offset)?;
        }
    }
    Ok(())
}

/// Joins subtitle documents in chronological order, in the format of the
/// first one.
///
/// Format-specific structure is kept. The first document sets the header and
/// script settings; ASS styles, embedded fonts and images, and WebVTT `STYLE`,
/// `REGION` and `NOTE` blocks of the others are added to it. An ASS style
/// whose name is taken by a different style is renamed (`Default 2`) along
/// with its uses. SRT cues are renumbered and a repeated WebVTT cue
/// identifier is dropped. Documents in another format are converted first.
pub fn merge(documents: &[Subtitle]) -> Result<Subtitle> {
    crate::merge::merge(documents)
}

/// Splits a document into cues starting strictly before `at` and the rest.
/// The cues need not be in time order (ASS files often are not).
pub fn split_at_time(document: &Subtitle, at: Time) -> Result<(Subtitle, Subtitle)> {
    let cues = document.plain_cues()?;
    Ok(document.split_where(|position| cues.get(position).is_some_and(|cue| cue.start < at)))
}

/// Splits a document after `index` cues. Both halves keep the source's
/// format-specific structure (see [`Subtitle::split_after`]).
pub fn split_at_index(document: &Subtitle, index: usize) -> Result<(Subtitle, Subtitle)> {
    let cues = document.plain_cues()?;
    if index > cues.len() {
        return Err(Error::SplitOutOfRange { index, count: cues.len() });
    }
    Ok(document.split_after(index))
}

// ---------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------

/// Removes inline markup and converts line breaks to spaces, leaving only
/// the text a viewer actually reads. Used for CPS and line-length checks and
/// for the formats without markup (SBV, LRC).
///
/// Only markup is removed: subtitle tags such as `<i>` and ASS overrides
/// (`{\i1}`). A literal `<` or `{` is text, as in `a < b` or `{x}`.
pub fn visible_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        let mut length = character.len_utf8();
        match character {
            '<' | '{' => match markup_length(rest) {
                Some(markup) => length = markup,
                None => output.push(character),
            },
            '\\' if rest[1..].starts_with(['N', 'n', 'h']) => {
                output.push(' ');
                length = 2;
            }
            '\n' | '\r' => output.push(' '),
            other => output.push(other),
        }
        rest = &rest[length..];
    }
    output
}

/// Number of visible characters, counting spaces but not markup or line breaks.
pub fn visible_char_count(text: &str) -> usize {
    visible_text(text).chars().count()
}

/// Splits text into whitespace-delimited visible words, ignoring markup.
pub fn word_tokens(text: &str) -> Vec<String> {
    visible_text(text).split_whitespace().map(str::to_owned).collect()
}

fn normalize_spaces(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes hearing-impaired annotations: `[...]` sound descriptions,
/// `(...)` cues and `♪...♪` song markers, including when inline or spanning
/// lines of the cue.
///
/// A bracket that is never closed, as in the emoticon `:(`, is text. A `♪`
/// without a partner marks the rest of its line as a lyric. Markup left empty
/// and lines left with nothing but a dialogue hyphen are removed too.
pub fn strip_hearing_impaired_text(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut found = false;
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        let annotation = match character {
            '[' => bracket_length(rest, '[', ']'),
            '(' => bracket_length(rest, '(', ')'),
            '♪' => Some(song_length(rest)),
            _ => None,
        };
        let length = annotation.unwrap_or(character.len_utf8());
        if annotation.is_some() {
            found = true;
            // Markup inside the annotation may close or open outside it.
            push_markup(&mut cleaned, &rest[..length]);
        } else {
            cleaned.push(character);
        }
        rest = &rest[length..];
    }
    if !found {
        let lines = text.lines().map(normalize_spaces).filter(|line| !line.is_empty());
        return lines.collect::<Vec<_>>().join("\n");
    }
    finish_removal(&cleaned)
}

/// Length of the bracketed text at the start of `text`, nested brackets
/// included, or `None` when its first bracket is never closed.
fn bracket_length(text: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, character) in text.char_indices() {
        if character == open {
            depth += 1;
        } else if character == close {
            depth -= 1;
            if depth == 0 {
                return Some(index + close.len_utf8());
            }
        }
    }
    None
}

/// Length of the song at the start of `text`, which begins with `♪`: up to
/// and including the matching `♪` (or `♪♪`), or to the end of the line. A `♪`
/// that starts a later line with lyrics after it opens that line's own song
/// (`♪ um\n♪ dois`) and is not a match.
fn song_length(text: &str) -> usize {
    let note = '♪'.len_utf8();
    let opening = text.len() - text.trim_start_matches('♪').len();
    let line_end = text.find('\n').unwrap_or(text.len());
    let Some(position) = text[opening..].find('♪').map(|position| opening + position) else {
        return line_end;
    };
    let closing = &text[position..];
    let after_run = closing.trim_start_matches('♪');
    if let Some(line_start) = text[..position].rfind('\n') {
        let before = visible_text(&text[line_start..position]);
        let after = visible_text(after_run.lines().next().unwrap_or_default());
        if matches!(before.trim(), "" | "-") && !after.trim().is_empty() {
            return line_end;
        }
    }
    let run = closing.len() - after_run.len();
    position + run.min(opening).max(note)
}

/// Appends only the markup of `text`.
fn push_markup(output: &mut String, text: &str) {
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        let markup = markup_length(rest);
        if let Some(length) = markup {
            output.push_str(&rest[..length]);
        }
        rest = &rest[markup.unwrap_or(character.len_utf8())..];
    }
}

/// Tidies text after a removal: normalises spaces, drops lines with nothing
/// visible left (or only a dialogue hyphen) and drops tags around nothing.
/// Tags of a dropped line move to the next one, so markup stays balanced.
fn finish_removal(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut markup = String::new();
    for line in remove_empty_tags(text).lines() {
        let visible = visible_text(line);
        if matches!(visible.trim(), "" | "-") {
            push_markup(&mut markup, line);
        } else {
            lines.push(format!("{}{}", std::mem::take(&mut markup), normalize_spaces(line)));
        }
    }
    match lines.last_mut() {
        Some(last) => last.push_str(&markup),
        None => return String::new(),
    }
    remove_empty_tags(&lines.join("\n"))
}

/// Removes tag pairs with only whitespace between them, innermost first.
fn remove_empty_tags(text: &str) -> String {
    let mut output = text.to_owned();
    let mut position = 0;
    while let Some(offset) = output[position..].find('<') {
        let start = position + offset;
        position = start + 1;
        let Some(open) = tag_at(&output[start..]).filter(|tag| !tag.closing) else { continue };
        let inside = &output[start + open.length..];
        let spaces = inside.len() - inside.trim_start().len();
        let Some(close) = tag_at(&inside[spaces..]) else { continue };
        if close.closing && close.name.eq_ignore_ascii_case(open.name) {
            let end = start + open.length + spaces + close.length;
            let kept = inside[..spaces].to_owned();
            output.replace_range(start..end, &kept);
            position = 0;
        }
    }
    output
}

/// Removes leading speaker labels such as `JOÃO:`, `- MARIA:` or ``NARRADOR>``.
/// A leading hyphen (the Netflix dual-speaker marker) is kept when a label
/// follows it, and so is markup around the label or the line.
pub fn strip_speaker_labels_text(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let (mut markup, mut rest) = split_leading_markup(line.trim());
        let mut prefix = "";
        if let Some(after_hyphen) = rest.strip_prefix('-') {
            prefix = "- ";
            let (inner, after_markup) = split_leading_markup(after_hyphen.trim_start());
            if inner.is_empty() {
                rest = after_markup;
            } else {
                markup.push_str(prefix);
                markup.push_str(&inner);
                prefix = "";
                rest = after_markup;
            }
        }
        lines.push(format!("{markup}{prefix}{}", strip_one_label(rest)));
    }
    finish_removal(&lines.join("\n"))
}

/// Splits the tags at the start of a line from the text after them.
fn split_leading_markup(line: &str) -> (String, &str) {
    let mut rest = line;
    while let Some(length) = markup_length(rest) {
        rest = rest[length..].trim_start();
    }
    let mut markup = String::new();
    push_markup(&mut markup, &line[..line.len() - rest.len()]);
    (markup, rest)
}

fn strip_one_label(line: &str) -> String {
    // A bracketed prefix is a speaker label only when explicitly followed by
    // a colon. `[MÚSICA] Olá` is a sound cue and belongs to the HI cleaner.
    if let Some(after_open) = line.strip_prefix('[') {
        if let Some(end) = after_open.find(']') {
            if let Some(remainder) = after_open[end + 1..].trim_start().strip_prefix(':') {
                if is_speaker_name(&after_open[..end]) {
                    return normalize_spaces(remainder.trim_start());
                }
            }
        }
    }
    if let Some(position) = line.find([':', '>']) {
        // `ÀS 18:30` is a time, not a label.
        let is_time = line[..position].ends_with(|c: char| c.is_ascii_digit())
            && line[position + 1..].starts_with(|c: char| c.is_ascii_digit());
        if !is_time && is_speaker_name(&line[..position]) {
            return normalize_spaces(&line[position + 1..]);
        }
    }
    normalize_spaces(line)
}

fn is_speaker_name(candidate: &str) -> bool {
    let candidate = candidate.trim();
    if candidate.is_empty() || candidate.chars().count() > 40 {
        return false;
    }
    let mut has_uppercase = false;
    for character in candidate.chars() {
        if character.is_uppercase() {
            has_uppercase = true;
        } else if !(character.is_numeric()
            || character.is_whitespace()
            || matches!(character, '.' | '-' | '\'' | '_' | '&' | '/' | ','))
        {
            // Lowercase letters and punctuation other than name separators
            // cannot be part of an all-caps speaker label.
            return false;
        }
    }
    has_uppercase
}

/// Removes hearing-impaired annotations from every cue, dropping cues left
/// with no text.
pub fn strip_hearing_impaired(cues: &mut Vec<PlainCue>) {
    for cue in cues.iter_mut() {
        cue.text = strip_hearing_impaired_text(&cue.text);
    }
    cues.retain(|cue| !cue.text.trim().is_empty());
}

/// Removes speaker labels from every cue, dropping cues left with no text.
pub fn strip_speaker_labels(cues: &mut Vec<PlainCue>) {
    for cue in cues.iter_mut() {
        cue.text = strip_speaker_labels_text(&cue.text);
    }
    cues.retain(|cue| !cue.text.trim().is_empty());
}

// ---------------------------------------------------------------------------
// Document helpers
// ---------------------------------------------------------------------------

/// Writes a modified cue list back to a document. When the cue count is
/// unchanged, the format-specific structure (SRT indices, WebVTT raw blocks,
/// ASS styles) is preserved; otherwise a new canonical document is built.
pub fn with_cues(source: &Subtitle, cues: &[PlainCue]) -> Result<Subtitle> {
    if source.plain_cues()?.len() == cues.len() {
        let mut result = source.clone();
        result.replace_plain_cues(cues)?;
        Ok(result)
    } else {
        Subtitle::from_plain(source.format(), cues)
    }
}

/// Parses a CLI time expression: an SRT/WebVTT timestamp, a number of seconds
/// (`1.5`, `1.5s`), or a number of milliseconds (`1500ms`), with optional sign.
pub fn parse_time(input: &str) -> Result<Time> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(invalid_time("expression", input, "empty time expression"));
    }
    if let Ok(time) = Time::parse_srt(trimmed) {
        return Ok(time);
    }
    let (negative, body) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let (body, unit) = if let Some(rest) = body.strip_suffix("ms") {
        (rest, Rational::new(1, 1_000)?)
    } else if let Some(rest) = body.strip_suffix('s') {
        (rest, Rational::ONE)
    } else {
        (body, Rational::ONE)
    };
    let value = parse_decimal_ratio(body)
        .ok_or_else(|| invalid_time("expression", input, "expected a timestamp or decimal time"))?
        .checked_mul(unit)?;
    let value = if negative { value.checked_mul(Rational::new(-1, 1)?)? } else { value };
    Ok(Time::from_rational_seconds(value))
}

/// Parses a decimal string into an exact ratio (e.g. `23.976` -> `2997/125`).
fn parse_decimal_ratio(input: &str) -> Option<Rational> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let (sign, body) = match input.strip_prefix('-') {
        Some(rest) => (-1i128, rest),
        None => match input.strip_prefix('+') {
            Some(rest) => (1, rest),
            None => (1, input),
        },
    };
    let (whole, fraction) = match body.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (body, None),
    };
    if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let whole = whole.parse::<i128>().ok()?;
    match fraction {
        None => {
            let numerator = i64::try_from(whole.checked_mul(sign)?).ok()?;
            Rational::new(numerator, 1).ok()
        }
        Some(fraction) => {
            if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let denominator = 10i128.checked_pow(u32::try_from(fraction.len()).ok()?)?;
            let fractional = fraction.parse::<i128>().ok()?;
            let numerator = whole.checked_mul(denominator)?.checked_add(fractional)?;
            let numerator = i64::try_from(numerator.checked_mul(sign)?).ok()?;
            Rational::new(numerator, u64::try_from(denominator).ok()?).ok()
        }
    }
}

/// Infers the output format strictly from the file extension. An unknown
/// extension is an error: silently writing SRT hides typos such as `out.xyz`.
/// Callers that intentionally want another format must pass it explicitly.
pub fn output_format_from_path(
    _source: &Format,
    path: impl AsRef<std::path::Path>,
) -> Result<Format> {
    let path = path.as_ref();
    Format::from_extension(path).ok_or_else(|| Error::CannotInferOutputFormat {
        extension: path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("<none>")
            .to_owned(),
    })
}

/// Infers a format for an output path from a subtitle document.
pub fn output_format(source: &Subtitle, path: impl AsRef<std::path::Path>) -> Result<Format> {
    output_format_from_path(&source.format(), path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: i64, end: i64, text: &str) -> PlainCue {
        PlainCue::new(Time::from_millis(start), Time::from_millis(end), text.to_owned())
    }

    #[test]
    fn frame_rates_are_exact() {
        assert_eq!(FrameRate::FPS_23_976.as_rational(), Rational::new(24_000, 1_001).unwrap());
        assert_eq!(FrameRate::FPS_29_97.frame_duration(1).unwrap().as_rational().num(), 1_001);
        assert_eq!(
            FrameRate::FPS_24.frame_duration(2).unwrap().as_rational(),
            Rational::new(1, 12).unwrap()
        );
        assert_eq!(FrameRate::parse("PAL").unwrap(), FrameRate::FPS_25);
        assert_eq!(FrameRate::parse("24000/1001").unwrap(), FrameRate::FPS_23_976);
        assert_eq!(FrameRate::parse("47.952").unwrap().numerator(), 5_994);
        assert!(FrameRate::parse("0").is_err());
    }

    #[test]
    fn parse_time_accepts_known_vectors() {
        assert_eq!(parse_time("00:00:01,500").unwrap(), Time::from_millis(1_500));
        assert_eq!(parse_time("1.5").unwrap(), Time::from_millis(1_500));
        assert_eq!(parse_time("1.5s").unwrap(), Time::from_millis(1_500));
        assert_eq!(parse_time("1500ms").unwrap(), Time::from_millis(1_500));
        assert_eq!(parse_time("-1.5s").unwrap(), Time::from_millis(-1_500));
        assert!(parse_time("not a time").is_err());
        assert!(parse_time("").is_err());
    }

    #[test]
    fn scaling_23_976_to_25_is_exact() {
        let mut cues = vec![cue(1_001, 2_002, "a")];
        scale(&mut cues, FrameRate::FPS_23_976, FrameRate::FPS_25).unwrap();
        assert_eq!(cues[0].start, Time::from_millis(960));
        assert_eq!(cues[0].end, Time::from_millis(1_920));
    }

    #[test]
    fn sync_maps_both_reference_points() {
        let mut cues = vec![cue(1_000, 2_000, "a"), cue(11_000, 12_000, "b")];
        sync(
            &mut cues,
            Time::from_millis(1_000),
            Time::from_millis(500),
            Time::from_millis(11_000),
            Time::from_millis(10_500),
        )
        .unwrap();
        assert_eq!(cues[0].start, Time::from_millis(500));
        assert_eq!(cues[1].start, Time::from_millis(10_500));
        assert!(matches!(
            sync(
                &mut cues,
                Time::from_millis(1_000),
                Time::ZERO,
                Time::from_millis(1_000),
                Time::from_millis(1_000),
            ),
            Err(Error::DegenerateSync)
        ));
    }

    #[test]
    fn clamp_keeps_only_overlapping_cues() {
        let mut cues = vec![cue(0, 1_000, "a"), cue(500, 2_500, "b"), cue(3_000, 4_000, "c")];
        clamp(&mut cues, Time::from_millis(500), Time::from_millis(2_000)).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start, Time::from_millis(500));
        assert_eq!(cues[0].end, Time::from_millis(1_000));
        assert_eq!(cues[1].end, Time::from_millis(2_000));
    }

    #[test]
    fn text_cleaners_handle_known_vectors() {
        assert_eq!(strip_hearing_impaired_text("[MÚSICA] Olá, [risos] mundo"), "Olá, mundo");
        assert_eq!(strip_hearing_impaired_text("(risos)\nOlá"), "Olá");
        assert_eq!(strip_hearing_impaired_text("♪ la la ♪\nOlá"), "Olá");
        assert_eq!(strip_speaker_labels_text("JOÃO: Olá, tudo bem?"), "Olá, tudo bem?");
        assert_eq!(strip_speaker_labels_text("- MARIA: Obrigada."), "- Obrigada.");
        assert_eq!(strip_speaker_labels_text("NARRADOR> Era uma vez"), "Era uma vez");
        assert_eq!(strip_speaker_labels_text("Olá, mundo: tudo bem?"), "Olá, mundo: tudo bem?");
        assert_eq!(visible_char_count("<i>Olá</i>\nmundo"), 9);
    }

    #[test]
    fn sort_and_fix_gaps_removes_overlaps() {
        let mut cues = vec![cue(2_000, 3_000, "b"), cue(0, 2_000, "a")];
        sort_and_fix_gaps(&mut cues, Time::from_millis(100)).unwrap();
        assert_eq!(cues[0].start, Time::ZERO);
        assert_eq!(cues[1].start, Time::from_millis(2_100));
        assert_eq!(cues[1].end, Time::from_millis(3_100));
    }
}
