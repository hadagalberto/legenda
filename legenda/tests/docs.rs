//! Item 5 (2026-12 plan): the documentation must point at the real repository
//! and every command it shows must still parse.

use std::fs;
use std::path::{Path, PathBuf};

use clap::error::ErrorKind;
use clap::Parser;
use legenda::cli::Cli;

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("workspace root").to_path_buf()
}

/// Every Markdown file in the repository, skipping build output and VCS data.
fn markdown_files(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("readable directory") {
        let path = entry.expect("directory entry").path();
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') {
                markdown_files(&path, found);
            }
        } else if name.ends_with(".md") {
            found.push(path);
        }
    }
}

#[test]
fn no_wrong_repository_urls() {
    // `github.com/HadagalbertoJunior/legenda` does not exist; the public
    // repository is `github.com/hadagalberto/legenda`.
    let mut files = Vec::new();
    markdown_files(&repository_root(), &mut files);
    assert!(files.iter().any(|path| path.ends_with("README.md")), "README.md not found");
    let offenders: Vec<String> = files
        .iter()
        .filter_map(|path| {
            let text = fs::read_to_string(path).ok()?;
            text.contains("HadagalbertoJunior").then(|| path.display().to_string())
        })
        .collect();
    assert!(offenders.is_empty(), "wrong repository URL in {offenders:?}");
}

/// Splits a shell command line into words, honouring single and double quotes.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut in_word = false;
    for character in line.chars() {
        match (quote, character) {
            (Some(open), c) if c == open => quote = None,
            (Some(_), c) => current.push(c),
            (None, '\'' | '"') => {
                quote = Some(character);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            (None, c) => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

/// The `legenda ...` command lines of every `sh` code block, with backslash
/// continuations joined and shell redirections, pipes and comments removed.
fn documented_commands(markdown: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut in_block = false;
    let mut pending = String::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_block = trimmed == "```sh";
            pending.clear();
            continue;
        }
        if !in_block {
            continue;
        }
        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(trimmed.trim_end_matches('\\').trim());
        if trimmed.ends_with('\\') {
            continue;
        }
        let line = std::mem::take(&mut pending);
        let line = line.find(" #").map_or(line.as_str(), |comment| &line[..comment]);
        // Every stage of a pipeline or `&&`/`||` chain is a command of its own.
        let stages = line.replace(" || ", " | ").replace(" && ", " | ").replace("; ", " | ");
        for stage in stages.split(" | ").map(str::trim) {
            if stage.starts_with("legenda ") {
                let end = stage.find(" >").unwrap_or(stage.len());
                commands.push(stage[..end].trim().to_owned());
            }
        }
    }
    commands
}

#[test]
fn readme_commands_parse() {
    let mut checked = 0;
    for readme in ["README.md", "README.pt-BR.md"] {
        let text = fs::read_to_string(repository_root().join(readme)).expect("README");
        let commands = documented_commands(&text);
        assert!(!commands.is_empty(), "no `legenda` commands found in {readme}");
        for command in commands {
            let words = shell_words(&command);
            match Cli::try_parse_from(&words) {
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
                    ) => {}
                Err(error) => panic!("{readme}: `{command}` does not parse:\n{error}"),
            }
            checked += 1;
        }
    }
    // README.md alone documents more than ten commands; guard against the
    // extractor silently matching nothing useful.
    assert!(checked >= 10, "only {checked} commands checked");
}

#[test]
fn extractor_joins_continuations_and_drops_redirections() {
    let markdown = "```sh\nlegenda reflow a.srt b.srt \\\n  --preset netflix-ptbr\n\
                    legenda lint b.srt --json > report.json || code=$?\n\
                    cat a.srt | legenda shift - - --by -2s | legenda convert - - --to vtt > b.vtt\n\
                    ```\n```yaml\nlegenda not-a-shell-block\n```\n";
    assert_eq!(
        documented_commands(markdown),
        vec![
            "legenda reflow a.srt b.srt --preset netflix-ptbr".to_owned(),
            "legenda lint b.srt --json".to_owned(),
            "legenda shift - - --by -2s".to_owned(),
            "legenda convert - - --to vtt".to_owned(),
        ]
    );
    assert_eq!(
        shell_words("legenda burn 'my video.mp4' x"),
        vec!["legenda", "burn", "my video.mp4", "x"]
    );
}
