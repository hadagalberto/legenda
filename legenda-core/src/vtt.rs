//! Tolerant WebVTT parser and strict writer.
//!
//! NOTE and STYLE blocks are kept as raw text in document order, so they
//! survive a parse -> write -> parse round trip unchanged.

use crate::error::{parse_error, Result};
use crate::model::ParseOptions;
use crate::srt::skip_block;
use crate::text_util::{
    clean_lines, normalize_newlines, push_cue_text, split_blocks_with_lines, split_joined_cues,
};
use crate::time::Time;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VttCue {
    pub id: Option<String>,
    pub start: Time,
    pub end: Time,
    /// Raw cue settings, e.g. `line:0 position:50% align:middle`.
    pub settings: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VttBlock {
    Cue(VttCue),
    /// A NOTE or STYLE block, preserved verbatim.
    Raw(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebVttDocument {
    /// The `WEBVTT` marker line plus any following header lines.
    pub header: Vec<String>,
    pub blocks: Vec<VttBlock>,
}

impl Default for WebVttDocument {
    fn default() -> Self {
        Self { header: vec!["WEBVTT".to_owned()], blocks: Vec::new() }
    }
}

/// Parses WebVTT text with the default, tolerant [`ParseOptions`]: a cue
/// whose timing line cannot be parsed is discarded with a warning, as the
/// WebVTT parsing algorithm does, unless no cue survives.
pub fn parse(input: &str) -> Result<WebVttDocument> {
    parse_with(input, ParseOptions::default())
}

/// Parses WebVTT text. With `options.strict` an unparseable timing line is
/// an error; otherwise that cue is skipped with a warning.
pub fn parse_with(input: &str, options: ParseOptions) -> Result<WebVttDocument> {
    let normalised = normalize_newlines(input);
    let mut lines = normalised.lines().peekable();

    let first = lines.next().ok_or_else(|| parse_error("WebVTT", "empty document"))?;
    let first = first.trim_end();
    if first.trim_start().get(..6) != Some("WEBVTT") {
        return Err(parse_error("WebVTT", "document must start with the WEBVTT marker"));
    }

    let mut header = vec![first.to_owned()];
    // Lines consumed so far, to report document line numbers in warnings.
    let mut consumed = 1;
    // A timing line ends the header even without a blank line before it
    // (WebVTT parser algorithm, "collect a WebVTT block" with *in header*).
    while let Some(line) = lines.next_if(|line| !is_timing_line(line)) {
        consumed += 1;
        if line.trim().is_empty() {
            break;
        }
        header.push(line.trim_end().to_owned());
    }

    let remaining: String = lines.collect::<Vec<_>>().join("\n");
    let mut blocks = Vec::new();
    let mut first_error = None;
    let mut timed_blocks = 0;
    // A second timing line in a block starts a new cue (same algorithm).
    let joined = split_joined_cues(split_blocks_with_lines(&remaining), is_timing_line, false);
    for (block_number, (line_number, block)) in joined.into_iter().enumerate() {
        let cleaned = clean_lines(&block);
        match parse_block(&cleaned) {
            Ok(parsed) => {
                timed_blocks += usize::from(matches!(parsed, VttBlock::Cue(_)));
                blocks.push(parsed);
            }
            Err(error) => {
                let timing_line = cleaned.iter().position(|line| line.contains("-->")).unwrap_or(0);
                let message = format!(
                    "skipped block {} (line {}): unparseable timing line ({error})",
                    block_number + 1,
                    consumed + line_number + timing_line
                );
                skip_block(&options, &mut first_error, error, message)?;
            }
        }
    }
    if timed_blocks == 0 {
        if let Some(error) = first_error {
            return Err(error);
        }
    }

    Ok(WebVttDocument { header, blocks })
}

/// Whether `line` is a complete, valid cue timing line.
fn is_timing_line(line: &str) -> bool {
    line.contains("-->") && matches!(parse_block(&[line.to_owned()]), Ok(VttBlock::Cue(_)))
}

fn parse_block(lines: &[String]) -> Result<VttBlock> {
    let Some(timestamp_index) = lines.iter().position(|line| line.contains("-->")) else {
        return Ok(VttBlock::Raw(lines.join("\n")));
    };

    let id = if timestamp_index > 0 { Some(lines[..timestamp_index].join("\n")) } else { None };

    let line = &lines[timestamp_index];
    let (start_text, rest) =
        line.split_once("-->").ok_or_else(|| parse_error("WebVTT", "cue has no '-->'"))?;
    let rest = rest.trim();
    let (end_text, settings) = match rest.find(char::is_whitespace) {
        Some(position) => (&rest[..position], rest[position..].trim().to_owned()),
        None => (rest, String::new()),
    };
    if end_text.is_empty() {
        return Err(parse_error("WebVTT", "cue has no end time"));
    }

    Ok(VttBlock::Cue(VttCue {
        id,
        start: Time::parse_vtt(start_text)?,
        end: Time::parse_vtt(end_text)?,
        settings,
        text: lines[timestamp_index + 1..].join("\n"),
    }))
}

/// Decodes WebVTT character references in cue text: the named references
/// `&amp;`, `&lt;`, `&gt;`, `&lrm;`, `&rlm;` and `&nbsp;`, and numeric
/// `&#NN;` / `&#xHH;` references. Anything else, including a bare `&`, is
/// kept literally, as a WebVTT parser does.
pub fn decode_entities(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ampersand) = rest.find('&') {
        output.push_str(&rest[..ampersand]);
        let after = &rest[ampersand + 1..];
        let decoded = after.find(';').filter(|&end| end <= 10).and_then(|end| {
            let name = &after[..end];
            let character = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "lrm" => Some('\u{200e}'),
                "rlm" => Some('\u{200f}'),
                "nbsp" => Some('\u{a0}'),
                _ => {
                    let number = name.strip_prefix('#')?;
                    let value = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse::<u32>().ok()?,
                    };
                    char::from_u32(value)
                }
            };
            character.map(|character| (character, end))
        });
        match decoded {
            Some((character, end)) => {
                output.push(character);
                rest = &after[end + 1..];
            }
            None => {
                output.push('&');
                rest = after;
            }
        }
    }
    output.push_str(rest);
    output
}

