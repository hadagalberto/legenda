//! Command-line definitions for `legenda`, shared by the binary and by tests
//! that check documented commands still parse.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// The `legenda` command line.
#[derive(Debug, Parser)]
#[command(name = "legenda", version, about = "Fast subtitle parsing, writing and conversion")]
///
/// Every subtitle input may be `-` for standard input; the format is then
/// detected from the content. Every subtitle output may be `-` for standard
/// output: `convert` then needs `--to`, and the editing commands keep the
/// input format unless `--output-format` says otherwise. Status messages go
/// to standard error whenever standard output carries a subtitle.
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
    /// Fail on the first malformed SRT/WebVTT block. By default such a block
    /// is skipped with a warning and every other cue is kept.
    #[arg(long, global = true)]
    pub strict: bool,
    /// Language tag written as `xml:lang` in TTML output (BCP 47, e.g. `pt-BR`).
    #[arg(long, global = true, default_value = "und")]
    pub lang: String,
    /// Explicit output format when the output path has an unknown extension.
    #[arg(long, global = true)]
    pub output_format: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Convert a subtitle file to another format: SRT, WebVTT, ASS, and the
    /// delivery formats TTML/IMSC 1.1 (`.ttml`, read and write), SBV (read
    /// and write) and LRC (write only).
    Convert {
        /// Input subtitle file (`-` reads standard input).
        input: PathBuf,
        /// Output subtitle file (`-` writes standard output and needs `--to`).
        output: PathBuf,
        /// Override the input format (inferred from the extension by default).
        #[arg(short = 'f', long)]
        from: Option<String>,
        /// Override the output format (inferred from the extension by default).
        #[arg(short = 't', long)]
        to: Option<String>,
    },
    /// Show format, encoding, cue count and timing range for a subtitle file.
    Info {
        /// Input subtitle file.
        input: PathBuf,
        /// Override the input format.
        #[arg(short = 'f', long)]
        format: Option<String>,
    },
    /// Shift every cue by a signed amount (e.g. `1.5s`, `-250ms`).
    Shift {
        input: PathBuf,
        output: PathBuf,
        /// Signed time offset.
        #[arg(short = 'b', long, allow_hyphen_values = true)]
        by: String,
    },
    /// Convert timings exactly between frame rates (e.g. 23.976 -> 25).
    Scale {
        input: PathBuf,
        output: PathBuf,
        /// Source frame rate.
        #[arg(short = 'f', long)]
        from: String,
        /// Target frame rate.
        #[arg(short = 't', long)]
        to: String,
    },
    /// Resynchronise all cues: manually through two reference points, or
    /// automatically against a correctly timed subtitle (`--reference`) or
    /// the speech in a media file (`--audio`, needs ffmpeg). Automatic sync
    /// finds an offset within 60 s and a frame-rate ratio among 1, 25/23.976,
    /// 23.976/25, 25/24 and 24/25, prints them with a score, and refuses to
    /// write when the score is below 0.25 unless `--force` is given.
    #[command(group(
        clap::ArgGroup::new("method").args(["from_a", "reference", "audio"]).required(true)
    ))]
    Sync {
        input: PathBuf,
        output: PathBuf,
        /// Source timestamp of the first reference point.
        #[arg(long, allow_hyphen_values = true, requires_all = ["to_a", "from_b", "to_b"])]
        from_a: Option<String>,
        /// Target timestamp of the first reference point.
        #[arg(long, allow_hyphen_values = true, requires = "from_a")]
        to_a: Option<String>,
        /// Source timestamp of the second reference point.
        #[arg(long, allow_hyphen_values = true, requires = "from_a")]
        from_b: Option<String>,
        /// Target timestamp of the second reference point.
        #[arg(long, allow_hyphen_values = true, requires = "from_a")]
        to_b: Option<String>,
        /// A correctly timed subtitle of the same content to align to.
        #[arg(long)]
        reference: Option<PathBuf>,
        /// A video or audio file whose speech the cues should follow.
        #[arg(long)]
        audio: Option<PathBuf>,
        /// Write the result even when the automatic alignment score is low.
        #[arg(long)]
        force: bool,
        /// Path to the ffmpeg executable for `--audio` (default `ffmpeg`).
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
    },
    /// Keep only cues within a time range.
    Clamp {
        input: PathBuf,
        output: PathBuf,
        /// Lower bound (inclusive).
        #[arg(long, allow_hyphen_values = true)]
        start: String,
        /// Upper bound (inclusive).
        #[arg(long, allow_hyphen_values = true)]
        end: String,
    },
    /// Merge several subtitle files chronologically into one.
    Merge {
        /// Input files, in any order. With no `--output`, the last path is
        /// treated as the output file.
        #[arg(required = true, num_args = 1..)]
        inputs: Vec<PathBuf>,
        /// Output file.
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
    },
    /// Split one file into two at a timestamp.
    Split {
        input: PathBuf,
        /// Output file for cues starting before the split point.
        first: PathBuf,
        /// Output file for the remaining cues.
        second: PathBuf,
        /// Split timestamp.
        #[arg(long, allow_hyphen_values = true)]
        at: String,
    },
    /// Remove hearing-impaired annotations and/or speaker labels.
    Clean {
        input: PathBuf,
        output: PathBuf,
        /// Remove hearing-impaired annotations only.
        #[arg(long)]
        hi: bool,
        /// Remove speaker labels only.
        #[arg(long)]
        speakers: bool,
    },
    /// Remove hearing-impaired annotations such as `[MÚSICA]` or `(risos)`.
    #[command(alias = "remove-hi", alias = "strip_hi")]
    StripHi { input: PathBuf, output: PathBuf },
    /// Remove leading speaker labels such as `JOÃO:`.
    #[command(alias = "remove-speakers", alias = "strip_speakers")]
    StripSpeakers { input: PathBuf, output: PathBuf },
    /// Report guideline violations. Exit 0 when clean, 1 when violations exist.
    Lint {
        input: PathBuf,
        /// Emit a machine-readable JSON report.
        #[arg(long)]
        json: bool,
        /// Guideline preset used for the thresholds.
        #[arg(long, default_value = "netflix-ptbr")]
        preset: String,
        /// Frame rate used for the two-frame gap check.
        #[arg(long)]
        fps: Option<String>,
        /// Use children's reading-speed limits.
        #[arg(long)]
        children: bool,
    },
    /// Reflow lines and timings to a guideline preset.
    Reflow {
        input: PathBuf,
        output: PathBuf,
        /// Guideline preset: `netflix-ptbr`, `netflix-ptbr-children` or `shorts`.
        #[arg(long, default_value = "netflix-ptbr")]
        preset: String,
        /// Frame rate used for the minimum gap.
        #[arg(long)]
        fps: Option<String>,
        /// Use children's reading-speed limits.
        #[arg(long)]
        children: bool,
    },
    /// Turn a word-level ASR transcript into animated karaoke ASS captions.
    Karaoke {
        /// WhisperX, whisper.cpp `-ojf` or OpenAI `verbose_json` transcript.
        input: PathBuf,
        /// Output ASS file.
        #[arg(short = 'o', long)]
        output: PathBuf,
        /// Visual preset: `hormozi`, `clean`, `karaoke` or `bounce`.
        #[arg(long, default_value = "hormozi")]
        preset: String,
        /// Font family written to the ASS style.
        #[arg(long)]
        font: Option<String>,
        /// Font size in script pixels.
        #[arg(long)]
        font_size: Option<u32>,
        /// Outline width in script pixels.
        #[arg(long)]
        outline: Option<u32>,
        /// Shadow distance in script pixels.
        #[arg(long)]
        shadow: Option<u32>,
        /// Left safe-area margin in pixels.
        #[arg(long)]
        safe_left: Option<u32>,
        /// Right safe-area margin in pixels.
        #[arg(long)]
        safe_right: Option<u32>,
        /// Top safe-area margin in pixels.
        #[arg(long)]
        safe_top: Option<u32>,
        /// Bottom safe-area margin in pixels.
        #[arg(long)]
        safe_bottom: Option<u32>,
        /// Canvas width in pixels (default 1080).
        #[arg(long)]
        width: Option<u32>,
        /// Canvas height in pixels (default 1920).
        #[arg(long)]
        height: Option<u32>,
        /// Words rendered in the emphasis colour (repeatable).
        #[arg(long)]
        emphasis: Vec<String>,
        /// Maximum words per caption page.
        #[arg(long)]
        words_per_page: Option<usize>,
        /// Maximum characters per caption page.
        #[arg(long)]
        max_chars: Option<usize>,
        /// Pause in milliseconds that starts a new page (default 300).
        #[arg(long)]
        pause_ms: Option<u64>,
        /// Maximum gap in milliseconds closed between pages (default 300).
        #[arg(long)]
        page_gap_ms: Option<u64>,
    },
    /// Burn ASS captions into a video with ffmpeg.
    Burn {
        /// Input video file.
        video: PathBuf,
        /// ASS caption file.
        captions: PathBuf,
        /// Output video file.
        #[arg(short = 'o', long)]
        output: PathBuf,
        /// Video encoder, e.g. `libx264` or `h264_nvenc`.
        #[arg(long, default_value = "libx264")]
        encoder: String,
        /// Encoder option in `key=value` form (repeatable).
        #[arg(long)]
        encoder_option: Vec<String>,
        /// Path to the ffmpeg executable (default `ffmpeg` on PATH).
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
        /// Show ffmpeg's full log instead of only errors and progress.
        #[arg(long)]
        verbose: bool,
    },
}
