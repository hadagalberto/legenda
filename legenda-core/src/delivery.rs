//! Delivery formats built on the neutral cue model: TTML (IMSC 1.1 Text
//! Profile) for Netflix-style timed-text delivery, YouTube's SBV, and LRC
//! lyrics.
//!
//! Unlike SRT, WebVTT and ASS these formats are not edited in place: they are
//! read into [`PlainCue`]s and written from them.
//!
//! | Format | Read | Write | Kept |
//! | --- | --- | --- | --- |
//! | TTML / IMSC 1.1 | basic `<p begin end>` / `dur`, `<br/>`, italic/bold/underline spans | yes | timing, line breaks, `<i>`/`<b>`/`<u>`, top/bottom position, speaker (`ttm:agent`) |
//! | SBV | yes | yes | timing and plain text (markup is removed) |
//! | LRC | no | yes | start times in centiseconds, one line per cue |

use crate::error::{parse_error, Result};
use crate::model::PlainCue;
use crate::ops::visible_text;
use crate::text_util::{clean_lines, normalize_newlines, split_blocks_with_lines, tag_at};
use crate::time::{Rational, Time};

/// A format handled through plain cues only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryFormat {
    Ttml,
    Sbv,
    Lrc,
}

impl DeliveryFormat {
    pub const ALL: [Self; 3] = [Self::Ttml, Self::Sbv, Self::Lrc];

    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "ttml" | "dfxp" | "imsc" | "xml" => Some(Self::Ttml),
            "sbv" => Some(Self::Sbv),
            "lrc" => Some(Self::Lrc),
            _ => None,
        }
    }

    pub fn from_extension(path: impl AsRef<std::path::Path>) -> Option<Self> {
        Self::from_name(path.as_ref().extension()?.to_str()?)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ttml => "ttml",
            Self::Sbv => "sbv",
            Self::Lrc => "lrc",
        }
    }

    /// Parses `text` into cues. LRC is write-only.
    pub fn parse(self, text: &str) -> Result<Vec<PlainCue>> {
        match self {
            Self::Ttml => parse_ttml(text),
            Self::Sbv => parse_sbv(text),
            Self::Lrc => Err(parse_error("LRC", "LRC is supported as an output format only")),
        }
    }

    /// Writes `cues`. `language` is the BCP 47 tag for TTML's `xml:lang`.
    pub fn write(self, cues: &[PlainCue], language: &str) -> String {
        match self {
            Self::Ttml => write_ttml(cues, language),
            Self::Sbv => write_sbv(cues),
            Self::Lrc => write_lrc(cues),
        }
    }
}

fn millis(time: Time) -> i64 {
    time.as_millis().round().max(0)
}

// ---------------------------------------------------------------------------
// TTML / IMSC 1.1 Text Profile
// ---------------------------------------------------------------------------

/// The IMSC 1.1 Text Profile designator.
pub const IMSC1_1_TEXT_PROFILE: &str = "http://www.w3.org/ns/ttml/profile/imsc1.1/text";

const TT_NS: &str = "http://www.w3.org/ns/ttml";
const TTP_NS: &str = "http://www.w3.org/ns/ttml#parameter";
const TTS_NS: &str = "http://www.w3.org/ns/ttml#styling";
const TTM_NS: &str = "http://www.w3.org/ns/ttml#metadata";

/// The TTML namespace and the ones older drafts used. `.dfxp` files written
/// before the 2010 Recommendation still carry the latter.
const TT_NAMESPACES: [&str; 4] = [
    TT_NS,
    "http://www.w3.org/2006/10/ttaf1",
    "http://www.w3.org/2006/04/ttaf1",
    "http://www.w3.org/2004/11/ttaf1",
];

fn is_tt_element(node: roxmltree::Node, name: &str) -> bool {
    node.tag_name().name() == name
        && node.tag_name().namespace().is_some_and(|uri| TT_NAMESPACES.contains(&uri))
}

/// The attribute `name` from the TTML vocabulary `fragment` (`parameter`,
/// `styling`, `metadata`), in the current namespace or an older one. The
/// drafts also used `#style` for `#styling`.
fn tt_attribute<'a>(node: roxmltree::Node<'a, '_>, fragment: &str, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| {
            attribute.name() == name
                && attribute.namespace().and_then(|uri| uri.split_once('#')).is_some_and(
                    |(base, found)| {
                        TT_NAMESPACES.contains(&base)
                            && (found == fragment || (found == "style" && fragment == "styling"))
                    },
                )
        })
        .map(|attribute| attribute.value())
}

