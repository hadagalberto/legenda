//! Same-format edits must change only what the user asked for.
//!
//! These tests run the real CLI on the fixture corpus and compare its output
//! with the fixture text itself. The expected values are computed here, with
//! this file's own timestamp parsers and plain text arithmetic, or written
//! out by hand; the library is never used to produce an expected value. The
//! normalisation every writer applies is documented in the README: UTF-8
//! without a BOM, LF line endings and a final newline (plus the per-format
//! canonical spellings listed there and pinned literally in
//! `convert_same_format_writes_the_documented_normalisation`).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_dir() -> PathBuf {
    let sequence = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let directory = std::env::temp_dir().join(format!("legenda-preserve-{nanos}-{sequence}"));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_legenda")).args(arguments).output().unwrap()
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../legenda-core/tests/fixtures")
}

/// Every fixture named `{prefix}*.{extension}`, sorted for stable output.
fn fixtures(prefix: &str, extension: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.starts_with(prefix) && name.ends_with(&format!(".{extension}"))
        })
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no {prefix}*.{extension} fixtures found");
    paths
}

/// Fixture text with the documented writer normalisation applied: UTF-8 BOM
/// removed and every line ending turned into LF. Returns the lines.
fn normalised_lines(bytes: &[u8]) -> Vec<String> {
    let text = std::str::from_utf8(bytes).expect("text fixtures are UTF-8");
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.replace("\r\n", "\n").replace('\r', "\n").lines().map(str::to_owned).collect()
}

fn output_lines(path: &Path) -> Vec<String> {
    let bytes = std::fs::read(path).unwrap();
    let text = String::from_utf8(bytes).expect("writers emit UTF-8");
    assert!(!text.starts_with('\u{feff}') && !text.contains('\r'));
    text.lines().map(str::to_owned).collect()
}

