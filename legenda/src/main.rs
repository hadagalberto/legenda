//! The `legenda` command line interface.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use clap::Parser;
use legenda::cli::{Cli, Command};
use legenda_core::align;
use legenda_core::burn::{self, BurnOptions};
use legenda_core::delivery::DeliveryFormat;
use legenda_core::encoding::{self, Encoding};
use legenda_core::error::Result;
use legenda_core::karaoke::{self, KaraokeOptions, KaraokePreset};
use legenda_core::lint::{LintConfig, LintReport};
use legenda_core::ops::{self, FrameRate};
use legenda_core::reflow::{self, Preset};
use legenda_core::time::Time;
use legenda_core::transcript;
use legenda_core::{ass, convert, Error, Format, ParseOptions, Subtitle};

/// Set once a subtitle has been written to standard output, so that status
/// messages printed afterwards go to standard error instead.
static STDOUT_CARRIES_DATA: AtomicBool = AtomicBool::new(false);

/// Prints a status line on standard output, or on standard error when
/// standard output carries the subtitle itself.
macro_rules! status {
    ($($argument:tt)*) => {
        if STDOUT_CARRIES_DATA.load(Ordering::Relaxed) {
            eprintln!($($argument)*);
        } else {
            println!($($argument)*);
        }
    };
}

fn main() {
    let code = run();
    if code != 0 {
        std::process::exit(code);
    }
}

/// Exit codes: 0 success/clean, 1 lint violations, 2 operational error.
fn run() -> i32 {
    let result = execute();
    // Library routines that recover from bad input (encoding fallback, shifts
    // past zero, etc.) record non-fatal diagnostics here; print them all once.
    for warning in legenda_core::warnings::take() {
        eprintln!("warning: {warning}");
    }
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            2
        }
    }
}