/// Converts WebVTT cue text into neutral markup.
///
/// Returns the text and the speaker of the first `<v Name>` span. `<i>`,
/// `<b>` and `<u>` (with or without classes) become neutral tags and
/// SRT-style `<font>` tags are kept; `<v>`,
/// `<c>`, `<lang>`, `<ruby>`/`<rt>` and inline timestamps are dropped, as
/// they have no SRT/ASS equivalent; character references are decoded.
pub fn to_plain_text(text: &str) -> (String, Option<String>) {
    let mut output = String::with_capacity(text.len());
    let mut speaker = None;
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        output.push_str(&decode_entities(&rest[..open]));
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            // An unterminated tag runs to the end of the cue and is ignored.
            return (output, speaker);
        };
        let inner = &after[..close];
        rest = &after[close + 1..];
        if inline_timestamp(inner).is_some() {
            continue;
        }
        let (closing, body) = match inner.strip_prefix('/') {
            Some(body) => (true, body),
            None => (false, inner),
        };
        let name_end = body.find(|character: char| character == '.' || character.is_whitespace());
        let name = body[..name_end.unwrap_or(body.len())].to_ascii_lowercase();
        match name.as_str() {
            "i" | "b" | "u" => {
                output.push('<');
                if closing {
                    output.push('/');
                }
                output.push_str(&name);
                output.push('>');
            }
            // SRT-style colour tags written by `from_plain_text`.
            "font" => {
                output.push('<');
                output.push_str(inner);
                output.push('>');
            }
            "v" if !closing && speaker.is_none() => {
                // `<v.loud Roger Bingham>`: the annotation follows the first
                // whitespace, after any classes.
                let annotation = body
                    .find(char::is_whitespace)
                    .map(|position| decode_entities(body[position..].trim()))
                    .filter(|name| !name.is_empty());
                speaker = annotation;
            }
            _ => {}
        }
    }
    output.push_str(&decode_entities(rest));
    (output, speaker)
}