/// `HH:MM:SS.mmm`, a TTML clock time with a fraction.
fn ttml_clock(time: Time) -> String {
    let ms = millis(time);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

/// Escapes `text` for XML content and attributes. Characters that XML 1.0
/// forbids even as references (most control characters) are dropped.
fn escape_xml(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\t' | '\n' | '\r' => output.push(character),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => output.push(character),
        }
    }
    output
}

/// Neutral cue text to TTML content: `<i>`, `<b>` and `<u>` become styled
/// spans, a newline becomes `<br/>`, any other tag is dropped and literal
/// characters are escaped.
///
/// The result is always well formed. A tag left open (`{\i1}` in ASS lasts to
/// the end of the line without a closing tag) is closed at the end, a stray
/// closing tag is ignored, and overlapping tags (`<b><i></b></i>`) are closed
/// and reopened so each keeps its extent.
fn ttml_content(text: &str) -> String {
    fn open(output: &mut String, tag: char) {
        output.push_str(match tag {
            'i' => r#"<span tts:fontStyle="italic">"#,
            'b' => r#"<span tts:fontWeight="bold">"#,
            _ => r#"<span tts:textDecoration="underline">"#,
        });
    }

    let mut output = String::new();
    let mut stack: Vec<char> = Vec::new();
    let mut rest = text;
    while let Some(position) = rest.find('<') {
        output.push_str(&escape_xml(&rest[..position]).replace('\n', "<br/>"));
        rest = &rest[position..];
        let Some(tag) = tag_at(rest) else {
            output.push_str("&lt;");
            rest = &rest[1..];
            continue;
        };
        let style = match tag.name {
            "i" | "I" => Some('i'),
            "b" | "B" => Some('b'),
            "u" | "U" => Some('u'),
            _ => None,
        };
        match style {
            Some(style) if !tag.closing => {
                open(&mut output, style);
                stack.push(style);
            }
            Some(style) => {
                if let Some(depth) = stack.iter().rposition(|&opened| opened == style) {
                    output.push_str(&"</span>".repeat(stack.len() - depth));
                    stack.remove(depth);
                    for &reopened in &stack[depth..] {
                        open(&mut output, reopened);
                    }
                }
            }
            None => {}
        }
        rest = &rest[tag.length..];
    }
    output.push_str(&escape_xml(rest).replace('\n', "<br/>"));
    output.push_str(&"</span>".repeat(stack.len()));
    output
}

fn write_ttml(cues: &[PlainCue], language: &str) -> String {
    let mut output = String::new();
    output.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    output.push_str(&format!(
        "<tt xmlns=\"{TT_NS}\" xmlns:ttp=\"{TTP_NS}\" xmlns:tts=\"{TTS_NS}\" \
         xmlns:ttm=\"{TTM_NS}\" xml:lang=\"{}\" ttp:timeBase=\"media\" \
         ttp:profile=\"{IMSC1_1_TEXT_PROFILE}\" ttp:contentProfiles=\"{IMSC1_1_TEXT_PROFILE}\">\n",
        escape_xml(language)
    ));
    output.push_str(
        "  <head>\n    <styling>\n      <style xml:id=\"default\" tts:textAlign=\"center\" \
         tts:fontFamily=\"proportionalSansSerif\" tts:fontSize=\"100%\" tts:color=\"white\"/>\n    \
         </styling>\n    <layout>\n      <region xml:id=\"bottom\" tts:origin=\"10% 10%\" \
         tts:extent=\"80% 80%\" tts:displayAlign=\"after\"/>\n      <region xml:id=\"top\" \
         tts:origin=\"10% 10%\" tts:extent=\"80% 80%\" tts:displayAlign=\"before\"/>\n    \
         </layout>\n  </head>\n  <body style=\"default\">\n    <div>\n",
    );
    for cue in cues {
        let region = match cue.alignment {
            Some(7..=9) => "top",
            _ => "bottom",
        };
        let agent = cue
            .speaker
            .as_deref()
            .map(|speaker| format!(" ttm:role=\"caption\" ttm:agent=\"{}\"", escape_xml(speaker)))
            .unwrap_or_default();
        output.push_str(&format!(
            "      <p begin=\"{}\" end=\"{}\" region=\"{region}\"{agent}>{}</p>\n",
            ttml_clock(cue.start),
            ttml_clock(cue.end),
            ttml_content(&cue.text)
        ));
    }
    output.push_str("    </div>\n  </body>\n</tt>\n");
    output
}

