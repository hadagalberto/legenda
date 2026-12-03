//! Regression tests for the independent-review findings (milestone 8).
//!
//! Every expected value in this file is derived by hand from the SPEC, the
//! official ASR writer source, or simple arithmetic written out in a comment.
//! No expected value is taken from a snapshot accepted without reading it and
//! no oracle is computed by the library under test.

use legenda_core::ass;
use legenda_core::encoding::{self, Encoding};
use legenda_core::karaoke::{render, KaraokeOptions, KaraokePreset};
use legenda_core::lint::{LintConfig, LintReport, LintRule};
use legenda_core::ops::{self, visible_char_count, FrameRate};
use legenda_core::reflow::{self, Preset, ReflowOptions};
use legenda_core::time::Time;
use legenda_core::transcript::{parse_transcript, TranscriptFormat, Word};
use legenda_core::{warnings, PlainCue};

fn cue(start_ms: i64, end_ms: i64, text: &str) -> PlainCue {
    PlainCue::new(Time::from_millis(start_ms), Time::from_millis(end_ms), text.to_owned())
}

fn word(text: &str, start_ms: i64, end_ms: i64) -> Word {
    Word {
        text: text.to_owned(),
        start: Time::from_millis(start_ms),
        end: Time::from_millis(end_ms),
        score: None,
    }
}

fn netflix() -> ReflowOptions {
    ReflowOptions::new(Preset::NetflixPtBr, FrameRate::FPS_24).unwrap()
}

// ---------------------------------------------------------------------------
// HIGH: karaoke \k fill must cover gaps and start each word on its spoken time
// ---------------------------------------------------------------------------

/// Pulls the numeric argument of every `\kNN` tag (not `\kfNN`) out of an ASS
/// dialogue line, in text order.
fn k_values(text: &str) -> Vec<i64> {
    let bytes = text.as_bytes();
    let mut result = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b'\\' && bytes[index + 1] == b'k' {
            let next = bytes.get(index + 2).copied();
            if next.is_some_and(|byte| byte == b'f' || byte == b'o') {
                index += 2;
                continue;
            }
            let mut end = index + 2;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end > index + 2 {
                result.push(text[index + 2..end].parse().unwrap());
                index = end;
                continue;
            }
        }
        index += 1;
    }
    result
}

/// First timestamp (ms) of each `\t(from,to,...)` transform.
fn transform_starts(text: &str) -> Vec<i64> {
    let bytes = text.as_bytes();
    let mut result = Vec::new();
    let pattern = b"\\t(";
    let mut index = 0;
    while index + pattern.len() <= bytes.len() {
        if &bytes[index..index + pattern.len()] == pattern {
            let mut end = index + pattern.len();
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            result.push(text[index + pattern.len()..end].parse().unwrap());
            index = end;
            continue;
        }
        index += 1;
    }
    result
}

#[test]
fn karaoke_fill_covers_gaps_and_starts_each_word_at_its_spoken_time() {
    // Four words spoken at 1000/1450/1850/2250 ms, each ~350 ms long. The
    // line runs from the first word's start (1000 ms) to the last word's end
    // (2600 ms): 1600 ms = 160 centiseconds. ASS \k durations are cumulative,
    // so the four fills must be:
    //   word 1: 1000 -> 1450 = 45 cs   (includes the 110 ms gap after speech)
    //   word 2: 1450 -> 1850 = 40 cs
    //   word 3: 1850 -> 2250 = 40 cs
    //   word 4: 2250 -> 2600 = 35 cs
    // Sum = 160 cs. The old code emitted only spoken durations
    // (\k35 \k35 \k35 \k35 = 140 cs, with \t(450) following a \k35), so the
    // fill drifted ahead of the voice by the accumulated gaps.
    let words = vec![
        word("um", 1_000, 1_350),
        word("dois", 1_450, 1_800),
        word("tres", 1_850, 2_200),
        word("quatro", 2_250, 2_600),
    ];
    let document = render(&words, &KaraokeOptions::new(KaraokePreset::Karaoke)).unwrap();
    let text = ass::write(&document).unwrap();
    let reparsed = ass::parse(&text).unwrap();
    let dialogues = reparsed.dialogues();
    assert_eq!(dialogues.len(), 1, "four short words must form one page");
    let (format, event) = dialogues[0];
    let body = event.text(format).unwrap();

    let durations = k_values(body);
    assert_eq!(durations, [45, 40, 40, 35], "cumulative \\k fill: {body}");
    assert_eq!(durations.iter().sum::<i64>(), 160, "fill must span 1000..2600 ms");

    // The pop-in transform for word N fires at that word's spoken start, so
    // the end of fill N and the start of transform N+1 must coincide.
    let starts = transform_starts(body);
    assert!(starts.contains(&450), "word 2 transform must start at 450 ms: {body}");
    assert!(starts.contains(&850), "word 3 transform must start at 850 ms: {body}");
    assert!(starts.contains(&1_250), "word 4 transform must start at 1250 ms: {body}");
}

