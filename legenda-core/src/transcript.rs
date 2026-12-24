//! Word-level transcript ingestion for karaoke captions.
//!
//! Three ASR JSON shapes are supported and normalised to one [`Transcript`]:
//!
//! * **WhisperX**: `segments[].words[]` with `word`, `start`, `end`, `score`
//!   (times in seconds).
//! * **whisper.cpp** `-ojf`: `transcription[].tokens[]` with `text` and
//!   `offsets: { from, to }` (milliseconds, written as `t0 * 10` by the
//!   official `times_o()` writer in `examples/cli/cli.cpp`). Legacy
//!   `start`/`end` keys are also accepted.
//! * **OpenAI** `verbose_json`: top-level `words[]` with `word`, `start`,
//!   `end` (times in seconds), optionally accompanied by `segments[]`.
//!
//! Missing word timings are interpolated linearly within the enclosing
//! segment, weighted by visible character count. Explicit timings are kept
//! verbatim, so pauses between words survive and can drive page grouping.

use serde_json::Value;

use crate::error::{parse_error, Result};
use crate::time::{Rational, Time};

/// The ASR format a transcript was read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscriptFormat {
    WhisperX,
    WhisperCpp,
    OpenAiVerbose,
}

impl TranscriptFormat {
    pub const fn name(self) -> &'static str {
        match self {
            Self::WhisperX => "whisperx",
            Self::WhisperCpp => "whisper.cpp",
            Self::OpenAiVerbose => "openai-verbose-json",
        }
    }
}

/// One fully timed word. `score` is the ASR confidence when supplied.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: Time,
    pub end: Time,
    pub score: Option<f64>,
}

/// A word as it appears in ASR JSON, where timings may be absent.
#[derive(Clone, Debug, PartialEq)]
struct RawWord {
    text: String,
    start: Option<Time>,
    end: Option<Time>,
    score: Option<f64>,
}

/// An ASR segment; retained for provenance and as the interpolation domain.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: Time,
    pub end: Time,
    pub text: Option<String>,
    pub words: Vec<Word>,
}

/// A normalised transcript. `words` is the flattened, time-ordered word list
/// used by karaoke rendering.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub format: TranscriptFormat,
    pub segments: Vec<Segment>,
    pub words: Vec<Word>,
}

/// Parses transcript JSON, detecting the ASR format from its shape.
pub fn parse_transcript(input: &str) -> Result<Transcript> {
    let value: Value = serde_json::from_str(input)?;
    parse_value(&value)
}

/// Parses an already-decoded JSON value.
pub fn parse_value(value: &Value) -> Result<Transcript> {
    let detected = detect_format(value)
        .ok_or_else(|| parse_error("transcript", "unrecognised ASR JSON shape"))?;
    let segments = match detected {
        TranscriptFormat::WhisperX => parse_whisperx(value)?,
        TranscriptFormat::WhisperCpp => parse_whisper_cpp(value)?,
        TranscriptFormat::OpenAiVerbose => parse_openai(value)?,
    };
    let words = segments.iter().flat_map(|segment| segment.words.iter().cloned()).collect();
    Ok(Transcript { format: detected, segments, words })
}

/// Detects the producer from the top-level JSON shape.
pub fn detect_format(value: &Value) -> Option<TranscriptFormat> {
    if value.get("words").is_some_and(Value::is_array) {
        Some(TranscriptFormat::OpenAiVerbose)
    } else if value.get("transcription").is_some_and(Value::is_array) {
        Some(TranscriptFormat::WhisperCpp)
    } else if value.get("segments").is_some_and(Value::is_array) {
        Some(TranscriptFormat::WhisperX)
    } else {
        None
    }
}

