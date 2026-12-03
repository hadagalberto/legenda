//! Item 9 (2026-12 plan): TTML/IMSC 1.1, SBV and LRC delivery formats. Every
//! expected document below was written by hand from the format descriptions,
//! not produced by the writers.

use legenda_core::delivery::{DeliveryFormat, IMSC1_1_TEXT_PROFILE};
use legenda_core::{PlainCue, Time};

fn cue(start_ms: i64, end_ms: i64, text: &str) -> PlainCue {
    PlainCue::new(Time::from_millis(start_ms), Time::from_millis(end_ms), text.to_owned())
}

fn sample() -> Vec<PlainCue> {
    let mut top = cue(3_000, 4_500, "No topo\nduas linhas");
    top.alignment = Some(8);
    vec![cue(1_000, 2_000, "<i>Olá</i> & <b>adeus</b>"), top]
}

/// Element names (local parts) allowed in an IMSC 1.1 Text Profile document:
/// the TTML content, styling, layout and metadata vocabulary it permits.
/// Images (`image`), audio, animation beyond `set`, and `chunk`/`data` are
/// not part of the text profile.
const IMSC1_1_TEXT_ELEMENTS: &[&str] = &[
    "tt",
    "head",
    "body",
    "div",
    "p",
    "span",
    "br",
    "styling",
    "style",
    "layout",
    "region",
    "metadata",
    "set",
    "initial",
    "title",
    "desc",
    "copyright",
    "agent",
    "name",
    "actor",
];

#[test]
fn ttml_writer_emits_imsc_text_profile() {
    let document = DeliveryFormat::Ttml.write(&sample(), "pt-BR");
    let xml = roxmltree::Document::parse(&document).expect("well-formed XML");
    let root = xml.root_element();
    assert_eq!(root.tag_name().name(), "tt");
    assert_eq!(root.tag_name().namespace(), Some("http://www.w3.org/ns/ttml"));
    assert_eq!(
        root.attribute(("http://www.w3.org/ns/ttml#parameter", "profile")),
        Some("http://www.w3.org/ns/ttml/profile/imsc1.1/text")
    );
    assert_eq!(IMSC1_1_TEXT_PROFILE, "http://www.w3.org/ns/ttml/profile/imsc1.1/text");
    assert_eq!(root.attribute(("http://www.w3.org/XML/1998/namespace", "lang")), Some("pt-BR"));
    for element in xml.descendants().filter(|node| node.is_element()) {
        let name = element.tag_name().name();
        assert!(
            IMSC1_1_TEXT_ELEMENTS.contains(&name),
            "<{name}> is not in the IMSC 1.1 text profile"
        );
    }
    // Hand-written expected paragraphs: clock times with milliseconds, styled
    // spans for <i>/<b>, `&` escaped, a newline as <br/>, the top region for
    // an `{\an8}`-style alignment.
    assert!(document.contains(
        "<p begin=\"00:00:01.000\" end=\"00:00:02.000\" region=\"bottom\">\
         <span tts:fontStyle=\"italic\">Olá</span> &amp; \
         <span tts:fontWeight=\"bold\">adeus</span></p>"
    ));
    assert!(document.contains(
        "<p begin=\"00:00:03.000\" end=\"00:00:04.500\" region=\"top\">No topo<br/>duas linhas</p>"
    ));
}

#[test]
fn ttml_reader_reads_back_what_the_writer_writes() {
    let cues = sample();
    let read = DeliveryFormat::Ttml.parse(&DeliveryFormat::Ttml.write(&cues, "pt-BR")).unwrap();
    assert_eq!(read, cues);
}

#[test]
fn ttml_reader_handles_offsets_frames_ticks_and_nested_begin() {
    // Hand-computed: div begins at 10 s. p1: 1.5 s offset + 10 = 11.5 s, dur
    // 2 s -> 13.5 s. p2: 00:00:20:12 at 25 fps = 20.48 s, + 10 = 30.48 s; end
    // 250000 ticks at ttp:tickRate 10000 = 25 s, + 10 = 35 s.
    let document = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttp="http://www.w3.org/ns/ttml#parameter"
    ttp:frameRate="25" ttp:tickRate="10000" xml:lang="en">
  <body>
    <div begin="10s">
      <p begin="1.5s" dur="2s">First
        line<br/>second</p>
      <p begin="00:00:20:12" end="250000t">Second cue</p>
    </div>
  </body>
</tt>"#;
    let cues = DeliveryFormat::Ttml.parse(document).unwrap();
    assert_eq!(
        cues,
        vec![cue(11_500, 13_500, "First line\nsecond"), cue(30_480, 35_000, "Second cue")]
    );
}

#[test]
fn ttml_reader_rejects_a_document_that_is_not_ttml() {
    assert!(DeliveryFormat::Ttml.parse("<html><body/></html>").is_err());
    assert!(DeliveryFormat::Ttml.parse("<tt><p begin=").is_err());
}

#[test]
fn sbv_roundtrip() {
    // YouTube's SBV: `H:MM:SS.mmm,H:MM:SS.mmm`, text lines, blank separator.
    let document = "0:00:01.000,0:00:02.500\nOlá, mundo\nsegunda linha\n\n\
                    1:02:03.040,1:02:04.000\nDepois de uma hora\n";
    let cues = DeliveryFormat::Sbv.parse(document).unwrap();
    assert_eq!(
        cues,
        vec![
            cue(1_000, 2_500, "Olá, mundo\nsegunda linha"),
            cue(3_723_040, 3_724_000, "Depois de uma hora"),
        ]
    );
    assert_eq!(DeliveryFormat::Sbv.write(&cues, "pt-BR"), document);
}

#[test]
fn sbv_writer_removes_markup() {
    let written = DeliveryFormat::Sbv.write(&[cue(0, 1_000, "<i>Itálico</i>")], "pt-BR");
    assert_eq!(written, "0:00:00.000,0:00:01.000\nItálico\n");
    assert!(DeliveryFormat::Sbv.parse("0:00:61.000,0:00:62.000\nx\n").is_err());
}

#[test]
fn lrc_writer_uses_centiseconds() {
    // 1.500 s -> [00:01.50]; 2.254 s rounds to [00:02.25]; 2.255 s to
    // [00:02.26]; 61.005 s -> [01:01.01] (minutes, no hours). Cue 2 starts
    // when cue 1 ends, so no clearing line is written between them.
    let cues = vec![
        cue(1_500, 2_254, "Olá"),
        cue(2_254, 2_900, "<i>duas</i>\nlinhas"),
        cue(61_005, 62_255, "Depois"),
    ];
    let expected =
        "[00:01.50]Olá\n[00:02.25]duas linhas\n[00:02.90]\n[01:01.01]Depois\n[01:02.26]\n";
    assert_eq!(DeliveryFormat::Lrc.write(&cues, "pt-BR"), expected);
    assert!(DeliveryFormat::Lrc.parse(expected).is_err(), "LRC is write-only");
}
