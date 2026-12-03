//! Tolerant ASS/SSA parser and strict, libass-compatible writer.
//!
//! Script info, style and event sections are parsed field-by-field according
//! to their `Format:` lines. Unknown sections, comments and non-Dialogue event
//! kinds are preserved so that a full document survives a round trip.

use crate::error::{parse_error, Error, Result};
use crate::text_util::normalize_newlines;
use crate::time::Time;

pub const DEFAULT_STYLE_FORMAT: &[&str] = &[
    "Name",
    "Fontname",
    "Fontsize",
    "PrimaryColour",
    "SecondaryColour",
    "OutlineColour",
    "BackColour",
    "Bold",
    "Italic",
    "Underline",
    "StrikeOut",
    "ScaleX",
    "ScaleY",
    "Spacing",
    "Angle",
    "BorderStyle",
    "Outline",
    "Shadow",
    "Alignment",
    "MarginL",
    "MarginR",
    "MarginV",
    "Encoding",
];

pub const DEFAULT_STYLE_VALUES: &[&str] = &[
    "Default",
    "Arial",
    "20",
    "&H00FFFFFF&",
    "&H000000FF&",
    "&H00000000&",
    "&H80000000&",
    "0",
    "0",
    "0",
    "0",
    "100",
    "100",
    "0",
    "0",
    "1",
    "2",
    "2",
    "2",
    "10",
    "10",
    "10",
    "1",
];

pub const DEFAULT_EVENT_FORMAT: &[&str] =
    &["Layer", "Start", "End", "Style", "Name", "MarginL", "MarginR", "MarginV", "Effect", "Text"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssStyle {
    /// Values aligned to the enclosing section's `Format:` fields.
    pub values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssEvent {
    /// `Dialogue`, `Comment`, `Picture`, ... exactly as written.
    pub kind: String,
    /// Values aligned to the enclosing section's `Format:` fields.
    pub values: Vec<String>,
}

impl AssEvent {
    pub fn field<'a>(&'a self, format: &[String], name: &str) -> Option<&'a str> {
        let index = format.iter().position(|field| field.eq_ignore_ascii_case(name))?;
        self.values.get(index).map(String::as_str)
    }

    pub fn start(&self, format: &[String]) -> Result<Time> {
        let value = self.required_field(format, "Start")?;
        Time::parse_ass(value)
    }

    pub fn end(&self, format: &[String]) -> Result<Time> {
        let value = self.required_field(format, "End")?;
        Time::parse_ass(value)
    }

    pub fn text(&self, format: &[String]) -> Result<&str> {
        self.required_field(format, "Text")
    }

    pub fn required_field<'a>(&'a self, format: &[String], name: &'static str) -> Result<&'a str> {
        self.field(format, name)
            .ok_or_else(|| Error::MissingAssField { field: name, kind: self.kind.clone() })
    }
}

/// One line of a `[V4+ Styles]` or `[Events]` section, in source order.
///
/// The parser records where the `Format:` line, every comment or blank line
/// and every entry appeared, so the writer can reproduce the original line
/// order. `Comment` consumes the next element of the section's `comments`
/// and `Entry` the next style or event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssSlot {
    Format,
    Comment,
    Entry,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssSection {
    ScriptInfo {
        lines: Vec<String>,
    },
    Styles {
        header: String,
        format: Vec<String>,
        styles: Vec<AssStyle>,
        /// Comment and blank lines, in source order.
        comments: Vec<String>,
        /// Source line order. Empty for documents built in code, which are
        /// written as `Format:`, comments, then styles.
        layout: Vec<AssSlot>,
    },
    Events {
        format: Vec<String>,
        events: Vec<AssEvent>,
        /// Comment and blank lines, in source order.
        comments: Vec<String>,
        /// Source line order. Empty for documents built in code, which are
        /// written as `Format:`, comments, then events.
        layout: Vec<AssSlot>,
    },
    Raw {
        header: String,
        lines: Vec<String>,
    },
}

/// The layout the parser records for a section written in canonical order:
/// the `Format:` line followed by `entries` styles or events. Documents built
/// in code use it so that they compare equal to their parsed output.
pub fn canonical_layout(entries: usize) -> Vec<AssSlot> {
    let mut layout = Vec::with_capacity(entries + 1);
    layout.push(AssSlot::Format);
    layout.resize(entries + 1, AssSlot::Entry);
    layout
}

