use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use clap::Parser;

use crate::diff::{CompareMode, CompareOptions};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;
const KB: u64 = 1000;
const MB: u64 = 1000 * KB;
const GB: u64 = 1000 * MB;

#[derive(Debug, Parser)]
#[command(
    name = "copycat",
    version,
    about = "Preview and apply a one-way folder mirror between local and SSH paths."
)]
pub struct CliArgs {
    /// Source folder. SSH paths must use <username>@<host>:/path/to/folder.
    #[arg(long = "source", short = 's', value_name = "PATH")]
    pub source: String,
    /// Destination folder. SSH paths must use <username>@<host>:/path/to/folder.
    #[arg(long = "destination", short = 'd', value_name = "PATH")]
    pub destination: String,
    /// Comma-separated directories, relative to the sync root, that should be ignored.
    #[arg(long = "ignore-dirs", value_name = "DIRS", default_value = "")]
    pub ignore_dirs: String,
    /// File comparison mode for same-size files with different timestamps.
    #[arg(
        long = "compare-mode",
        value_name = "MODE",
        value_enum,
        default_value_t = CompareMode::Hybrid
    )]
    pub compare_mode: CompareMode,
    /// Size threshold for switching to sampled comparison in hybrid mode.
    #[arg(
        long = "large-file-threshold",
        value_name = "SIZE",
        default_value = "128MiB",
        value_parser = parse_size
    )]
    pub large_file_threshold: u64,
    /// Skip the final confirmation prompt and apply the plan immediately.
    #[arg(short = 'y', long = "yes")]
    pub yes: bool,
}

impl CliArgs {
    pub fn parsed_ignore_dirs(&self) -> Result<Vec<PathBuf>> {
        parse_ignore_dirs(&self.ignore_dirs)
    }

    pub fn compare_options(&self) -> CompareOptions {
        CompareOptions {
            mode: self.compare_mode,
            large_file_threshold: self.large_file_threshold,
        }
    }
}

fn parse_ignore_dirs(input: &str) -> Result<Vec<PathBuf>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    trimmed
        .split(',')
        .map(str::trim)
        .map(|entry| {
            if entry.is_empty() {
                bail!("Ignored directories must not contain empty entries");
            }

            let path = PathBuf::from(entry);
            if path.is_absolute() {
                return Err(anyhow!(
                    "Ignored directories must be relative to the sync root"
                ));
            }

            Ok(path)
        })
        .collect()
}

fn parse_size(input: &str) -> Result<u64, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("size must not be empty".to_string());
    }

    let digits_end = trimmed
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (number_part, suffix_part) = trimmed.split_at(digits_end);

    if number_part.is_empty() {
        return Err(format!("`{input}` must start with a number"));
    }

    let number = number_part
        .parse::<u64>()
        .map_err(|_| format!("`{input}` is not a valid size"))?;
    let multiplier = match suffix_part.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kb" => KB,
        "kib" => KIB,
        "mb" => MB,
        "mib" => MIB,
        "gb" => GB,
        "gib" => GIB,
        _ => {
            return Err(format!(
                "`{input}` has an unsupported size suffix; use B, KiB, MiB, or GiB"
            ));
        }
    };

    number
        .checked_mul(multiplier)
        .ok_or_else(|| format!("`{input}` is too large"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::{CommandFactory, Parser};

    use super::CliArgs;
    use crate::diff::CompareMode;

    #[test]
    fn parses_named_arguments_and_ignore_dirs() {
        let cli = CliArgs::parse_from([
            "copycat",
            "--source",
            "./src",
            "--destination",
            "./dst",
            "--ignore-dirs",
            "target, .git, nested/cache",
            "--compare-mode",
            "sampled",
            "--large-file-threshold",
            "2GiB",
            "--yes",
        ]);

        assert_eq!(cli.source, "./src");
        assert_eq!(cli.destination, "./dst");
        assert_eq!(
            cli.parsed_ignore_dirs().unwrap(),
            vec![
                PathBuf::from("target"),
                PathBuf::from(".git"),
                PathBuf::from("nested/cache"),
            ]
        );
        assert_eq!(cli.compare_mode, CompareMode::Sampled);
        assert_eq!(cli.large_file_threshold, 2 * 1024 * 1024 * 1024);
        assert!(cli.yes);
    }

    #[test]
    fn rejects_absolute_ignore_dirs() {
        let cli = CliArgs::parse_from([
            "copycat",
            "--source",
            "./src",
            "--destination",
            "./dst",
            "--ignore-dirs",
            "/tmp/cache",
        ]);

        assert!(cli.parsed_ignore_dirs().is_err());
    }

    #[test]
    fn uses_hybrid_mode_defaults() {
        let cli = CliArgs::parse_from(["copycat", "--source", "./src", "--destination", "./dst"]);

        assert_eq!(cli.compare_mode, CompareMode::Hybrid);
        assert_eq!(cli.large_file_threshold, 128 * 1024 * 1024);
    }

    #[test]
    fn rejects_unknown_threshold_suffixes() {
        let error = CliArgs::try_parse_from([
            "copycat",
            "--source",
            "./src",
            "--destination",
            "./dst",
            "--large-file-threshold",
            "5TB",
        ])
        .unwrap_err();

        assert!(error.to_string().contains("unsupported size suffix"));
    }

    #[test]
    fn verify_cli() {
        CliArgs::command().debug_assert();
    }
}
