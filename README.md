# legenda

A fast Rust CLI and library for creators' subtitles.

> **Status:** no packages are published (crates.io) and there are no binary
> releases or tags yet. Build it from source or install it from git; see
> [Install](#install).

[Português (Brasil)](README.pt-BR.md)

`legenda` parses and writes SRT, WebVTT and ASS/SSA with tolerant input
handling (encoding detection, BOMs, mixed line endings). Every file is
written as UTF-8 without a BOM, with LF line endings and a final newline, so
`convert` to the same format is a normalising rewrite, not a byte copy: ASS
keeps every line as written; WebVTT keeps its header, notes, ids, settings
and text, but writes hourless timestamps with hours (`00:01.000` becomes
`00:00:01.000`) and collapses repeated spaces between cue settings; SRT is
rewritten canonically (missing indices filled in, `HH:MM:SS,mmm` timestamps,
non-standard `X1..Y2` coordinates dropped, trailing spaces and extra blank
lines removed). Timing edits keep ASS styles,
comments and WebVTT layout; cross-format conversion keeps what the target
format can express (see `legenda-core/src/convert.rs`). It shifts, rescales,
synchronises, reflows and lints cues with exact rational timing, and turns WhisperX / whisper.cpp / OpenAI word-level
transcripts into animated karaoke-style ASS captions for vertical shorts,
ready to burn in with ffmpeg.

- **No external encoding crates**: UTF-8 (with BOM), UTF-16 LE/BE (BOM) and a
  windows-1252 fallback for legacy Brazilian Portuguese files are detected in
  house.
- **No floating-point timing decisions**: every timestamp is an exact
  rational, so 23.976 ↔ 25 fps conversions and shift/unshift round trips are
  lossless.
- **Guideline-aware**: the `netflix-ptbr` preset uses the published Netflix
  values (42 chars/line, 2 lines, 17 CPS adults / 13 CPS children, 5/6 s–7 s).
  Sources are cited in [docs/netflix-ptbr-style-guide.md](docs/netflix-ptbr-style-guide.md).

MIT licensed. Author: Hadagalberto Junior.

## Install

Requires Rust stable (MSRV 1.85). No system libraries are needed to build the
CLI; ffmpeg is only required for the `burn` command and the end-to-end test.

```sh
git clone https://github.com/hadagalberto/legenda.git
cd legenda
cargo build --release
# binary: target/release/legenda  (target\release\legenda.exe on Windows)
```

To install the binary into your cargo bin directory, from the checkout or
straight from git (once published, `cargo install legenda` will also work):

```sh
cargo install --path legenda
cargo install --git https://github.com/hadagalberto/legenda legenda
legenda --help
```

From a checkout, run the whole quality gate with:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --release
```

### ffmpeg needs libass

`burn` needs an ffmpeg build compiled with **libass**. Without it ffmpeg exits
8 with the cryptic `Filter not found`, because the `subtitles`/`ass` filter
does not exist. Check your build first:

```sh
ffmpeg -hide_banner -filters | grep -E ' (subtitles|ass) '
```

If that prints nothing, install a build with libass:

- **Linux (Debian/Ubuntu):** `sudo apt-get install ffmpeg`
- **macOS:** Homebrew's default `ffmpeg` omits libass. Install the keg-only
  `ffmpeg-full` formula and use its binaries: `brew install ffmpeg-full`, then
  `$(brew --prefix ffmpeg-full)/bin/ffmpeg` (or pass that path to
  `legenda burn --ffmpeg PATH`).
- **Windows:** `choco install ffmpeg` (the gyan.dev builds include libass).

`legenda burn` probes the filter list before starting ffmpeg and fails fast
with these instructions when libass is missing.

## Command overview

| Command | Purpose |
| --- | --- |
| `convert IN OUT` | Convert between SRT, VTT and ASS (format from extension; `-f`/`-t` override). |
| `convert IN OUT.ttml --lang pt-BR` | Delivery formats: TTML/IMSC 1.1 Text Profile (`.ttml`, read/write), YouTube SBV (`.sbv`, read/write), LRC lyrics (`.lrc`, write). |
| `info IN` | Report format, detected encoding, cue count and timing range. |
| `shift IN OUT --by 1.5s` | Shift every cue; signed seconds/ms or a timestamp (`--by -250ms` works). |
| `scale IN OUT --from 23.976 --to 25` | Exact framerate conversion. |
| `sync IN OUT --from-a … --to-a … --from-b … --to-b …` | Two-point affine resync. |
| `sync IN OUT --reference REF.srt` / `--audio VIDEO` | Automatic resync to a timed subtitle or to the speech in a video (ffmpeg `silencedetect`): offset within ±60 s and a 1, 25/23.976, 23.976/25, 25/24 or 24/25 ratio. Refuses a low score unless `--force`. |
| `clamp IN OUT --start … --end …` | Keep only cues overlapping a range. |
| `merge A B -o OUT` / `split IN A B --at …` | Join chronologically / split. Both keep ASS styles and WebVTT settings and `STYLE`/`REGION` blocks; `merge` renames a style whose name is already used by a different one. |
| `strip-hi`, `strip-speakers`, `clean` | Remove `[música]`, `(risos)`, `♪…♪` and/or `JOÃO:` labels. |
| `lint IN --json [--preset …] [--fps …]` | Report violations; exit 1 when dirty, 2 on error. |
| `reflow IN OUT --preset netflix-ptbr\|shorts` | Linguistic line breaks, CPS and duration fixes. |
| `karaoke TRANSCRIPT.json -o OUT.ass --preset …` | Word-level animated ASS captions. |
| `burn VIDEO CAPTIONS.ass -o OUT.mp4` | Burn ASS into video with ffmpeg. |

Run `legenda <command> --help` for every flag.

Any subtitle input or output may be `-` for standard input or output, so
commands compose in pipes. The input format is then detected from the
content; `convert` to standard output needs `--to`, while the editing
commands keep the input format. Status messages move to standard error.

A damaged SRT or WebVTT block (for example a timing line written with `->`)
is skipped with a `warning: skipped block N (line L): ...` message and every
other cue is kept, as players do. Pass `--strict` to fail on it instead.

```sh
cat legendas.srt | legenda shift - - --by -2s | legenda convert - - --to vtt > legendas.vtt
```

## Recipe: WhisperX → shorts captions → burn

Assume `video.mp4` (vertical, 1080×1920) and a WhisperX JSON export with
`segments[].words[]` containing `word`, `start`, `end` and `score`.

```sh
# 1. Generate animated ASS pages (one page per ~8 words / punctuation / pause).
legenda karaoke whisperx.json -o shorts.ass --preset hormozi

# 2. Optional: tune typography and the platform safe area.
legenda karaoke whisperx.json -o shorts.ass --preset bounce \
  --font Anton --font-size 96 --outline 6 \
  --safe-top 180 --safe-bottom 420 \
  --emphasis nunca --emphasis jamais

# 3. Burn with ffmpeg (software encoder by default).
legenda burn video.mp4 shorts.ass -o reel.mp4

# Hardware encoder passthrough (flags forwarded verbatim):
legenda burn video.mp4 shorts.ass -o reel.mp4 \
  --encoder h264_nvenc --encoder-option preset=p4 --encoder-option crf=28
```

Other transcript shapes work with the same command: whisper.cpp `-ojf` JSON
(`transcription[].tokens[].offsets`, milliseconds) and OpenAI
`verbose_json` (`words[]`, seconds). Missing word timings are interpolated
within their segment. Presets: `hormozi` (bold uppercase + accent pop),
`clean` (soft reveal on a subtle box), `karaoke` (`\k` fill) and `bounce`
(overshoot-and-settle). Emoji pass through untouched; braces are escaped.

The caption file is copied to a temporary ASCII-only name before burning, so
filtergraph metacharacters in your paths (`, ; [ ] '`), spaces and accents never
reach ffmpeg's two-level escaping. Video and output paths are passed verbatim.
Works on Linux, macOS and Windows with a libass-enabled ffmpeg (see Install).
By default `burn` shows only ffmpeg errors and its progress line; add
`--verbose` for the full ffmpeg log. The presets default to a font that ships
with the OS (Arial on Windows and macOS, DejaVu Sans on Linux); pass `--font`
to choose another.

## Recipe: Netflix-style reflow

```sh
# Reflow to the published pt-BR style guide at 25 fps.
legenda reflow legendas.srt legendas-reflow.srt \
  --preset netflix-ptbr --fps 25

# Children's reading speed uses 13 CPS instead of 17.
legenda reflow legendas.srt legendas-criancas.srt \
  --preset netflix-ptbr-children --fps 25

# Check the result; exit 0 means clean, 1 means violations, 2 means error.
legenda lint legendas-reflow.srt --preset netflix-ptbr --fps 25 --json
```

Reflow breaks after punctuation and before conjunctions/prepositions, never
splits an article from its noun, balances lines bottom-heavy, bounds each cue
to 5/6 s–7 s, meets 17/13 CPS by extending events only into the free time
before the next cue (later cues never move), and keeps a two-frame minimum
gap. Overlong events are split at word boundaries inside their own time
interval; no words are lost. What cannot fit is left for `lint` to report. The `shorts` preset uses one line per page of
roughly four words.

## Recipe: lint in CI

`lint` is machine-readable and uses the exit code to fail a build:

```yaml
- name: Check subtitle timing
  shell: bash
  run: |
    legenda lint captions/pt-BR.srt --json > lint-report.json || code=$?
    cat lint-report.json
    # 0 = clean, 1 = violations, 2 = usage/IO error: anything but 0 fails
    test "${code:-0}" -eq 0
```

A simpler step for a single file:

```yaml
- name: Lint captions
  run: cargo run --quiet --bin legenda -- lint captions/pt-BR.srt --fps 25
```

The JSON report contains `cues`, `violations`, `by_rule` and `issues`. Rules:
`invalid_timing`, `cps`, `overlap`, `gap`, `too_short`, `too_long`,
`line_length`, `too_many_lines`.

## Library

```rust
use legenda_core::{Format, Subtitle};

let bytes = std::fs::read("captions.srt")?;
let subtitles = Subtitle::decode(&bytes, Format::Srt)?;   // encoding auto-detected
let cues = subtitles.plain_cues()?;
let vtt = legenda_core::convert::convert(&subtitles, Format::Vtt)?;
std::fs::write("captions.vtt", vtt.encode()?)?;
```

## Project layout

- `legenda-core/` — library: parsers, writers, conversions, timing, encoding,
  operations, reflow, lint, transcript ingestion, karaoke rendering and ffmpeg
  argument building.
- `legenda/` — clap-derived CLI.
- `legenda-core/tests/fixtures/` — byte-exact fixture corpus (57 files across
  SRT/VTT/ASS). Parsed-model and rewritten-output insta snapshots live in
  `legenda-core/tests/snapshots/`.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development and testing rules and
[CHANGELOG.md](CHANGELOG.md) for release history.

## License

MIT — see [LICENSE](LICENSE).