fn execute() -> Result<i32> {
    let cli = Cli::parse();
    STRICT_PARSING.store(cli.strict, Ordering::Relaxed);
    let output_format = cli.output_format.as_deref().map(parse_target_name).transpose()?;
    let _ = LANGUAGE.set(cli.lang.clone());
    match cli.command {
        Command::Convert { input, output, from, to } => {
            let (subtitle, source) = read_subtitle(&input, from.as_deref())?;
            let target = match to {
                Some(name) => parse_target_name(&name)?,
                None => match output_format {
                    Some(target) => target,
                    None if is_stdio(&output) => return Err(Error::StdoutNeedsFormat),
                    None => target_from_path(&output)?,
                },
            };
            write_subtitle(&output, &subtitle, Some(target))?;
            status!(
                "converted {} -> {} ({} cues)",
                source.name(),
                target.name(),
                subtitle.plain_cues()?.len()
            );
        }
        Command::Info { input, format } => {
            let bytes = read_bytes(&input)?;
            let (_, encoding_name) = encoding::decode(&bytes);
            let (subtitle, detected) = decode_input(&bytes, &input, format.as_deref())?;
            let cues = subtitle.plain_cues()?;
            let first = cues.first().map(|cue| cue.start.to_string()).unwrap_or_default();
            let last = cues.last().map(|cue| cue.end.to_string()).unwrap_or_default();
            println!("format: {}", detected.name());
            println!("encoding: {encoding_name}");
            println!("cues: {}", cues.len());
            println!("first start: {first}");
            println!("last end: {last}");
        }
        Command::Shift { input, output, by } => {
            let delta = ops::parse_time(&by)?;
            edit_document(&input, &output, output_format, |document| {
                ops::shift_document(document, delta).map(|_| ())
            })?;
            status!("shifted cues by {by}");
        }
        Command::Scale { input, output, from, to } => {
            let source = FrameRate::parse(&from)?;
            let target = FrameRate::parse(&to)?;
            edit_document(&input, &output, output_format, |document| {
                ops::scale_document(document, source, target)
            })?;
            status!("scaled cues from {source} fps to {target} fps");
        }
        Command::Sync {
            input,
            output,
            from_a,
            to_a,
            from_b,
            to_b,
            reference,
            audio,
            force,
            ffmpeg,
        } => {
            if let (Some(from_a), Some(to_a), Some(from_b), Some(to_b)) =
                (from_a, to_a, from_b, to_b)
            {
                let (source_a, target_a, source_b, target_b) = (
                    ops::parse_time(&from_a)?,
                    ops::parse_time(&to_a)?,
                    ops::parse_time(&from_b)?,
                    ops::parse_time(&to_b)?,
                );
                edit_document(&input, &output, output_format, |document| {
                    ops::sync_document(document, source_a, target_a, source_b, target_b)
                })?;
                status!("synchronised cues using two reference points");
                return Ok(0);
            }
            let reference_intervals = match (&reference, &audio) {
                (Some(path), _) => align::cue_intervals(&read_subtitle(path, None)?.0)?,
                (None, Some(media)) => {
                    let ffmpeg = ffmpeg.unwrap_or_else(|| PathBuf::from("ffmpeg"));
                    align::speech_intervals(&ffmpeg, media)?
                }
                (None, None) => unreachable!("clap requires one sync method"),
            };
            let (mut subtitle, _) = read_subtitle(&input, None)?;
            let alignment = align::align(&reference_intervals, &align::cue_intervals(&subtitle)?)?;
            let ratio = alignment.ratio;
            eprintln!(
                "sync: offset {:+.3} s, ratio {}/{} ({:.6}), score {:.2}",
                alignment.offset_ms as f64 / 1_000.0,
                ratio.num(),
                ratio.den(),
                ratio.to_f64(),
                alignment.score
            );
            if alignment.score < align::MIN_SCORE && !force {
                return Err(Error::AlignmentScoreTooLow {
                    score: alignment.score,
                    threshold: align::MIN_SCORE,
                });
            }
            // Cues moved before zero are reported through the warnings buffer.
            align::apply(&mut subtitle, &alignment)?;
            write_subtitle(&output, &subtitle, output_format)?;
            status!("synchronised cues automatically");
        }
        Command::Clamp { input, output, start, end } => {
            let lower = ops::parse_time(&start)?;
            let upper = ops::parse_time(&end)?;
            edit_document(&input, &output, output_format, |document| {
                ops::clamp_document(document, lower, upper)
            })?;
            status!("clamped cues to [{start}, {end}]");
        }
        Command::Merge { inputs, output } => {
            let (inputs, output) = match output {
                Some(path) => (inputs, path),
                None if inputs.len() > 1 => {
                    let output = inputs.last().expect("checked above").clone();
                    (inputs[..inputs.len() - 1].to_vec(), output)
                }
                None => return Err(Error::EmptyMerge),
            };
            let mut documents = Vec::with_capacity(inputs.len());
            for path in &inputs {
                documents.push(read_subtitle(path, None)?.0);
            }
            let merged = ops::merge(&documents)?;
            let count = merged.plain_cues()?.len();
            write_subtitle(&output, &merged, output_format)?;
            status!("merged {} files into {count} cues", inputs.len());
        }
        Command::Split { input, first, second, at } => {
            let boundary = ops::parse_time(&at)?;
            let subtitle = read_subtitle(&input, None)?.0;
            let (head, tail) = ops::split_at_time(&subtitle, boundary)?;
            write_subtitle(&first, &head, output_format)?;
            write_subtitle(&second, &tail, output_format)?;
            status!(
                "split at {at}: {} / {} cues",
                head.plain_cues()?.len(),
                tail.plain_cues()?.len()
            );
        }
        Command::Clean { input, output, hi, speakers } => {
            let remove_hi = hi || !speakers;
            let remove_speakers = speakers || !hi;
            edit_document(&input, &output, output_format, |document| {
                document.edit_text(|text| {
                    let mut text = text.to_owned();
                    if remove_hi {
                        text = ops::strip_hearing_impaired_text(&text);
                    }
                    if remove_speakers {
                        text = ops::strip_speaker_labels_text(&text);
                    }
                    text
                })
            })?;
            status!("cleaned cues");
        }
        Command::StripHi { input, output } => {
            edit_document(&input, &output, output_format, |document| {
                document.edit_text(ops::strip_hearing_impaired_text)
            })?;
            status!("removed hearing-impaired annotations");
        }
        Command::StripSpeakers { input, output } => {
            edit_document(&input, &output, output_format, |document| {
                document.edit_text(ops::strip_speaker_labels_text)
            })?;
            status!("removed speaker labels");
        }
        Command::Lint { input, json, preset, fps, children } => {
            let (subtitle, _) = read_subtitle(&input, None)?;
            let frame_rate = match fps {
                Some(value) => FrameRate::parse(&value)?,
                None => FrameRate::FPS_24,
            };
            let selected = Preset::parse(&preset)?;
            let children = children || selected == Preset::NetflixPtBrChildren;
            let config = if selected == Preset::Shorts {
                LintConfig::shorts(frame_rate)?
            } else {
                LintConfig::netflix_ptbr(frame_rate, children)?
            };
            let report = LintReport::new(&subtitle.plain_cues()?, &config);
            if json {
                println!("{}", report.to_json()?);
            } else {
                print!("{}", report.to_text());
            }
            return Ok(i32::from(report.has_violations()));
        }
        Command::Reflow { input, output, preset, fps, children } => {
            let (subtitle, _) = read_subtitle(&input, None)?;
            let selected =
                if children { Preset::NetflixPtBrChildren } else { Preset::parse(&preset)? };
            let frame_rate = match fps {
                Some(value) => FrameRate::parse(&value)?,
                None => FrameRate::FPS_24,
            };
            let options = reflow::ReflowOptions::new(selected, frame_rate)?;
            let mut cues = subtitle.plain_cues()?;
            reflow::reflow(&mut cues, &options)?;
            let result = ops::with_cues(&subtitle, &cues)?;
            write_subtitle(&output, &result, output_format)?;
            status!("reflowed {} cues with preset {}", cues.len(), selected.name());
        }
        Command::Karaoke {
            input,
            output,
            preset,
            font,
            font_size,
            outline,
            shadow,
            safe_left,
            safe_right,
            safe_top,
            safe_bottom,
            width,
            height,
            emphasis,
            words_per_page,
            max_chars,
            pause_ms,
            page_gap_ms,
        } => {
            let selected = KaraokePreset::parse(&preset)?;
            let mut options = KaraokeOptions::new(selected);
            if let Some(font) = font {
                options.font = font;
            }
            if let Some(size) = font_size {
                if size == 0 {
                    return Err(Error::Parse {
                        format: "karaoke",
                        message: "font size must be greater than zero".to_owned(),
                    });
                }
                options.font_size = size;
            }
            if let Some(outline) = outline {
                options.outline = outline;
            }
            if let Some(shadow) = shadow {
                options.shadow = shadow;
            }
            if let Some(margin) = safe_left {
                options.safe_area.left = margin;
            }
            if let Some(margin) = safe_right {
                options.safe_area.right = margin;
            }
            if let Some(margin) = safe_top {
                options.safe_area.top = margin;
            }
            if let Some(margin) = safe_bottom {
                options.safe_area.bottom = margin;
            }
            if let Some(width) = width {
                options.width = width;
            }
            if let Some(height) = height {
                options.height = height;
            }
            if let Some(words) = words_per_page {
                options.page.max_words = words;
            }
            if let Some(chars) = max_chars {
                options.page.max_chars = chars;
            }
            if let Some(millis) = pause_ms {
                options.page.pause_threshold = Time::from_millis(cli_millis(millis)?);
            }
            if let Some(millis) = page_gap_ms {
                options.page_gap_threshold = Time::from_millis(cli_millis(millis)?);
            }
            options.emphasis = emphasis;
            let json = read_json(&input)?;
            let transcript = transcript::parse_transcript(&json)?;
            let document = karaoke::render(&transcript.words, &options)?;
            let pages = document.dialogues().len();
            write_bytes(&output, ass::write(&document)?.as_bytes())?;
            status!(
                "wrote {pages} karaoke pages ({}) from {} words to {}",
                selected.name(),
                transcript.words.len(),
                output.display()
            );
        }
        Command::Burn { video, captions, output, encoder, encoder_option, ffmpeg, verbose } => {
            let mut options = BurnOptions { encoder, verbose, ..BurnOptions::default() };
            for option in &encoder_option {
                options.encoder_options.push(BurnOptions::parse_encoder_option(option)?);
            }
            if let Some(ffmpeg) = ffmpeg {
                options.ffmpeg = ffmpeg;
            }
            // Probe once up front: a build without libass fails deep inside
            // the filtergraph with exit 8 ("Filter not found"), which is both
            // late and cryptic. Fail fast with installation instructions.
            burn::ensure_libass(&options.ffmpeg)?;
            // Keep the invocation alive until ffmpeg exits: it owns the
            // temporary, safely named copy of the caption file.
            let invocation = burn::build_args(&video, &captions, &output, &options)?;
            let status = StdCommand::new(&options.ffmpeg).args(invocation.args()).status()?;
            if !status.success() {
                return Err(Error::FfmpegFailed(status.to_string()));
            }
            println!("burned captions into {}", output.display());
        }
    }
    Ok(0)
}

