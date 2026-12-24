//! Regression tests for the 2026-12-24 audit (`docs/AUDIT-2026-12-24.md`).
//!
//! Every expected value was worked out by hand from the input, a format
//! specification or ffmpeg's behaviour, never copied from the library.

use legenda_core::delivery::DeliveryFormat;
use legenda_core::karaoke::{self, KaraokeOptions, KaraokePreset};
use legenda_core::lint::{lint, LintConfig, LintRule};
use legenda_core::ops;
use legenda_core::reflow::{reflow, ReflowOptions};
use legenda_core::transcript::{parse_transcript, Word};
use legenda_core::{Format, FrameRate, PlainCue, Rational, ReflowPreset, Subtitle, Time};

fn cue(start_ms: i64, end_ms: i64, text: &str) -> PlainCue {
    PlainCue::new(Time::from_millis(start_ms), Time::from_millis(end_ms), text)
}

fn interval(cue: &PlainCue) -> (Time, Time) {
    (cue.start, cue.end)
}

#[test]
fn reflow_never_accumulates_drift_over_simultaneous_cues() {
    // Dialogue and an on-screen sign share the same two seconds, 50 times.
    // Neither can be shortened to make room for the other, so both keep
    // their times and `lint` reports the overlap. Each pair used to push
    // every later cue 85 ms further and cut the dialogue to 1 ms.
    let mut cues: Vec<PlainCue> = (0..50)
        .flat_map(|k| {
            [cue(k * 4_000, k * 4_000 + 2_000, "Fala"), cue(k * 4_000, k * 4_000 + 2_000, "Placa")]
        })
        .collect();
    let original = cues.clone();
    let options = ReflowOptions::new(ReflowPreset::NetflixPtBr, FrameRate::FPS_24).unwrap();
    reflow(&mut cues, &options).unwrap();
    assert_eq!(cues, original);
}

#[test]
fn reflow_handles_overlapping_cues_with_fractional_milliseconds() {
    // Frames 1000-1048 and 1001-1049 at 24000/1001 fps. By hand:
    // 1000 * 1001 / 24000 = 41.70833 s, 1048 -> 43.71033, 1001 -> 41.75004,
    // 1049 -> 43.75204. Rounded up to milliseconds: 41.709-43.711 and
    // 41.751-43.753. The first cue used to end at 125.126 s: the numerator
    // of 125125/3 ms was read as a whole number of milliseconds.
    let frame = |n: i64| Time::from_rational_seconds(Rational::new(n * 1_001, 24_000).unwrap());
    let mut cues = vec![
        PlainCue::new(frame(1_000), frame(1_048), "um"),
        PlainCue::new(frame(1_001), frame(1_049), "dois"),
    ];
    let options = ReflowOptions::new(ReflowPreset::NetflixPtBr, FrameRate::FPS_24).unwrap();
    reflow(&mut cues, &options).unwrap();
    assert_eq!(interval(&cues[0]), (Time::from_millis(41_709), Time::from_millis(43_711)));
    assert_eq!(interval(&cues[1]), (Time::from_millis(41_751), Time::from_millis(43_753)));
}

#[test]
fn reflow_still_trims_an_overlap_that_has_room() {
    // 1.0-3.5 s overlaps 3.0 s; the gap is 84 ms (two frames at 24 fps,
    // rounded up), so the first cue ends at 2.916 s and nothing else moves.
    let mut cues = vec![cue(1_000, 3_500, "um"), cue(3_000, 5_000, "dois")];
    let options = ReflowOptions::new(ReflowPreset::NetflixPtBr, FrameRate::FPS_24).unwrap();
    reflow(&mut cues, &options).unwrap();
    assert_eq!(interval(&cues[0]), (Time::from_millis(1_000), Time::from_millis(2_916)));
    assert_eq!(interval(&cues[1]), (Time::from_millis(3_000), Time::from_millis(5_000)));
}

/// `(text, start ms, end ms)` of every word; fails on a non-millisecond time.
fn timings(words: &[Word]) -> Vec<(&str, i64, i64)> {
    let millis = |time: Time| {
        let value = time.as_millis();
        assert_eq!(value.den(), 1, "{time:?} is not a whole millisecond");
        value.num()
    };
    words.iter().map(|word| (word.text.as_str(), millis(word.start), millis(word.end))).collect()
}

