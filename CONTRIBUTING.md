# Contributing to legenda

Thanks for helping improve `legenda`. This document describes the quality bar
every change must meet. The authoritative feature list is [SPEC.md](SPEC.md);
the Netflix values are sourced in
[docs/netflix-ptbr-style-guide.md](docs/netflix-ptbr-style-guide.md).

## Development setup

```sh
git clone https://github.com/hadagalberto/legenda.git
cd legenda
cargo build --workspace
```

Rust stable with MSRV 1.85 is required. Components: `rustfmt` and `clippy`.
No system library is needed for the library or CLI. The `burn` end-to-end test
needs `ffmpeg` **and** `ffprobe` builds with libass (check with
`ffmpeg -hide_banner -filters | grep -E ' (subtitles|ass) '`). Homebrew's
default macOS `ffmpeg` lacks libass, so use `brew install ffmpeg-full` there
and put `$(brew --prefix ffmpeg-full)/bin` first on `PATH`. CI installs a
libass-enabled build on every matrix platform and verifies the filters before
running tests; the burn e2e tests never skip in CI.

## Quality gate — run before every commit

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo test --workspace --release
```

The same commands run in CI. Warnings are errors (`#![deny(warnings)]` in both
crates plus `-D warnings`). Never silence a warning by weakening a test,
adding `#[allow(...)]` around real code, or deleting coverage. Fix the root
cause instead.

## Tests

- No stubs, `todo!()`, `unimplemented!()`, ignored tests or placeholders.
- Every test must assert real behaviour using known-valid **and** known-invalid
  vectors. A snapshot without an explicit assertion is not enough on its own.
- Unit tests live next to the code they cover; integration tests live in
  `legenda-core/tests/` and `legenda/tests/`.
- The parsing layer has a byte-exact corpus of 57 fixtures under
  `legenda-core/tests/fixtures/`. `tests/corpus.rs` generates four tests per
  fixture: parsed-model snapshot with known-vector assertions, rewritten-output
  snapshot, lossless round trip and byte-stable second write. Add new edge
  cases there, with the matching snapshots in `tests/snapshots/` and a
  hand-verified expected cue count, start, end and first cue text.
- Generate or refresh snapshots deliberately:

  ```sh
  INSTA_UPDATE=always cargo test -p legenda-core --test corpus
  ```

  Then review the diff before committing. On PowerShell set the variable with
  `$env:INSTA_UPDATE='always'` first.
- **A snapshot is not an oracle.** The insta snapshots record what the
  writers produce, so they cannot tell a correct change from a regression.
  Every snapshot change must come with an assertion whose expected value was
  derived by hand (from the format spec, a fixture you read, or reasoning
  written in a comment) and never copied from the library's output. Read
  every `.snap.new` diff line by line before accepting it.
- Independent oracles:
  - `legenda/tests/preserve.rs` runs the CLI on rich ASS/WebVTT fixtures and
    checks that every line an edit should not touch comes back unchanged.
  - `legenda/tests/oracle_ffmpeg.rs` converts every `srt_*`, `vtt_*` and
    `ass_*` text fixture with both `legenda convert` and ffmpeg and compares
    cue count, millisecond timing and visible text, read by a small SRT
    reader that shares no code with `legenda-core`. Known, explained
    differences are listed in `known_divergence` with their reason. The test
    prints the ffmpeg version it used, and a `SKIP` line when ffmpeg is not
    installed (it never skips in CI). Add new fixtures there too.
- Property tests cover shift/unshift identity, exact scale round trips,
  sync/inverse identity, sorted non-overlapping results after fix operations,
  reflow word preservation and line/CPS limits, page grouping and per-format
  parse→write→parse round trips.

## Cross-platform rules

The CI matrix runs Ubuntu, Windows and macOS. Every step in
`.github/workflows/ci.yml` must work on all three. Keep these lessons in mind:

- `.gitattributes` declares `* text=auto eol=lf` and marks byte-exact fixtures
  as `binary`. Formatter output is LF (`rustfmt.toml` sets
  `newline_style = "Unix"`). Never commit CRLF in source or snapshot files.
- Never locate `cargo`, `rustc`, `npm` or any other toolchain through the
  language runtime's binary path. CI installs Rust with
  `dtolnay/rust-toolchain`; integration tests that need the CLI use Cargo's
  `env!("CARGO_BIN_EXE_legenda")`, and the workflow builds before testing.
- Tests must not depend on OS- or ICU-specific behaviour: no locale/culture
  formatting, no `TextDecoder`-style label tables, no host timezone, and no
  assumptions about path separators or line endings. Normalise input in the
  parser (`text_util::normalize_newlines`) and use `/` in ffmpeg filter paths.
- Paths in tests are built with `Path::join`; the burn e2e test deliberately
  uses filtergraph metacharacters, spaces and accents in every path component
  on all three OSes. `burn::build_args` copies the caption file to a safe
  temporary name, while `video` and `output` stay verbatim argv elements.
- The e2e burn test generates its video with ffmpeg `lavfi` and asserts the
  output duration with ffprobe; it never assumes a pre-existing media file.
- `burn::ensure_libass` probes `ffmpeg -hide_banner -filters` once before
  spawning ffmpeg, so a build without the `subtitles`/`ass` filters fails with
  installation instructions instead of ffmpeg exit 8. The e2e tests gate on the
  same probe: locally they may skip with a printed reason only when libass is
  missing; in CI a missing filter is a hard failure.

## Commits

Use Conventional Commits, for example:

```text
docs: add bilingual README and CI lint recipes
test: expand tolerant-parser fixture corpus with snapshots
fix(lint): apply shorts limits when --preset shorts is selected
```

Keep commits local. **Never** run `git push`, `gh`, `cargo publish` or any
other publishing command; release and publication are out of scope.

## Release builds

`.github/workflows/release.yml` is manual only: run it from the Actions tab
(or with `gh workflow run release.yml`). It builds Linux x86_64, Windows
x86_64 and macOS x86_64/arm64 binaries and uploads the archives plus
`SHA256SUMS` as workflow artifacts. It does not create tags or GitHub
releases and does not publish to crates.io; those remain manual decisions.

## License

By contributing you agree that your contributions are licensed under the MIT
License, as found in [LICENSE](LICENSE).