/// Timing parameters from the root `tt` element.
struct TimeParameters {
    frame_rate: Rational,
    tick_rate: Rational,
}

/// Parses a TTML time expression: clock time `HH:MM:SS(.fff)` or
/// `HH:MM:SS:FF(.sub)`, or an offset time `N(.n)(h|m|s|ms|f|t)`.
fn parse_ttml_time(input: &str, parameters: &TimeParameters) -> Result<Time> {
    let input = input.trim();
    let invalid = || parse_error("TTML", format!("invalid time expression {input:?}"));
    let decimal = |text: &str| -> Result<Rational> {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        if !fraction.bytes().all(|b| b.is_ascii_digit()) || fraction.len() > 9 {
            return Err(invalid());
        }
        let digits = format!("{whole}{fraction}");
        let numerator: i64 = digits.parse().map_err(|_| invalid())?;
        Rational::new(numerator, 10u64.pow(u32::try_from(fraction.len()).map_err(|_| invalid())?))
    };
    if input.contains(':') {
        let parts: Vec<&str> = input.split(':').collect();
        let (hours, minutes, seconds, frames) = match parts.as_slice() {
            [h, m, s] => (*h, *m, *s, None),
            [h, m, s, f] => (*h, *m, *s, Some(*f)),
            _ => return Err(invalid()),
        };
        let mut total = decimal(hours)?
            .checked_mul(Rational::from_int(3_600))?
            .checked_add(decimal(minutes)?.checked_mul(Rational::from_int(60))?)?
            .checked_add(decimal(seconds)?)?;
        if let Some(frames) = frames {
            total = total.checked_add(decimal(frames)?.checked_div(parameters.frame_rate)?)?;
        }
        return Ok(Time::from_rational_seconds(total));
    }
    let split = input.find(|c: char| c.is_ascii_alphabetic()).ok_or_else(invalid)?;
    let (number, metric) = input.split_at(split);
    let value = decimal(number)?;
    let seconds = match metric {
        "h" => value.checked_mul(Rational::from_int(3_600))?,
        "m" => value.checked_mul(Rational::from_int(60))?,
        "s" => value,
        "ms" => value.checked_div(Rational::from_int(1_000))?,
        "f" => value.checked_div(parameters.frame_rate)?,
        "t" => value.checked_div(parameters.tick_rate)?,
        _ => return Err(invalid()),
    };
    Ok(Time::from_rational_seconds(seconds))
}

/// Collects the text of a `p` (or nested span) as neutral markup.
fn ttml_text(node: roxmltree::Node, output: &mut String) {
    for child in node.children() {
        if child.is_text() {
            // XML whitespace inside a paragraph collapses like HTML's.
            let text = child.text().unwrap_or_default();
            let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let leading = text.starts_with(char::is_whitespace) && !output.ends_with(['\n', ' ']);
            let trailing = text.ends_with(char::is_whitespace) && !collapsed.is_empty();
            if leading && !output.is_empty() {
                output.push(' ');
            }
            output.push_str(&collapsed);
            if trailing {
                output.push(' ');
            }
        } else if child.is_element() {
            match child.tag_name().name() {
                "br" => {
                    let trimmed = output.trim_end_matches(' ').len();
                    output.truncate(trimmed);
                    output.push('\n');
                }
                "span" => {
                    let style = |name: &str| tt_attribute(child, "styling", name);
                    let mut tags = Vec::new();
                    if style("fontStyle") == Some("italic") {
                        tags.push("i");
                    }
                    if style("fontWeight") == Some("bold") {
                        tags.push("b");
                    }
                    if style("textDecoration") == Some("underline") {
                        tags.push("u");
                    }
                    for tag in &tags {
                        output.push_str(&format!("<{tag}>"));
                    }
                    ttml_text(child, output);
                    for tag in tags.iter().rev() {
                        output.push_str(&format!("</{tag}>"));
                    }
                }
                _ => ttml_text(child, output),
            }
        }
    }
}