// ---------------------------------------------------------------------------
// HIGH: whisper.cpp -ojf uses offsets.from/to (milliseconds)
// ---------------------------------------------------------------------------

#[test]
fn whisper_cpp_real_ojf_full_json_offsets_from_to() {
    // The official writer (whisper.cpp examples/cli/cli.cpp, times_o()) emits
    // `offsets: {"from": t0*10, "to": t1*10}` with t0/t1 in centiseconds, i.e.
    // millisecond integers, and `tokens[].offsets` with the same shape. It
    // never emits `start`/`end` inside `offsets`.
    let json = include_str!("fixtures/whisper_cpp_full_ojf.json");
    let transcript = parse_transcript(json).unwrap();
    assert_eq!(transcript.format, TranscriptFormat::WhisperCpp);
    assert_eq!(transcript.segments.len(), 2);
    assert_eq!(transcript.words.len(), 4);
    assert_eq!(transcript.words[0].text, "Olá");
    assert_eq!(transcript.words[0].start, Time::from_millis(1_000));
    assert_eq!(transcript.words[0].end, Time::from_millis(1_600));
    assert_eq!(transcript.words[1].text, "mundo");
    assert_eq!(transcript.words[1].start, Time::from_millis(1_650));
    assert_eq!(transcript.words[1].end, Time::from_millis(2_500));
    assert_eq!(transcript.words[2].start, Time::from_millis(2_600));
    assert_eq!(transcript.words[3].end, Time::from_millis(3_200));
}

// ---------------------------------------------------------------------------
// HIGH: reflow must split long cues by text length across time
// ---------------------------------------------------------------------------

#[test]
fn reflow_splits_a_142_character_cue_into_linted_lines() {
    // 11 words of 12 visible characters plus 10 spaces = 11*12 + 10 = 142.
    let text = (0..11).map(|i| format!("w{i:02}abcdefghi")).collect::<Vec<_>>().join(" ");
    assert_eq!(visible_char_count(&text), 142);

    let mut cues = vec![cue(1_000, 3_000, &text)];
    let before: Vec<String> = ops::word_tokens(&text);
    reflow::reflow(&mut cues, &netflix()).unwrap();
    let after: Vec<String> = cues.iter().flat_map(|cue| ops::word_tokens(&cue.text)).collect();
    assert_eq!(before, after, "reflow must not lose or duplicate words");
    assert!(cues.len() >= 2, "142 chars cannot fit in one 2-line cue");

    let config = LintConfig::netflix_ptbr(FrameRate::FPS_24, false).unwrap();
    let report = LintReport::new(&cues, &config);
    assert!(!report.issues.iter().any(|issue| issue.rule == LintRule::LineLength));
    assert!(!report.issues.iter().any(|issue| issue.rule == LintRule::TooManyLines));
    assert!(!report.issues.iter().any(|issue| issue.rule == LintRule::TooLong));
    assert!(!report.issues.iter().any(|issue| issue.rule == LintRule::Overlap));
    assert!(!report.issues.iter().any(|issue| issue.rule == LintRule::Gap));
    for cue in &cues {
        assert!(cue.end > cue.start);
        assert!(cue.text.lines().all(|line| visible_char_count(line) <= 42));
    }
}

