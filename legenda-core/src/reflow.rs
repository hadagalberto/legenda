//! Guideline-driven reflow: linguistic line breaks, presets and timing fixes.
//!
//! Preset thresholds are the exact published Netflix values documented in
//! `docs/netflix-ptbr-style-guide.md`:
//!
//! * Portuguese (Brazil) guide I.2: 42 characters per line.
//! * I.11: two lines maximum, prefer one line, bottom-heavy balance, break
//!   after punctuation and before conjunctions/prepositions, never split an
//!   article from its noun, a verb from its subject pronoun, etc.
//! * I.14: 17 CPS adult / 13 CPS children.
//! * General Requirements §1: 5/6 s minimum and 7 s maximum duration.
//!
//! Sources:
//! <https://partnerhelp.netflixstudios.com/hc/en-us/articles/215600497-Portuguese-Brazil-Timed-Text-Style-Guide>
//! <https://partnerhelp.netflixstudios.com/hc/en-us/articles/215758617-Timed-Text-Style-Guide-General-Requirements>
//!
//! The two-frame minimum gap is a `SPEC.md` requirement, not a Netflix value.

use crate::error::{Error, Result};
use crate::lint::LintConfig;
use crate::model::PlainCue;
use crate::ops::{visible_char_count, FrameRate};
use crate::time::{Rational, Time};

/// A reflow preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Netflix Brazilian Portuguese, adult reading speed (17 CPS).
    NetflixPtBr,
    /// Netflix Brazilian Portuguese, children's reading speed (13 CPS).
    NetflixPtBrChildren,
    /// Vertical shorts: one short line per page, about four words.
    Shorts,
}

impl Preset {
    pub fn parse(input: &str) -> Result<Self> {
        match input.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "netflix-ptbr" | "netflix" | "netflix-pt-br" => Ok(Self::NetflixPtBr),
            "netflix-ptbr-children" | "netflix-children" | "children" => {
                Ok(Self::NetflixPtBrChildren)
            }
            "shorts" => Ok(Self::Shorts),
            _ => Err(crate::error::Error::UnknownPreset(input.to_owned())),
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::NetflixPtBr => "netflix-ptbr",
            Self::NetflixPtBrChildren => "netflix-ptbr-children",
            Self::Shorts => "shorts",
        }
    }
}

/// Fully resolved thresholds for a reflow run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReflowOptions {
    pub preset: Preset,
    pub fps: FrameRate,
    pub max_chars_per_line: usize,
    pub max_lines: usize,
    pub max_cps: Rational,
    pub min_duration: Time,
    pub max_duration: Time,
    pub min_gap: Time,
    /// Soft page size for the `shorts` preset; zero disables page splitting.
    pub words_per_page: usize,
}

impl ReflowOptions {
    pub fn new(preset: Preset, fps: FrameRate) -> Result<Self> {
        let children = preset == Preset::NetflixPtBrChildren;
        let lint = if preset == Preset::Shorts {
            LintConfig::shorts(fps)?
        } else {
            LintConfig::netflix_ptbr(fps, children)?
        };
        let (max_lines, max_cps, words_per_page) = match preset {
            Preset::NetflixPtBr | Preset::NetflixPtBrChildren => (2, lint.max_cps, 0),
            Preset::Shorts => (1, Rational::new(20, 1)?, 4),
        };
        Ok(Self {
            preset,
            fps,
            max_chars_per_line: lint.max_chars_per_line,
            max_lines,
            max_cps,
            min_duration: lint.min_duration,
            max_duration: lint.max_duration,
            // SRT/WebVTT writers emit milliseconds: round the two-frame gap
            // up so the serialized file still satisfies the requirement.
            min_gap: ceil_millis(lint.min_gap)?,
            words_per_page,
        })
    }
}

