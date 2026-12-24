//! End-to-end tests for the milestone-2 CLI operations.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use legenda_core::{Format, Subtitle};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_dir() -> PathBuf {
    let sequence = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let directory = std::env::temp_dir().join(format!("legenda-ops-{nanos}-{sequence}"));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_legenda")).args(arguments).output().unwrap()
}

fn cue_texts(path: &PathBuf) -> Vec<String> {
    let subtitle = Subtitle::decode(&std::fs::read(path).unwrap(), Format::Srt).unwrap();
    subtitle.plain_cues().unwrap().into_iter().map(|cue| cue.text).collect()
}

const SAMPLE: &str = "1\n00:00:01,000 --> 00:00:02,000\nOlá, mundo\n\n\
                      2\n00:00:03,000 --> 00:00:04,000\nAté logo\n";

#[test]
fn shift_command_moves_every_cue() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.srt");
    std::fs::write(&input, SAMPLE).unwrap();

    let result = run(&["shift", input.to_str().unwrap(), output.to_str().unwrap(), "--by", "1.5s"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let text = std::fs::read_to_string(&output).unwrap();
    assert!(text.contains("00:00:02,500 --> 00:00:03,500"));
    assert!(text.contains("00:00:04,500 --> 00:00:05,500"));
}

#[test]
fn scale_command_converts_framerate_exactly() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.srt");
    std::fs::write(&input, "1\n00:00:01,000 --> 00:00:02,000\nTexto\n").unwrap();

    let result = run(&[
        "scale",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--from",
        "23.976",
        "--to",
        "25",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let text = std::fs::read_to_string(&output).unwrap();
    assert!(text.contains("00:00:00,959 --> 00:00:01,918"), "{text}");
}

#[test]
fn sync_command_maps_reference_points() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.srt");
    std::fs::write(&input, "1\n00:00:10,000 --> 00:00:11,000\nTexto\n").unwrap();

    let result = run(&[
        "sync",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--from-a",
        "10s",
        "--to-a",
        "20s",
        "--from-b",
        "20s",
        "--to-b",
        "40s",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let text = std::fs::read_to_string(&output).unwrap();
    assert!(text.contains("00:00:20,000 --> 00:00:22,000"), "{text}");
}

#[test]
fn clamp_command_discards_cues_outside_range() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.srt");
    std::fs::write(&input, SAMPLE).unwrap();

    let result = run(&[
        "clamp",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--start",
        "1.5s",
        "--end",
        "2.5s",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(cue_texts(&output), ["Olá, mundo"]);
}

#[test]
fn merge_and_split_commands() {
    let directory = temp_dir();
    let first = directory.join("a.srt");
    let second = directory.join("b.srt");
    let merged = directory.join("merged.srt");
    let head = directory.join("head.srt");
    let tail = directory.join("tail.srt");
    std::fs::write(&first, "1\n00:00:03,000 --> 00:00:04,000\nTerceiro\n").unwrap();
    std::fs::write(&second, "1\n00:00:01,000 --> 00:00:02,000\nPrimeiro\n").unwrap();

    let result = run(&[
        "merge",
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        "--output",
        merged.to_str().unwrap(),
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(cue_texts(&merged), ["Primeiro", "Terceiro"]);

    let result = run(&[
        "split",
        merged.to_str().unwrap(),
        head.to_str().unwrap(),
        tail.to_str().unwrap(),
        "--at",
        "00:00:02,500",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(cue_texts(&head), ["Primeiro"]);
    assert_eq!(cue_texts(&tail), ["Terceiro"]);
}

#[test]
fn cleaning_commands_remove_annotations_and_labels() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let hi = directory.join("hi.srt");
    let labels = directory.join("labels.srt");
    let clean = directory.join("clean.srt");
    std::fs::write(
        &input,
        "1\n00:00:01,000 --> 00:00:02,000\n[MÚSICA] Olá, tudo bem?\n\n\
         2\n00:00:03,000 --> 00:00:04,000\nJOÃO: Como vai?\n",
    )
    .unwrap();

    assert!(run(&["strip-hi", input.to_str().unwrap(), hi.to_str().unwrap()]).status.success());
    assert_eq!(cue_texts(&hi), ["Olá, tudo bem?", "JOÃO: Como vai?"]);

    assert!(run(&["strip-speakers", input.to_str().unwrap(), labels.to_str().unwrap()])
        .status
        .success());
    assert_eq!(cue_texts(&labels), ["[MÚSICA] Olá, tudo bem?", "Como vai?"]);

    assert!(run(&["clean", input.to_str().unwrap(), clean.to_str().unwrap()]).status.success());
    assert_eq!(cue_texts(&clean), ["Olá, tudo bem?", "Como vai?"]);
}

#[test]
fn lint_exit_codes_and_json_report() {
    let directory = temp_dir();
    let clean_input = directory.join("clean.srt");
    let bad_input = directory.join("bad.srt");
    std::fs::write(&clean_input, "1\n00:00:01,000 --> 00:00:04,000\nOlá, tudo bem?\n").unwrap();
    std::fs::write(&bad_input, "1\n00:00:01,000 --> 00:00:01,050\nOlá, tudo bem?\n").unwrap();

    let clean_result = run(&["lint", clean_input.to_str().unwrap(), "--json"]);
    assert_eq!(
        clean_result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&clean_result.stderr)
    );
    let clean_json: serde_json::Value = serde_json::from_slice(&clean_result.stdout).unwrap();
    assert_eq!(clean_json["violations"], 0);

    let bad_result = run(&["lint", bad_input.to_str().unwrap(), "--json"]);
    assert_eq!(bad_result.status.code(), Some(1));
    let bad_json: serde_json::Value = serde_json::from_slice(&bad_result.stdout).unwrap();
    assert!(bad_json["violations"].as_u64().unwrap() > 0);
    assert_eq!(bad_json["by_rule"]["too_short"], 1);
    assert_eq!(bad_json["by_rule"]["cps"], 1);

    let error_result = run(&["lint", bad_input.to_str().unwrap(), "--fps", "nonsense"]);
    assert_eq!(error_result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&error_result.stderr).contains("invalid frame rate"));
}

#[test]
fn lint_shorts_preset_uses_its_own_limits() {
    let directory = temp_dir();
    let input = directory.join("shorts.srt");
    // Two lines are fine for Netflix pt-BR but violate the shorts preset.
    std::fs::write(&input, "1\n00:00:01,000 --> 00:00:04,000\nlinha um\nlinha dois\n").unwrap();

    let netflix = run(&["lint", input.to_str().unwrap(), "--json"]);
    assert_eq!(netflix.status.code(), Some(0));
    let shorts = run(&["lint", input.to_str().unwrap(), "--json", "--preset", "shorts"]);
    assert_eq!(shorts.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&shorts.stdout).unwrap();
    assert_eq!(report["by_rule"]["too_many_lines"], 1);
}

#[test]
fn unknown_output_extension_is_an_error_without_an_explicit_format() {
    // Silently falling back to SRT hides typos such as `out.xyz`. The command
    // must fail and tell the user to pass `--to` (the output-format flag).
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.xyz");
    std::fs::write(&input, "1\n00:00:01,000 --> 00:00:02,000\nOlá\n").unwrap();

    let result = run(&["convert", input.to_str().unwrap(), output.to_str().unwrap()]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("cannot infer output format"), "{stderr}");
    assert!(stderr.contains("--to"), "{stderr}");

    let explicit =
        run(&["convert", input.to_str().unwrap(), output.to_str().unwrap(), "--to", "srt"]);
    assert!(explicit.status.success(), "{}", String::from_utf8_lossy(&explicit.stderr));
}

#[test]
fn io_errors_name_the_file_that_failed() {
    let missing = temp_dir().join("does-not-exist.srt");
    let result = run(&["info", missing.to_str().unwrap()]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("I/O error"), "{stderr}");
    assert!(stderr.contains("does-not-exist.srt"), "{stderr}");
}

#[test]
fn reflow_command_enforces_preset_limits() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.srt");
    std::fs::write(
        &input,
        "1\n00:00:01,000 --> 00:00:01,200\nMuitos acreditam que só encontramos um amor verdadeiro em nossas vidas.\n",
    )
    .unwrap();

    let result = run(&[
        "reflow",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--preset",
        "netflix-ptbr",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));

    let subtitle = Subtitle::decode(&std::fs::read(&output).unwrap(), Format::Srt).unwrap();
    let cues = subtitle.plain_cues().unwrap();
    assert!(!cues.is_empty());
    for cue in &cues {
        assert!(cue.text.lines().count() <= 2);
        assert!(cue.text.lines().all(|line| legenda_core::ops::visible_char_count(line) <= 42));
    }

    let lint_result = run(&["lint", output.to_str().unwrap(), "--json"]);
    assert_eq!(
        lint_result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&lint_result.stdout)
    );
}

// ---------------------------------------------------------------------------
// Item 7 (2026-12 plan): negative times without `=`, and `-` for stdin/stdout
// ---------------------------------------------------------------------------

fn run_with_stdin(arguments: &[&str], stdin: &[u8]) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_legenda"))
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn negative_shift_without_equals() {
    // `--by -1s` used to fail with "unexpected argument '-1' found"; only
    // `--by=-1s` worked although `shift --help` advertises `-250ms`.
    let directory = temp_dir();
    let input = directory.join("in.srt");
    let output = directory.join("out.srt");
    std::fs::write(&input, "1\n00:00:10,000 --> 00:00:11,000\nDez\n").unwrap();

    let result = run(&["shift", input.to_str().unwrap(), output.to_str().unwrap(), "--by", "-1s"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let text = std::fs::read_to_string(&output).unwrap();
    assert!(text.contains("00:00:09,000 --> 00:00:10,000"), "{text}");
}

#[test]
fn negative_sync_and_clamp_values_parse_without_equals() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    std::fs::write(&input, SAMPLE).unwrap();
    let output = directory.join("out.srt");
    // Map 1 s -> 0 s and 3 s -> 2 s: a -1 s shift expressed through sync.
    let result = run(&[
        "sync",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--from-a",
        "1s",
        "--to-a",
        "0s",
        "--from-b",
        "3s",
        "--to-b",
        "2s",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    // A negative lower bound keeps every cue.
    let result = run(&[
        "clamp",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--start",
        "-5s",
        "--end",
        "10s",
    ]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(cue_texts(&output), vec!["Olá, mundo".to_owned(), "Até logo".to_owned()]);
}

#[test]
fn stdin_to_stdout_pipeline() {
    let result = run_with_stdin(&["convert", "-", "-", "--to", "vtt"], SAMPLE.as_bytes());
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(stdout.starts_with("WEBVTT"), "{stdout}");
    assert!(stdout.contains("00:00:01.000 --> 00:00:02.000\nOlá, mundo"), "{stdout}");
    // The status line must not corrupt the subtitle on stdout.
    assert!(!stdout.contains("converted"), "{stdout}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("converted srt -> vtt"));
}

#[test]
fn stdout_without_target_format_is_an_error_for_convert() {
    let result = run_with_stdin(&["convert", "-", "-"], SAMPLE.as_bytes());
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("--to"));
}

#[test]
fn edits_to_stdout_keep_the_input_format() {
    let result = run_with_stdin(&["shift", "-", "-", "--by", "-500ms"], SAMPLE.as_bytes());
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(stdout.starts_with("1\n00:00:00,500 --> 00:00:01,500\n"), "{stdout}");
}

// ---------------------------------------------------------------------------
// Item 6 (2026-12 plan): tolerant parsing by default, `--strict` to fail
// ---------------------------------------------------------------------------

#[test]
fn one_bad_block_is_skipped_with_a_warning_unless_strict() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../legenda-core/tests/fixtures/srt_one_bad_block.srt");
    let directory = temp_dir();
    let output = directory.join("out.srt");

    let result = run(&["shift", fixture.to_str().unwrap(), output.to_str().unwrap(), "--by", "1s"]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("warning: skipped block 2 (line 5): no '-->' timing line"), "{stderr}");
    assert_eq!(cue_texts(&output), vec!["Primeira fala".to_owned(), "Terceira fala".to_owned()]);

    let result = run(&[
        "shift",
        fixture.to_str().unwrap(),
        output.to_str().unwrap(),
        "--by",
        "1s",
        "--strict",
    ]);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("block 2 has no '-->'"));
}

// ---------------------------------------------------------------------------
// Item 8 (2026-12 plan): automatic sync against a reference or audio
// ---------------------------------------------------------------------------

fn srt_from_intervals(intervals: &[(i64, i64)]) -> String {
    let stamp = |ms: i64| {
        format!(
            "{:02}:{:02}:{:02},{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1_000 % 60,
            ms % 1_000
        )
    };
    intervals
        .iter()
        .enumerate()
        .map(|(index, (start, end))| {
            format!("{}\n{} --> {}\nFala {}\n", index + 1, stamp(*start), stamp(*end), index + 1)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn srt_starts(path: &PathBuf) -> Vec<i64> {
    let subtitle = Subtitle::decode(&std::fs::read(path).unwrap(), Format::Srt).unwrap();
    subtitle.plain_cues().unwrap().iter().map(|cue| cue.start.as_millis().round()).collect()
}

#[test]
fn sync_reference_shifts_a_late_subtitle_back() {
    // 30 cues with irregular gaps (hand-written pattern) and the same cues
    // 2.5 s late. The automatic sync must recover the reference timing.
    let reference: Vec<(i64, i64)> = (0..30i64)
        .map(|index| {
            let start = 2_000 + index * 3_100 + (index * index % 7) * 230;
            (start, start + 900 + (index % 4) * 400)
        })
        .collect();
    let late: Vec<(i64, i64)> = reference.iter().map(|(s, e)| (s + 2_500, e + 2_500)).collect();
    let directory = temp_dir();
    let (reference_path, input, output) =
        (directory.join("ref.srt"), directory.join("late.srt"), directory.join("out.srt"));
    std::fs::write(&reference_path, srt_from_intervals(&reference)).unwrap();
    std::fs::write(&input, srt_from_intervals(&late)).unwrap();

    let result = run(&[
        "sync",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--reference",
        reference_path.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{stderr}");
    assert!(stderr.contains("sync: offset -2.500 s, ratio 1/1"), "{stderr}");
    let expected: Vec<i64> = reference.iter().map(|(start, _)| *start).collect();
    assert_eq!(srt_starts(&output), expected);
}

#[test]
fn sync_reference_refuses_an_unrelated_subtitle_unless_forced() {
    let directory = temp_dir();
    let (reference_path, input, output) =
        (directory.join("ref.srt"), directory.join("other.srt"), directory.join("out.srt"));
    // Evenly spaced reference vs a target whose cues are far apart and long:
    // no offset makes them agree better than chance.
    let reference: Vec<(i64, i64)> = (0..40i64).map(|i| (i * 2_000, i * 2_000 + 1_000)).collect();
    let other: Vec<(i64, i64)> =
        (0..5i64).map(|i| (i * 17_000 + 300, i * 17_000 + 9_000)).collect();
    std::fs::write(&reference_path, srt_from_intervals(&reference)).unwrap();
    std::fs::write(&input, srt_from_intervals(&other)).unwrap();
    let arguments = [
        "sync",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--reference",
        reference_path.to_str().unwrap(),
    ];
    let refused = run(&arguments);
    assert_eq!(refused.status.code(), Some(2), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--force"));
    assert!(!output.exists(), "nothing may be written when the sync is refused");

    let mut forced = arguments.to_vec();
    forced.push("--force");
    let result = run(&forced);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(output.exists());
}

#[test]
fn sync_requires_a_method() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    std::fs::write(&input, SAMPLE).unwrap();
    let result = run(&["sync", input.to_str().unwrap(), directory.join("o.srt").to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(2));
}

#[test]
fn sync_audio_recovers_offset() {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        assert!(std::env::var_os("CI").is_none(), "CI installs ffmpeg");
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            b"SKIP sync_audio_recovers_offset: ffmpeg not found on PATH\n",
        );
        return;
    }
    // Tone bursts of 1 kHz at known times; silence elsewhere. Commas inside
    // the expression are escaped for the filtergraph parser.
    let bursts = [(1_000, 2_000), (3_500, 4_200), (6_000, 7_500), (9_000, 9_600), (11_000, 12_500)];
    let gate = bursts
        .iter()
        .map(|(start, end)| format!(r"between(t\,{}\,{})", *start as f64 / 1e3, *end as f64 / 1e3))
        .collect::<Vec<_>>()
        .join("+");
    let directory = temp_dir();
    let audio = directory.join("bursts.wav");
    let generated = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg(format!("aevalsrc=0.5*sin(2*PI*1000*t)*({gate}):s=16000:d=14"))
        .arg("-y")
        .arg(&audio)
        .status()
        .unwrap();
    assert!(generated.success(), "ffmpeg could not generate the tone bursts");

    // The subtitle is 1.5 s late.
    let late: Vec<(i64, i64)> = bursts.iter().map(|(s, e)| (s + 1_500, e + 1_500)).collect();
    let (input, output) = (directory.join("late.srt"), directory.join("out.srt"));
    std::fs::write(&input, srt_from_intervals(&late)).unwrap();
    let result = run(&[
        "sync",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--audio",
        audio.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{stderr}");
    for (start, (burst, _)) in srt_starts(&output).iter().zip(bursts) {
        assert!((start - burst).abs() <= 50, "cue at {start} ms, burst at {burst} ms: {stderr}");
    }
}

// ---------------------------------------------------------------------------
// Item 9 (2026-12 plan): TTML/IMSC 1.1, SBV and LRC through the CLI
// ---------------------------------------------------------------------------

#[test]
fn convert_writes_and_reads_delivery_formats() {
    let directory = temp_dir();
    let input = directory.join("in.srt");
    std::fs::write(&input, SAMPLE).unwrap();

    // SRT -> TTML with a language, -> SBV, -> LRC (hand-written expectations).
    let ttml = directory.join("out.ttml");
    let result =
        run(&["convert", input.to_str().unwrap(), ttml.to_str().unwrap(), "--lang", "pt-BR"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let document = std::fs::read_to_string(&ttml).unwrap();
    assert!(document.contains("xml:lang=\"pt-BR\""), "{document}");
    assert!(document.contains(
        "<p begin=\"00:00:01.000\" end=\"00:00:02.000\" region=\"bottom\">Olá, mundo</p>"
    ));

    let sbv = directory.join("out.sbv");
    assert!(run(&["convert", input.to_str().unwrap(), sbv.to_str().unwrap()]).status.success());
    assert_eq!(
        std::fs::read_to_string(&sbv).unwrap(),
        "0:00:01.000,0:00:02.000\nOlá, mundo\n\n0:00:03.000,0:00:04.000\nAté logo\n"
    );

    let lrc = directory.join("out.lrc");
    assert!(run(&["convert", input.to_str().unwrap(), lrc.to_str().unwrap()]).status.success());
    assert_eq!(
        std::fs::read_to_string(&lrc).unwrap(),
        "[00:01.00]Olá, mundo\n[00:02.00]\n[00:03.00]Até logo\n[00:04.00]\n"
    );

    // TTML and SBV read back into SRT with the original cues.
    for source in [&ttml, &sbv] {
        let back = directory.join("back.srt");
        let result = run(&["convert", source.to_str().unwrap(), back.to_str().unwrap()]);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        assert_eq!(std::fs::read_to_string(&back).unwrap(), SAMPLE);
    }
    // LRC is write-only.
    let result =
        run(&["convert", lrc.to_str().unwrap(), directory.join("x.srt").to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(2));
}

#[test]
fn edits_keep_a_delivery_format_output() {
    let directory = temp_dir();
    let input = directory.join("in.sbv");
    let output = directory.join("out.sbv");
    std::fs::write(&input, "0:00:01.000,0:00:02.000\nUm\n").unwrap();
    let result = run(&["shift", input.to_str().unwrap(), output.to_str().unwrap(), "--by", "1.5s"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "0:00:02.500,0:00:03.500\nUm\n");
}

#[test]
fn karaoke_reads_a_transcript_saved_by_powershell() {
    // Windows PowerShell's `>` writes UTF-16 with a BOM, `-Encoding utf8`
    // writes UTF-8 with one. Both used to be rejected.
    let json = r#"{"words":[{"word":"Olá","start":0,"end":1}]}"#;
    let utf8_bom = [b"\xEF\xBB\xBF", json.as_bytes()].concat();
    let utf16_bom: Vec<u8> = json.encode_utf16().fold(vec![0xFF, 0xFE], |mut bytes, unit| {
        bytes.extend(unit.to_le_bytes());
        bytes
    });
    let directory = temp_dir();
    for (name, bytes) in [("utf8.json", utf8_bom), ("utf16.json", utf16_bom)] {
        let input = directory.join(name);
        let output = directory.join("out.ass");
        std::fs::write(&input, bytes).unwrap();
        let result = run(&["karaoke", input.to_str().unwrap(), "-o", output.to_str().unwrap()]);
        assert!(result.status.success(), "{name}: {}", String::from_utf8_lossy(&result.stderr));
        let written = std::fs::read_to_string(&output).unwrap();
        assert!(written.to_lowercase().contains("olá"), "{name}: {written}");
    }
}

#[test]
fn karaoke_works_in_a_pipe() {
    let json = r#"{"words":[{"word":"oi","start":0,"end":1}]}"#;
    let result = run_with_stdin(&["karaoke", "-", "-o", "-"], json.as_bytes());
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let stdout = String::from_utf8(result.stdout).unwrap();
    // Only the subtitle goes to standard output; the summary goes to stderr.
    assert!(stdout.starts_with("[Script Info]"), "{stdout}");
    assert!(stdout.lines().last().unwrap().starts_with("Dialogue:"), "{stdout}");
}
