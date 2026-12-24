# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

The 2026-12 improvement round. See `docs/IMPROVEMENTS-2026-12.md` for the
item table and the tests that cover each item.

### Added

- `legenda sync IN OUT --reference REF` and `--audio MEDIA` align a subtitle
  automatically. The aligner searches offsets within ±60 s and the common
  frame-rate ratios, prints the offset, ratio and score, and refuses to
  write a low-scoring result unless `--force` is given. `--audio` finds
  speech with ffmpeg `silencedetect`.
- Delivery formats: TTML/IMSC 1.1 Text Profile (`.ttml`, read and write,
  `--lang` sets `xml:lang`), YouTube SBV (`.sbv`, read and write) and LRC
  (`.lrc`, write only).
- `-` reads standard input or writes standard output. `convert` to standard
  output needs `--to`; other commands keep the input format.
- `--strict` fails on the first malformed block. By default a malformed
  SRT/WebVTT block is skipped with a warning naming the block and its line.
- `legenda burn --verbose` shows ffmpeg's full log.
- `.github/workflows/release.yml`: a manual (`workflow_dispatch`) build of
  four targets with `SHA256SUMS`, uploaded as workflow artifacts only. It
  creates no tag or release and publishes nothing.
- An ffmpeg oracle test compares every SRT, WebVTT and ASS text fixture
  with ffmpeg's own conversion. The libass frame checks now cover the
  `clean` and `bounce` karaoke presets too.
- `merge` keeps the structure of the files it joins. ASS styles, overrides,
  comments and embedded fonts, and WebVTT settings, `STYLE`, `REGION` and
  `NOTE` blocks used to be dropped for plain text in a default style. A style
  whose name clashes with a different one is renamed with its uses
  (`Default 2`), and files with different `PlayRes` values raise a warning.

### Changed

- Same-format edits (`shift`, `scale`, `sync`, `clamp`, `split`,
  `strip-hi`, `convert` to the same format) keep ASS styles and sections and
  WebVTT cue settings, regions and inline timestamps. Only the edited
  fields change.
- `burn` passes `-loglevel error -stats` to ffmpeg by default.
- The karaoke presets default to Arial on Windows and macOS and to DejaVu
  Sans elsewhere, so libass no longer substitutes a font silently.
- Negative times (`--by -1s`, `--at -500ms`) no longer need `=`.
- `#![deny(warnings)]` was removed from the sources. CI builds with
  `RUSTFLAGS=-Dwarnings` and `clippy -D warnings`.
- Crate metadata now lists the repository, readme, keywords and categories.

### Fixed

- **2026-12-24 audit** (see `docs/AUDIT-2026-12-24.md`)
  - `reflow` no longer shifts every later cue when two cues start together
    (dialogue plus an on-screen sign). Each such pair added 85 ms of drift and
    cut one of the two cues to 1 ms; both now keep their times and `lint`
    reports the overlap. Overlapping cues with fractional-millisecond times
    (TTML frames) no longer get an end minutes too late.
  - Several untimed words in a row (WhisperX leaves numerals untimed) share the
    time before the next timed word. The later ones used to start after they
    ended, so their karaoke page was invisible.
  - whisper.cpp transcripts: word pieces are joined into words (`in` + `acred`
    + `itável` + `!` was four separate karaoke words) and the `[_TT_n]`
    timestamp tokens are no longer shown as text.
  - TTML output is well-formed XML for an unclosed `<i>` (every ASS line with
    `{\i1}` and no `{\i0}`), a stray or overlapping closing tag and control
    characters; readers rejected the whole file. Text between a literal `<`
    and a later `>` is no longer dropped.
  - `a < b e c > d` keeps its text when written as WebVTT.
  - SBV and LRC output keep the text after a literal `<` or `{` (`a < b` was
    cut to `a`), and `lint` and `reflow` count it. Only known subtitle tags
    are removed, so `<p>` or `<strike>` in an SRT file now stays as text in
    SBV, LRC and TTML, as it already did in WebVTT and ASS.
  - A missing blank line between two SRT or WebVTT cues no longer turns the
    second cue, timing line included, into text of the first; a WebVTT cue
    right after the `WEBVTT` line is no longer dropped.
  - A blank line inside a cue (ASS `\N\N`) is left out of SRT and WebVTT
    output, where it ended the cue and hid the rest of the text.
  - `split --at` sorts every cue into the right half when the file is not in
    time order, as many ASS files are not.
  - `strip-hi` keeps the text after an unclosed bracket (`:(` deleted the rest
    of the line), removes annotations that span two lines, and no longer
    leaves empty `<i></i>` cues or lone hyphens.
  - `strip-speakers` no longer takes `CHEGOU ÀS 18:30` for a speaker label,
    and removes labels inside markup (`<i>JOÃO: oi</i>`).
  - `lint` compares each cue with everything still on screen, in time order:
    it missed overlaps with a long earlier cue, reported false ones in files
    out of time order, and overstated the length of a contained overlap. The
    message is now "cue overlaps an earlier cue"; the rule name is unchanged.
  - Karaoke pages from overlapping transcript segments no longer cover each
    other: a page ends when the next one starts.
  - TTML in the namespaces of the older drafts (`.dfxp`) is read instead of
    giving zero cues with a successful exit, and an unknown namespace is an
    error. Ticks default to frames when only `ttp:frameRate` is given.
  - The frame rate name `ntsc` means 29.97 fps, as in ffmpeg; it meant 23.976.
    Use `ntsc-film` for that.
  - `karaoke` reads transcripts saved with a BOM or as UTF-16 (Windows
    PowerShell redirection) and accepts `-` for its input; with `-o -` its
    summary no longer ends up inside the ASS output.
  - A number at the end of a WhisperX segment (`em 2024.`), which has no timing
    and starts where the segment ends, gets time on screen instead of none.
  - `karaoke --font` rejects a name with a comma, which shifted every later
    field of the ASS style.
  - `strip-hi` pairs each bracket with its own partner, so `:( mas ok (risos)`
    keeps `mas ok` and nested annotations are removed whole.
