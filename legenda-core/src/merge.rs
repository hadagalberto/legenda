//! Joining documents without losing their format-specific structure.
//!
//! The first document sets the format and the script-wide settings. What the
//! other documents define (ASS styles and embedded fonts, WebVTT `STYLE` and
//! `REGION` blocks) is added to it, so every cue keeps its look.

use std::collections::{HashMap, HashSet};

use crate::ass::{AssDocument, AssEvent, AssSection, AssSlot, AssStyle};
use crate::error::{Error, Result};
use crate::model::{Format, PlainCue, Subtitle};
use crate::time::Time;
use crate::vtt::{VttBlock, VttCue, WebVttDocument};
use crate::warnings;

/// See [`crate::ops::merge`].
pub(crate) fn merge(documents: &[Subtitle]) -> Result<Subtitle> {
    let first = documents.first().ok_or(Error::EmptyMerge)?;
    match first {
        Subtitle::Srt(_) => {
            let mut cues = Vec::new();
            for document in documents {
                cues.extend(document.plain_cues()?);
            }
            cues.sort_by_key(|cue: &PlainCue| (cue.start, cue.end));
            Subtitle::from_plain(Format::Srt, &cues)
        }
        Subtitle::Vtt(_) => {
            let mut parts = Vec::with_capacity(documents.len());
            for document in documents {
                parts.push(match document {
                    Subtitle::Vtt(part) => part.clone(),
                    other => match Subtitle::from_plain(Format::Vtt, &other.plain_cues()?)? {
                        Subtitle::Vtt(part) => part,
                        _ => unreachable!("from_plain returns the requested format"),
                    },
                });
            }
            Ok(Subtitle::Vtt(merge_vtt(parts)))
        }
        Subtitle::Ass(base) => {
            let mut merged = base.clone();
            for document in &documents[1..] {
                match document {
                    Subtitle::Ass(part) => append_ass(&mut merged, part),
                    other => {
                        // Cues from a format without styles take the look of
                        // the first document's `Default` style.
                        let converted = Subtitle::from_plain(Format::Ass, &other.plain_cues()?)?;
                        let Subtitle::Ass(mut part) = converted else {
                            unreachable!("from_plain returns the requested format")
                        };
                        if style_names(&merged).contains("Default") {
                            part.sections
                                .retain(|section| !matches!(section, AssSection::Styles { .. }));
                        }
                        part.sections
                            .retain(|section| !matches!(section, AssSection::ScriptInfo { .. }));
                        append_ass(&mut merged, &part);
                    }
                }
            }
            sort_events(&mut merged)?;
            Ok(Subtitle::Ass(merged))
        }
    }
}

// ---------------------------------------------------------------------------
// WebVTT
// ---------------------------------------------------------------------------

fn merge_vtt(parts: Vec<WebVttDocument>) -> WebVttDocument {
    let header = parts.first().map(|part| part.header.clone()).unwrap_or_default();
    let mut definitions = Vec::new();
    // Each cue travels with the comments written right before it.
    let mut cues: Vec<(Vec<VttBlock>, VttCue)> = Vec::new();
    let mut trailing = Vec::new();
    // Blocks of earlier documents: both halves of a split file carry the same
    // comments and definitions, which must not be doubled when rejoined.
    let mut known: HashSet<String> = HashSet::new();
    let mut ids: HashSet<String> = HashSet::new();

    for part in parts {
        let mut own = Vec::new();
        let mut pending = Vec::new();
        for block in part.blocks {
            match block {
                VttBlock::Raw(raw) => {
                    own.push(raw.clone());
                    if known.contains(&raw) {
                        continue;
                    }
                    // Definitions are only valid before the first cue.
                    let keyword = raw.split_whitespace().next().unwrap_or_default();
                    if matches!(keyword, "STYLE" | "REGION") {
                        definitions.push(VttBlock::Raw(raw));
                    } else {
                        pending.push(VttBlock::Raw(raw));
                    }
                }
                VttBlock::Cue(mut cue) => {
                    // Identifiers must be unique within a file.
                    if cue.id.as_ref().is_some_and(|id| !ids.insert(id.clone())) {
                        cue.id = None;
                    }
                    cues.push((std::mem::take(&mut pending), cue));
                }
            }
        }
        trailing.append(&mut pending);
        known.extend(own);
    }

    cues.sort_by_key(|(_, cue)| (cue.start, cue.end));
    let mut blocks = definitions;
    for (mut comments, cue) in cues {
        blocks.append(&mut comments);
        blocks.push(VttBlock::Cue(cue));
    }
    blocks.append(&mut trailing);
    WebVttDocument { header, blocks }
}