fn run_ok(arguments: &[&str]) {
    let result = run(arguments);
    assert!(
        result.status.success(),
        "legenda {arguments:?} failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

// ---------------------------------------------------------------------------
// Independent timestamp arithmetic
// ---------------------------------------------------------------------------

/// Parses an ASS `H:MM:SS.cc` time (1 or 2 fraction digits) into centiseconds.
fn ass_centis(text: &str) -> i64 {
    let parts: Vec<&str> = text.trim().split(':').collect();
    assert_eq!(parts.len(), 3, "not an ASS time: {text:?}");
    let (seconds, fraction) = parts[2].split_once('.').unwrap_or((parts[2], "0"));
    // `.5` means 50 cs and `.25` 25 cs: the fraction is a decimal part.
    let fraction = format!("{fraction:0<2}");
    parts[0].parse::<i64>().unwrap() * 360_000
        + parts[1].parse::<i64>().unwrap() * 6_000
        + seconds.parse::<i64>().unwrap() * 100
        + fraction[..2].parse::<i64>().unwrap()
}

/// Formats centiseconds the way the ASS spec writes times: `H:MM:SS.cc` with
/// an unpadded hour.
fn ass_time(centis: i64) -> String {
    let (hours, rest) = (centis / 360_000, centis % 360_000);
    let (minutes, rest) = (rest / 6_000, rest % 6_000);
    format!("{hours}:{minutes:02}:{:02}.{:02}", rest / 100, rest % 100)
}

/// Parses a WebVTT `hh:mm:ss.ttt` or `mm:ss.ttt` timestamp into milliseconds.
fn vtt_millis(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let (seconds, millis) = parts.last()?.split_once('.')?;
    if millis.len() != 3 {
        return None;
    }
    let numbers: Option<Vec<i64>> = parts[..parts.len() - 1]
        .iter()
        .chain([&seconds, &millis])
        .map(|part| {
            (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| part.parse::<i64>().ok())
                .flatten()
        })
        .collect();
    let numbers = numbers?;
    let (hours, minutes) =
        if parts.len() == 3 { (numbers[0], numbers[1]) } else { (0, numbers[0]) };
    let count = numbers.len();
    Some(((hours * 60 + minutes) * 60 + numbers[count - 2]) * 1_000 + numbers[count - 1])
}

/// Splits a cue text line into literal text and `<timestamp>` tags.
fn split_inline_timestamps(line: &str) -> Vec<Result<String, i64>> {
    let mut pieces = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else { break };
        let inner = &rest[open + 1..open + close];
        if let Some(millis) = vtt_millis(inner) {
            pieces.push(Ok(rest[..open].to_owned()));
            pieces.push(Err(millis));
        } else {
            pieces.push(Ok(rest[..=open + close].to_owned()));
        }
        rest = &rest[open + close + 1..];
    }
    pieces.push(Ok(rest.to_owned()));
    // Merge adjacent literal pieces so that equal text compares equal.
    let mut merged: Vec<Result<String, i64>> = Vec::new();
    for piece in pieces {
        match (merged.last_mut(), piece) {
            (Some(Ok(previous)), Ok(text)) => previous.push_str(&text),
            (_, piece) => merged.push(piece),
        }
    }
    merged
}

fn is_event_line(line: &str) -> bool {
    line.starts_with("Dialogue:") || line.starts_with("Comment:")
}

// ---------------------------------------------------------------------------
// ASS
// ---------------------------------------------------------------------------

#[test]
fn shift_ass_changes_only_event_times() {
    let directory = temp_dir();
    for fixture in fixtures("ass_", "ass") {
        let output = directory.join("out.ass");
        run_ok(&["shift", fixture.to_str().unwrap(), output.to_str().unwrap(), "--by", "1s"]);

        let input = normalised_lines(&std::fs::read(&fixture).unwrap());
        let actual = output_lines(&output);
        assert_eq!(actual.len(), input.len(), "line count changed for {}", fixture.display());
        let mut events = 0;
        for (number, (before, after)) in input.iter().zip(&actual).enumerate() {
            if !is_event_line(before) {
                assert_eq!(after, before, "{} line {} changed", fixture.display(), number + 1);
                continue;
            }
            events += 1;
            let before_fields: Vec<&str> = before.splitn(4, ',').collect();
            let after_fields: Vec<&str> = after.splitn(4, ',').collect();
            // Field 0 is `Kind: Layer` (or `Marked=0`), field 3 is the rest of
            // the line, including the text; both must be untouched.
            assert_eq!(after_fields[0], before_fields[0], "{}", fixture.display());
            assert_eq!(after_fields[3], before_fields[3], "{}", fixture.display());
            for field in [1, 2] {
                let expected = ass_time(ass_centis(before_fields[field]) + 100);
                assert_eq!(
                    after_fields[field],
                    expected,
                    "{} line {} field {field}",
                    fixture.display(),
                    number + 1
                );
            }
        }
        assert!(events > 0, "{} has no events", fixture.display());
    }
}

#[test]
fn convert_same_format_is_identity_for_ass_lines() {
    // Every ASS fixture is a canonical Aegisub-style file, so converting it to
    // ASS must reproduce the input line for line.
    let directory = temp_dir();
    for fixture in fixtures("ass_", "ass") {
        let output = directory.join("same.ass");
        run_ok(&["convert", fixture.to_str().unwrap(), output.to_str().unwrap()]);
        let input = normalised_lines(&std::fs::read(&fixture).unwrap());
        assert_eq!(output_lines(&output), input, "{}", fixture.display());
    }
}

/// One literal case: the input file text and the exact bytes the
/// same-format `convert` must write, both written by hand.
struct SameFormatCase {
    name: &'static str,
    extension: &'static str,
    input: &'static [u8],
    expected: &'static str,
}

const SAME_FORMAT_CASES: &[SameFormatCase] = &[
    // ASS: every line is kept as written (Aegisub hour style included).
    SameFormatCase {
        name: "ass unchanged",
        extension: "ass",
        input: b"[Script Info]\nTitle: Teste\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Default,Arial,20\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nComment: 0,0:00:00.00,0:00:00.50,Default,,0,0,0,,nota\nDialogue: 0,0:00:01.00,0:00:02.50,Default,Ana,0,0,0,,{\\i1}Ol\xc3\xa1{\\i0}\\Nmundo\n",
        expected: "[Script Info]\nTitle: Teste\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Default,Arial,20\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nComment: 0,0:00:00.00,0:00:00.50,Default,,0,0,0,,nota\nDialogue: 0,0:00:01.00,0:00:02.50,Default,Ana,0,0,0,,{\\i1}Olá{\\i0}\\Nmundo\n",
    },
    // ASS: BOM dropped, CRLF -> LF, final newline added.
    SameFormatCase {
        name: "ass bom crlf",
        extension: "ass",
        input: b"\xef\xbb\xbf[Script Info]\r\nScriptType: v4.00+\r\n\r\n[Events]\r\nFormat: Layer, Start, End, Style, Text\r\nDialogue: 0,0:00:01.00,0:00:02.00,Default,Oi",
        expected: "[Script Info]\nScriptType: v4.00+\n\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,Oi\n",
    },
    // WebVTT: header, NOTE, ids, settings, voice spans and text are kept.
    SameFormatCase {
        name: "vtt unchanged",
        extension: "vtt",
        input: b"WEBVTT - legendas\n\nNOTE coment\xc3\xa1rio\n\nfala-1\n00:00:01.000 --> 00:00:02.500 align:start line:0\n<v Ana>Ol\xc3\xa1</v>\n\n00:00:03.000 --> 00:00:04.000\nTchau\n",
        expected: "WEBVTT - legendas\n\nNOTE comentário\n\nfala-1\n00:00:01.000 --> 00:00:02.500 align:start line:0\n<v Ana>Olá</v>\n\n00:00:03.000 --> 00:00:04.000\nTchau\n",
    },
    // WebVTT: BOM dropped, CRLF -> LF, hourless timestamps gain their hours,
    // spaces between settings collapse to one, an empty cue stays a bare
    // timing line, final newline added.
    SameFormatCase {
        name: "vtt normalised",
        extension: "vtt",
        input: b"\xef\xbb\xbfWEBVTT\r\n\r\n00:01.000 --> 00:02.500   align:end\r\nOl\xc3\xa1\r\n\r\n00:00:03.000 --> 00:00:04.000\r\n\r\n00:00:05.000 --> 00:00:06.000\r\nFim",
        expected: "WEBVTT\n\n00:00:01.000 --> 00:00:02.500 align:end\nOlá\n\n00:00:03.000 --> 00:00:04.000\n\n00:00:05.000 --> 00:00:06.000\nFim\n",
    },
    // SRT: canonical input is written back byte for byte.
    SameFormatCase {
        name: "srt unchanged",
        extension: "srt",
        input: b"1\n00:00:01,000 --> 00:00:02,500\nOl\xc3\xa1, mundo!\n\n2\n00:00:03,000 --> 00:00:04,000\n<i>\xc3\x8anfase</i>\nsegunda linha\n",
        expected: "1\n00:00:01,000 --> 00:00:02,500\nOlá, mundo!\n\n2\n00:00:03,000 --> 00:00:04,000\n<i>Ênfase</i>\nsegunda linha\n",
    },
    // SRT is rewritten canonically: BOM dropped, CRLF -> LF, a missing
    // index filled in, `.` milliseconds and hourless times written as
    // HH:MM:SS,mmm, the non-standard X1..Y2 coordinates dropped, trailing
    // spaces and extra blank lines removed, an empty cue kept as index and
    // timing only, final newline added.
    SameFormatCase {
        name: "srt normalised",
        extension: "srt",
        input: b"\xef\xbb\xbf\r\n\r\n00:00:01.250 --> 00:00:02.750  X1:10 X2:20 Y1:30 Y2:40\r\nPrimeira   \r\n\r\n\r\n2\r\n00:03,000 --> 00:04,000\r\n\r\n3\r\n00:00:05,000 --> 00:00:06,000\r\nFim",
        expected: "1\n00:00:01,250 --> 00:00:02,750\nPrimeira\n\n2\n00:00:03,000 --> 00:00:04,000\n\n3\n00:00:05,000 --> 00:00:06,000\nFim\n",
    },
];

#[test]
fn convert_same_format_writes_the_documented_normalisation() {
    // 2026-12 review follow-up: this test used to take its expected bytes
    // from `Subtitle::decode(..).encode()`, i.e. from the code under test.
    // The expectations are now literal text written by hand from the
    // normalisation the README documents.
    let directory = temp_dir();
    for case in SAME_FORMAT_CASES {
        let input = directory.join(format!("input.{}", case.extension));
        let output = directory.join(format!("output.{}", case.extension));
        std::fs::write(&input, case.input).unwrap();
        run_ok(&["convert", input.to_str().unwrap(), output.to_str().unwrap()]);
        let written = String::from_utf8(std::fs::read(&output).unwrap()).unwrap();
        assert_eq!(written, case.expected, "{}", case.name);
    }
}

/// The lines of the `[V4+ Styles]` section, header included, up to the next
/// section header.
fn styles_section(lines: &[String]) -> Vec<String> {
    let start = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case("[V4+ Styles]"))
        .expect("fixture has a styles section");
    let length = lines[start + 1..]
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .unwrap_or(lines.len() - start - 1);
    lines[start..=start + length].to_vec()
}