- **2026-12 improvement round**
  - SRT `{\an8}` becomes an ASS `\an8` override and WebVTT `line:0`, and
    comes back when converting to SRT, instead of showing as visible text.
  - WebVTT entities (`&amp;`, `&lt;`, ...) are decoded and voice spans map
    to the ASS speaker name. SRT text is escaped when written as WebVTT.
  - Reflow keeps every split part inside the original cue's interval, so a
    split cue no longer overlaps the next one. Lines no longer end with an
    article or a preposition, and a comma is preferred as a break point.
  - The `overlap` lint reports the overlap in seconds (limit 0), like every
    other rule.
  - Out-of-range integers are rejected instead of wrapping:
    - `Rational::new(i64::MIN, 2^63)` returned +1;
    - frame rates with terms above `i64::MAX` were accepted;
    - `--pause-ms`/`--page-gap-ms` of `u64::MAX` became −1 ms;
    - huge JSON transcript times saturated.
  - README: the real repository URL, no "single-binary" or release claims,
    install from source or with `cargo install --git`, and a corrected lint
    CI snippet.

### Fixed (independent review follow-up)

- ASS times are written with a single-digit hour (`0:00:01.00`), as the
  SSA v4.00+ specification, Aegisub and FFmpeg write them. Times of ten
  hours or more keep their full hour (`10:00:00.00`). Editing a file that
  zero-pads its hours (`00:00:01.00`) keeps the padding.
- The WebVTT writer no longer adds a blank line after the last cue.
- An empty SRT or WebVTT cue is written as its timing line followed by one
  blank line, not two.
- README: `convert` to the same format was described as writing the
  document back unchanged. It is a normalising rewrite; the README now lists
  what each format keeps and what it rewrites.
- The test that checked same-format `convert` compared the CLI output with
  the library's own output. It now compares against hand-written literal
  text for each format.

### Fixed (earlier maintainer passes)

- **Maintainer fix pass (milestone 7)**
  - `legenda burn` now probes `ffmpeg -hide_banner -filters` before spawning
    ffmpeg and fails fast with actionable, per-OS libass install instructions
    when neither the `subtitles` nor the `ass` filter exists, instead of
    surfacing ffmpeg's exit 8 `Filter not found` on macOS.
  - Probe parsing is unit-tested with known-valid and adversarial listings:
    descriptions and lookalike filter names no longer count as libass support.
  - macOS CI installs the keg-only `ffmpeg-full` formula (which includes
    libass) ahead of the default ffmpeg on `PATH`; a dedicated workflow step
    verifies the filters on every OS and fails the job loudly if absent. Burn
    e2e tests never skip in CI; locally they skip with a printed reason only
    when the probe proves libass is missing.
  - README/README.pt-BR install notes explain how to check for and install a
    libass-enabled ffmpeg on Linux, macOS and Windows.
- **Maintainer fix pass (milestone 6)**
  - `legenda burn` no longer puts user caption paths in the ffmpeg
    filtergraph. The ASS file is copied to a uniquely named ASCII-only
    temporary file and referenced with `subtitles=filename=...`, so commas,
    brackets, semicolons, apostrophes, spaces, accents and drive letters can
    no longer break two-level filtergraph escaping (the macOS CI failure).
    Video and output paths remain verbatim argv elements.
  - Consecutive karaoke pages closer than 300 ms (`--page-gap-ms`) are now
    extended to the next page's start, removing the caption blink between
    pages produced by width-aware layout splitting.