/// Converts neutral markup into WebVTT cue text.
///
/// `<i>`, `<b>`, `<u>` and SRT-style `<font>` tags are kept, and every other
/// `&`, `<` and `>` is escaped as the WebVTT spec requires for literal text.
pub fn from_plain_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find(['&', '<', '>']) {
        output.push_str(&rest[..position]);
        let character = rest.as_bytes()[position];
        let after = &rest[position + 1..];
        if character == b'<' {
            // `a < b > c` is literal text: no tag starts with a space.
            if let Some(close) = after.find('>').filter(|_| !after.starts_with(char::is_whitespace))
            {
                let tag = after[..close].trim().to_ascii_lowercase();
                let name = tag.split_whitespace().next().unwrap_or_default();
                match name {
                    "i" | "b" | "u" | "/i" | "/b" | "/u" => {
                        output.push('<');
                        output.push_str(name);
                        output.push('>');
                        rest = &after[close + 1..];
                        continue;
                    }
                    // Not WebVTT markup, but kept so that colours survive a
                    // round trip through WebVTT; a WebVTT parser ignores an
                    // unknown tag and still shows its text.
                    "font" | "/font" => {
                        output.push('<');
                        output.push_str(&after[..close]);
                        output.push('>');
                        rest = &after[close + 1..];
                        continue;
                    }
                    _ => {}
                }
            }
        }
        output.push_str(match character {
            b'&' => "&amp;",
            b'<' => "&lt;",
            _ => "&gt;",
        });
        rest = after;
    }
    output.push_str(rest);
    output
}

/// Wraps WebVTT cue text in a `<v Name>` voice span when there is a speaker.
pub fn with_voice(text: &str, speaker: Option<&str>) -> String {
    match speaker {
        Some(name) if !name.trim().is_empty() => {
            format!("<v {}>{text}</v>", from_plain_text(name.trim()))
        }
        _ => text.to_owned(),
    }
}

/// The numpad position (`1`..`9`) described by WebVTT cue settings, or `None`
/// for the default bottom-centre position.
///
/// `line:N` with `N >= 0` counts lines from the top and `N < 0` from the
/// bottom; `line:P%` puts the cue in the top (`P < 34`), middle (`P <= 66`)
/// or bottom third. `align:start`/`left` and `align:end`/`right` select the
/// left and right columns.
pub fn alignment_from_settings(settings: &str) -> Option<u8> {
    let mut row = 0u8; // 0 bottom, 1 middle, 2 top
    let mut column = 1u8; // 0 left, 1 centre, 2 right
    for setting in settings.split_whitespace() {
        let Some((name, value)) = setting.split_once(':') else {
            continue;
        };
        match name {
            "line" => {
                let value = value.split(',').next().unwrap_or_default();
                if let Some(percent) = value.strip_suffix('%') {
                    if let Ok(percent) = percent.parse::<f64>() {
                        row = if percent < 34.0 {
                            2
                        } else if percent <= 66.0 {
                            1
                        } else {
                            0
                        };
                    }
                } else if let Ok(line) = value.parse::<i64>() {
                    row = if line >= 0 { 2 } else { 0 };
                }
            }
            "align" => {
                column = match value {
                    "start" | "left" => 0,
                    "end" | "right" => 2,
                    _ => 1,
                };
            }
            _ => {}
        }
    }
    let position = 1 + column + 3 * row;
    (position != 2).then_some(position)
}

/// WebVTT cue settings for a numpad position: 7/8/9 become `line:0`, 4/5/6
/// `line:50%`, 1/4/7 `align:start` and 3/6/9 `align:end`; the bottom row
/// keeps the default line.
pub fn settings_from_alignment(alignment: Option<u8>) -> String {
    let Some(position @ 1..=9) = alignment else {
        return String::new();
    };
    let mut settings = Vec::new();
    match position {
        7..=9 => settings.push("line:0"),
        4..=6 => settings.push("line:50%"),
        _ => {}
    }
    match position % 3 {
        1 => settings.push("align:start"),
        0 => settings.push("align:end"),
        _ => {}
    }
    settings.join(" ")
}

/// Whether `inner` (the text between `<` and `>`) is a WebVTT cue timestamp
/// tag such as `00:00:03.500` or `00:03.500`.
fn inline_timestamp(inner: &str) -> Option<Time> {
    let looks_like_time = !inner.is_empty()
        && inner.starts_with(|character: char| character.is_ascii_digit())
        && inner.bytes().all(|byte| byte.is_ascii_digit() || byte == b':' || byte == b'.');
    if looks_like_time {
        Time::parse_vtt(inner).ok()
    } else {
        None
    }
}