/// Reads basic TTML: every `p` with `begin` and `end` (or `dur`), with
/// times inherited from enclosing `body`/`div` `begin` offsets. Styles,
/// regions other than a top/bottom guess and animation are ignored.
pub fn parse_ttml(text: &str) -> Result<Vec<PlainCue>> {
    let normalised = normalize_newlines(text);
    let document = roxmltree::Document::parse(&normalised)
        .map_err(|error| parse_error("TTML", format!("not well-formed XML: {error}")))?;
    let root = document.root_element();
    if root.tag_name().name() != "tt" {
        return Err(parse_error("TTML", "the root element is not <tt>"));
    }
    if !is_tt_element(root, "tt") {
        let namespace = root.tag_name().namespace().unwrap_or("none");
        return Err(parse_error("TTML", format!("unsupported namespace on <tt>: {namespace}")));
    }
    let rate = |name: &str, default: i64| -> Result<Rational> {
        match tt_attribute(root, "parameter", name) {
            Some(value) => {
                let parsed: i64 = value
                    .trim()
                    .parse()
                    .map_err(|_| parse_error("TTML", format!("invalid ttp:{name} {value:?}")))?;
                Ok(Rational::from_int(parsed.max(1)))
            }
            None => Ok(Rational::from_int(default)),
        }
    };
    let mut frame_rate = rate("frameRate", 30)?;
    if let Some(multiplier) = tt_attribute(root, "parameter", "frameRateMultiplier") {
        let mut parts = multiplier.split_whitespace().map(str::parse::<i64>);
        if let (Some(Ok(num)), Some(Ok(den))) = (parts.next(), parts.next()) {
            if num > 0 && den > 0 {
                frame_rate = frame_rate.checked_mul(Rational::new(num, den.unsigned_abs())?)?;
            }
        }
    }
    // TTML1 6.2.10: without ttp:tickRate a tick is a sub-frame when a frame
    // rate is given, and one second otherwise.
    let default_tick_rate = if tt_attribute(root, "parameter", "frameRate").is_some() {
        frame_rate.checked_mul(rate("subFrameRate", 1)?)?
    } else {
        Rational::from_int(1)
    };
    let tick_rate = match tt_attribute(root, "parameter", "tickRate") {
        Some(_) => rate("tickRate", 1)?,
        None => default_tick_rate,
    };
    let parameters = TimeParameters { frame_rate, tick_rate };

    let mut regions_top = std::collections::HashSet::new();
    for region in root.descendants().filter(|node| is_tt_element(*node, "region")) {
        if tt_attribute(region, "styling", "displayAlign") == Some("before") {
            if let Some(id) = region.attribute(("http://www.w3.org/XML/1998/namespace", "id")) {
                regions_top.insert(id.to_owned());
            }
        }
    }

    let mut cues = Vec::new();
    for paragraph in root.descendants().filter(|node| is_tt_element(*node, "p")) {
        // Begin times of enclosing elements accumulate (TTML time containment).
        let mut base = Rational::ZERO;
        for ancestor in paragraph.ancestors().skip(1) {
            if let Some(begin) = ancestor.attribute("begin") {
                base = base.checked_add(parse_ttml_time(begin, &parameters)?.as_rational())?;
            }
        }
        let Some(begin) = paragraph.attribute("begin") else {
            continue;
        };
        let start = base.checked_add(parse_ttml_time(begin, &parameters)?.as_rational())?;
        let end = match (paragraph.attribute("end"), paragraph.attribute("dur")) {
            (Some(end), _) => base.checked_add(parse_ttml_time(end, &parameters)?.as_rational())?,
            (None, Some(duration)) => {
                start.checked_add(parse_ttml_time(duration, &parameters)?.as_rational())?
            }
            (None, None) => continue,
        };
        let mut text = String::new();
        ttml_text(paragraph, &mut text);
        let text = text.lines().map(str::trim).collect::<Vec<_>>().join("\n");
        let mut cue = PlainCue::new(
            Time::from_rational_seconds(start),
            Time::from_rational_seconds(end),
            text.trim().to_owned(),
        );
        if paragraph.attribute("region").is_some_and(|region| regions_top.contains(region)) {
            cue.alignment = Some(8);
        }
        cue.speaker = tt_attribute(paragraph, "metadata", "agent").map(str::to_owned);
        cues.push(cue);
    }
    Ok(cues)
}