fn parse_whisperx(value: &Value) -> Result<Vec<Segment>> {
    let segments = value["segments"]
        .as_array()
        .ok_or_else(|| parse_error("transcript", "WhisperX JSON has no segments array"))?;
    let mut result = Vec::with_capacity(segments.len());
    for (index, segment) in segments.iter().enumerate() {
        let raw_words = segment
            .get("words")
            .and_then(Value::as_array)
            .ok_or_else(|| parse_error("transcript", "WhisperX segment has no words array"))?;
        let raw = raw_words
            .iter()
            .filter_map(|word| {
                let text = clean_word(word.get("word").and_then(Value::as_str));
                (!text.is_empty()).then(|| RawWord {
                    text,
                    start: seconds_value(word.get("start")),
                    end: seconds_value(word.get("end")),
                    score: word
                        .get("score")
                        .and_then(Value::as_f64)
                        .filter(|score| score.is_finite()),
                })
            })
            .collect::<Vec<_>>();
        if raw.is_empty() {
            continue;
        }
        let (start, segment_end) = segment_bounds(segment, &raw)?;
        let next = segments[index + 1..].iter().find_map(|next| seconds_value(next.get("start")));
        let end = room_for_trailing_words(&raw, start, segment_end, next);
        let words = interpolate_word_timings(&raw, start, end)?;
        result.push(Segment {
            start,
            end,
            text: segment.get("text").and_then(Value::as_str).map(ToOwned::to_owned),
            words,
        });
    }
    if result.is_empty() {
        return Err(parse_error("transcript", "WhisperX JSON has no words"));
    }
    Ok(result)
}

fn parse_whisper_cpp(value: &Value) -> Result<Vec<Segment>> {
    let entries = value["transcription"]
        .as_array()
        .ok_or_else(|| parse_error("transcript", "whisper.cpp JSON has no transcription array"))?;
    let mut result = Vec::with_capacity(entries.len());
    for entry in entries {
        let offsets = entry.get("offsets");
        let start = offset_value(offsets, "from", "start");
        let end = offset_value(offsets, "to", "end");
        let raw: Vec<RawWord> = if let Some(tokens) = entry.get("tokens").and_then(Value::as_array)
        {
            words_from_tokens(tokens)
        } else {
            entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split_whitespace()
                .map(|text| RawWord {
                    text: clean_word(Some(text)),
                    start: None,
                    end: None,
                    score: None,
                })
                .collect()
        };
        if raw.is_empty() {
            continue;
        }
        let fallback_start = raw.iter().find_map(|word| word.start);
        let fallback_end = raw.iter().rev().find_map(|word| word.end);
        let start = start.or(fallback_start).ok_or_else(|| {
            parse_error("transcript", "whisper.cpp segment has no start time and no timed token")
        })?;
        let end = end.or(fallback_end).ok_or_else(|| {
            parse_error("transcript", "whisper.cpp segment has no end time and no timed token")
        })?;
        let words = interpolate_word_timings(&raw, start, end)?;
        result.push(Segment {
            start,
            end,
            text: entry.get("text").and_then(Value::as_str).map(ToOwned::to_owned),
            words,
        });
    }
    if result.is_empty() {
        return Err(parse_error("transcript", "whisper.cpp JSON has no words"));
    }
    Ok(result)
}

/// Joins whisper.cpp tokens into words.
///
/// A token is a piece of a word: the first piece of a word starts with a
/// space (`" in"`, `"acred"`, `"itável"`) and punctuation is a token of its
/// own. A piece without the space continues the previous word, except between
/// two characters of a script written without spaces (Chinese, Japanese,
/// Thai), where the tokens stay separate so a page can break between them.
/// A segment in which no token has a leading space carries no word
/// boundaries at all, so its tokens are taken as whole words.
fn words_from_tokens(tokens: &[Value]) -> Vec<RawWord> {
    let pieces: Vec<(&str, &Value)> = tokens
        .iter()
        .filter_map(|token| Some((token.get("text").and_then(Value::as_str)?, token)))
        // The full JSON also contains control tokens such as `[_BEG_]` and
        // `<|endoftext|>`; they are not words a viewer should see.
        .filter(|(text, _)| !text.is_empty() && !is_special_token(text.trim()))
        .collect();
    let has_boundaries = pieces.iter().any(|(text, _)| text.starts_with(char::is_whitespace));
    let mut words: Vec<RawWord> = Vec::new();
    // Whether the next piece may continue the last word.
    let mut open = false;
    for (text, token) in pieces {
        let offsets = token.get("offsets");
        let end = offset_value(offsets, "to", "end");
        let score =
            token.get("p").and_then(Value::as_f64).filter(|probability| probability.is_finite());
        let cleaned = clean_word(Some(text));
        let continues = open && has_boundaries && !text.starts_with(char::is_whitespace);
        open = !text.ends_with(char::is_whitespace);
        if cleaned.is_empty() {
            continue;
        }
        if let Some(last) = words.last_mut().filter(|last| {
            continues
                && !(last.text.chars().next_back().is_some_and(|character| {
                    is_unspaced_script(character) || is_wide_punctuation(character)
                }) && cleaned.chars().next().is_some_and(is_unspaced_script))
        }) {
            last.text.push_str(&cleaned);
            last.end = end.or(last.end);
            // A word is only as certain as its least certain piece.
            last.score = match (last.score, score) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            continue;
        }
        words.push(RawWord {
            text: cleaned,
            start: offset_value(offsets, "from", "start"),
            end,
            score,
        });
    }
    words
}