// ---------------------------------------------------------------------------
// HIGH (design): CPS extension may use only the gap before the next cue
// ---------------------------------------------------------------------------

#[test]
fn cps_extension_never_moves_a_later_cue_start() {
    // The third cue needs far more than 100 ms to be readable. The old code
    // extended it and shifted every following cue forward by the same delta,
    // moving "Quarto" from 10 s to ~19 s. With the gap-limited policy the
    // fourth cue must still start at exactly 10 s; any unmet CPS requirement
    // is left for `lint` to report instead.
    let mut cues = vec![
        cue(0, 1_000, "Curto"),
        cue(2_000, 2_100, "Este texto e realmente bastante longo"),
        cue(4_000, 4_100, "Outro texto tambem bem longo aqui"),
        cue(10_000, 11_000, "Quarto"),
    ];
    reflow::reflow(&mut cues, &netflix()).unwrap();
    let fourth = cues.iter().find(|cue| cue.text.contains("Quarto")).expect("fourth cue");
    assert_eq!(fourth.start, Time::from_millis(10_000));
    assert_eq!(fourth.end, Time::from_millis(11_000));
    assert!(cues.iter().all(|cue| cue.start <= Time::from_millis(10_000)));
}

// ---------------------------------------------------------------------------
// MED: shifting before zero clamps / drops and warns
// ---------------------------------------------------------------------------

#[test]
fn shift_to_negative_time_clamps_drops_and_warns() {
    let _ = warnings::take();
    let mut cues = vec![
        cue(0, 1_000, "gone"),        // -5000..-4000 -> dropped
        cue(3_000, 6_000, "partial"), // -2000.. 1000 -> start clamped to 0
        cue(8_000, 9_000, "keep"),    //  3000.. 4000 -> untouched
    ];
    let emitted = ops::shift(&mut cues, Time::from_millis(-5_000)).unwrap();

    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].text, "partial");
    assert_eq!(cues[0].start, Time::ZERO);
    assert_eq!(cues[0].end, Time::from_millis(1_000));
    assert_eq!(cues[1].text, "keep");
    assert_eq!(cues[1].start, Time::from_millis(3_000));

    assert!(emitted.iter().any(|message| message.contains("dropped")), "{emitted:?}");
    assert!(emitted.iter().any(|message| message.contains("clamp")), "{emitted:?}");
}

#[test]
fn every_writer_formats_negative_time_as_zero() {
    // A writer can never emit "-00:00:05,000": the parser rejects it, so the
    // round-trip guarantee would break. Defensive clamping belongs in the
    // shared formatter used by SRT, WebVTT and ASS alike.
    let negative = Time::from_millis(-5_000);
    assert_eq!(negative.format_srt(), "00:00:00,000");
    assert_eq!(negative.format_vtt(), "00:00:00.000");
    // 2026-12 review follow-up: single-digit ASS hour (SSA spec, Aegisub, ffmpeg).
    assert_eq!(negative.format_ass(), "0:00:00.00");
}

// ---------------------------------------------------------------------------
// MED: per-sequence UTF-8 -> windows-1252 fallback
// ---------------------------------------------------------------------------