impl AssSection {
    /// Keeps only the events for which `keep` returns `true`, letting it edit
    /// the events it keeps. The source line order of the remaining events,
    /// comments and blank lines is preserved. Does nothing for other sections.
    pub fn retain_events(&mut self, mut keep: impl FnMut(&[String], &mut AssEvent) -> bool) {
        let Self::Events { format, events, layout, .. } = self else {
            return;
        };
        let mut kept_flags = Vec::with_capacity(events.len());
        events.retain_mut(|event| {
            let kept = keep(format, event);
            kept_flags.push(kept);
            kept
        });
        if layout.is_empty() || kept_flags.iter().all(|kept| *kept) {
            return;
        }
        let mut entry = 0;
        layout.retain(|slot| {
            if *slot != AssSlot::Entry {
                return true;
            }
            let kept = kept_flags.get(entry).copied().unwrap_or(true);
            entry += 1;
            kept
        });
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssDocument {
    pub sections: Vec<AssSection>,
}

impl AssDocument {
    /// Iterates over every event together with the field format of its section.
    pub fn events(&self) -> impl Iterator<Item = (&[String], &AssEvent)> + '_ {
        self.sections
            .iter()
            .filter_map(|section| match section {
                AssSection::Events { format, events, .. } => Some((format.as_slice(), events)),
                _ => None,
            })
            .flat_map(|(format, events)| events.iter().map(move |event| (format, event)))
    }

    /// Returns all dialogue events with their section's field format.
    pub fn dialogues(&self) -> Vec<(&[String], &AssEvent)> {
        let mut result = Vec::new();
        for section in &self.sections {
            if let AssSection::Events { format, events, .. } = section {
                for event in events {
                    if event.kind.eq_ignore_ascii_case("Dialogue") {
                        result.push((format.as_slice(), event));
                    }
                }
            }
        }
        result
    }
}

/// The numpad position (`1`..`9`) set by the first `\anN` or legacy SSA
/// `\aN` override in ASS dialogue text, if any.
///
/// Legacy `\aN` codes count 1-3 for the bottom row, add 4 for the top row and
/// 8 for the middle row (`\a5` = top left, `\a10` = middle centre); they are
/// mapped to the numpad layout `\an` uses.
pub fn alignment_from_text(text: &str) -> Option<u8> {
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let close = after.find('}')?;
        for tag in after[..close].split('\\').map(str::trim) {
            if let Some(value) = tag.strip_prefix("an") {
                if let Ok(position @ 1..=9) = value.parse::<u8>() {
                    return Some(position);
                }
            } else if let Some(value) = tag.strip_prefix('a') {
                if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
                    let legacy = match value.parse::<u8>() {
                        Ok(code @ 1..=3) => Some(code),
                        Ok(code @ 5..=7) => Some(code + 2),
                        Ok(code @ 9..=11) => Some(code - 5),
                        _ => None,
                    };
                    if legacy.is_some() {
                        return legacy;
                    }
                }
            }
        }
        rest = &after[close + 1..];
    }
    None
}

pub fn parse(input: &str) -> Result<AssDocument> {
    let normalised = normalize_newlines(input);
    let mut sections = Vec::new();

    for (header, lines) in split_sections(&normalised) {
        let lowered = header.to_ascii_lowercase();
        let section = match lowered.as_str() {
            "[script info]" => AssSection::ScriptInfo { lines },
            "[v4+ styles]" | "[v4 styles]" => parse_styles(header, lines),
            "[events]" => parse_events(lines)?,
            _ => AssSection::Raw { header, lines },
        };
        sections.push(section);
    }

    Ok(AssDocument { sections })
}