#[test]
fn clamp_ass_keeps_styles() {
    let directory = temp_dir();
    let fixture = fixtures_dir().join("ass_aegisub_full.ass");
    let output = directory.join("clamped.ass");
    run_ok(&[
        "clamp",
        fixture.to_str().unwrap(),
        output.to_str().unwrap(),
        "--start",
        "00:00:01,500",
        "--end",
        "00:00:05,500",
    ]);
    let input = normalised_lines(&std::fs::read(&fixture).unwrap());
    let actual = output_lines(&output);
    let styles = styles_section(&input);
    assert_eq!(styles.len(), 5, "header, Format, two styles and a blank line");
    assert_eq!(styles_section(&actual), styles);

    // Hand-derived: the clamp window [1.5 s, 5.5 s] keeps the cues at
    // 1.00-2.50, 2.00-4.00 and 5.00-6.20, trimmed to the window, and drops
    // the drawing (7 s) and the ten-hour cue. The Comment is kept as written.
    let events: Vec<&String> = actual.iter().filter(|line| is_event_line(line)).collect();
    assert_eq!(
        events,
        [
            "Comment: 0,0:00:00.00,0:00:01.00,Default,Revisor,0,0,0,,nota de revisão",
            "Dialogue: 0,0:00:01.50,0:00:02.50,Default,Ana,0,0,0,,Olá, mundo!",
            "Dialogue: 1,0:00:02.00,0:00:04.00,Top,,0,0,0,,{\\an8}No topo",
            "Dialogue: 0,0:00:05.00,0:00:05.50,Default,,0,0,0,,{\\k35}Pa{\\k40}la{\\k25}vra",
        ]
    );
    // Every non-event line survives unchanged and in order.
    let non_events = |lines: &[String]| -> Vec<String> {
        lines.iter().filter(|line| !is_event_line(line)).cloned().collect()
    };
    assert_eq!(non_events(&actual), non_events(&input));
}