#[test]
fn stray_cp1252_byte_does_not_mojibake_the_whole_utf8_file() {
    let _ = warnings::take();
    // "Ação" is 41 C3 A7 C3 A3 6F in UTF-8. One stray 0x92 (cp1252 right
    // single quote) used to make `detect` classify the whole file as cp1252,
    // turning the valid sequences into "AÃ§Ã£o". Only the stray byte may be
    // remapped; the result must be "Ação" + U+2019 + "!".
    let mut bytes = b"A".to_vec();
    bytes.extend_from_slice("ção".as_bytes());
    bytes.push(0x92);
    bytes.extend_from_slice(b"!");

    let (text, detected) = encoding::decode(&bytes);
    assert_eq!(text, "Ação’!");
    assert_eq!(detected, Encoding::Utf8With1252Fallback);
    let warnings = warnings::take();
    assert!(warnings.iter().any(|message| message.contains("windows-1252")), "{warnings:?}");
}

#[test]
fn pure_cp1252_file_is_still_reported_as_windows_1252() {
    let _ = warnings::take();
    let bytes = [0x4F, 0x6C, 0xE1, 0x2C, 0x20, 0x80];
    let (text, detected) = encoding::decode(&bytes);
    assert_eq!(text, "Olá, €");
    assert_eq!(detected, Encoding::Windows1252);
}

// ---------------------------------------------------------------------------
// LOW: lint overlap units
// ---------------------------------------------------------------------------

#[test]
fn lint_overlap_values_are_reported_in_seconds_like_every_other_rule() {
    // Cue 1 ends at 2.000 s, cue 2 starts at 1.500 s. Values are in SECONDS
    // as for CPS/gap issues. The old code wrote 1500.0 / 2000.0 (milliseconds)
    // here while every other rule used seconds.
    //
    // Item 4 (2026-12 plan): `value` is the overlap length, 2.000 - 1.500 =
    // 0.5 s, and `limit` is 0 (no overlap is allowed). The previous assertion
    // expected value = start (1.5) and limit = previous end (2.0), which
    // printed "value: 4.000, limit: 4.001" for a 1 ms overlap: meaningless.
    let config = LintConfig::netflix_ptbr(FrameRate::FPS_24, false).unwrap();
    let report =
        LintReport::new(&[cue(1_000, 2_000, "Primeira"), cue(1_500, 3_000, "Segunda")], &config);
    let overlap =
        report.issues.iter().find(|issue| issue.rule == LintRule::Overlap).expect("overlap issue");
    assert!((overlap.value - 0.5).abs() < 1e-9, "overlap length in seconds: {overlap:?}");
    assert!(overlap.limit.abs() < 1e-9, "limit is zero: {overlap:?}");
}

// ---------------------------------------------------------------------------
// Item 4 (2026-12 plan): reflow splits inside the source interval and never
// strands an article at the end of a line
// ---------------------------------------------------------------------------

const ITEM4_TEXT: &str = "Eu não sei se você percebeu, mas o cachorro da vizinha comeu todo o \
                          bolo de chocolate que a gente fez ontem.";

/// The plan's evidence input: a 108-character cue at 1.000 -> 4.000 followed
/// by a cue at 4.000, reflowed with `--preset netflix-ptbr --fps 25`.
fn item4_reflowed() -> Vec<PlainCue> {
    assert_eq!(visible_char_count(ITEM4_TEXT), 108);
    let mut cues = vec![cue(1_000, 4_000, ITEM4_TEXT), cue(4_000, 5_000, "Rápido!")];
    let options = ReflowOptions::new(Preset::NetflixPtBr, FrameRate::FPS_25).unwrap();
    reflow::reflow(&mut cues, &options).unwrap();
    cues
}

fn item4_lines(cues: &[PlainCue]) -> Vec<String> {
    cues.iter()
        .filter(|cue| !cue.text.contains("Rápido"))
        .flat_map(|cue| cue.text.lines().map(str::to_owned).collect::<Vec<_>>())
        .collect()
}