/// Letters of scripts that put no space between words: Thai, Lao, Myanmar,
/// Khmer, kana and Han. Their punctuation is not included.
fn is_unspaced_script(character: char) -> bool {
    matches!(character,
        '\u{0e00}'..='\u{0eff}'
            | '\u{1000}'..='\u{109f}'
            | '\u{1780}'..='\u{17ff}'
            | '\u{3005}'..='\u{3007}'
            | '\u{3041}'..='\u{30ff}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{3ffff}')
}

/// CJK and full-width punctuation such as `、` and `！`.
fn is_wide_punctuation(character: char) -> bool {
    matches!(character, '\u{3001}'..='\u{303f}' | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff1f}')
}

fn parse_openai(value: &Value) -> Result<Vec<Segment>> {
    let raw_words = value["words"]
        .as_array()
        .ok_or_else(|| parse_error("transcript", "verbose_json has no words array"))?;
    let raw: Vec<RawWord> = raw_words
        .iter()
        .filter_map(|word| {
            let text = clean_word(word.get("word").and_then(Value::as_str));
            if text.is_empty() {
                return None;
            }
            let start = seconds_value(word.get("start"));
            let mut end = seconds_value(word.get("end"));
            if let (Some(start), Some(explicit_end)) = (start, end) {
                if explicit_end <= start {
                    // verbose_json occasionally emits a zero-length final
                    // word; give it a 10 ms duration so \k stays well formed.
                    end = Some(Time::from_rational_seconds(
                        start.as_rational() + Rational::new(1, 100).ok()?,
                    ));
                }
            }
            Some(RawWord { text, start, end, score: None })
        })
        .collect();
    if raw.is_empty() {
        return Err(parse_error("transcript", "verbose_json has no words"));
    }

    let bounds: Vec<(Time, Time)> = value["segments"]
        .as_array()
        .map(|segments| {
            segments
                .iter()
                .filter_map(|segment| {
                    Some((seconds_value(segment.get("start"))?, seconds_value(segment.get("end"))?))
                })
                .collect()
        })
        .unwrap_or_default();

    if bounds.is_empty() {
        let start = raw
            .iter()
            .find_map(|word| word.start)
            .ok_or_else(|| parse_error("transcript", "verbose_json words have no timings"))?;
        let end = raw.iter().rev().find_map(|word| word.end).unwrap_or(start);
        let words = interpolate_word_timings(&raw, start, end)?;
        return Ok(vec![Segment { start, end, text: None, words }]);
    }

    // Assign every word to exactly one segment. Untimed words follow the end
    // of the previous timed word, so they are never duplicated across
    // segments (or dropped when they fall outside the declared bounds).
    let mut assignments = Vec::with_capacity(raw.len());
    let mut cursor = bounds.first().map(|bound| bound.0);
    for word in &raw {
        let position = word.start.or(cursor).unwrap_or(Time::ZERO);
        let index = bounds
            .iter()
            .position(|(start, end)| position >= *start && position < *end)
            .unwrap_or(bounds.len() - 1);
        assignments.push(index);
        if let Some(end) = word.end {
            cursor = Some(end);
        }
    }

    let mut segments = Vec::with_capacity(bounds.len());
    for (index, (start, end)) in bounds.into_iter().enumerate() {
        let selected: Vec<RawWord> = raw
            .iter()
            .zip(&assignments)
            .filter(|(_, assigned)| **assigned == index)
            .map(|(word, _)| word.clone())
            .collect();
        if selected.is_empty() {
            continue;
        }
        let words = interpolate_word_timings(&selected, start, end)?;
        segments.push(Segment { start, end, text: None, words });
    }
    if segments.is_empty() {
        return Err(parse_error("transcript", "verbose_json segments do not cover any words"));
    }
    Ok(segments)
}