// ---------------------------------------------------------------------------
// ASS
// ---------------------------------------------------------------------------

fn field_index(format: &[String], name: &str) -> Option<usize> {
    format.iter().position(|field| field.trim().eq_ignore_ascii_case(name))
}

/// Reorders `values` from `source` fields to `target` fields. A field the
/// source does not have becomes `0`, or empty for the text-like ones.
fn remap(values: &[String], source: &[String], target: &[String]) -> Vec<String> {
    target
        .iter()
        .map(|name| {
            let name = name.trim();
            field_index(source, name).and_then(|index| values.get(index).cloned()).unwrap_or_else(
                || match name.to_ascii_lowercase().as_str() {
                    "name" | "actor" | "effect" | "style" | "text" => String::new(),
                    _ => "0".to_owned(),
                },
            )
        })
        .collect()
}

fn style_names(document: &AssDocument) -> HashSet<String> {
    let mut names = HashSet::new();
    for section in &document.sections {
        if let AssSection::Styles { format, styles, .. } = section {
            if let Some(index) = field_index(format, "Name") {
                names.extend(
                    styles.iter().filter_map(|style| Some(style.values.get(index)?.trim().into())),
                );
            }
        }
    }
    names
}

/// The value of a `Key: value` line in `[Script Info]`.
fn script_info<'a>(document: &'a AssDocument, key: &str) -> Option<&'a str> {
    document.sections.iter().find_map(|section| match section {
        AssSection::ScriptInfo { lines } => lines.iter().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim().eq_ignore_ascii_case(key).then(|| value.trim())
        }),
        _ => None,
    })
}

/// Adds the styles, embedded files and events of `part` to `merged`.
fn append_ass(merged: &mut AssDocument, part: &AssDocument) {
    for key in ["PlayResX", "PlayResY"] {
        if let (Some(ours), Some(theirs)) = (script_info(merged, key), script_info(part, key)) {
            if ours != theirs {
                warnings::warn(format!(
                    "merged files have different {key} ({ours} and {theirs}): sizes and \
                     positions of the later file are not rescaled"
                ));
            }
        }
    }

    let renamed = append_styles(merged, part);
    for section in &part.sections {
        match section {
            AssSection::Events { format, events, .. } => {
                append_events(merged, format, events, &renamed);
            }
            AssSection::Raw { header, lines } => append_raw(merged, header, lines),
            AssSection::ScriptInfo { .. } | AssSection::Styles { .. } => {}
        }
    }
}

/// Adds the styles `merged` does not have. A style with the name of an
/// existing one but other values gets a new name; the map returned gives the
/// new name of each.
fn append_styles(merged: &mut AssDocument, part: &AssDocument) -> HashMap<String, String> {
    let mut renamed = HashMap::new();
    let mut names = style_names(merged);
    names.extend(style_names(part));

    for section in &part.sections {
        let AssSection::Styles { header, format, styles, .. } = section else { continue };
        let existing = merged.sections.iter_mut().find_map(|section| match section {
            AssSection::Styles { format, styles, layout, .. } => Some((format, styles, layout)),
            _ => None,
        });
        let Some((target, ours, layout)) = existing else {
            let position = merged
                .sections
                .iter()
                .position(|section| matches!(section, AssSection::Events { .. }))
                .unwrap_or(merged.sections.len());
            merged.sections.insert(position, section.clone());
            continue;
        };
        let Some(name_index) = field_index(target, "Name") else {
            warnings::warn(format!("styles of {header} not merged: no Name field"));
            continue;
        };
        for style in styles {
            let mut values = remap(&style.values, format, target);
            let name = values[name_index].trim().to_owned();
            let same_name = ours.iter().find(|style| {
                style.values.get(name_index).is_some_and(|value| value.trim() == name)
            });
            if let Some(same_name) = same_name {
                let equal = same_name.values.len() == values.len()
                    && same_name.values.iter().zip(&values).all(|(a, b)| a.trim() == b.trim());
                if equal {
                    continue;
                }
                // No parentheses: in `{\\rName (2)}` libass and VSFilter take
                // `(` for the start of tag arguments and miss the style.
                let unused = (2..)
                    .map(|number| format!("{name} {number}"))
                    .find(|candidate| !names.contains(candidate))
                    .expect("the range is unbounded");
                names.insert(unused.clone());
                renamed.insert(name, unused.clone());
                values[name_index] = unused;
            }
            ours.push(AssStyle { values });
            if !layout.is_empty() {
                let after_last = layout.iter().rposition(|slot| *slot != AssSlot::Comment);
                layout.insert(after_last.map_or(0, |index| index + 1), AssSlot::Entry);
            }
        }
    }
    renamed
}