#[test]
fn scale_and_sync_ass_change_only_event_times() {
    let directory = temp_dir();
    let fixture = fixtures_dir().join("ass_aegisub_full.ass");
    let input = normalised_lines(&std::fs::read(&fixture).unwrap());

    // 25 -> 50 fps halves every time: t' = t * 25/50.
    let scaled = directory.join("scaled.ass");
    run_ok(&[
        "scale",
        fixture.to_str().unwrap(),
        scaled.to_str().unwrap(),
        "--from",
        "25",
        "--to",
        "50",
    ]);
    // Two-point sync mapping 1 s -> 3 s and 2 s -> 4 s is a +2 s shift.
    let synced = directory.join("synced.ass");
    run_ok(&[
        "sync",
        fixture.to_str().unwrap(),
        synced.to_str().unwrap(),
        "--from-a",
        "1s",
        "--to-a",
        "3s",
        "--from-b",
        "2s",
        "--to-b",
        "4s",
    ]);

    for (path, map) in
        [(scaled, (|centis: i64| centis / 2) as fn(i64) -> i64), (synced, |c| c + 200)]
    {
        let actual = output_lines(&path);
        assert_eq!(actual.len(), input.len());
        for (before, after) in input.iter().zip(&actual) {
            if !is_event_line(before) {
                assert_eq!(after, before);
                continue;
            }
            let before_fields: Vec<&str> = before.splitn(4, ',').collect();
            let after_fields: Vec<&str> = after.splitn(4, ',').collect();
            assert_eq!(after_fields[0], before_fields[0]);
            assert_eq!(after_fields[3], before_fields[3]);
            for field in [1, 2] {
                // Every fixture time is a whole even number of centiseconds,
                // so halving is exact.
                assert_eq!(after_fields[field], ass_time(map(ass_centis(before_fields[field]))));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// WebVTT
// ---------------------------------------------------------------------------

/// Non-blank lines: the writer may collapse runs of blank lines between
/// blocks, which WebVTT treats as one separator.
fn non_blank(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().filter(|line| !line.trim().is_empty()).collect()
}

/// `(start_ms, end_ms, settings)` of a cue timing line.
fn timing(line: &str) -> (i64, i64, String) {
    let (start, rest) = line.split_once("-->").unwrap();
    let rest = rest.trim_start();
    let (end, settings) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (vtt_millis(start.trim()).unwrap(), vtt_millis(end).unwrap(), settings.trim().to_owned())
}

#[test]
fn shift_vtt_preserves_layout_and_inline_timestamps() {
    let directory = temp_dir();
    let mut inline_checked = 0;
    for fixture in fixtures("vtt_", "vtt") {
        let output = directory.join("out.vtt");
        run_ok(&["shift", fixture.to_str().unwrap(), output.to_str().unwrap(), "--by", "1s"]);
        let input = non_blank(normalised_lines(&std::fs::read(&fixture).unwrap()));
        let actual = non_blank(output_lines(&output));
        assert_eq!(actual.len(), input.len(), "{}", fixture.display());
        for (before, after) in input.iter().zip(&actual) {
            if before.contains("-->") {
                let (start, end, settings) = timing(before);
                assert_eq!(timing(after), (start + 1_000, end + 1_000, settings));
                continue;
            }
            let expected: Vec<Result<String, i64>> = split_inline_timestamps(before)
                .into_iter()
                .map(|piece| piece.map_err(|millis| millis + 1_000))
                .collect();
            inline_checked += expected.iter().filter(|piece| piece.is_err()).count();
            assert_eq!(split_inline_timestamps(after), expected, "{}", fixture.display());
            if !expected.iter().any(Result::is_err) {
                assert_eq!(after, before, "{}", fixture.display());
            }
        }
    }
    assert_eq!(inline_checked, 2, "vtt_inline_timestamps.vtt has two inline timestamps");
}

#[test]
fn shift_vtt_keeps_cue_settings_verbatim() {
    let directory = temp_dir();
    let fixture = fixtures_dir().join("vtt_inline_timestamps.vtt");
    let output = directory.join("out.vtt");
    run_ok(&["shift", fixture.to_str().unwrap(), output.to_str().unwrap(), "--by", "1s"]);
    let text = std::fs::read_to_string(&output).unwrap();
    assert!(text.contains(
        "c1\n00:00:02.000 --> 00:00:05.000 region:fala align:start position:10% line:0\n\
         <v Roger Bingham>Karaoke <00:00:03.000>palavra <00:00:04.500>seguinte</v>\n"
    ));
    assert!(text.contains("STYLE\n::cue(.yellow) { color: yellow; }\n"));
    assert!(text.contains("REGION\nid:fala\nwidth:40%\nregionanchor:0%,100%\n"));
    assert!(text.starts_with("WEBVTT - Karaokê de teste\nKind: captions\n\n"));
}

// ---------------------------------------------------------------------------
// Text edits and split
// ---------------------------------------------------------------------------

#[test]
fn strip_hi_on_ass_edits_only_the_changed_cue() {
    let directory = temp_dir();
    let input_path = directory.join("hi.ass");
    let fixture =
        normalised_lines(&std::fs::read(fixtures_dir().join("ass_aegisub_full.ass")).unwrap());
    // Append one hearing-impaired cue to the full Aegisub fixture.
    let mut source = fixture.clone();
    source.push("Dialogue: 0,0:00:09.00,0:00:10.00,Default,,0,0,0,,[RISOS] Engraçado".to_owned());
    std::fs::write(&input_path, source.join("\n") + "\n").unwrap();
    let output = directory.join("clean.ass");
    run_ok(&["strip-hi", input_path.to_str().unwrap(), output.to_str().unwrap()]);

    // Only the appended cue loses its `[RISOS]` annotation; every other line,
    // including `{\an8}`, `{\k}` and the drawing, is byte-identical.
    let mut expected = fixture;
    expected.push("Dialogue: 0,0:00:09.00,0:00:10.00,Default,,0,0,0,,Engraçado".to_owned());
    assert_eq!(output_lines(&output), expected);
}

#[test]
fn split_ass_keeps_styles_in_both_halves() {
    let directory = temp_dir();
    let fixture = fixtures_dir().join("ass_aegisub_full.ass");
    let (first, second) = (directory.join("a.ass"), directory.join("b.ass"));
    run_ok(&[
        "split",
        fixture.to_str().unwrap(),
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        "--at",
        "00:00:04,500",
    ]);
    let input = normalised_lines(&std::fs::read(&fixture).unwrap());
    let dialogues = |lines: &[String]| -> Vec<String> {
        lines.iter().filter(|line| line.starts_with("Dialogue:")).cloned().collect()
    };
    let all = dialogues(&input);
    // Cues starting before 4.5 s: the ones at 1.00 and 2.00 s.
    assert_eq!(dialogues(&output_lines(&first)), all[..2]);
    assert_eq!(dialogues(&output_lines(&second)), all[2..]);
    for half in [&first, &second] {
        let lines = output_lines(half);
        assert_eq!(styles_section(&lines), styles_section(&input));
        let others = |lines: &[String]| -> Vec<String> {
            lines.iter().filter(|line| !line.starts_with("Dialogue:")).cloned().collect()
        };
        assert_eq!(others(&lines), others(&input));
    }
}
