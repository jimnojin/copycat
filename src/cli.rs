use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use clap::Parser;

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
    /// Skip the final confirmation prompt and apply the plan immediately.
    #[arg(short = 'y', long = "yes")]
    pub yes: bool,
}

impl CliArgs {
    pub fn parsed_ignore_dirs(&self) -> Result<Vec<PathBuf>> {
        parse_ignore_dirs(&self.ignore_dirs)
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;

    use super::CliArgs;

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
}