fn append_events(
    merged: &mut AssDocument,
    format: &[String],
    events: &[AssEvent],
    renamed: &HashMap<String, String>,
) {
    let rename = |values: &mut [String], format: &[String]| {
        if let Some(value) = field_index(format, "Style").and_then(|index| values.get_mut(index)) {
            if let Some(name) = renamed.get(value.trim()) {
                *value = name.clone();
            }
        }
        if let Some(value) = field_index(format, "Text").and_then(|index| values.get_mut(index)) {
            *value = rename_resets(value, renamed);
        }
    };
    let target = merged.sections.iter_mut().find_map(|section| match section {
        AssSection::Events { format, events, layout, .. } => Some((format, events, layout)),
        _ => None,
    });
    if let Some((target, ours, layout)) = target {
        let already = ours.len();
        for event in events {
            let mut values = remap(&event.values, format, target);
            rename(&mut values, target);
            // `split` copies comments into both halves; keep one of them.
            if !event.kind.eq_ignore_ascii_case("Dialogue")
                && ours[..already].iter().any(|own| own.kind == event.kind && own.values == values)
            {
                continue;
            }
            ours.push(AssEvent { kind: event.kind.clone(), values });
            if !layout.is_empty() {
                layout.push(AssSlot::Entry);
            }
        }
    } else {
        let mut events = events.to_vec();
        for event in &mut events {
            rename(&mut event.values, format);
        }
        merged.sections.push(AssSection::Events {
            format: format.to_vec(),
            events,
            comments: Vec::new(),
            layout: Vec::new(),
        });
    }
}

/// Applies new style names to the `\rStyle` overrides of dialogue text.
fn rename_resets(text: &str, renamed: &HashMap<String, String>) -> String {
    if renamed.is_empty() || !text.contains("\\r") {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|close| open + close) else { break };
        output.push_str(&rest[..open]);
        for (position, tag) in rest[open..close].split('\\').enumerate() {
            if position > 0 {
                output.push('\\');
            }
            match tag.strip_prefix('r').and_then(|name| renamed.get(name.trim())) {
                Some(name) => {
                    output.push('r');
                    output.push_str(name);
                }
                None => output.push_str(tag),
            }
        }
        output.push('}');
        rest = &rest[close + 1..];
    }
    output.push_str(rest);
    output
}

/// Adds embedded fonts and images. Any other extra section (editor state,
/// for example) is taken only when `merged` does not have it.
fn append_raw(merged: &mut AssDocument, header: &str, lines: &[String]) {
    let existing = merged.sections.iter_mut().find_map(|section| match section {
        AssSection::Raw { header: ours, lines } if ours.eq_ignore_ascii_case(header) => Some(lines),
        _ => None,
    });
    match existing {
        None => merged
            .sections
            .push(AssSection::Raw { header: header.to_owned(), lines: lines.to_vec() }),
        Some(ours) => {
            let embedded =
                ["[fonts]", "[graphics]"].iter().any(|name| header.eq_ignore_ascii_case(name));
            if embedded && ours != lines {
                while ours.last().is_some_and(|line| line.trim().is_empty()) {
                    ours.pop();
                }
                ours.extend_from_slice(lines);
            }
        }
    }
}

/// Puts the events of every section in time order. Events that start together
/// keep their order, which decides how libass stacks them.
fn sort_events(document: &mut AssDocument) -> Result<()> {
    for section in &mut document.sections {
        let AssSection::Events { format, events, layout, .. } = section else { continue };
        let mut keyed: Vec<(Time, AssEvent)> = Vec::with_capacity(events.len());
        for event in events.drain(..) {
            let start = match event.start(format) {
                Ok(start) => start,
                // Only dialogue needs a valid time; a comment without one
                // goes to the top.
                Err(_) if !event.kind.eq_ignore_ascii_case("Dialogue") => Time::ZERO,
                Err(error) => return Err(error),
            };
            keyed.push((start, event));
        }
        keyed.sort_by_key(|(start, _)| *start);
        events.extend(keyed.into_iter().map(|(_, event)| event));
        // Comment lines between events have no time: those before the first
        // event stay on top, the others go after the last one.
        if let Some(first) = layout.iter().position(|slot| *slot == AssSlot::Entry) {
            layout[first..].sort_by_key(|slot| *slot != AssSlot::Entry);
        }
    }
    Ok(())
}