fn split_sections(input: &str) -> Vec<(String, Vec<String>)> {
    let mut sections = Vec::new();
    let mut header = String::new();
    let mut lines: Vec<String> = Vec::new();
    let mut have_header = false;

    for raw_line in input.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim();
        let is_header = trimmed.len() >= 2 && trimmed.starts_with('[') && trimmed.ends_with(']');
        if is_header {
            if have_header || !lines.is_empty() {
                sections.push((std::mem::take(&mut header), std::mem::take(&mut lines)));
            }
            have_header = true;
            header = trimmed.to_owned();
        } else {
            lines.push(line.to_owned());
        }
    }
    if have_header || !lines.is_empty() {
        sections.push((header, lines));
    }
    sections
}

fn parse_styles(header: String, lines: Vec<String>) -> AssSection {
    let mut format: Option<Vec<String>> = None;
    let mut styles = Vec::new();
    let mut comments = Vec::new();
    let mut layout = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if let Some(rest) = strip_prefix_ignore_case(trimmed, "Format:") {
            // Only the first `Format:` line defines the fields; a repeated one
            // is kept verbatim as an unparsed line instead of being misread.
            if format.is_none() {
                format = Some(split_fields(rest));
                layout.push(AssSlot::Format);
            } else {
                comments.push(line);
                layout.push(AssSlot::Comment);
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ignore_case(trimmed, "Style:") {
            let fields = format.clone().unwrap_or_else(|| default_format(DEFAULT_STYLE_FORMAT));
            styles.push(AssStyle { values: split_values(rest.trim(), fields.len()) });
            layout.push(AssSlot::Entry);
        } else {
            comments.push(line);
            layout.push(AssSlot::Comment);
        }
    }

    AssSection::Styles {
        header,
        format: format.unwrap_or_else(|| default_format(DEFAULT_STYLE_FORMAT)),
        styles,
        comments,
        layout,
    }
}

fn parse_events(lines: Vec<String>) -> Result<AssSection> {
    let mut format: Option<Vec<String>> = None;
    let mut events = Vec::new();
    let mut comments = Vec::new();
    let mut layout = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if let Some(rest) = strip_prefix_ignore_case(trimmed, "Format:") {
            // Only the first `Format:` line defines the fields; a repeated one
            // is kept verbatim as an unparsed line instead of being misread.
            if format.is_none() {
                format = Some(split_fields(rest));
                layout.push(AssSlot::Format);
            } else {
                comments.push(line);
                layout.push(AssSlot::Comment);
            }
            continue;
        }
        if let Some((kind, rest)) = trimmed.split_once(':') {
            if !kind.is_empty() && kind.chars().all(|character| character.is_ascii_alphabetic()) {
                let field_names =
                    format.clone().unwrap_or_else(|| default_format(DEFAULT_EVENT_FORMAT));
                let values = split_values(rest.trim(), field_names.len());
                events.push(AssEvent { kind: kind.to_owned(), values });
                layout.push(AssSlot::Entry);
                continue;
            }
        }
        comments.push(line);
        layout.push(AssSlot::Comment);
    }

    let format =
        format.ok_or_else(|| parse_error("ASS", "[Events] section has no Format: line"))?;
    Ok(AssSection::Events { format, events, comments, layout })
}