/// The end of a WhisperX segment, moved later when it ends with words that
/// have no timing and no time left.
///
/// WhisperX takes a segment's end from its last aligned character and cannot
/// align digits, so in `... em 2024.` the segment stops where the number
/// starts. The number then gets time at the segment's own speaking rate, up
/// to the next segment.
fn room_for_trailing_words(
    raw: &[RawWord],
    start: Time,
    end: Time,
    next_start: Option<Time>,
) -> Time {
    let timed = raw.iter().rposition(|word| word.end.is_some()).map_or(0, |index| index + 1);
    let Some(last_end) = timed.checked_sub(1).and_then(|index| raw[index].end) else {
        return end;
    };
    if timed == raw.len() || last_end < end || last_end <= start {
        return end;
    }
    let characters = |words: &[RawWord]| {
        let count: usize = words.iter().map(|word| word.text.chars().count()).sum();
        Rational::from_int(i64::try_from(count.max(1)).unwrap_or(i64::MAX))
    };
    let rate = (last_end.as_rational() - start.as_rational()) / characters(&raw[..timed]);
    let wanted = last_end.as_rational() + characters(&raw[timed..]) * rate;
    let limit = next_start.map_or(wanted, |next| next.as_rational().min(wanted));
    Time::from_rational_seconds(limit.max(end.as_rational()))
}

fn segment_bounds(segment: &Value, raw: &[RawWord]) -> Result<(Time, Time)> {
    let fallback_start = raw.iter().find_map(|word| word.start);
    let fallback_end = raw.iter().rev().find_map(|word| word.end);
    let start = seconds_value(segment.get("start"))
        .or(fallback_start)
        .ok_or_else(|| parse_error("transcript", "segment has no start time and no timed word"))?;
    let end = seconds_value(segment.get("end"))
        .or(fallback_end)
        .ok_or_else(|| parse_error("transcript", "segment has no end time and no timed word"))?;
    Ok((start, end))
}

/// Fills unknown word timings by distributing time between explicit anchors.
///
/// Words with a known start or end keep it exactly. An unknown start is set to
/// the previous word's end (or the segment start); an unknown end is the
/// start plus a length proportional to the word's character count. A run of
/// words without an end shares the time up to the next known time (or the
/// segment end) in the same proportion when it would not fit, so words never
/// overlap or end before they start. WhisperX leaves numbers such as `2024`
/// untimed, so runs of several such words are common.
fn interpolate_word_timings(
    raw: &[RawWord],
    segment_start: Time,
    segment_end: Time,
) -> Result<Vec<Word>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let start = segment_start.as_rational();
    let end = segment_end.as_rational();
    if end <= start {
        return Err(parse_error("transcript", "segment end must be after segment start"));
    }
    let weights: Vec<Rational> = raw
        .iter()
        .map(|word| {
            Rational::from_int(i64::try_from(word.text.chars().count().max(1)).unwrap_or(i64::MAX))
        })
        .collect();
    let total_weight: Rational =
        weights.iter().copied().fold(Rational::ZERO, |sum, weight| sum + weight);
    let rate = (end - start) / total_weight;

    let mut words = Vec::with_capacity(raw.len());
    let mut previous_end = start;
    // The run of words without a known end being filled: where it stops and
    // the duration per unit of weight inside it.
    let mut run_end = 0;
    let mut run_rate = rate;
    for (index, source) in raw.iter().enumerate() {
        let word_start = source.start.map(Time::as_rational).unwrap_or(previous_end);
        if index >= run_end {
            run_end = index + 1;
            run_rate = rate;
            if source.end.is_none() {
                while raw.get(run_end).is_some_and(|word| word.start.is_none()) {
                    run_end += 1;
                    if raw[run_end - 1].end.is_some() {
                        break;
                    }
                }
                let known_end = raw[run_end - 1].end;
                let next_start = raw.get(run_end).and_then(|word| word.start);
                let limit = known_end.or(next_start).map(Time::as_rational).unwrap_or(end);
                let weight = weights[index..run_end]
                    .iter()
                    .copied()
                    .fold(Rational::ZERO, |sum, weight| sum + weight);
                let available = (limit - word_start).max(Rational::ZERO);
                if weight * rate > available {
                    run_rate = available / weight;
                }
            }
        }
        let duration = weights[index] * run_rate;
        let mut word_end = source.end.map(Time::as_rational).unwrap_or(word_start + duration);
        if word_end <= word_start {
            word_end = word_start + duration;
        }
        if let Some(next_start) =
            raw.get(index + 1).and_then(|word| word.start).map(Time::as_rational)
        {
            if word_end > next_start {
                word_end = next_start.max(word_start);
            }
        }
        if index + 1 == raw.len() && word_end > end {
            word_end = end.max(word_start);
        }
        words.push(Word {
            text: source.text.clone(),
            start: Time::from_rational_seconds(word_start),
            end: Time::from_rational_seconds(word_end),
            score: source.score,
        });
        previous_end = word_end;
    }
    Ok(words)
}