/// Rounds a time up to the next whole millisecond, so writing to SRT/WebVTT
/// never shortens a duration or a gap by sub-millisecond rounding.
pub fn ceil_millis(time: Time) -> Result<Time> {
    // Item 11: the denominator is a u64 and may exceed i64::MAX, so divide
    // in i128. The result's magnitude is at most |num| + 1, which fits.
    let millis = time.as_millis();
    let num = i128::from(millis.num());
    let den = i128::from(millis.den());
    let ceiled = -(-num).div_euclid(den);
    Ok(Time::from_millis(i64::try_from(ceiled).map_err(|_| Error::ArithmeticOverflow)?))
}

/// Rounds a time down to a whole millisecond.
fn floor_millis(time: Time) -> Time {
    let millis = time.as_millis();
    let floored = i128::from(millis.num()).div_euclid(i128::from(millis.den()));
    // With den >= 1, |floor(num / den)| <= |num|, so it fits back in i64.
    Time::from_millis(i64::try_from(floored).expect("floor of num/den fits in i64"))
}

/// A word with the inline markup that belongs immediately before and after it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WordPiece {
    before: String,
    word: String,
    after: String,
}

fn flush_word(pieces: &mut Vec<WordPiece>, pending: &mut String, current: &mut String) -> bool {
    if current.is_empty() {
        false
    } else {
        pieces.push(WordPiece {
            before: std::mem::take(pending),
            word: std::mem::take(current),
            after: String::new(),
        });
        true
    }
}

fn tokenize(text: &str) -> Vec<WordPiece> {
    let mut pieces: Vec<WordPiece> = Vec::new();
    let mut pending = String::new();
    let mut after_word = false;
    let mut current = String::new();

    let characters: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        let tag_end = match character {
            '<' => Some('>'),
            '{' => Some('}'),
            _ => None,
        };
        if let Some(closing) = tag_end {
            if flush_word(&mut pieces, &mut pending, &mut current) {
                after_word = true;
            }
            if let Some(end) =
                (index + 1..characters.len()).find(|&position| characters[position] == closing)
            {
                let tag: String = characters[index..=end].iter().collect();
                if after_word && pending.is_empty() {
                    if let Some(last) = pieces.last_mut() {
                        last.after.push_str(&tag);
                    }
                    after_word = false;
                } else {
                    pending.push_str(&tag);
                }
                index = end + 1;
                continue;
            }
        }
        if character.is_whitespace() {
            if flush_word(&mut pieces, &mut pending, &mut current) {
                after_word = true;
            }
        } else {
            current.push(character);
        }
        index += 1;
    }
    flush_word(&mut pieces, &mut pending, &mut current);
    if !pending.is_empty() {
        if let Some(last) = pieces.last_mut() {
            last.after.push_str(&pending);
        }
    }
    pieces
}

fn rebuild(pieces: &[WordPiece]) -> String {
    let mut output = String::new();
    for (position, piece) in pieces.iter().enumerate() {
        if position > 0 {
            output.push(' ');
        }
        output.push_str(&piece.before);
        output.push_str(&piece.word);
        output.push_str(&piece.after);
    }
    output
}

fn span_length(pieces: &[WordPiece]) -> usize {
    pieces.iter().map(|piece| visible_char_count(&piece.word)).sum::<usize>()
        + pieces.len().saturating_sub(1)
}

fn bare(word: &str) -> String {
    word.trim_matches(|character: char| !character.is_alphanumeric()).to_lowercase()
}

fn in_list(word: &str, list: &[&str]) -> bool {
    list.contains(&word)
}

