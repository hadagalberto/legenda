# Improvements — 2026-12

This round implements the 2026-12 review plan for legenda. Each test uses an
independent oracle: the format specification, ffmpeg/libass, or a value
derived by hand in a comment. No expected value comes from the library
itself. Nothing was published and no tag or release was created.

| # | Item | Status | Tests |
|---|------|--------|-------|
| 1 | Same-format edits keep ASS styles and WebVTT layout | DONE (same-format `convert` normalises; see the follow-up below) | `legenda/tests/preserve.rs` (9 tests, e.g. `shift_ass_changes_only_event_times`, `convert_same_format_writes_the_documented_normalisation`, `shift_vtt_keeps_cue_settings_verbatim`) |
| 2 | SRT `{\an8}` maps to ASS/WebVTT position and back | DONE | `formats.rs`: `an8_survives_srt_roundtrip`, `an8_maps_to_ass_override`, `an8_maps_to_vtt_line_0`, `ass_an8_survives_to_srt` |
| 3 | WebVTT entities and markup decoded; SRT text escaped for WebVTT | DONE | `formats.rs`: `vtt_entities_are_decoded_for_srt`, `vtt_voice_becomes_ass_name`, `vtt_inline_timestamps_are_dropped_for_srt`, `srt_specials_are_escaped_in_vtt`, `ass_name_becomes_vtt_voice`, `unknown_braces_are_literal` |
| 4 | Reflow: split parts stay in the source interval, no line ends in an article | DONE | `review_fixes.rs`: `reflow_split_stays_inside_the_original_interval`, `reflow_output_is_lint_clean_on_this_input`, `reflow_never_ends_a_line_with_an_article`, `reflow_prefers_breaking_after_comma`; proptest `ops.rs::reflow_parts_of_adjacent_cues_never_overlap`. The overlap lint value assertion was corrected (Item 4 comment). |
| 5 | Wrong URLs and claims in the docs | DONE | `legenda/tests/docs.rs`: `no_wrong_repository_urls`, `readme_commands_parse` |
| 6 | One malformed block no longer aborts the file; `--strict` | DONE | `formats.rs`: `tolerant_parse_skips_bad_block_and_warns`, `strict_parse_still_fails`, `tolerant_vtt_parse_discards_a_cue_with_an_unparseable_timing_line`, `tolerant_parse_reports_bad_timestamps_with_their_line`; `cli_ops.rs::one_bad_block_is_skipped_with_a_warning_unless_strict` |
| 7 | Negative times without `=`; `-` for stdin/stdout | DONE | `cli_ops.rs`: `negative_shift_without_equals`, `negative_sync_and_clamp_values_parse_without_equals`, `stdin_to_stdout_pipeline`, `stdout_without_target_format_is_an_error_for_convert`, `edits_to_stdout_keep_the_input_format` |
| 8 | `sync --reference` and `sync --audio` (ffmpeg `silencedetect`) | DONE | `legenda-core/tests/align.rs`: `sync_reference_recovers_known_offset_and_ratio` and 2 more; `cli_ops.rs`: `sync_reference_shifts_a_late_subtitle_back`, `sync_reference_refuses_an_unrelated_subtitle_unless_forced`, `sync_requires_a_method`, `sync_audio_recovers_offset` (tone bursts generated with ffmpeg `aevalsrc`) |
| 9 | TTML/IMSC 1.1 (read/write), SBV (read/write), LRC (write) | DONE | `legenda-core/tests/delivery.rs` (7 tests, incl. `ttml_writer_emits_imsc_text_profile` checked with roxmltree against the IMSC 1.1 text element list, `sbv_roundtrip`, `lrc_writer_uses_centiseconds`); `cli_ops.rs`: `convert_writes_and_reads_delivery_formats`, `edits_keep_a_delivery_format_output` |
| 10 | Tests that do not trust the library | DONE (the ffmpeg oracle skips 3 fixtures ffmpeg cannot read and compares 3 only on text or timing; see below) | (a) `preserve.rs`; (b) `legenda/tests/oracle_ffmpeg.rs` compares every `srt_*`, `vtt_*` and `ass_*` text fixture with `ffmpeg -i X -f srt -`, prints SKIP without ffmpeg and fails in CI if ffmpeg is missing; (c) `karaoke_visual.rs`: `bounce_frames_show_the_accent_and_respect_the_safe_area`, `clean_frames_light_only_the_active_word_and_respect_the_safe_area` (libass frames, next to the existing hormozi check); CONTRIBUTING documents the snapshot rule |
| 11 | Release workflow, crate metadata, lint hygiene | PARTIAL (pedantic clippy is not green) | `time::tests::huge_millisecond_values_do_not_wrap`, `reflow::tests::ceil_millis_handles_denominators_above_i64_max`, `transcript::tests::out_of_range_json_times_are_rejected_not_saturated`, `karaoke_cli.rs::karaoke_command_rejects_invalid_options` (u64::MAX `--pause-ms`) |
| 12 | Quieter `burn`, per-OS default font | DONE | `burn::tests::default_args_are_quiet`, `karaoke::tests::default_font_is_platform_appropriate` |