fn default_format(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// Splits a `Format:` line into its field names. The list is kept exactly as
/// long as written: SSA v4 styles have 18 fields, ASS v4+ styles 23, and
/// padding or truncating either would corrupt every `Style:` line.
fn split_fields(text: &str) -> Vec<String> {
    text.split(',').map(|field| field.trim().to_owned()).collect()
}

fn split_values(text: &str, field_count: usize) -> Vec<String> {
    let mut values: Vec<String> =
        text.splitn(field_count, ',').map(|value| value.trim().to_owned()).collect();
    values.resize(field_count, String::new());
    values
}

pub fn write(document: &AssDocument) -> Result<String> {
    let mut output = String::new();
    for section in &document.sections {
        match section {
            AssSection::ScriptInfo { lines } => {
                output.push_str("[Script Info]\n");
                for line in lines {
                    output.push_str(line);
                    output.push('\n');
                }
            }
            AssSection::Styles { header, format, styles, comments, layout } => {
                output.push_str(header);
                output.push('\n');
                let entries: Vec<String> = styles
                    .iter()
                    .map(|style| format!("Style: {}", aligned_values(&style.values, format.len())))
                    .collect();
                write_section_body(&mut output, format, comments, &entries, layout);
            }
            AssSection::Events { format, events, comments, layout } => {
                output.push_str("[Events]\n");
                let entries: Vec<String> = events
                    .iter()
                    .map(|event| {
                        format!("{}: {}", event.kind, aligned_values(&event.values, format.len()))
                    })
                    .collect();
                write_section_body(&mut output, format, comments, &entries, layout);
            }
            AssSection::Raw { header, lines } => {
                if !header.is_empty() {
                    output.push_str(header);
                    output.push('\n');
                }
                for line in lines {
                    output.push_str(line);
                    output.push('\n');
                }
            }
        }
    }
    Ok(output)
}

/// Writes the `Format:` line, comments and entries of a styles or events
/// section in their recorded source order. Entries or comments added in code
/// after parsing (beyond what `layout` records) are appended at the end.
fn write_section_body(
    output: &mut String,
    format: &[String],
    comments: &[String],
    entries: &[String],
    layout: &[AssSlot],
) {
    let format_line = format!("Format: {}", format.join(", "));
    let mut comments = comments.iter();
    let mut entries = entries.iter();
    if !layout.contains(&AssSlot::Format) {
        output.push_str(&format_line);
        output.push('\n');
    }
    for slot in layout {
        let line = match slot {
            AssSlot::Format => Some(&format_line),
            AssSlot::Comment => comments.next(),
            AssSlot::Entry => entries.next(),
        };
        if let Some(line) = line {
            output.push_str(line);
            output.push('\n');
        }
    }
    for line in comments.chain(entries) {
        output.push_str(line);
        output.push('\n');
    }
}

fn aligned_values(values: &[String], field_count: usize) -> String {
    let mut adjusted: Vec<&str> = values.iter().map(String::as_str).collect();
    adjusted.resize(field_count, "");
    adjusted.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 480\n\
                          \n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, \
                          SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, \
                          StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, \
                          Alignment, MarginL, MarginR, MarginV, Encoding\n\
                          Style: Default,Arial,20,&H00FFFFFF&,&H000000FF&,&H00000000&,&H80000000&,\
                          0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n\
                          \n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                          Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,{\\i1}Olá{\\i0}\n";

    #[test]
    fn parses_full_ass_document() {
        let document = parse(SAMPLE).unwrap();
        assert_eq!(document.sections.len(), 3);
        let dialogues = document.dialogues();
        assert_eq!(dialogues.len(), 1);
        let (format, dialogue) = dialogues[0];
        assert_eq!(dialogue.start(format).unwrap(), Time::from_millis(1_000));
        assert_eq!(dialogue.end(format).unwrap(), Time::from_millis(2_500));
        assert_eq!(dialogue.text(format).unwrap(), "{\\i1}Olá{\\i0}");
    }

    #[test]
    fn round_trip_preserves_all_sections() {
        let document = parse(SAMPLE).unwrap();
        let written = write(&document).unwrap();
        assert_eq!(parse(&written).unwrap(), document);
    }

    #[test]
    fn preserves_unknown_sections_and_comments() {
        let input = "[Script Info]\n; gerado por teste\nScriptType: v4.00+\n\
                     [Fonts]\nfontname: Arial\n\
                     [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                     Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,nota\n\
                     Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,texto\n";
        let document = parse(input).unwrap();
        assert_eq!(parse(&write(&document).unwrap()).unwrap(), document);
        assert!(
            matches!(&document.sections[1], AssSection::Raw { header, .. } if header == "[Fonts]")
        );
    }

    #[test]
    fn rejects_events_without_format() {
        let error = parse("[Events]\nDialogue: 0,0:00:00.00,0:00:01.00\n").unwrap_err();
        assert!(error.to_string().contains("no Format: line"));
    }

    #[test]
    fn handles_ssa_v4_styles_header() {
        let input = "[Script Info]\nScriptType: v4.00\n\
                     [V4 Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, \
                     OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, \
                     Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                     Style: Default,Arial,20,&H00FFFFFF&,&H000000FF&,&H00000000&,&H80000000&,\
                     0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n\
                     [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";
        let document = parse(input).unwrap();
        assert!(
            matches!(&document.sections[1], AssSection::Styles { header, .. } if header == "[V4 Styles]")
        );
    }
}