#[test]
fn a_run_of_untimed_words_fits_before_the_next_timed_word() {
    // WhisperX leaves numerals untimed. `2024 2025` must share the half
    // second between `Em` (ends 1.0) and `foi` (starts 1.5): same length, so
    // 1.0-1.25 and 1.25-1.5. `2025` used to run from 3.5 back to 1.5.
    let transcript = parse_transcript(
        r#"{"segments":[{"start":0,"end":10,"words":[
            {"word":"Em","start":0,"end":1},{"word":"2024"},{"word":"2025"},
            {"word":"foi","start":1.5,"end":2},{"word":"bom","start":2.1,"end":10}]}]}"#,
    )
    .unwrap();
    assert_eq!(
        timings(&transcript.words),
        [
            ("Em", 0, 1_000),
            ("2024", 1_000, 1_250),
            ("2025", 1_250, 1_500),
            ("foi", 1_500, 2_000),
            ("bom", 2_100, 10_000)
        ]
    );
}

#[test]
fn a_trailing_run_of_untimed_words_ends_with_the_segment() {
    // One second is left after `sala` for `234` and `1`: weights 3 and 1, so
    // 3.0-3.75 and 3.75-4.0. `1` used to run from 4.5 back to 4.0.
    let transcript = parse_transcript(
        r#"{"segments":[{"start":0,"end":4,"words":[
            {"word":"sala","start":0,"end":3},{"word":"234"},{"word":"1"}]}]}"#,
    )
    .unwrap();
    assert_eq!(
        timings(&transcript.words),
        [("sala", 0, 3_000), ("234", 3_000, 3_750), ("1", 3_750, 4_000)]
    );
}

#[test]
fn whisper_cpp_word_pieces_are_joined_and_control_tokens_dropped() {
    // The shape `whisper-cli -ojf` writes: a word starts with a space, its
    // remaining pieces and the punctuation do not, and the segment is framed
    // by `[_BEG_]` and `[_TT_n]` timestamp tokens.
    let transcript = parse_transcript(
        r#"{"transcription":[{"offsets":{"from":0,"to":2000},"text":" Olá, inacreditável!","tokens":[
            {"text":"[_BEG_]","offsets":{"from":0,"to":0},"p":0.9},
            {"text":" Olá","offsets":{"from":0,"to":400},"p":0.9},
            {"text":",","offsets":{"from":400,"to":500},"p":0.8},
            {"text":" in","offsets":{"from":500,"to":700},"p":0.9},
            {"text":"acred","offsets":{"from":700,"to":1100},"p":0.5},
            {"text":"itável","offsets":{"from":1100,"to":1700},"p":0.7},
            {"text":"!","offsets":{"from":1700,"to":2000},"p":0.9},
            {"text":"[_TT_100]","offsets":{"from":2000,"to":2000},"p":0.4}]}]}"#,
    )
    .unwrap();
    assert_eq!(timings(&transcript.words), [("Olá,", 0, 500), ("inacreditável!", 500, 2_000)]);
    assert_eq!(transcript.words[1].score, Some(0.5));
}

#[test]
fn whisper_cpp_tokens_of_unspaced_scripts_stay_separate() {
    let transcript = parse_transcript(
        r#"{"transcription":[{"offsets":{"from":0,"to":2000},"text":" 今日は、晴れ","tokens":[
            {"text":" 今日","offsets":{"from":0,"to":500}},
            {"text":"は","offsets":{"from":500,"to":800}},
            {"text":"、","offsets":{"from":800,"to":1000}},
            {"text":"晴れ","offsets":{"from":1000,"to":2000}}]}]}"#,
    )
    .unwrap();
    assert_eq!(
        timings(&transcript.words),
        [("今日", 0, 500), ("は、", 500, 1_000), ("晴れ", 1_000, 2_000)],
        "punctuation joins the word before it; two letters do not join"
    );
}

/// Writes one cue as TTML, checks the XML with an independent parser and
/// returns what legenda reads back.
fn ttml_round_trip(text: &str) -> String {
    let document = DeliveryFormat::Ttml.write(&[cue(1_000, 2_000, text)], "pt-BR");
    roxmltree::Document::parse(&document)
        .unwrap_or_else(|error| panic!("{text:?} gives malformed XML: {error}\n{document}"));
    let cues = DeliveryFormat::Ttml.parse(&document).unwrap();
    assert_eq!(cues.len(), 1);
    cues[0].text.clone()
}

