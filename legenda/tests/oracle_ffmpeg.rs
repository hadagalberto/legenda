//! Oracle tests: every `srt_*`, `vtt_*` and `ass_*` text fixture is converted
//! to SRT twice, once by `legenda convert` (the real CLI path) and once by
//! ffmpeg, an independent implementation. Both outputs are read by the small
//! SRT reader below, which shares no code with `legenda-core`.
//!
//! The comparison is deliberately tolerant of ffmpeg versions: it checks the
//! cue count, start and end in whole milliseconds and the visible text with
//! markup removed and whitespace collapsed. Cues with no visible text are
//! ignored, because they show nothing on screen and ffmpeg drops them.
//!
//! Item 10 of the 2026-12 plan. When ffmpeg is not installed the tests print a
//! SKIP line (outside CI) instead of failing; CI installs ffmpeg and must run
//! them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Written straight to the process's stderr: libtest captures `println!` and
/// `eprintln!`, but not direct writes, so the line is always visible.
fn visible(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The first line of `ffmpeg -version`, or `None` when ffmpeg is missing.
fn ffmpeg_version() -> Option<String> {
    let output = Command::new("ffmpeg").arg("-version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).lines().next().map(str::to_owned)
}

fn ffmpeg_or_skip(test: &str) -> bool {
    match ffmpeg_version() {
        Some(version) => {
            visible(&format!("oracle_ffmpeg::{test}: using {version}"));
            true
        }
        None if std::env::var_os("CI").is_some() => {
            panic!("ffmpeg is installed in CI, so the oracle tests must run there")
        }
        None => {
            visible(&format!("SKIP oracle_ffmpeg::{test}: ffmpeg not found on PATH"));
            false
        }
    }
}

fn temp_dir() -> PathBuf {
    let sequence = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let directory = std::env::temp_dir().join(format!("legenda-oracle-{nanos}-{sequence}"));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn fixtures(prefix: &str, extension: &str) -> Vec<PathBuf> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../legenda-core/tests/fixtures");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with(prefix) && name.ends_with(extension)
        })
        .collect();
    paths.sort();
    paths
}

/// One cue as a viewer sees it: start and end in milliseconds, visible text.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SeenCue {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

/// `HH:MM:SS,mmm` (SRT, as both programs write it) to milliseconds.
fn srt_millis(stamp: &str) -> Option<u64> {
    let (clock, millis) = stamp.trim().split_once([',', '.'])?;
    let mut parts = clock.split(':').map(|part| part.parse::<u64>().ok());
    let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
    Some(((hours * 60 + minutes) * 60 + seconds) * 1_000 + millis.parse::<u64>().ok()?)
}

/// Visible text: tags `<...>` and ASS override blocks `{...}` removed, the
/// three XML entities an SRT writer may emit decoded, an ASS `\h` hard space
/// read as a space (ffmpeg's SRT encoder leaves it literal), and whitespace,
/// including line breaks, collapsed to single spaces.
fn visible_text(text: &str) -> String {
    let mut plain = String::new();
    let mut depth: Option<char> = None;
    for character in text.chars() {
        match (depth, character) {
            (None, '<') => depth = Some('>'),
            (None, '{') => depth = Some('}'),
            (Some(close), c) if c == close => depth = None,
            (Some(_), _) => {}
            (None, c) => plain.push(c),
        }
    }
    let plain =
        plain.replace("\\h", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reads SRT output: blocks separated by blank lines, the first line with
/// `-->` is the timing, every later line is text. Cues are sorted by time.
fn read_srt(output: &str) -> Vec<SeenCue> {
    let normalised = output.replace("\r\n", "\n");
    let mut cues = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    for line in normalised.lines().chain(std::iter::once("")) {
        if !line.trim().is_empty() {
            block.push(line);
            continue;
        }
        if let Some(timing) = block.iter().position(|line| line.contains("-->")) {
            let (start, end) = block[timing].split_once("-->").unwrap();
            let end = end.split_whitespace().next().unwrap_or_default();
            let cue = SeenCue {
                start_ms: srt_millis(start).expect("timing written by ffmpeg/legenda"),
                end_ms: srt_millis(end).expect("timing written by ffmpeg/legenda"),
                text: visible_text(&block[timing + 1..].join("\n")),
            };
            if !cue.text.is_empty() {
                cues.push(cue);
            }
        }
        block.clear();
    }
    cues.sort();
    cues
}

/// What to compare for a fixture on which the two programs disagree for a
/// reason that is understood and documented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Known {
    /// ffmpeg cannot read the file correctly; nothing is compared.
    FfmpegCannotRead,
    /// Same cues and timing; the text differs by design.
    TimingOnly,
    /// Same cues and text; the timing differs by design.
    TextOnly,
}

fn known_divergence(name: &str) -> Option<(Known, &'static str)> {
    Some(match name {
        "ass_cr_only.ass" | "vtt_cr_only.vtt" => (
            Known::FfmpegCannotRead,
            "ffmpeg's demuxer does not split lines on a lone CR (classic Mac line endings)",
        ),
        "srt_hourless.srt" => (
            Known::FfmpegCannotRead,
            "ffmpeg's SRT demuxer requires the hour field (`00:01,000` has none)",
        ),
        "srt_one_bad_block.srt" => (
            Known::TimingOnly,
            "ffmpeg appends the block with a `->` arrow to the previous cue's text; \
             legenda skips it with a warning (item 6)",
        ),
        "srt_partial_fraction.srt" | "ass_partial_fraction.ass" => (
            Known::TextOnly,
            "a short fraction such as `01,5` / `01.5`: legenda reads a decimal fraction \
             (0.5 s), ffmpeg and libass read the digits as milliseconds / centiseconds",
        ),
        _ => return None,
    })
}

/// ffmpeg's demuxer name for a fixture. Forcing it avoids content probing,
/// which rejects some valid-but-unusual files (for example missing indices).
fn demuxer(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("srt") => "srt",
        Some("vtt") => "webvtt",
        Some("ass") => "ass",
        other => panic!("unexpected fixture extension {other:?}"),
    }
}

