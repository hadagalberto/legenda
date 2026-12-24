//! Shared helpers for the tolerant text parsers.

/// Normalises CRLF and CR line endings to LF and removes a leading BOM.
pub(crate) fn normalize_newlines(input: &str) -> String {
    let normalised = input.replace("\r\n", "\n").replace('\r', "\n");
    normalised.strip_prefix('\u{feff}').unwrap_or(&normalised).to_owned()
}

/// Splits a document into cue blocks, treating blank (or whitespace-only)
/// lines as separators and collapsing runs of them into one. Each block comes
/// with the one-based number of its first line within `input`, for
/// diagnostics.
pub(crate) fn split_blocks_with_lines(input: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut current = String::new();
    let mut first_line = 0;

    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            if !current.trim().is_empty() {
                blocks.push((first_line, std::mem::take(&mut current)));
            }
        } else {
            if current.is_empty() {
                first_line = index + 1;
            } else {
                current.push('\n');
            }
            current.push_str(line);
        }
    }
    if !current.trim().is_empty() {
        blocks.push((first_line, current));
    }
    blocks
}

/// Splits blocks in which a later timing line starts another cue because the
/// blank line before it is missing. `is_timing` recognises a complete timing
/// line, so a `-->` inside cue text does not split. With `numbered`, a line
/// of digits right before the timing line belongs to the new cue (SRT).
pub(crate) fn split_joined_cues(
    blocks: Vec<(usize, String)>,
    is_timing: impl Fn(&str) -> bool,
    numbered: bool,
) -> Vec<(usize, String)> {
    let mut result = Vec::with_capacity(blocks.len());
    for (first_line, block) in blocks {
        let lines: Vec<&str> = block.lines().collect();
        let mut start = 0;
        let mut timing = lines.iter().position(|line| line.contains("-->"));
        while let Some(previous) = timing {
            timing = (previous + 1..lines.len()).find(|&index| is_timing(lines[index]));
            let Some(next) = timing else { break };
            let index_line = lines[next - 1].trim();
            let has_index = numbered
                && next - 1 > previous
                && !index_line.is_empty()
                && index_line.bytes().all(|byte| byte.is_ascii_digit());
            let boundary = if has_index { next - 1 } else { next };
            result.push((first_line + start, lines[start..boundary].join("\n")));
            start = boundary;
        }
        result.push((first_line + start, lines[start..].join("\n")));
    }
    result
}

/// Appends cue text to an SRT or WebVTT document. Blank lines are left out:
/// both formats end the cue at the first one, so everything after it would
/// be lost to the reader.
pub(crate) fn push_cue_text(output: &mut String, text: &str) {
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        output.push_str(line);
        output.push('\n');
    }
}

/// Removes leading and trailing blank lines from a block and trims trailing
/// whitespace from every remaining line.
pub(crate) fn clean_lines(block: &str) -> Vec<String> {
    let mut lines: Vec<String> = block.lines().map(|line| line.trim_end().to_owned()).collect();
    while lines.first().is_some_and(|line| line.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines
}

/// An inline tag at the start of a string.
pub(crate) struct Tag<'a> {
    /// Length in bytes, from `<` to `>` inclusive.
    pub(crate) length: usize,
    pub(crate) closing: bool,
    /// The name as written, without attributes.
    pub(crate) name: &'a str,
}

/// Reads the inline tag at the start of `text`, or returns `None` when the
/// `<` there is literal text, as in `a < b`, `<3` or `x<y and z>w`. Only the
/// names subtitle files use for markup count as tags.
pub(crate) fn tag_at(text: &str) -> Option<Tag<'_>> {
    const NAMES: [&str; 14] =
        ["i", "b", "u", "s", "font", "br", "em", "strong", "span", "c", "v", "lang", "ruby", "rt"];
    let close = text.strip_prefix('<')?.find('>')? + 1;
    let inner = &text[1..close];
    let (closing, body) = match inner.strip_prefix('/') {
        Some(body) => (true, body.trim_start()),
        None => (false, inner),
    };
    let name = body.split(|c: char| c.is_whitespace() || c == '.' || c == '/').next()?;
    NAMES.iter().any(|known| name.eq_ignore_ascii_case(known)).then_some(Tag {
        length: close + 1,
        closing,
        name,
    })
}

/// Length in bytes of the inline tag or ASS override block at the start of
/// `text`, or `None` when it starts with literal text.
pub(crate) fn markup_length(text: &str) -> Option<usize> {
    if text.starts_with("{\\") {
        return text.find('}').map(|close| close + 1);
    }
    tag_at(text).map(|tag| tag.length)
}