#[test]
fn ttml_is_well_formed_for_unbalanced_markup_and_control_characters() {
    // `{\\i1}aberto` in ASS has no closing tag; it lasts to the end of the cue.
    assert_eq!(ttml_round_trip("<i>aberto"), "<i>aberto</i>");
    assert_eq!(ttml_round_trip("solto</i> fim"), "solto fim");
    assert_eq!(ttml_round_trip("<b>x<i>y</b>z</i>"), "<b>x<i>y</i></b><i>z</i>");
    // U+000B is not an XML 1.0 `Char`, not even as `&#11;`.
    assert_eq!(ttml_round_trip("oi\u{b}z"), "oiz");
}

#[test]
fn ttml_keeps_literal_angle_brackets() {
    assert_eq!(ttml_round_trip("a < b e c > d"), "a < b e c > d");
    assert_eq!(ttml_round_trip("eu <3 você"), "eu <3 você");
}

#[test]
fn a_comparison_is_not_markup_in_any_format() {
    // `< b e c >` starts with a space, so it is not a tag. WebVTT output used
    // to be `a <b> d`: the text between the signs was lost.
    let text = "a < b e c > d";
    for format in [Format::Srt, Format::Vtt, Format::Ass] {
        let written = Subtitle::from_plain(format, &[cue(1_000, 2_000, text)]).unwrap();
        let read = Subtitle::decode(&written.encode().unwrap(), format).unwrap();
        assert_eq!(read.plain_cues().unwrap()[0].text, text, "{}", format.name());
    }
}

#[test]
fn formats_without_markup_keep_literal_brackets() {
    let cues = [cue(1_000, 2_000, "<i>se</i> a < b então {x} fim")];
    assert_eq!(
        DeliveryFormat::Sbv.write(&cues, ""),
        "0:00:01.000,0:00:02.000\nse a < b então {x} fim\n"
    );
    assert_eq!(
        DeliveryFormat::Lrc.write(&cues, ""),
        "[00:01.00]se a < b então {x} fim\n[00:02.00]\n"
    );
}

#[test]
fn reading_speed_counts_the_text_after_a_literal_bracket() {
    // `5 < 6` is five characters; markup is none.
    assert_eq!(ops::visible_char_count("5 < 6"), 5);
    assert_eq!(ops::visible_char_count("{\\an8}<font color=\"#FFF\">5</font> <b>< 6</b>"), 5);
}

/// `(start ms, text)` of every cue in a document.
fn starts_and_texts(input: &str, format: Format) -> Vec<(i64, String)> {
    let document = Subtitle::decode(input.as_bytes(), format).unwrap();
    let cues = document.plain_cues().unwrap();
    cues.into_iter().map(|cue| (cue.start.as_millis().num(), cue.text)).collect()
}

fn owned(expected: &[(i64, &str)]) -> Vec<(i64, String)> {
    expected.iter().map(|(start, text)| (*start, (*text).to_owned())).collect()
}

#[test]
fn srt_cues_without_a_blank_line_between_them_are_separate() {
    // ffmpeg 9.0 reads the same three cues from this input. Cue 2 used to be
    // shown as text of cue 1, index and timing line included.
    let input = "1\n00:00:01,000 --> 00:00:02,000\num\n\
                 2\n00:00:03,000 --> 00:00:04,000\ndois\n\n\
                 3\n00:00:05,000 --> 00:00:06,000\ntrês --> fim\n";
    assert_eq!(
        starts_and_texts(input, Format::Srt),
        owned(&[(1_000, "um"), (3_000, "dois"), (5_000, "três --> fim")])
    );
}

#[test]
fn vtt_timing_lines_start_a_cue_without_a_blank_line() {
    // WebVTT spec, "collect a WebVTT block": a line with `-->` ends the
    // header, and a second one ends the current cue. A line before it is
    // text of the previous cue, not an identifier.
    let input = "WEBVTT\n00:01.000 --> 00:02.000\num\n00:03.000 --> 00:04.000\ndois\n\n\
                 00:05.000 --> 00:06.000\ntrês\n";
    assert_eq!(
        starts_and_texts(input, Format::Vtt),
        owned(&[(1_000, "um"), (3_000, "dois"), (5_000, "três")])
    );
}