#[test]
fn reflow_split_stays_inside_the_original_interval() {
    let cues = item4_reflowed();
    let next = cues.iter().find(|cue| cue.text == "Rápido!").expect("next cue");
    // The following cue is never moved.
    assert_eq!(next.start, Time::from_millis(4_000));
    assert_eq!(next.end, Time::from_millis(5_000));
    let parts: Vec<&PlainCue> = cues.iter().filter(|cue| cue.text != "Rápido!").collect();
    assert!(parts.len() >= 2, "108 characters need more than one 2x42 cue: {parts:?}");
    for part in &parts {
        assert!(Time::from_millis(1_000) <= part.start, "{part:?}");
        assert!(part.start < part.end, "{part:?}");
        assert!(part.end <= Time::from_millis(4_000), "{part:?}");
        assert!(part.start < next.start, "a part starts at or after the next cue: {part:?}");
    }
    for pair in parts.windows(2) {
        assert!(pair[0].end <= pair[1].start, "parts overlap: {pair:?}");
    }
    let words: Vec<String> = parts.iter().flat_map(|cue| ops::word_tokens(&cue.text)).collect();
    assert_eq!(words, ops::word_tokens(ITEM4_TEXT));
}

#[test]
fn reflow_output_is_lint_clean_on_this_input() {
    let cues = item4_reflowed();
    let config = LintConfig::netflix_ptbr(FrameRate::FPS_25, false).unwrap();
    let report = LintReport::new(&cues, &config);
    for issue in &report.issues {
        assert!(
            !matches!(
                issue.rule,
                LintRule::Overlap
                    | LintRule::TooShort
                    | LintRule::LineLength
                    | LintRule::TooManyLines
            ),
            "{issue:?} in {cues:?}"
        );
    }
}

#[test]
fn reflow_never_ends_a_line_with_an_article() {
    // Portuguese articles and prepositions (and their contractions) that must
    // stay on the same line as the word they introduce. Written out here,
    // independently of the list inside reflow.rs.
    const FORBIDDEN_LAST_WORDS: &[&str] = &[
        "o", "a", "os", "as", "um", "uma", "uns", "umas", "de", "da", "do", "das", "dos", "em",
        "no", "na", "nos", "nas", "ao", "aos", "à", "às", "por", "para", "com", "sem", "num",
        "numa",
    ];
    let lines = item4_lines(&item4_reflowed());
    assert!(lines.len() >= 3, "{lines:?}");
    for line in &lines {
        let last = line.split_whitespace().last().unwrap_or_default().to_lowercase();
        assert!(
            !FORBIDDEN_LAST_WORDS.contains(&last.as_str()),
            "line ends with {last:?}: {lines:?}"
        );
    }
}

#[test]
fn reflow_prefers_breaking_after_comma() {
    // Hand-derived (42 characters per line, two lines per cue): the text
    // needs three lines. Breaking after "percebeu," (28 chars) leaves
    // "mas o cachorro da vizinha comeu todo" (36) and
    // "o bolo de chocolate que a gente fez ontem." (42): every line fits,
    // no line ends with an article or preposition, and the first break is
    // at the comma. Guide I.11 ranks a break after punctuation above line
    // balance, so this packing must win over e.g. "... percebeu, mas" /
    // "o cachorro da vizinha comeu todo o bolo" / "de chocolate ...", which
    // also fits but does not break at the comma.
    let lines = item4_lines(&item4_reflowed());
    assert_eq!(
        lines,
        vec![
            "Eu não sei se você percebeu,".to_owned(),
            "mas o cachorro da vizinha comeu todo".to_owned(),
            "o bolo de chocolate que a gente fez ontem.".to_owned(),
        ]
    );
    assert!(lines[0].ends_with("percebeu,"));
}

// ---------------------------------------------------------------------------
// 2026-12 review follow-up: the ASS hour has a single digit
// ---------------------------------------------------------------------------
//
// Oracles, none computed by legenda:
// - SSA v4.00+ specification, [Events] "Start"/"End": "Hrs:Mins:Secs:hundredths"
//   written as `0:00:00:00`, one hour digit.
// - Aegisub `AssTime::GetAssFormatted` writes `H:MM:SS.cc` with one hour digit.
// - FFmpeg (`ffmpeg -i in.srt out.ass`) turns the SRT cue
//   `00:00:01,000 --> 00:00:02,500` / `Oi` into the line written below.
// - libass reads event times with `%d:%d:%d.%d`, so both `0:` and `00:` parse.