## Notes on partial items and open findings

- **Item 11, pedantic clippy.** Every possible-wrap, sign-loss and
  truncation cast in library and CLI code was fixed or justified. This
  includes real bugs: `Rational::new(i64::MIN, 2^63)` returned +1,
  `FrameRate::parse("18446744073709551615/1")` was accepted and then
  wrapped negative, and `--pause-ms 18446744073709551615` became −1 ms.
  The few casts left are in test code and the bounded grid indices of
  `align.rs`, which have a local `#[allow]` with the reason.
  `cargo clippy -- -W clippy::pedantic` still reports about 340 findings.
  Most are documentation and style lints: `missing_errors_doc`,
  `must_use_candidate`, `cast_lossless` and `doc_markdown`. `clippy --fix`
  rewrote some of them for the worse (format names such as WebVTT quoted as
  code, `assert!(x.is_empty())` changed to `assert_eq!(x, [] as [T; 0])`),
  so that change was not kept.
- **Item 11, release workflow.** `.github/workflows/release.yml` builds four
  targets and uploads the archives plus `SHA256SUMS` as workflow artifacts.
  It is `workflow_dispatch` only. The plan asked for a tag trigger; this
  round's rules forbid tags and releases, so the workflow has no tag
  trigger and never creates a GitHub release or publishes a crate.
  A manual dry run
  ([run 47124313922](https://github.com/hadagalberto/legenda/actions/runs/47124313922))
  uploaded the four archives and `SHA256SUMS`. `homepage` was left out of
  the metadata because cargo warns that it duplicates `repository`. Edition
  2024 was not adopted in this round.
- **Open finding (not fixed): short fractions in timestamps.** legenda
  reads a short fraction as a decimal: SRT `00:00:01,5` and ASS
  `0:00:01.5` are both 1.5 s. ffmpeg reads the SRT digits as milliseconds
  (`00:00:01,5` becomes `00:00:01,005`, checked with ffmpeg 9.0.2), and
  libass reads the ASS digits as centiseconds (1.05 s). `oracle_ffmpeg.rs`
  compares these two fixtures on text only and records the divergence.
  SRT has no formal specification that settles which reading is right.
- **Known oracle divergences** (listed in `oracle_ffmpeg.rs`):
  - ffmpeg's demuxers do not read CR-only (classic Mac) line endings or
    hour-less SRT timestamps, so those fixtures are not compared.
  - The fixture with one malformed block is compared on timing only.

## Independent review follow-up

| Finding | Status | Tests |
|---------|--------|-------|
| `convert_same_format_is_identity` was circular: its expected bytes came from `Subtitle::decode(..).encode()` | DONE | `preserve.rs::convert_same_format_writes_the_documented_normalisation`: six hand-written literal cases (ASS, WebVTT and SRT, each unchanged and normalised) |
| README said same-format `convert` writes the document back unchanged; WebVTT and SRT are rewritten | DONE (README corrected, output not made byte-preserving) | Same test; the README lists what each format keeps and rewrites |
| ASS times written as `00:00:01.00`; the SSA spec, Aegisub and FFmpeg write `0:00:01.00` | DONE | `review_fixes.rs`: `ass_writer_uses_a_single_digit_hour_like_ffmpeg`, `ass_hour_is_unpadded_and_keeps_every_digit_past_nine_hours`, `ass_parser_accepts_padded_and_unpadded_hours`, `shifting_an_ass_file_keeps_its_hour_style`, `replacing_ass_cues_keeps_a_zero_padded_hour` |

- **Same-format `convert` is not a byte copy.** Making it one would also
  stop `convert` from re-encoding a windows-1252 file as UTF-8, which is
  useful. The README was corrected instead. Two writer defects found while
  measuring were fixed: the WebVTT writer added a blank line after the last
  cue, and an empty SRT or WebVTT cue was followed by two blank lines.
- **ASS hour.** The oracles are the SSA v4.00+ specification (`0:00:00:00`,
  one hour digit), Aegisub `AssTime::GetAssFormatted` and FFmpeg, which
  turns the SRT cue `00:00:01,000 --> 00:00:02,500` into
  `Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Oi`. Aegisub and FFmpeg
  clamp at `9:59:59.99`; legenda writes `10:00:00.00` instead, because
  libass reads the hour with `%d`, and clamping would move the cue. The
  snapshots that changed (`corpus__conversion__Srt_to_Ass`,
  `corpus__conversion__Vtt_to_Ass`, `formats__convert_srt_to_ass`,
  `formats__convert_vtt_to_ass`, `karaoke__custom_options` and the four
  `karaoke__preset_*`) were read line by line: only the hour digit changed.
  The two empty-cue corpus snapshots lost one blank line and nothing else.
- The short-fraction finding above is unchanged and still open.