#[test]
fn a_blank_line_inside_a_cue_does_not_cut_it_short() {
    // ASS `um\\N\\Ndois`: SRT and WebVTT end a cue at a blank line, so
    // `dois` used to be lost to every reader.
    let cues = [cue(1_000, 2_000, "um\n\ndois"), cue(3_000, 4_000, "fim")];
    for format in [Format::Srt, Format::Vtt] {
        let written = Subtitle::from_plain(format, &cues).unwrap().encode().unwrap();
        assert_eq!(
            starts_and_texts(std::str::from_utf8(&written).unwrap(), format),
            owned(&[(1_000, "um\ndois"), (3_000, "fim")]),
            "{}",
            format.name()
        );
    }
}

#[test]
fn split_by_time_works_on_events_out_of_time_order() {
    let event = |start: &str, end: &str, text: &str| {
        format!("Dialogue: 0,0:00:{start}.00,0:00:{end}.00,Default,,0,0,0,,{text}\n")
    };
    let input = format!(
        "[Script Info]\nScriptType: v4.00+\n\n[Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n{}{}{}",
        event("10", "12", "tarde"),
        event("01", "02", "cedo"),
        event("11", "12", "depois")
    );
    let document = Subtitle::decode(input.as_bytes(), Format::Ass).unwrap();
    let (first, second) = ops::split_at_time(&document, Time::from_millis(5_000)).unwrap();
    let texts = |half: &Subtitle| -> Vec<String> {
        half.plain_cues().unwrap().into_iter().map(|cue| cue.text).collect()
    };
    assert_eq!(texts(&first), ["cedo"]);
    assert_eq!(texts(&second), ["tarde", "depois"]);
}

#[test]
fn strip_hi_keeps_dialogue_around_annotations() {
    let strip = ops::strip_hearing_impaired_text;
    // An unclosed bracket is text; the rest of the line used to be deleted.
    assert_eq!(strip("Que pena :( mas ok"), "Que pena :( mas ok");
    // An annotation over two lines used to leave `bate] Olá`.
    assert_eq!(strip("[porta\nbate] Olá"), "Olá");
    // Nothing visible is left: the cue must become blank so it is removed.
    assert_eq!(strip("<i>[música]</i>"), "");
    // The hyphen of a removed speaker goes too.
    assert_eq!(strip("- [risos]\n- Oi"), "- Oi");
    // Markup that spans the removed line stays balanced.
    assert_eq!(strip("<i>[música]\nOlá</i>"), "<i>Olá</i>");
    assert_eq!(strip("♪♪ la la ♪♪"), "");
    assert_eq!(strip("♪ la\nla ♪\nOi"), "Oi");
}

#[test]
fn strip_speakers_keeps_times_and_finds_labels_inside_markup() {
    let strip = ops::strip_speaker_labels_text;
    // `18:30` is a time. The text before it used to be deleted.
    assert_eq!(strip("CHEGOU ÀS 18:30 EM CASA"), "CHEGOU ÀS 18:30 EM CASA");
    assert_eq!(strip("<i>JOÃO: oi</i>"), "<i>oi</i>");
    assert_eq!(strip("- <b>MARIA:</b> tchau"), "- tchau");
    assert_eq!(strip("AGENTE 7: pronto"), "pronto");
}

#[test]
fn strip_hi_leaves_cues_without_annotations_alone() {
    assert_eq!(ops::strip_hearing_impaired_text("<i></i>-\n-"), "<i></i>-\n-");
}

/// `(cue number, overlap in milliseconds)` of every overlap `lint` reports.
fn overlaps(cues: &[PlainCue]) -> Vec<(usize, i64)> {
    let config = LintConfig::netflix_ptbr(FrameRate::FPS_24, false).unwrap();
    lint(cues, &config)
        .into_iter()
        .filter(|issue| issue.rule == LintRule::Overlap)
        .map(|issue| (issue.cue, (issue.value * 1_000.0).round() as i64))
        .collect()
}