/// Rules for splitting a word stream into caption pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageOptions {
    pub max_words: usize,
    pub max_chars: usize,
    pub pause_threshold: Time,
    pub break_on_punctuation: bool,
}

impl Default for PageOptions {
    fn default() -> Self {
        Self {
            max_words: 8,
            max_chars: 34,
            pause_threshold: Time::from_millis(300),
            break_on_punctuation: true,
        }
    }
}

/// A caption page: a group of whole words with the timing of its first and
/// last word.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub words: Vec<Word>,
    pub start: Time,
    pub end: Time,
}

/// Groups words into pages. A word is never split: when a limit is reached the
/// page is flushed *before* the word that would exceed it.
pub fn group_pages(words: &[Word], options: &PageOptions) -> Vec<Page> {
    let max_words = options.max_words.max(1);
    let max_chars = options.max_chars.max(1);
    let mut pages = Vec::new();
    let mut current: Vec<Word> = Vec::new();
    let mut current_chars = 0usize;

    for word in words {
        let word_chars = word.text.chars().count();
        if let Some(previous) = current.last() {
            let pause = word.start.as_rational() - previous.end.as_rational();
            let pause_exceeded = pause > options.pause_threshold.as_rational();
            let punctuation_break =
                options.break_on_punctuation && ends_sentence(&previous.text, current.len());
            let size_exceeded =
                current.len() >= max_words || current_chars + 1 + word_chars > max_chars;
            if pause_exceeded || punctuation_break || size_exceeded {
                pages.push(page_from(std::mem::take(&mut current)));
                current_chars = 0;
            }
        }
        current_chars += if current.is_empty() { word_chars } else { 1 + word_chars };
        current.push(word.clone());
    }
    if !current.is_empty() {
        pages.push(page_from(current));
    }
    pages
}

fn page_from(words: Vec<Word>) -> Page {
    Page {
        start: words.first().expect("non-empty page").start,
        end: words.last().expect("non-empty page").end,
        words,
    }
}

fn ends_sentence(text: &str, current_words: usize) -> bool {
    match text.trim_end().chars().next_back() {
        Some('.' | '!' | '?' | '…' | '。' | '¿' | '¡') => true,
        Some(',' | ';' | ':' | '、') => current_words >= 2,
        _ => false,
    }
}

fn clean_word(text: Option<&str>) -> String {
    text.unwrap_or("").trim().to_owned()
}

/// Reads a time in seconds (`f64`) from JSON, quantised to microseconds.
fn seconds_value(value: Option<&Value>) -> Option<Time> {
    let number = match value? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.parse::<f64>().ok()?,
        _ => return None,
    };
    if !number.is_finite() {
        return None;
    }
    let micros = crate::time::float_to_i64((number * 1_000_000.0).round())?;
    Some(Time::from_rational_seconds(Rational::new(micros, 1_000_000).ok()?))
}