/// Set from `--strict` before any input is read.
static STRICT_PARSING: AtomicBool = AtomicBool::new(false);

fn parse_options() -> ParseOptions {
    ParseOptions { strict: STRICT_PARSING.load(Ordering::Relaxed) }
}

/// `-` stands for standard input or standard output.
fn is_stdio(path: &Path) -> bool {
    path.as_os_str() == "-"
}

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let io_error = |source| Error::IoWithPath { path: path.to_owned(), source };
    if is_stdio(path) {
        let mut bytes = Vec::new();
        std::io::stdin().lock().read_to_end(&mut bytes).map_err(io_error)?;
        return Ok(bytes);
    }
    std::fs::read(path).map_err(io_error)
}

/// Reads a JSON file: UTF-8 with or without a BOM, or UTF-16 with one, which
/// is what redirecting to a file in Windows PowerShell produces. JSON is always
/// Unicode, so other bytes are an error instead of being guessed.
fn read_json(path: &Path) -> Result<String> {
    let bytes = read_bytes(path)?;
    match encoding::detect(&bytes) {
        Encoding::Utf8Bom | Encoding::Utf16Le | Encoding::Utf16Be => Ok(encoding::decode(&bytes).0),
        _ => String::from_utf8(bytes).map_err(|error| Error::IoWithPath {
            path: path.to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, error),
        }),
    }
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let io_error = |source| Error::IoWithPath { path: path.to_owned(), source };
    if is_stdio(path) {
        STDOUT_CARRIES_DATA.store(true, Ordering::Relaxed);
        let mut stdout = std::io::stdout().lock();
        stdout.write_all(bytes).map_err(io_error)?;
        return stdout.flush().map_err(io_error);
    }
    std::fs::write(path, bytes).map_err(io_error)
}