fn ffmpeg_srt(path: &Path) -> Vec<SeenCue> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-v", "error", "-f", demuxer(path), "-i"])
        .arg(path)
        .args(["-f", "srt", "-"])
        .output()
        .expect("ffmpeg runs");
    assert!(
        output.status.success(),
        "ffmpeg failed on {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    read_srt(&String::from_utf8_lossy(&output.stdout))
}

fn legenda_srt(path: &Path, directory: &Path) -> Vec<SeenCue> {
    let output_path =
        directory.join(format!("{}.srt", path.file_name().unwrap().to_string_lossy()));
    let output = Command::new(env!("CARGO_BIN_EXE_legenda"))
        .arg("convert")
        .arg(path)
        .arg(&output_path)
        .args(["--to", "srt"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "legenda convert failed on {}: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    read_srt(&std::fs::read_to_string(&output_path).unwrap())
}

/// Compares every fixture with the given prefix and returns how many were
/// compared in full.
fn compare_fixtures(prefix: &str, extension: &str) -> usize {
    let directory = temp_dir();
    let paths = fixtures(prefix, extension);
    assert!(!paths.is_empty(), "no {prefix}*{extension} fixtures");
    let mut failures = Vec::new();
    let mut full = 0;
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let known = known_divergence(&name);
        if let Some((Known::FfmpegCannotRead, reason)) = known {
            visible(&format!("  {name}: not compared ({reason})"));
            continue;
        }
        let ours = legenda_srt(path, &directory);
        let theirs = ffmpeg_srt(path);
        let agree = match known {
            None => ours == theirs,
            Some((Known::TimingOnly, _)) => {
                ours.len() == theirs.len()
                    && ours
                        .iter()
                        .zip(&theirs)
                        .all(|(a, b)| (a.start_ms, a.end_ms) == (b.start_ms, b.end_ms))
            }
            Some((Known::TextOnly, _)) => {
                ours.len() == theirs.len()
                    && ours.iter().zip(&theirs).all(|(a, b)| a.text == b.text)
            }
            Some((Known::FfmpegCannotRead, _)) => unreachable!(),
        };
        if let Some((kind, reason)) = known {
            visible(&format!("  {name}: compared {kind:?} only ({reason})"));
        } else {
            full += 1;
        }
        if !agree {
            failures.push(format!("{name}:\n    legenda: {ours:?}\n    ffmpeg:  {theirs:?}"));
        }
    }
    assert!(failures.is_empty(), "legenda and ffmpeg disagree:\n{}", failures.join("\n"));
    full
}

#[test]
fn srt_fixtures_match_ffmpeg() {
    if !ffmpeg_or_skip("srt_fixtures_match_ffmpeg") {
        return;
    }
    let full = compare_fixtures("srt_", ".srt");
    assert!(full >= 15, "only {full} SRT fixtures compared in full");
}

#[test]
fn vtt_to_srt_text_matches_ffmpeg() {
    if !ffmpeg_or_skip("vtt_to_srt_text_matches_ffmpeg") {
        return;
    }
    let full = compare_fixtures("vtt_", ".vtt");
    assert!(full >= 12, "only {full} WebVTT fixtures compared in full");
}

#[test]
fn ass_fixtures_match_ffmpeg() {
    if !ffmpeg_or_skip("ass_fixtures_match_ffmpeg") {
        return;
    }
    let full = compare_fixtures("ass_", ".ass");
    assert!(full >= 12, "only {full} ASS fixtures compared in full");
}

#[test]
fn reader_ignores_markup_and_empty_cues() {
    let output =
        "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Olá</i>,\r\n{\\an8}mundo &amp; cia\r\n\r\n\
                  2\r\n00:00:03,000 --> 00:00:04,000\r\n\r\n";
    assert_eq!(
        read_srt(output),
        vec![SeenCue { start_ms: 1_000, end_ms: 2_500, text: "Olá, mundo & cia".to_owned() }]
    );
}