- **Karaoke caption layout and highlighting (milestone 5)**
  - Pages are now packed against the estimated glyph width and the safe area
    (`width - safe_left - safe_right`), capped at two lines and 3-4 words per
    default `hormozi` page, so long lines no longer run off the frame.
  - ASS `\t` transform times are written in milliseconds relative to the
    Dialogue start (the old centisecond values made highlights fire for 8 ms).
    The active colour is held for the whole word with an 80 ms scale pop;
    `\k`/`\kf` remain centiseconds, as libass specifies.
  - Cumulative ASS override tags are reset per word, so highlighting one word
    no longer paints every following word in the line.
  - Added a pixel-level ffmpeg e2e test that burns a black video, samples raw
    RGB frames at every word midpoint and checks both the highlight colour and
    the left/right 2% safe-area edges.

### Security

- `serde_json` is updated from 1.0.154 to 1.0.157 in `Cargo.lock`, and
  `legenda-core` now requires at least 1.0.157. This clears RUSTSEC-2026-0649,
  RUSTSEC-2026-0650 (stack overflow when parsing untrusted JSON into `Value`,
  which is how transcripts are read) and RUSTSEC-2026-0659.

## 0.1.0 — 2026-11-20

First version of the CLI and library for creators' subtitles. It was not
tagged and no release or package was published; build it from source.

### Added

- **Parsing, writing and conversion (milestone 1)**
  - Tolerant SRT parser (UTF-8 BOM, LF/CRLF/CR, missing indices, `,` or `.`
    millisecond separators, coordinates, extra blank lines, inline markup) and
    strict canonical writer.
  - WebVTT parser/writer preserving header metadata, cue ids, cue settings and
    `NOTE`/`STYLE`/`REGION` blocks; `MM:SS.mmm` timestamps accepted.
  - ASS/SSA field-by-field parser and libass-compatible writer, preserving
    `[Fonts]`, `[Graphics]`, `[Aegisub Project Garbage]`, comments and
    non-dialogue events; reordered `Format:` fields and SSA v4 supported.
  - In-house encoding detection: UTF-8 (BOM), UTF-16 LE/BE (BOM) and a
    windows-1252 fallback for legacy pt-BR files.
  - Lossless round trips and a documented cross-format styling mapping
    (italics/bold/underline/colour/newlines).
- **Operations, reflow and lint (milestone 2)**
  - `shift`, exact `scale` (23.976 ↔ 25 etc.), two-point `sync`, `clamp`,
    `merge`, `split`, `strip-hi`, `strip-speakers` and `clean`.
  - `netflix-ptbr`, `netflix-ptbr-children` and `shorts` reflow presets with
    published Netflix values, linguistic line breaking, CPS/duration fixes and
    a two-frame minimum gap. Sources cited in
    `docs/netflix-ptbr-style-guide.md`.
  - `lint` with JSON output, eight rule kinds and exit codes 0/1/2.
- **Word-level karaoke captions (milestone 3)**
  - WhisperX, whisper.cpp `-ojf` and OpenAI `verbose_json` transcript
    ingestion with interpolation of missing word timings.
  - `hormozi`, `clean`, `karaoke` and `bounce` ASS presets at 1080×1920 with
    configurable font, outline, shadow, safe area, emphasis list and canvas.
  - `legenda burn` wrapping ffmpeg with cross-platform `subtitles=` escaping
    and hardware encoder passthrough.
- **Documentation, corpus and cross-platform CI (milestone 4)**
  - `README.md` and `README.pt-BR.md` with installation, WhisperX → shorts →
    burn, Netflix-style reflow and lint-in-CI recipes.
  - `CONTRIBUTING.md` describing the quality gate, fixture conventions and
    cross-platform rules; this changelog.
  - A byte-exact fixture corpus of 57 SRT/VTT/ASS files with insta snapshots
    of both the parsed model and the rewritten output, proptest round trips
    per format and snapshots for all nine directed conversions.
  - CI matrix on Ubuntu, Windows and macOS with rustfmt, clippy
    (`-D warnings`), debug and release test suites and ffmpeg end-to-end burn.
  - `.gitattributes` keeps byte-exact fixtures (BOMs, UTF-16, windows-1252,
    CR-only) unchanged on every platform.

### Fixed

- `lint --preset shorts` now applies the shorts limits (one line, 34
  characters, 20 CPS) instead of silently using the Netflix thresholds.
- The release performance bound now enforces the SPEC target of parsing and
  writing 100 000 cues in under one second; debug builds retain a generous
  regression bound.

[Unreleased]: https://github.com/hadagalberto/legenda/commits/main
