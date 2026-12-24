//! Format-neutral document types and dispatch helpers.

use std::path::Path;

use crate::ass::{self, AssDocument, AssSection};
use crate::convert::{ass_from_plain, ass_to_plain_text, plain_cue_to_ass_text};
use crate::encoding;
use crate::error::{Error, Result};
use crate::srt::{self, SrtDocument};
use crate::time::Time;
use crate::vtt::{self, VttBlock, VttCue, WebVttDocument};

/// Supported subtitle formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Srt,
    Vtt,
    Ass,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Srt, Self::Vtt, Self::Ass];

    pub fn from_extension(path: impl AsRef<Path>) -> Option<Self> {
        let extension = path.as_ref().extension()?.to_str()?;
        Self::from_name(extension)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "srt" => Some(Self::Srt),
            "vtt" | "webvtt" => Some(Self::Vtt),
            "ass" | "ssa" => Some(Self::Ass),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Ass => "ass",
        }
    }

    /// Detects the format from the file extension, falling back to content
    /// sniffing for files with an unusual or missing extension.
    pub fn detect(bytes: &[u8], path: impl AsRef<Path>) -> Result<Self> {
        if let Some(format) = Self::from_extension(&path) {
            return Ok(format);
        }
        let (text, _) = encoding::decode(bytes);
        let snippet = text.chars().take(256).collect::<String>();
        if snippet.trim_start().starts_with("WEBVTT") {
            Ok(Self::Vtt)
        } else if snippet.contains("[Script Info]") || snippet.contains("[Events]") {
            Ok(Self::Ass)
        } else if snippet.contains("-->") {
            Ok(Self::Srt)
        } else {
            Err(Error::UnsupportedFormat(
                path.as_ref()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or("<none>")
                    .to_owned(),
            ))
        }
    }
}

/// A cue in the format-neutral representation used for conversions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainCue {
    pub start: Time,
    pub end: Time,
    /// Neutral markup: SRT/WebVTT-style inline tags (`<i>`, `<b>`, `<u>`,
    /// `<font color>`). Literal `<`, `>` and `&` are plain characters here;
    /// each writer escapes them as its format requires.
    pub text: String,
    /// Screen position on the numeric keypad (`1`..`9`, `2` = bottom centre),
    /// from an SRT `{\anN}` tag, an ASS `\anN`/`\aN` override or WebVTT
    /// `line`/`align` settings. `None` means the format's default position.
    /// It is structural: writers never emit it as visible text.
    pub alignment: Option<u8>,
    /// Speaker from a WebVTT `<v Name>` span or the ASS `Name` field.
    pub speaker: Option<String>,
}

impl PlainCue {
    /// A cue with the default position and no speaker.
    pub fn new(start: Time, end: Time, text: impl Into<String>) -> Self {
        Self { start, end, text: text.into(), alignment: None, speaker: None }
    }
}

/// How strictly SRT and WebVTT input is parsed.
///
/// The default is tolerant, like players and ffmpeg: a block whose timing
/// line is missing or unparseable is skipped with a warning (see
/// [`crate::warnings`]) and every other cue is kept. A file in which no cue
/// survives is still an error. `strict` fails on the first bad block instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParseOptions {
    pub strict: bool,
}

impl ParseOptions {
    /// Fail on the first malformed block.
    pub const STRICT: Self = Self { strict: true };
    /// Skip malformed blocks with a warning (the default).
    pub const TOLERANT: Self = Self { strict: false };
}

/// A parsed subtitle document in one of the supported formats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subtitle {
    Srt(SrtDocument),
    Vtt(WebVttDocument),
    Ass(AssDocument),
}

impl Subtitle {
    /// Decodes the bytes (including encoding detection) and parses the format
    /// with the default, tolerant [`ParseOptions`].
    pub fn decode(bytes: &[u8], format: Format) -> Result<Self> {
        Self::decode_with(bytes, format, ParseOptions::default())
    }