#[test]
fn lint_reports_every_overlap_with_its_real_length() {
    // Cue 1 lasts 0-6 s. Cue 2 (1-2 s) overlaps it for its whole second, not
    // for five, and cue 3 (4-5 s) overlaps it too; it used to be compared
    // with cue 2 only.
    let long = [cue(0, 6_000, "um"), cue(1_000, 2_000, "dois"), cue(4_000, 5_000, "três")];
    assert_eq!(overlaps(&long), [(2, 1_000), (3, 1_000)]);
    // Stored out of time order, but nothing overlaps.
    assert_eq!(overlaps(&[cue(10_000, 12_000, "tarde"), cue(1_000, 2_000, "cedo")]), []);
}

#[test]
fn overlapping_karaoke_pages_are_not_drawn_on_top_of_each_other() {
    let transcript = parse_transcript(
        r#"{"segments":[
            {"start":0,"end":2.4,"words":[{"word":"um","start":0,"end":1},{"word":"dois.","start":1,"end":2.4}]},
            {"start":2,"end":3,"words":[{"word":"três","start":2,"end":3}]}]}"#,
    )
    .unwrap();
    let document =
        karaoke::render(&transcript.words, &KaraokeOptions::new(KaraokePreset::Karaoke)).unwrap();
    let cues = Subtitle::Ass(document).plain_cues().unwrap();
    assert_eq!(
        cues.iter().map(interval).collect::<Vec<_>>(),
        [
            (Time::ZERO, Time::from_millis(2_000)),
            (Time::from_millis(2_000), Time::from_millis(3_000))
        ]
    );
}