const ONE_CUE_SRT: &str = "1\n00:00:01,000 --> 00:00:02,500\nOi\n";

#[test]
fn ass_writer_uses_a_single_digit_hour_like_ffmpeg() {
    use legenda_core::{convert, Format, Subtitle};
    let srt = Subtitle::decode(ONE_CUE_SRT.as_bytes(), Format::Srt).unwrap();
    let ass = convert::convert(&srt, Format::Ass).unwrap();
    let text = String::from_utf8(ass.encode().unwrap()).unwrap();
    // Copied from FFmpeg's output for the same input.
    assert!(text.contains("\nDialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Oi\n"), "{text}");
    assert!(!text.contains("00:00:01.00"), "{text}");
}

#[test]
fn ass_hour_is_unpadded_and_keeps_every_digit_past_nine_hours() {
    // H:MM:SS.cc written out by hand.
    assert_eq!(Time::from_millis(0).format_ass(), "0:00:00.00");
    assert_eq!(Time::from_hms_millis(9, 59, 59, 990).unwrap().format_ass(), "9:59:59.99");
    // Ten hours does not fit one digit. Aegisub and FFmpeg clamp to
    // 9:59:59.99; legenda keeps the real time, which libass reads (`%d`).
    assert_eq!(Time::from_hms_millis(10, 0, 0, 0).unwrap().format_ass(), "10:00:00.00");
    assert_eq!(Time::from_hms_millis(12, 34, 56, 780).unwrap().format_ass(), "12:34:56.78");
}

#[test]
fn ass_parser_accepts_padded_and_unpadded_hours() {
    let one_second = Time::from_millis(1_000);
    assert_eq!(Time::parse_ass("0:00:01.00").unwrap(), one_second);
    assert_eq!(Time::parse_ass("00:00:01.00").unwrap(), one_second);
    // 10 h = 10 * 3_600_000 ms.
    assert_eq!(Time::parse_ass("10:00:00.00").unwrap(), Time::from_millis(36_000_000));
}

fn ass_with_times(start: &str, end: &str) -> String {
    format!(
        "[Script Info]\nScriptType: v4.00+\n\n[Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
         Dialogue: 0,{start},{end},Default,,0,0,0,,Oi\n"
    )
}

#[test]
fn shifting_an_ass_file_keeps_its_hour_style() {
    use legenda_core::{Format, Subtitle};
    // A file written with zero-padded hours (some tools do this) keeps them
    // after an in-place edit; an unpadded file stays unpadded. +1 s each.
    for (start, end, shifted_start, shifted_end) in [
        ("00:00:01.00", "00:00:02.00", "00:00:02.00", "00:00:03.00"),
        ("0:00:01.00", "0:00:02.00", "0:00:02.00", "0:00:03.00"),
    ] {
        let input = ass_with_times(start, end);
        let mut document = Subtitle::decode(input.as_bytes(), Format::Ass).unwrap();
        ops::shift_document(&mut document, Time::from_millis(1_000)).unwrap();
        let written = String::from_utf8(document.encode().unwrap()).unwrap();
        assert_eq!(written, ass_with_times(shifted_start, shifted_end));
    }
}

#[test]
fn replacing_ass_cues_keeps_a_zero_padded_hour() {
    use legenda_core::{Format, Subtitle};
    let input = ass_with_times("00:00:01.00", "00:00:02.00");
    let mut document = Subtitle::decode(input.as_bytes(), Format::Ass).unwrap();
    document.replace_plain_cues(&[cue(3_000, 4_500, "Oi")]).unwrap();
    let written = String::from_utf8(document.encode().unwrap()).unwrap();
    assert_eq!(written, ass_with_times("00:00:03.00", "00:00:04.50"));
}