    /// Like [`Subtitle::decode`], with explicit parse options. ASS parsing is
    /// structural and is the same in both modes.
    pub fn decode_with(bytes: &[u8], format: Format, options: ParseOptions) -> Result<Self> {
        let (text, _) = encoding::decode(bytes);
        Ok(match format {
            Format::Srt => Self::Srt(srt::parse_with(&text, options)?),
            Format::Vtt => Self::Vtt(vtt::parse_with(&text, options)?),
            Format::Ass => Self::Ass(ass::parse(&text)?),
        })
    }

    /// Serialises to UTF-8 bytes.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let text = match self {
            Self::Srt(document) => srt::write(document),
            Self::Vtt(document) => vtt::write(document),
            Self::Ass(document) => ass::write(document)?,
        };
        Ok(text.into_bytes())
    }

    pub fn format(&self) -> Format {
        match self {
            Self::Srt(_) => Format::Srt,
            Self::Vtt(_) => Format::Vtt,
            Self::Ass(_) => Format::Ass,
        }
    }

    /// Replaces the timing and text of every cue while preserving the
    /// document's format-specific structure (SRT indices, WebVTT ids/settings
    /// and raw NOTE/STYLE blocks, ASS styles and non-dialogue events).
    ///
    /// ASS override markup is converted to neutral markup on read by
    /// [`Subtitle::plain_cues`] and rebuilt from neutral markup here; unknown
    /// ASS overrides are therefore not retained by edit operations.
    pub fn replace_plain_cues(&mut self, cues: &[PlainCue]) -> Result<()> {
        match self {
            Self::Srt(document) => {
                check_count(document.cues.len(), cues.len())?;
                for (target, source) in document.cues.iter_mut().zip(cues) {
                    target.start = source.start;
                    target.end = source.end;
                    target.text = srt_text(source);
                }
            }
            Self::Vtt(document) => {
                let count = document
                    .blocks
                    .iter()
                    .filter(|block| matches!(block, VttBlock::Cue(_)))
                    .count();
                check_count(count, cues.len())?;
                let mut source = cues.iter();
                for block in &mut document.blocks {
                    if let VttBlock::Cue(cue) = block {
                        if let Some(next) = source.next() {
                            cue.start = next.start;
                            cue.end = next.end;
                            cue.text = vtt_text(next);
                        }
                    }
                }
            }
            Self::Ass(document) => {
                let dialogue_count = document.dialogues().len();
                check_count(dialogue_count, cues.len())?;
                let mut cursor = cues.iter();
                for section in &mut document.sections {
                    let AssSection::Events { format, events, .. } = section else {
                        continue;
                    };
                    let start_index =
                        format.iter().position(|name| name.eq_ignore_ascii_case("Start"));
                    let end_index = format.iter().position(|name| name.eq_ignore_ascii_case("End"));
                    let text_index =
                        format.iter().position(|name| name.eq_ignore_ascii_case("Text"));
                    let (Some(start_index), Some(end_index), Some(text_index)) =
                        (start_index, end_index, text_index)
                    else {
                        continue;
                    };
                    for event in events.iter_mut() {
                        if !event.kind.eq_ignore_ascii_case("Dialogue") {
                            continue;
                        }
                        if let Some(next) = cursor.next() {
                            let start = event.values.get(start_index).map_or("", String::as_str);
                            let start = ass_time_like(start, next.start);
                            let end = event.values.get(end_index).map_or("", String::as_str);
                            let end = ass_time_like(end, next.end);
                            set_field(event, start_index, start);
                            set_field(event, end_index, end);
                            set_field(event, text_index, plain_cue_to_ass_text(next));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The displayed cues in the format-neutral representation.
    ///
    /// SRT `{\anN}` tags, ASS `\anN`/`\aN` overrides and WebVTT `line`/`align`
    /// settings become [`PlainCue::alignment`]; WebVTT `<v>` voices and the
    /// ASS `Name` field become [`PlainCue::speaker`]. WebVTT character
    /// references are decoded and WebVTT-only spans dropped (see
    /// [`vtt::to_plain_text`]).
    pub fn plain_cues(&self) -> Result<Vec<PlainCue>> {
        Ok(match self {
            Self::Srt(document) => document.cues.iter().map(srt_plain).collect(),
            Self::Vtt(document) => document
                .blocks
                .iter()
                .filter_map(|block| match block {
                    VttBlock::Cue(cue) => Some(vtt_plain(cue)),
                    VttBlock::Raw(_) => None,
                })
                .collect(),
            Self::Ass(document) => document
                .dialogues()
                .into_iter()
                .map(|(format, event)| ass_plain(format, event))
                .collect::<Result<_>>()?,
        })
    }

    /// Rewrites every time in the document through `f`, in place.
    ///
    /// Only the times change; everything else is kept as parsed:
    ///
    /// * ASS: only the `Start`/`End` fields of `Dialogue:` and `Comment:`
    ///   events are rewritten. A `Dialogue:` whose start or end maps to `None`
    ///   is removed; a `Comment:` is never removed. Styles, script info, other
    ///   sections, comments and override tags (`{\an8}`, `{\k}`, drawings) are
    ///   untouched.
    /// * WebVTT: the cue timing line and every inline `<hh:mm:ss.ttt>` tag are
    ///   rewritten; cue ids, settings, header, NOTE/STYLE/REGION blocks and
    ///   cue text are kept.
    /// * SRT: the cue text bytes are kept.
    pub fn map_times(&mut self, mut f: impl FnMut(Time) -> Option<Time>) -> Result<()> {
        let map = std::cell::RefCell::new(&mut f);
        self.map_cue_times(
            |start, end| {
                let mut map = map.borrow_mut();
                Ok(map(start).zip(map(end)))
            },
            |time| Ok(map.borrow_mut()(time)),
        )
    }

    /// Like [`Subtitle::map_times`], but the cue callback sees both ends of a
    /// cue, so an operation can clamp one end or drop the cue as a whole, and
    /// both callbacks may fail. `inline` maps WebVTT inline timestamps; a tag
    /// it maps to `None` is removed.
    pub fn map_cue_times(
        &mut self,
        mut cue: impl FnMut(Time, Time) -> Result<Option<(Time, Time)>>,
        mut inline: impl FnMut(Time) -> Result<Option<Time>>,
    ) -> Result<()> {
        match self {
            Self::Srt(document) => {
                let mut kept = Vec::with_capacity(document.cues.len());
                for mut item in document.cues.drain(..) {
                    if let Some((start, end)) = cue(item.start, item.end)? {
                        item.start = start;
                        item.end = end;
                        kept.push(item);
                    }
                }
                document.cues = kept;
            }
            Self::Vtt(document) => {
                let mut kept = Vec::with_capacity(document.blocks.len());
                for block in document.blocks.drain(..) {
                    match block {
                        VttBlock::Cue(mut item) => {
                            let Some((start, end)) = cue(item.start, item.end)? else {
                                continue;
                            };
                            item.start = start;
                            item.end = end;
                            item.text = vtt::map_inline_timestamps(&item.text, &mut inline)?;
                            kept.push(VttBlock::Cue(item));
                        }
                        raw @ VttBlock::Raw(_) => kept.push(raw),
                    }
                }
                document.blocks = kept;
            }
            Self::Ass(document) => {
                let mut failure = None;
                for section in &mut document.sections {
                    section.retain_events(|format, event| {
                        if failure.is_some() {
                            return true;
                        }
                        let is_dialogue = event.kind.eq_ignore_ascii_case("Dialogue");
                        if !is_dialogue && !event.kind.eq_ignore_ascii_case("Comment") {
                            return true;
                        }
                        let mapped = event
                            .start(format)
                            .and_then(|start| Ok((start, event.end(format)?)))
                            .and_then(|(start, end)| cue(start, end));
                        match mapped {
                            Ok(Some((start, end))) => {
                                replace_time_field(event, format, "Start", start);
                                replace_time_field(event, format, "End", end);
                                true
                            }
                            // A Comment is never removed: it is not displayed,
                            // and dropping it would lose data nobody asked to edit.
                            Ok(None) => !is_dialogue,
                            Err(error) => {
                                failure = Some(error);
                                true
                            }
                        }
                    });
                }
                if let Some(error) = failure {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// Rewrites the text of every displayed cue through `f`, in place.
    ///
    /// `f` receives the neutral text that [`Subtitle::plain_cues`] reports. A
    /// cue whose text `f` returns unchanged is not touched at all, so its
    /// native markup (ASS overrides, WebVTT spans) survives. A cue whose new
    /// text is blank is removed. Everything that is not cue text (styles,
    /// headers, comments, ids, settings) is always kept.
    pub fn edit_text(&mut self, mut f: impl FnMut(&str) -> String) -> Result<()> {
        // Applies `f` to one cue. `None` keeps the cue untouched, `Some(None)`
        // removes it and `Some(Some(cue))` replaces its text.
        let mut edit = |plain: PlainCue| -> Option<Option<PlainCue>> {
            let updated = f(&plain.text);
            if updated == plain.text {
                None
            } else if updated.trim().is_empty() {
                Some(None)
            } else {
                Some(Some(PlainCue { text: updated, ..plain }))
            }
        };
        match self {
            Self::Srt(document) => {
                document.cues.retain_mut(|cue| match edit(srt_plain(cue)) {
                    None => true,
                    Some(None) => false,
                    Some(Some(plain)) => {
                        cue.text = srt_text(&plain);
                        true
                    }
                });
            }
            Self::Vtt(document) => {
                document.blocks.retain_mut(|block| {
                    let VttBlock::Cue(cue) = block else {
                        return true;
                    };
                    match edit(vtt_plain(cue)) {
                        None => true,
                        Some(None) => false,
                        Some(Some(plain)) => {
                            cue.text = vtt_text(&plain);
                            true
                        }
                    }
                });
            }
            Self::Ass(document) => {
                for section in &mut document.sections {
                    section.retain_events(|format, event| {
                        if !event.kind.eq_ignore_ascii_case("Dialogue") {
                            return true;
                        }
                        let Ok(plain) = ass_plain(format, event) else {
                            return true;
                        };
                        match edit(plain) {
                            None => true,
                            Some(None) => false,
                            Some(Some(plain)) => {
                                set_named_field(
                                    event,
                                    format,
                                    "Text",
                                    plain_cue_to_ass_text(&plain),
                                );
                                true
                            }
                        }
                    });
                }
            }
        }
        Ok(())
    }

    /// Splits the document after its first `count` displayed cues, keeping
    /// every format-specific detail in both halves. Non-cue content (ASS
    /// styles and `Comment:` events, WebVTT header and NOTE/STYLE/REGION
    /// blocks) is copied into both halves.
    pub fn split_after(&self, count: usize) -> (Self, Self) {
        self.split_where(|position| position < count)
    }

    /// Like [`Subtitle::split_after`], with the first half made of the cues
    /// whose zero-based position satisfies `in_first`.
    pub(crate) fn split_where(&self, in_first: impl Fn(usize) -> bool) -> (Self, Self) {
        let mut first = self.clone();
        let mut second = self.clone();
        first.retain_cues(&in_first);
        second.retain_cues(|position| !in_first(position));
        (first, second)
    }

    /// Keeps the displayed cues whose zero-based position satisfies `keep`.
    fn retain_cues(&mut self, mut keep: impl FnMut(usize) -> bool) {
        let mut position = 0;
        let mut next = || {
            let kept = keep(position);
            position += 1;
            kept
        };
        match self {
            Self::Srt(document) => document.cues.retain(|_| next()),
            Self::Vtt(document) => {
                document.blocks.retain(|block| !matches!(block, VttBlock::Cue(_)) || next());
            }
            Self::Ass(document) => {
                for section in &mut document.sections {
                    section.retain_events(|_, event| {
                        !event.kind.eq_ignore_ascii_case("Dialogue") || next()
                    });
                }
            }
        }
    }

    /// Builds a document in `format` from neutral cues.
    pub fn from_plain(format: Format, cues: &[PlainCue]) -> Result<Self> {
        Ok(match format {
            Format::Srt => Self::Srt(SrtDocument {
                cues: cues
                    .iter()
                    .enumerate()
                    .map(|(position, cue)| crate::srt::SrtCue {
                        index: u32::try_from(position + 1).unwrap_or(u32::MAX),
                        start: cue.start,
                        end: cue.end,
                        text: srt_text(cue),
                    })
                    .collect(),
            }),
            Format::Vtt => Self::Vtt(WebVttDocument {
                header: vec!["WEBVTT".to_owned()],
                blocks: cues
                    .iter()
                    .map(|cue| {
                        VttBlock::Cue(VttCue {
                            id: None,
                            start: cue.start,
                            end: cue.end,
                            settings: vtt::settings_from_alignment(cue.alignment),
                            text: vtt_text(cue),
                        })
                    })
                    .collect(),
            }),
            Format::Ass => Self::Ass(ass_from_plain(cues)),
        })
    }
}

fn srt_plain(cue: &srt::SrtCue) -> PlainCue {
    let (text, alignment) = srt::split_alignment(&cue.text);
    PlainCue { start: cue.start, end: cue.end, text, alignment, speaker: None }
}

fn vtt_plain(cue: &VttCue) -> PlainCue {
    let (text, speaker) = vtt::to_plain_text(&cue.text);
    PlainCue {
        start: cue.start,
        end: cue.end,
        text,
        alignment: vtt::alignment_from_settings(&cue.settings),
        speaker,
    }
}

fn ass_plain(format: &[String], event: &crate::ass::AssEvent) -> Result<PlainCue> {
    let raw = event.text(format)?;
    Ok(PlainCue {
        start: event.start(format)?,
        end: event.end(format)?,
        text: ass_to_plain_text(raw),
        alignment: ass::alignment_from_text(raw),
        speaker: event
            .field(format, "Name")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
    })
}

/// SRT cue text: the neutral text with its `{\anN}` tag. SRT has no
/// speaker field, so a speaker is dropped.
fn srt_text(cue: &PlainCue) -> String {
    srt::with_alignment(&cue.text, cue.alignment)
}

/// WebVTT cue text: escaped neutral text in a `<v>` span for a speaker.
fn vtt_text(cue: &PlainCue) -> String {
    vtt::with_voice(&vtt::from_plain_text(&cue.text), cue.speaker.as_deref())
}

fn check_count(expected: usize, actual: usize) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::CueCountMismatch { expected, actual })
    }
}

/// Rewrites an ASS time field, keeping the hour style it was written with.
///
/// The ASS spec, Aegisub and the canonical writer use an unpadded hour
/// (`0:00:01.00`). An in-place edit should change only the value, so a file
/// that zero-pads its hours (`00:00:01.00`) keeps that style.
fn replace_time_field(event: &mut crate::ass::AssEvent, format: &[String], name: &str, time: Time) {
    let original = event.field(format, name).unwrap_or_default();
    let value = ass_time_like(original, time);
    set_named_field(event, format, name, value);
}

/// `time` in ASS form (`H:MM:SS.cc`), zero-padded to two hour digits only
/// when `original` was written that way (`00:00:01.00`).
fn ass_time_like(original: &str, time: Time) -> String {
    let mut value = time.format_ass();
    let hour = original.trim().split(':').next().unwrap_or_default();
    let zero_padded = hour.len() >= 2 && hour.starts_with('0');
    if zero_padded && value.find(':') == Some(1) {
        value.insert(0, '0');
    }
    value
}

fn set_named_field(event: &mut crate::ass::AssEvent, format: &[String], name: &str, value: String) {
    if let Some(index) = format.iter().position(|field| field.eq_ignore_ascii_case(name)) {
        set_field(event, index, value);
    }
}

fn set_field(event: &mut crate::ass::AssEvent, index: usize, value: String) {
    if let Some(field) = event.values.get_mut(index) {
        *field = value;
    }
}