#[test]
fn ttml_from_before_the_recommendation_is_read() {
    // The 2006 draft namespace, still found in `.dfxp` files. It used to give
    // zero cues and exit successfully.
    let input = r##"<tt xmlns="http://www.w3.org/2006/10/ttaf1"
        xmlns:tts="http://www.w3.org/2006/10/ttaf1#style"><body><div>
        <p begin="00:00:01.00" end="00:00:02.00"><span tts:fontStyle="italic">oi</span></p>
        </div></body></tt>"##;
    let cues = DeliveryFormat::Ttml.parse(input).unwrap();
    assert_eq!(cues, [cue(1_000, 2_000, "<i>oi</i>")]);
    // A namespace that is not TTML is an error, not an empty subtitle.
    assert!(DeliveryFormat::Ttml.parse(r#"<tt xmlns="urn:x"><body/></tt>"#).is_err());
}

#[test]
fn ttml_ticks_default_to_frames_when_a_frame_rate_is_given() {
    // TTML1 6.2.10. At 25 fps without ttp:tickRate, 50t is 2 s (it used to be
    // 50 s); without a frame rate a tick is one second.
    let document = |parameters: &str| {
        format!(
            "<tt xmlns=\"http://www.w3.org/ns/ttml\" \
             xmlns:ttp=\"http://www.w3.org/ns/ttml#parameter\" {parameters}>\
             <body><div><p begin=\"50t\" end=\"75t\">x</p></div></body></tt>"
        )
    };
    let start = |parameters: &str| {
        DeliveryFormat::Ttml.parse(&document(parameters)).unwrap()[0].start.as_millis().num()
    };
    assert_eq!(start("ttp:frameRate=\"25\""), 2_000);
    assert_eq!(start("ttp:frameRate=\"25\" ttp:subFrameRate=\"2\""), 1_000);
    assert_eq!(start("ttp:frameRate=\"25\" ttp:tickRate=\"100\""), 500);
    assert_eq!(start(""), 50_000);
}

#[test]
fn ntsc_is_the_video_rate() {
    // ffmpeg-utils "Video rate": ntsc = 30000/1001, ntsc-film = 24000/1001.
    assert_eq!(FrameRate::parse("ntsc").unwrap(), FrameRate::FPS_29_97);
    assert_eq!(FrameRate::parse("ntsc-film").unwrap(), FrameRate::FPS_23_976);
}

const ASS_HEAD: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n\
    [V4+ Styles]\nFormat: Name, Fontname, Fontsize\n";
const ASS_EVENTS: &str =
    "\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";

fn merge_text(inputs: &[(&str, Format)]) -> String {
    let documents: Vec<Subtitle> = inputs
        .iter()
        .map(|(input, format)| Subtitle::decode(input.as_bytes(), *format).unwrap())
        .collect();
    String::from_utf8(ops::merge(&documents).unwrap().encode().unwrap()).unwrap()
}

#[test]
fn merging_ass_files_keeps_styles_and_renames_clashing_ones() {
    let first = format!(
        "{ASS_HEAD}Style: Default,Arial,20\nStyle: Placa,Impact,30\n{ASS_EVENTS}\
         Dialogue: 0,0:00:05.00,0:00:06.00,Placa,,0,0,0,,{{\\\\pos(10,20)}}SAIDA\n\
         Dialogue: 0,0:00:01.00,0:00:02.00,Default,Ana,0,0,0,,um\n"
    )
    .replace("\\\\", "\\");
    // `Default` differs, `Placa` is the same, `Canto` is new. The field order
    // of the styles differs too.
    let second = "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\n\
         Format: Name, Fontsize, Fontname\nStyle: Default,40,Verdana\n\
         Style: Placa,30,Impact\nStyle: Canto,18,Georgia\n"
        .to_owned()
        + ASS_EVENTS
        + "Comment: 0,0:00:03.00,0:00:03.00,Default,,0,0,0,,nota\n\
           Dialogue: 0,0:00:03.00,0:00:04.00,Canto,,0,0,0,,la{\\rDefault}la\n\
           Dialogue: 0,0:00:07.00,0:00:08.00,Default,,0,0,0,,fim\n";
    let expected = format!(
        "{ASS_HEAD}Style: Default,Arial,20\nStyle: Placa,Impact,30\n\
         Style: Default 2,Verdana,40\nStyle: Canto,Georgia,18\n{ASS_EVENTS}\
         Dialogue: 0,0:00:01.00,0:00:02.00,Default,Ana,0,0,0,,um\n\
         Comment: 0,0:00:03.00,0:00:03.00,Default 2,,0,0,0,,nota\n\
         Dialogue: 0,0:00:03.00,0:00:04.00,Canto,,0,0,0,,la{{\\rDefault 2}}la\n\
         Dialogue: 0,0:00:05.00,0:00:06.00,Placa,,0,0,0,,{{\\pos(10,20)}}SAIDA\n\
         Dialogue: 0,0:00:07.00,0:00:08.00,Default 2,,0,0,0,,fim\n"
    );
    assert_eq!(merge_text(&[(&first, Format::Ass), (&second, Format::Ass)]), expected);
}

#[test]
fn merging_srt_into_ass_uses_the_ass_default_style() {
    let first = format!(
        "{ASS_HEAD}Style: Default,Arial,20\n{ASS_EVENTS}\
         Dialogue: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,dois\n"
    );
    let expected = format!(
        "{ASS_HEAD}Style: Default,Arial,20\n{ASS_EVENTS}\
         Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{{\\i1}}um{{\\i0}}\n\
         Dialogue: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,dois\n"
    );
    let srt = "1\n00:00:01,000 --> 00:00:02,000\n<i>um</i>\n";
    assert_eq!(merge_text(&[(&first, Format::Ass), (srt, Format::Srt)]), expected);
}

#[test]
fn merging_vtt_files_keeps_settings_and_definitions() {
    // STYLE and REGION blocks must come before every cue, and identifiers
    // must be unique (WebVTT spec, 4.1 and 4.3).
    let first = "WEBVTT - um\n\nREGION\nid:topo\n\nintro\n\
         00:00:05.000 --> 00:00:06.000 region:topo\n<c.x>dois</c>\n";
    let second = "WEBVTT\n\nSTYLE\n::cue(.x) { color: red }\n\nNOTE antes de um\n\nintro\n\
         00:00:01.000 --> 00:00:02.000 line:0\n<v Ana>um</v>\n";
    let expected = "WEBVTT - um\n\nREGION\nid:topo\n\nSTYLE\n::cue(.x) { color: red }\n\n\
         NOTE antes de um\n\n00:00:01.000 --> 00:00:02.000 line:0\n<v Ana>um</v>\n\n\
         intro\n00:00:05.000 --> 00:00:06.000 region:topo\n<c.x>dois</c>\n";
    assert_eq!(merge_text(&[(first, Format::Vtt), (second, Format::Vtt)]), expected);
}

#[test]
fn merging_the_halves_of_a_split_file_restores_it() {
    let ass = format!(
        "{ASS_HEAD}Style: Default,Arial,20\n{ASS_EVENTS}\
         Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,nota\n\
         Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,um\n\
         Dialogue: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,dois\n"
    );
    let vtt = "WEBVTT\n\nSTYLE\n::cue { color: red }\n\nNOTE oi\n\n\
               00:00:01.000 --> 00:00:02.000 line:0\num\n\n\
               00:00:05.000 --> 00:00:06.000\ndois\n";
    for (input, format) in [(ass.as_str(), Format::Ass), (vtt, Format::Vtt)] {
        let document = Subtitle::decode(input.as_bytes(), format).unwrap();
        let (head, tail) = ops::split_at_time(&document, Time::from_millis(3_000)).unwrap();
        let merged = ops::merge(&[head, tail]).unwrap();
        assert_eq!(String::from_utf8(merged.encode().unwrap()).unwrap(), input);
    }
}

#[test]
fn a_number_at_the_end_of_a_whisperx_segment_gets_time_on_screen() {
    // `fim.` takes 2 s for 4 characters, so `2024` gets 2 s as well, or less
    // when the next segment starts first. It used to last no time at all, and
    // its page was never shown.
    let words = |next: &str| {
        let json = format!(
            r#"{{"segments":[{{"start":0,"end":2,"words":[
                {{"word":"fim.","start":0,"end":2}},{{"word":"2024"}}]}}{next}]}}"#
        );
        parse_transcript(&json).unwrap().words
    };
    assert_eq!(timings(&words("")), [("fim.", 0, 2_000), ("2024", 2_000, 4_000)]);
    let next = r#",{"start":2.5,"end":3,"words":[{"word":"e","start":2.5,"end":3}]}"#;
    assert_eq!(
        timings(&words(next)),
        [("fim.", 0, 2_000), ("2024", 2_000, 2_500), ("e", 2_500, 3_000)]
    );
}