/// Reads a millisecond timestamp from a whisper.cpp `offsets` object.
///
/// The official writer emits `{"from": t0*10, "to": t1*10}` where t0/t1 are
/// centiseconds, i.e. integer milliseconds. `start`/`end` are accepted as a
/// legacy alias so third-party exporters keep working.
fn offset_value(offsets: Option<&Value>, name: &str, legacy: &str) -> Option<Time> {
    let offsets = offsets?;
    millis_value(offsets.get(name)).or_else(|| millis_value(offsets.get(legacy)))
}

/// True for whisper.cpp control tokens, which are never spoken words:
/// `<|endoftext|>` and friends, and the names whisper.cpp gives its own
/// (`[_BEG_]`, `[_TT_100]`, `[_LANG_pt]`, `[_extra_token_50257]`).
fn is_special_token(text: &str) -> bool {
    (text.starts_with("<|") && text.ends_with("|>"))
        || (text.starts_with("[_") && text.ends_with(']'))
}

/// Reads a time in milliseconds (whisper.cpp) from JSON.
fn millis_value(value: Option<&Value>) -> Option<Time> {
    let number = match value? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.parse::<f64>().ok()?,
        _ => return None,
    };
    if !number.is_finite() {
        return None;
    }
    Some(Time::from_millis(crate::time::float_to_i64(number.round())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(text: &str, start: Option<Time>, end: Option<Time>) -> RawWord {
        RawWord { text: text.to_owned(), start, end, score: None }
    }

    #[test]
    fn out_of_range_json_times_are_rejected_not_saturated() {
        // Item 11 (2026-12 plan): 1e300 seconds does not fit in i64
        // microseconds. `as i64` saturates to i64::MAX, which used to turn
        // garbage input into a timestamp of ~292,000 years; it must be
        // treated like any other unreadable time (None).
        let huge = serde_json::json!(1e300);
        assert_eq!(seconds_value(Some(&huge)), None);
        assert_eq!(millis_value(Some(&huge)), None);
        let negative = serde_json::json!(-1e300);
        assert_eq!(seconds_value(Some(&negative)), None);
        assert_eq!(millis_value(Some(&negative)), None);
        // In-range values are untouched: 1.5 s and 1500 ms.
        let seconds = serde_json::json!(1.5);
        assert_eq!(seconds_value(Some(&seconds)), Some(Time::from_millis(1_500)));
        let millis = serde_json::json!(1500);
        assert_eq!(millis_value(Some(&millis)), Some(Time::from_millis(1_500)));
    }

    #[test]
    fn detects_every_supported_shape() {
        assert_eq!(
            detect_format(&serde_json::json!({"segments": []})),
            Some(TranscriptFormat::WhisperX)
        );
        assert_eq!(
            detect_format(&serde_json::json!({"transcription": []})),
            Some(TranscriptFormat::WhisperCpp)
        );
        assert_eq!(
            detect_format(&serde_json::json!({"words": []})),
            Some(TranscriptFormat::OpenAiVerbose)
        );
        assert_eq!(detect_format(&serde_json::json!({"text": "hi"})), None);
    }

    #[test]
    fn interpolation_distributes_untimed_words_by_character_weight() {
        let raw = vec![raw("a", None, None), raw("bbb", None, None)];
        let words =
            interpolate_word_timings(&raw, Time::from_millis(0), Time::from_millis(800)).unwrap();
        assert_eq!(words[0].start, Time::from_millis(0));
        assert_eq!(words[0].end, Time::from_millis(200));
        assert_eq!(words[1].start, Time::from_millis(200));
        assert_eq!(words[1].end, Time::from_millis(800));
    }

    #[test]
    fn interpolation_keeps_explicit_timings_and_rejects_bad_segments() {
        let sources = vec![
            raw("a", Some(Time::from_millis(100)), Some(Time::from_millis(300))),
            raw("b", None, Some(Time::from_millis(700))),
        ];
        let words =
            interpolate_word_timings(&sources, Time::ZERO, Time::from_millis(1_000)).unwrap();
        assert_eq!(words[0].start, Time::from_millis(100));
        assert_eq!(words[0].end, Time::from_millis(300));
        assert_eq!(words[1].start, Time::from_millis(300));
        assert_eq!(words[1].end, Time::from_millis(700));
        assert!(interpolate_word_timings(
            &[raw("x", None, None)],
            Time::from_millis(5),
            Time::from_millis(5)
        )
        .is_err());
    }
}