const PREPOSITIONS: &[&str] = &[
    "de", "em", "por", "para", "com", "sem", "sobre", "sob", "até", "desde", "como", "ante",
    "após", "contra", "dentre", "entre", "perante", "segundo", "via", "ao", "aos", "à", "às", "do",
    "dos", "da", "das", "no", "nos", "na", "nas", "num", "numa", "nuns", "numas",
];
const CONJUNCTIONS: &[&str] = &[
    "e", "ou", "mas", "nem", "que", "porque", "pois", "porém", "contudo", "todavia", "então", "se",
    "quando", "enquanto", "embora", "logo", "assim", "pois",
];
const ARTICLES: &[&str] = &[
    "o", "a", "os", "as", "um", "uma", "uns", "umas", "este", "esta", "estes", "estas", "esse",
    "essa", "esses", "essas", "aquele", "aquela", "aqueles", "aquelas",
];
const AUXILIARIES: &[&str] = &[
    "não", "se", "si", "já", "ainda", "também", "mais", "muito", "ser", "estar", "ter", "haver",
    "poder", "dever", "querer", "ir", "vou", "vai", "vamos", "era", "foi", "foram", "são",
];

/// A line break after an article or preposition separates it from its noun,
/// which the guide forbids. The penalty is larger than any combination of the
/// other terms, so such a break is only chosen when no other break fits.
const FORBIDDEN_BREAK: i32 = 1_000;

/// Preference for breaking a line at this word boundary, independent of line
/// lengths: positive after punctuation and before a preposition or
/// conjunction, strongly negative after an article or preposition and
/// negative after an auxiliary, pronoun or negation.
fn boundary_score(previous: &str, next: &str) -> i32 {
    let previous_bare = bare(previous);
    let next_bare = bare(next);
    let mut score = 0;

    // Guide I.11: break after punctuation. It outranks line balance.
    if previous
        .trim_end()
        .ends_with(['.', ',', ';', ':', '!', '?', '…', '"', '\u{201d}', '\u{2019}', '\u{2026}'])
    {
        score += 12;
    }
    if in_list(&next_bare, PREPOSITIONS) || in_list(&next_bare, CONJUNCTIONS) {
        score += 4;
    }
    // Never split a noun from its article, or a preposition from its object.
    if in_list(&previous_bare, ARTICLES) || in_list(&previous_bare, PREPOSITIONS) {
        score -= FORBIDDEN_BREAK;
    }
    // Avoid splitting a verb from an auxiliary, reflexive pronoun or negation.
    if in_list(&previous_bare, AUXILIARIES) {
        score -= 12;
    }
    score
}

fn break_score(previous: &str, next: &str, left: usize, right: usize, words_on_top: usize) -> i32 {
    let mut score = boundary_score(previous, next);
    // Prefer bottom-heavy (pyramid) subtitles and balanced line lengths.
    if left <= right {
        score += 2;
    } else {
        score -= 2;
    }
    score -= i32::try_from(left.abs_diff(right) / 4).unwrap_or(i32::MAX);
    if words_on_top <= 2 {
        score -= 3;
    }
    score
}

fn best_break(pieces: &[WordPiece], start: usize, max_chars: usize) -> Option<usize> {
    let mut best: Option<(usize, i32)> = None;
    for boundary in start + 1..pieces.len() {
        let left = span_length(&pieces[start..boundary]);
        let right = span_length(&pieces[boundary..]);
        if left > max_chars || right > max_chars {
            continue;
        }
        let score = break_score(
            &pieces[boundary - 1].word,
            &pieces[boundary].word,
            left,
            right,
            boundary - start,
        );
        if best.is_none_or(|(_, previous)| score > previous) {
            best = Some((boundary, score));
        }
    }
    best.map(|(boundary, _)| boundary)
}

/// Cost of one more line in [`pack_lines_optimal`]. It exceeds any bonus a
/// single break can earn, so the fewest lines always win, but it is smaller
/// than [`FORBIDDEN_BREAK`]: an extra line is better than a split article.
const LINE_COST: i64 = 100;