#[test]
fn a_font_name_that_would_break_the_style_line_is_rejected() {
    // `Style: Karaoke,Arial, x,92,...` gives libass the font size ` x`.
    let mut options = KaraokeOptions::new(KaraokePreset::Karaoke);
    options.font = "Arial, x".to_owned();
    let word =
        Word { text: "oi".into(), start: Time::ZERO, end: Time::from_millis(1), score: None };
    assert!(karaoke::render(&[word], &options).is_err());
}

#[test]
fn strip_hi_pairs_each_bracket_with_its_own_partner() {
    // The bracket of `:(` used to pair with the end of `(risos)`, and a nested
    // annotation ended at the inner bracket.
    for (input, expected) in [
        ("Que pena :( mas ok (risos)", "Que pena :( mas ok"),
        ("(ri (alto) sem parar) Oi", "Oi"),
        ("[porta [range] bate] Oi", "Oi"),
    ] {
        assert_eq!(ops::strip_hearing_impaired_text(input), expected);
    }
}

#[test]
fn merging_ass_files_tolerates_a_comment_without_a_valid_time() {
    let event = "Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,um\n";
    let comment = "Comment: 0,x,x,Default,,0,0,0,,nota\n";
    let head = format!("{ASS_HEAD}Style: Default,Arial,20\n{ASS_EVENTS}");
    let merged = merge_text(&[
        (&format!("{head}{event}"), Format::Ass),
        (&format!("{head}{comment}"), Format::Ass),
    ]);
    assert_eq!(merged, format!("{head}{comment}{event}"));
}

#[test]
fn strip_hi_removes_lyrics_marked_only_at_the_start_of_each_line() {
    for (input, expected) in [
        ("♪ Linha um\n♪ Linha dois", ""),
        ("<i>♪ Linha um</i>\n<i>♪ Linha dois</i>", ""),
        ("- ♪ Linha um\n- ♪ Linha dois", ""),
        ("♪ Linha um\n♪ Linha dois ♪", ""),
        ("♪ Linha um\nLinha dois ♪", ""),
        ("♪\nLetra\n♪", ""),
        ("♪ Letra ♪\nFala", "Fala"),
        ("♪ Letra\nFala", "Fala"),
    ] {
        assert_eq!(ops::strip_hearing_impaired_text(input), expected, "{input}");
    }
}