/// Rewrites every inline cue timestamp tag (`<00:00:03.500>`) in WebVTT cue
/// text through `map`. Tags for which `map` returns `None` are removed; all
/// other text and markup is copied verbatim.
pub fn map_inline_timestamps(
    text: &str,
    map: &mut impl FnMut(Time) -> Result<Option<Time>>,
) -> Result<String> {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        output.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            output.push_str(&rest[open..]);
            return Ok(output);
        };
        let inner = &after[..close];
        match inline_timestamp(inner) {
            Some(time) => {
                if let Some(mapped) = map(time)? {
                    output.push('<');
                    output.push_str(&mapped.format_vtt());
                    output.push('>');
                }
            }
            None => {
                output.push('<');
                output.push_str(inner);
                output.push('>');
            }
        }
        rest = &after[close + 1..];
    }
    output.push_str(rest);
    Ok(output)
}

/// Serialises a WebVTT document with LF line endings. Blocks are separated
/// by one blank line and the file ends with a single newline after the last
/// block (the WebVTT file body separates blocks with two or more line
/// terminators; nothing asks for a blank line at the end).
pub fn write(document: &WebVttDocument) -> String {
    let mut output = String::new();
    for line in &document.header {
        output.push_str(line);
        output.push('\n');
    }

    for block in &document.blocks {
        output.push('\n');
        match block {
            VttBlock::Cue(cue) => {
                if let Some(id) = &cue.id {
                    output.push_str(id);
                    output.push('\n');
                }
                output.push_str(&cue.start.format_vtt());
                output.push_str(" --> ");
                output.push_str(&cue.end.format_vtt());
                if !cue.settings.is_empty() {
                    output.push(' ');
                    output.push_str(&cue.settings);
                }
                output.push('\n');
                push_cue_text(&mut output, &cue.text);
            }
            VttBlock::Raw(raw) => {
                output.push_str(raw);
                output.push('\n');
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_ids_settings_and_short_timestamps() {
        let input = "WEBVTT - Legendado\nKind: captions\n\
                     Language: pt-BR\n\n\
                     intro\n00:01.000 --> 00:03.500 line:0 position:50%\n\
                     Olá, mundo\n\n\
                     00:00:04.000 --> 00:00:05.000\n<i>Segundo</i>\n";
        let document = parse(input).unwrap();
        assert_eq!(document.header.len(), 3);
        let VttBlock::Cue(first) = &document.blocks[0] else {
            panic!("first block should be a cue");
        };
        assert_eq!(first.id.as_deref(), Some("intro"));
        assert_eq!(first.start, Time::from_millis(1_000));
        assert_eq!(first.end, Time::from_millis(3_500));
        assert_eq!(first.settings, "line:0 position:50%");
        assert_eq!(first.text, "Olá, mundo");
        assert_eq!(document.blocks.len(), 2);
    }

    #[test]
    fn preserves_note_and_style_blocks() {
        let input = "WEBVTT\n\nNOTE tradução revisada\npor João\n\n\
                     STYLE\n::cue { color: yellow; }\n\n\
                     00:00:01.000 --> 00:00:02.000\nTexto\n";
        let document = parse(input).unwrap();
        assert!(matches!(&document.blocks[0], VttBlock::Raw(raw) if raw.starts_with("NOTE")));
        assert!(matches!(&document.blocks[1], VttBlock::Raw(raw) if raw.starts_with("STYLE")));
        assert_eq!(parse(&write(&document)).unwrap(), document);
    }

    #[test]
    fn rejects_document_without_marker() {
        let error = parse("NOT WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nOlá\n").unwrap_err();
        assert!(error.to_string().contains("WEBVTT marker"));
    }

    #[test]
    fn writer_uses_full_timestamps() {
        let document = WebVttDocument {
            header: vec!["WEBVTT".to_owned()],
            blocks: vec![VttBlock::Cue(VttCue {
                id: None,
                start: Time::from_millis(1_000),
                end: Time::from_millis(2_000),
                settings: String::new(),
                text: "Olá".to_owned(),
            })],
        };
        // 2026-12 review follow-up: the file ends after the last cue with one
        // newline; the old writer appended an extra blank line.
        assert_eq!(write(&document), "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nOlá\n");
    }
}