/// Packs word pieces into visual lines. Unlike the old `wrap`, overflow is
/// never appended to the final line: a long cue produces more lines, which
/// the caller then splits across cues. Each line is within `max_chars`
/// whenever the longest individual word allows it.
///
/// Text that fits on two lines is split at the best-balanced linguistic
/// break ([`best_break`]). Longer text is packed by [`pack_lines_optimal`],
/// which minimises the number of lines first and then prefers breaks after
/// punctuation and never after an article or preposition when it can avoid
/// it. A greedy left-to-right packing cannot do that: it filled line one up
/// to "... percebeu, mas o" and stranded the article.
fn pack_lines(pieces: &[WordPiece], max_chars: usize) -> Vec<Vec<WordPiece>> {
    if pieces.is_empty() {
        return Vec::new();
    }
    if span_length(pieces) <= max_chars {
        return vec![pieces.to_vec()];
    }
    if let Some(boundary) = best_break(pieces, 0, max_chars) {
        return vec![pieces[..boundary].to_vec(), pieces[boundary..].to_vec()];
    }
    pack_lines_optimal(pieces, max_chars)
}

/// Minimum-cost line breaking by dynamic programming over word boundaries.
///
/// The cost of a packing is `LINE_COST` per line minus the
/// [`boundary_score`] of every break. A single word longer than `max_chars`
/// gets a line of its own.
fn pack_lines_optimal(pieces: &[WordPiece], max_chars: usize) -> Vec<Vec<WordPiece>> {
    let count = pieces.len();
    // best[i] = (cost, start of the last line) of the best packing of the
    // first `i` words.
    let mut best: Vec<Option<(i64, usize)>> = vec![None; count + 1];
    best[0] = Some((0, 0));
    for end in 1..=count {
        let break_cost = if end < count {
            -i64::from(boundary_score(&pieces[end - 1].word, &pieces[end].word))
        } else {
            0
        };
        for start in (0..end).rev() {
            if start + 1 < end && span_length(&pieces[start..end]) > max_chars {
                break;
            }
            let Some((previous, _)) = best[start] else {
                continue;
            };
            let cost = previous + LINE_COST + break_cost;
            if best[end].is_none_or(|(current, _)| cost < current) {
                best[end] = Some((cost, start));
            }
        }
    }
    let mut lines = Vec::new();
    let mut end = count;
    while end > 0 {
        let (_, start) = best[end].expect("every prefix has a packing");
        lines.push(pieces[start..end].to_vec());
        end = start;
    }
    lines.reverse();
    lines
}

/// Visual lines for the line-breaking unit tests.
#[cfg(test)]
fn wrap_lines(pieces: &[WordPiece], max_chars: usize) -> Vec<String> {
    pack_lines(pieces, max_chars).iter().map(|line| rebuild(line)).collect()
}

/// Groups visual lines into cue texts of at most `max_lines` lines.
fn group_texts(lines: Vec<Vec<WordPiece>>, max_lines: usize) -> Vec<String> {
    lines
        .chunks(max_lines)
        .map(|group| group.iter().map(|line| rebuild(line)).collect::<Vec<_>>().join("\n"))
        .collect()
}

fn time_add(time: Time, delta: Rational) -> Result<Time> {
    Ok(Time::from_rational_seconds(time.as_rational().checked_add(delta)?))
}

fn chunk_pieces(pieces: Vec<WordPiece>, group_count: usize) -> Vec<Vec<WordPiece>> {
    let count = group_count.min(pieces.len()).max(1);
    let base = pieces.len() / count;
    let remainder = pieces.len() % count;
    let mut groups = Vec::with_capacity(count);
    let mut iterator = pieces.into_iter();
    for index in 0..count {
        let size = base + usize::from(index < remainder);
        groups.push(iterator.by_ref().take(size).collect());
    }
    groups
}

fn page_pieces(pieces: Vec<WordPiece>, words_per_page: usize) -> Vec<Vec<WordPiece>> {
    if words_per_page == 0 || pieces.len() <= words_per_page {
        return vec![pieces];
    }
    pieces.chunks(words_per_page).map(|chunk| chunk.to_vec()).collect()
}