// ---------------------------------------------------------------------------
// SBV (YouTube)
// ---------------------------------------------------------------------------

/// `H:MM:SS.mmm`, with an unpadded hour as YouTube writes it.
fn sbv_time(time: Time) -> String {
    let ms = millis(time);
    format!("{}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1_000 % 60, ms % 1_000)
}

fn write_sbv(cues: &[PlainCue]) -> String {
    cues.iter()
        .map(|cue| {
            let text: Vec<String> = cue
                .text
                .lines()
                .map(|line| visible_text(line).trim().to_owned())
                .filter(|line| !line.is_empty())
                .collect();
            format!("{},{}\n{}\n", sbv_time(cue.start), sbv_time(cue.end), text.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_sbv_time(text: &str) -> Result<Time> {
    let invalid = || parse_error("SBV", format!("invalid timestamp {:?}", text.trim()));
    let (clock, fraction) = text.trim().split_once('.').ok_or_else(invalid)?;
    let parts: Vec<i64> = clock
        .split(':')
        .map(|part| part.parse::<i64>().map_err(|_| invalid()))
        .collect::<Result<_>>()?;
    let (hours, minutes, seconds) = match parts.as_slice() {
        [h, m, s] => (*h, *m, *s),
        [m, s] => (0, *m, *s),
        _ => return Err(invalid()),
    };
    if minutes > 59 || seconds > 59 || fraction.is_empty() || fraction.len() > 3 {
        return Err(invalid());
    }
    let fraction_ms: i64 = format!("{fraction:0<3}").parse().map_err(|_| invalid())?;
    Ok(Time::from_millis(((hours * 60 + minutes) * 60 + seconds) * 1_000 + fraction_ms))
}

/// Reads SBV: blocks separated by blank lines, each starting with
/// `start,end` (`H:MM:SS.mmm`), followed by the text lines.
pub fn parse_sbv(text: &str) -> Result<Vec<PlainCue>> {
    let normalised = normalize_newlines(text);
    let mut cues = Vec::new();
    for (line_number, block) in split_blocks_with_lines(&normalised) {
        let lines = clean_lines(&block);
        let (start, end) = lines[0].split_once(',').ok_or_else(|| {
            parse_error("SBV", format!("line {line_number}: expected `start,end` timing"))
        })?;
        cues.push(PlainCue::new(
            parse_sbv_time(start)?,
            parse_sbv_time(end)?,
            lines[1..].join("\n"),
        ));
    }
    Ok(cues)
}

// ---------------------------------------------------------------------------
// LRC
// ---------------------------------------------------------------------------

/// A time in whole centiseconds, rounded to the nearest one.
fn centiseconds(time: Time) -> i64 {
    (millis(time) + 5) / 10
}

/// `[mm:ss.xx]` in centiseconds; minutes are not wrapped into hours (LRC
/// has no hour field).
fn lrc_stamp(time: Time) -> String {
    let centiseconds = centiseconds(time);
    format!(
        "[{:02}:{:02}.{:02}]",
        centiseconds / 6_000,
        centiseconds / 100 % 60,
        centiseconds % 100
    )
}

/// Writes one `[mm:ss.xx]text` line per cue, with the cue's lines joined by a
/// space. When the next cue starts after this one ends, an empty timestamped
/// line clears the lyric at the cue's end; lines stay in time order.
fn write_lrc(cues: &[PlainCue]) -> String {
    let mut output = String::new();
    for (index, cue) in cues.iter().enumerate() {
        let text: Vec<String> = cue
            .text
            .lines()
            .map(|line| visible_text(line).trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        output.push_str(&format!("{}{}\n", lrc_stamp(cue.start), text.join(" ")));
        let next_start = cues.get(index + 1).map(|next| next.start);
        if next_start.is_none_or(|start| centiseconds(start) > centiseconds(cue.end)) {
            output.push_str(&format!("{}\n", lrc_stamp(cue.end)));
        }
    }
    output
}