/// A format the CLI can write: one edited in place (SRT, WebVTT, ASS) or a
/// delivery format written from plain cues (TTML, SBV, LRC).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Native(Format),
    Delivery(DeliveryFormat),
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Self::Native(format) => format.name(),
            Self::Delivery(format) => format.name(),
        }
    }
}

/// Language for TTML output, from `--lang`.
static LANGUAGE: OnceLock<String> = OnceLock::new();

fn parse_target_name(name: &str) -> Result<Target> {
    Format::from_name(name)
        .map(Target::Native)
        .or_else(|| DeliveryFormat::from_name(name).map(Target::Delivery))
        .ok_or_else(|| Error::UnsupportedFormat(name.to_owned()))
}

fn target_from_path(path: &Path) -> Result<Target> {
    match Format::from_extension(path) {
        Some(format) => Ok(Target::Native(format)),
        None => match DeliveryFormat::from_extension(path) {
            Some(format) => Ok(Target::Delivery(format)),
            None => Err(Error::CannotInferOutputFormat {
                extension: path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or("<none>")
                    .to_owned(),
            }),
        },
    }
}

/// Decodes input bytes. A delivery format (TTML, SBV) named by `format` or
/// by the extension is read into plain cues and held as WebVTT, which keeps
/// their markup, position and speaker.
fn decode_input(bytes: &[u8], path: &Path, format: Option<&str>) -> Result<(Subtitle, Target)> {
    let delivery = match format {
        Some(name) => match parse_target_name(name)? {
            Target::Native(_) => None,
            Target::Delivery(delivery) => Some(delivery),
        },
        None if Format::from_extension(path).is_none() => DeliveryFormat::from_extension(path),
        None => None,
    };
    if let Some(delivery) = delivery {
        let (text, _) = encoding::decode(bytes);
        let cues = delivery.parse(&text)?;
        return Ok((Subtitle::from_plain(Format::Vtt, &cues)?, Target::Delivery(delivery)));
    }
    let detected = match format {
        Some(name) => parse_format_name(name)?,
        None => Format::detect(bytes, path)?,
    };
    Ok((Subtitle::decode_with(bytes, detected, parse_options())?, Target::Native(detected)))
}

/// Milliseconds from a `u64` option; values above i64::MAX are rejected
/// instead of wrapping negative (Item 11, 2026-12 plan).
fn cli_millis(millis: u64) -> Result<i64> {
    i64::try_from(millis).map_err(|_| Error::ArithmeticOverflow)
}

fn read_subtitle(path: &Path, format: Option<&str>) -> Result<(Subtitle, Target)> {
    decode_input(&read_bytes(path)?, path, format)
}

fn write_subtitle(path: &Path, subtitle: &Subtitle, target: Option<Target>) -> Result<()> {
    let target = match target {
        Some(target) => target,
        // Standard output has no extension: keep the input format.
        None if is_stdio(path) => Target::Native(subtitle.format()),
        None => target_from_path(path)?,
    };
    let bytes = match target {
        Target::Native(format) => convert::convert(subtitle, format)?.encode()?,
        Target::Delivery(format) => {
            let language = LANGUAGE.get().map_or("und", String::as_str);
            format.write(&subtitle.plain_cues()?, language).into_bytes()
        }
    };
    write_bytes(path, &bytes)
}

/// Applies an in-place edit to the parsed document, so every detail the edit
/// does not touch (ASS styles, WebVTT layout, override tags) is written back
/// unchanged when the output format equals the input format.
fn edit_document<F>(input: &Path, output: &Path, format: Option<Target>, change: F) -> Result<()>
where
    F: FnOnce(&mut Subtitle) -> Result<()>,
{
    let (mut subtitle, _) = read_subtitle(input, None)?;
    change(&mut subtitle)?;
    write_subtitle(output, &subtitle, format)
}

fn parse_format_name(name: &str) -> Result<Format> {
    Format::from_name(name).ok_or_else(|| Error::UnsupportedFormat(name.to_owned()))
}