/// Places a single (unsplit) cue: the source start is kept, and the end may
/// grow into the free time before the next source cue (never past `limit`,
/// the next source start minus one minimum gap) to meet the minimum duration
/// and reading speed. Any requirement that cannot be met inside that budget
/// is left for `lint` to report instead of moving the following subtitle.
fn place_single(
    cue: &PlainCue,
    text: String,
    limit: Option<Time>,
    options: &ReflowOptions,
) -> Result<PlainCue> {
    let start = cue.start;
    let characters = visible_char_count(&text);
    let reading_time = Rational::from_int(i64::try_from(characters).unwrap_or(i64::MAX))
        .checked_div(options.max_cps)?;
    let min_duration = options.min_duration.as_rational();
    let required = ceil_millis(Time::from_rational_seconds(reading_time.max(min_duration)))?;
    let required_end = time_add(start, required.as_rational())?;
    let mut end = if cue.end > required_end { cue.end } else { required_end };
    // Extending for reading speed must not create a `too_long` cue.
    let longest = time_add(start, options.max_duration.as_rational())?;
    if end > longest {
        end = longest.max(cue.end);
    }
    if let Some(limit) = limit {
        if end > limit {
            end = limit.max(cue.end);
        }
    }
    if end <= start {
        end = Time::from_millis(start.as_millis().round() + 1);
    }
    Ok(PlainCue { start, end, text, ..cue.clone() })
}

/// Splits `duration` into one share per weight, proportional to the weights
/// but never below `minimum` (water filling): shares that would fall below
/// the minimum are pinned to it and the rest is redistributed. The caller
/// guarantees `duration >= minimum * weights.len()`.
fn proportional_shares(
    duration: Rational,
    weights: &[usize],
    minimum: Rational,
) -> Result<Vec<Rational>> {
    let mut pinned = vec![false; weights.len()];
    loop {
        let pinned_count = pinned.iter().filter(|value| **value).count();
        let pinned_total =
            minimum.checked_mul(Rational::from_int(i64::try_from(pinned_count).unwrap_or(0)))?;
        let free = duration.checked_sub(pinned_total)?;
        let free_weight: usize =
            weights.iter().zip(&pinned).filter(|(_, pin)| !**pin).map(|(weight, _)| weight).sum();
        let free_weight = Rational::from_int(i64::try_from(free_weight.max(1)).unwrap_or(1));
        let mut shares = Vec::with_capacity(weights.len());
        let mut newly_pinned = false;
        for (index, weight) in weights.iter().enumerate() {
            if pinned[index] {
                shares.push(minimum);
                continue;
            }
            let weight = Rational::from_int(i64::try_from(*weight).unwrap_or(i64::MAX));
            let share = free.checked_mul(weight)?.checked_div(free_weight)?;
            if share < minimum {
                pinned[index] = true;
                newly_pinned = true;
            }
            shares.push(share);
        }
        if !newly_pinned {
            return Ok(shares);
        }
    }
}

/// Distributes a source cue's interval across its already-wrapped texts.
///
/// Every part stays inside the source cue's own interval `[start, end]`:
/// parts get time proportional to their visible characters, at least the
/// minimum duration each, with the minimum gap between them. A part never
/// starts at or after the next source cue. When the interval is too short
/// for that many parts of the minimum duration, the cue is kept whole (with
/// all its lines) and `lint` reports it, instead of creating flash cues
/// shorter than the minimum duration.
fn regroup_texts(
    cue: &PlainCue,
    texts: Vec<String>,
    limit: Option<Time>,
    options: &ReflowOptions,
) -> Result<Vec<PlainCue>> {
    let count = texts.len();
    if count == 0 {
        return Ok(Vec::new());
    }
    if count == 1 {
        let text = texts.into_iter().next().unwrap_or_default();
        return Ok(vec![place_single(cue, text, limit, options)?]);
    }

    let parts = Rational::from_int(i64::try_from(count).unwrap_or(i64::MAX));
    let gaps = Rational::from_int(i64::try_from(count - 1).unwrap_or(i64::MAX));
    // Whole milliseconds, so the serialised parts keep the minimum.
    let minimum = ceil_millis(options.min_duration)?.as_rational();
    let gap = options.min_gap.as_rational();
    let duration = cue.end.as_rational().checked_sub(cue.start.as_rational())?;
    let available = duration.checked_sub(gap.checked_mul(gaps)?)?;
    if available < minimum.checked_mul(parts)? {
        let separator = if options.max_lines == 1 { " " } else { "\n" };
        return Ok(vec![place_single(cue, texts.join(separator), limit, options)?]);
    }

    let weights: Vec<usize> = texts.iter().map(|text| visible_char_count(text).max(1)).collect();
    let shares = proportional_shares(available, &weights, minimum)?;
    let mut result = Vec::with_capacity(count);
    let mut start = cue.start;
    for (index, (text, share)) in texts.into_iter().zip(shares).enumerate() {
        let end = if index + 1 == count {
            cue.end
        } else {
            // Round down to the millisecond grid: the share is at least the
            // whole-millisecond minimum and the last part absorbs the
            // remainder, so no part drops below the minimum.
            floor_millis(time_add(start, share)?)
        };
        result.push(PlainCue { start, end, text, ..cue.clone() });
        start = time_add(end, gap)?;
    }
    Ok(result)
}

/// Sorts cues chronologically and restores the minimum gap by pulling the
/// earlier cue's end back. Unlike `ops::sort_and_fix_gaps` this never moves a
/// later cue's start, which is the core of the CPS-desync finding.
fn sort_and_fix_gaps_in_place(cues: &mut [PlainCue], min_gap: Time) -> Result<()> {
    cues.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.end.cmp(&b.end)));
    let gap = min_gap.as_rational();
    for cue in cues.iter_mut() {
        if cue.end <= cue.start {
            cue.end = time_add(cue.start, gap)?;
        }
    }
    for index in 0..cues.len().saturating_sub(1) {
        let latest_end = cues[index + 1].start.as_rational().checked_sub(gap)?;
        if cues[index].end.as_rational() > latest_end {
            cues[index].end = Time::from_rational_seconds(latest_end);
        }
        if cues[index].end <= cues[index].start {
            cues[index].end = Time::from_millis(cues[index].start.as_millis().num() + 1);
        }
        // If the previous cue had no room to shrink, nudge the following cues
        // by the few milliseconds still needed. This is a gap repair, never a
        // CPS-driven shift of seconds.
        let required_start = time_add(cues[index].end, gap)?;
        if cues[index + 1].start < required_start {
            let shift =
                required_start.as_rational().checked_sub(cues[index + 1].start.as_rational())?;
            for following in cues.iter_mut().skip(index + 1) {
                following.start = time_add(following.start, shift)?;
                following.end = time_add(following.end, shift)?;
            }
        }
    }
    Ok(())
}

/// Reflows cues in place: splits long events across time, wraps each piece by
/// the preset's linguistic rules and extends timings up to (but never past)
/// the gap before the following source cue.
pub fn reflow(cues: &mut Vec<PlainCue>, options: &ReflowOptions) -> Result<()> {
    sort_and_fix_gaps_in_place(cues, options.min_gap)?;

    // Serialisation uses millisecond precision. Quantise every timestamp up
    // to a whole millisecond, then restore the minimum gap on that exact grid.
    for cue in cues.iter_mut() {
        cue.start = ceil_millis(cue.start)?;
        cue.end = ceil_millis(cue.end)?;
        if cue.end <= cue.start {
            cue.end = Time::from_millis(cue.start.as_millis().num() + 1);
        }
    }
    sort_and_fix_gaps_in_place(cues, options.min_gap)?;

    // Absolute end limit per source cue: next source start minus one gap.
    // Collected before any splitting so later source cues are never moved.
    let limits = cues
        .iter()
        .enumerate()
        .map(|(index, _cue)| -> Result<Option<Time>> {
            if index + 1 < cues.len() {
                let start = cues[index + 1]
                    .start
                    .as_rational()
                    .checked_sub(options.min_gap.as_rational())?;
                Ok(Some(Time::from_rational_seconds(start)))
            } else {
                Ok(None)
            }
        })
        .collect::<Result<Vec<_>>>()?;

    let max_duration = options.max_duration.as_rational();
    let mut result = Vec::new();
    for (cue, limit) in cues.iter().zip(limits) {
        let duration = cue.end.as_rational().checked_sub(cue.start.as_rational())?;
        let groups_needed = if max_duration > Rational::ZERO && duration > max_duration {
            let ratio = duration.checked_div(max_duration)?;
            // Item 11: ceil(num / den) in i128; den may exceed i64::MAX.
            let groups = -(-i128::from(ratio.num())).div_euclid(i128::from(ratio.den()));
            i64::try_from(groups.max(1)).unwrap_or(i64::MAX)
        } else {
            1
        };

        let pages = page_pieces(tokenize(&cue.text), options.words_per_page);
        let mut lines = Vec::new();
        for page in pages {
            for chunk in chunk_pieces(page, usize::try_from(groups_needed).unwrap_or(usize::MAX)) {
                lines.extend(pack_lines(&chunk, options.max_chars_per_line));
            }
        }
        let texts = group_texts(lines, options.max_lines);
        result.extend(regroup_texts(cue, texts, limit, options)?);
    }
    *cues = result;
    // Sub-cues are appended in source order. In physically over-dense inputs
    // a sub-cue can be pushed past the following source cue's start; sorting
    // keeps the document in a valid, monotonic timeline for every writer.
    cues.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.end.cmp(&b.end)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{visible_text, word_tokens};
    use crate::time::Time;

    fn cue(start: i64, end: i64, text: &str) -> PlainCue {
        PlainCue::new(Time::from_millis(start), Time::from_millis(end), text.to_owned())
    }

    fn options(preset: Preset) -> ReflowOptions {
        ReflowOptions::new(preset, FrameRate::FPS_24).unwrap()
    }

    #[test]
    fn ceil_millis_handles_denominators_above_i64_max() {
        // Item 11 (2026-12 plan): a millisecond value with a denominator of
        // 2^63 + 1 (> i64::MAX) used to be cast to a negative i64. By hand:
        // 1 / (2^63 + 1) s is 1000 / (2^63 + 1) ms, a tiny positive time, so ceil is 1 ms; its
        // negation ceils to 0 ms.
        let den = (1_u64 << 63) + 1;
        let tiny = Time::from_rational_seconds(Rational::new(1, den).unwrap());
        assert_eq!(ceil_millis(tiny).unwrap(), Time::from_millis(1));
        assert_eq!(floor_millis(tiny), Time::ZERO);
        let negative = Time::from_rational_seconds(Rational::new(-1, den).unwrap());
        assert_eq!(ceil_millis(negative).unwrap(), Time::ZERO);
        assert_eq!(floor_millis(negative), Time::from_millis(-1));
    }

    #[test]
    fn preset_uses_exact_published_values() {
        let adult = options(Preset::NetflixPtBr);
        assert_eq!(adult.max_chars_per_line, 42);
        assert_eq!(adult.max_lines, 2);
        assert_eq!(adult.max_cps, Rational::new(17, 1).unwrap());
        assert_eq!(adult.min_duration, Time::from_rational_seconds(Rational::new(5, 6).unwrap()));
        assert_eq!(adult.max_duration, Time::from_rational_seconds(Rational::from_int(7)));
        assert_eq!(adult.min_gap, Time::from_millis(84));

        let children = options(Preset::NetflixPtBrChildren);
        assert_eq!(children.max_cps, Rational::new(13, 1).unwrap());

        let shorts = options(Preset::Shorts);
        assert_eq!(shorts.max_lines, 1);
        assert_eq!(shorts.words_per_page, 4);
        assert!(Preset::parse("netflix-ptbr").is_ok());
        assert!(Preset::parse("bogus").is_err());
    }

    #[test]
    fn wraps_after_punctuation_and_before_preposition() {
        let text = "Eu queria falar com vocês. Sobre isso, amanhã.";
        let pieces = tokenize(text);
        let lines = wrap_lines(&pieces, 42);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines.join(" "), text);
        assert!(lines.iter().all(|line| visible_char_count(line) <= 42));
        // The break lands after the full stop rather than inside "com vocês".
        assert!(lines[0].ends_with('.'));
    }

    #[test]
    fn never_splits_article_from_noun_when_alternative_exists() {
        let text = "Ela viu o filme ontem e gostou muito";
        let pieces = tokenize(text);
        let lines = wrap_lines(&pieces, 20);
        assert_eq!(lines.len(), 2);
        assert!(!lines[0].trim_end().ends_with("o"));
        assert!(!lines[1].starts_with("filme"));
    }

    #[test]
    fn reflow_preserves_words_and_enforces_limits() {
        let mut cues = vec![
            cue(
                2_000,
                2_500,
                "Muitos acreditam que só encontramos um amor verdadeiro em nossas vidas.",
            ),
            cue(2_550, 2_800, "O amor é uma boa razão para que tudo fracasse."),
        ];
        let before: Vec<String> = cues.iter().flat_map(|cue| word_tokens(&cue.text)).collect();
        let config = options(Preset::NetflixPtBr);
        reflow(&mut cues, &config).unwrap();
        let after: Vec<String> = cues.iter().flat_map(|cue| word_tokens(&cue.text)).collect();
        assert_eq!(before, after);

        let lint_config = LintConfig::netflix_ptbr(FrameRate::FPS_24, false).unwrap();
        let report = crate::lint::LintReport::new(&cues, &lint_config);
        // Review finding 5: this assertion used to require zero CPS violations,
        // which was only achievable by shifting every later cue forward (the
        // 4th cue moved from 10 s to 19 s) and desynchronising the file. CPS
        // extension now stops at the available gap and lint reports any
        // residual violation instead. Layout and timing invariants remain hard.
        assert!(!report.issues.iter().any(|item| item.rule == crate::lint::LintRule::LineLength));
        assert!(!report.issues.iter().any(|item| item.rule == crate::lint::LintRule::TooManyLines));
        assert!(!report.issues.iter().any(|item| item.rule == crate::lint::LintRule::Overlap));
        assert!(!report.issues.iter().any(|item| item.rule == crate::lint::LintRule::Gap));
    }

    #[test]
    fn shorts_pages_limit_words_per_page() {
        let mut cues = vec![cue(1_000, 6_000, "um dois três quatro cinco seis sete oito")];
        reflow(&mut cues, &options(Preset::Shorts)).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(word_tokens(&cues[0].text), ["um", "dois", "três", "quatro"]);
        assert_eq!(word_tokens(&cues[1].text), ["cinco", "seis", "sete", "oito"]);
        assert!(cues.iter().all(|cue| !cue.text.contains('\n')));
    }

    #[test]
    fn markup_survives_wrapping() {
        let text = "<i>Primeira frase com ênfase.</i> Segunda parte bem longa aqui.";
        let pieces = tokenize(text);
        let lines = wrap_lines(&pieces, 42);
        assert_eq!(lines.join(" "), text);
        assert!(lines[0].contains("<i>"));
        assert_eq!(visible_text(&lines.join(" ")), visible_text(text));
    }
}
