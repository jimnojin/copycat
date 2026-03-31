use std::{
    env,
    io::{IsTerminal, stderr},
    path::Path,
    time::Duration,
};

use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};

const DEFAULT_MESSAGE_WIDTH: usize = 48;
const MIN_MESSAGE_WIDTH: usize = 24;
const MAX_MESSAGE_WIDTH: usize = 96;
const BAR_RESERVED_WIDTH: usize = 24;
const SYNC_BAR_RESERVED_WIDTH: usize = 36;
const ACTION_WIDTH: usize = 9;

pub struct PhaseProgress {
    bar: ProgressBar,
    message_width: usize,
}

impl PhaseProgress {
    pub fn new(total: usize) -> Self {
        let bar = ProgressBar::new(total as u64);

        if !stderr().is_terminal() {
            bar.set_draw_target(ProgressDrawTarget::hidden());
        }

        bar.set_style(
            ProgressStyle::with_template("{msg} [{wide_bar:.green/white}] {pos:>3}/{len:>3}")
                .expect("valid progress template")
                .progress_chars("##-"),
        );

        Self {
            bar,
            message_width: detect_message_width(),
        }
    }

    pub fn add_total(&self, additional: usize) {
        self.bar.inc_length(additional as u64);
    }

    pub fn set_current(&self, action: &str, path: &Path) {
        self.set_current_text(action, &path.display().to_string());
    }

    pub fn set_current_text(&self, action: &str, text: &str) {
        self.bar
            .set_message(format_message(action, text, self.message_width));
    }

    pub fn advance(&self) {
        self.bar.inc(1);
    }

    pub fn finish(&self) {
        self.bar.finish_and_clear();
    }

    pub fn clear(&self) {
        self.bar.finish_and_clear();
    }
}

pub struct SyncProgress {
    bars: MultiProgress,
    message_width: usize,
}

impl SyncProgress {
    pub fn new() -> Self {
        let bars = MultiProgress::new();

        if !stderr().is_terminal() {
            bars.set_draw_target(ProgressDrawTarget::hidden());
        }

        Self {
            bars,
            message_width: detect_sync_message_width(),
        }
    }

    pub fn start_step(&self, action: &str, path: &Path, units: u64) -> SyncStepProgress {
        let path_text = path.display().to_string();
        let bar = self.bars.add(ProgressBar::new(units));
        bar.set_style(sync_progress_style());
        bar.set_message(format_sync_message(
            action,
            &path_text,
            None,
            self.message_width,
        ));
        bar.enable_steady_tick(Duration::from_millis(120));

        SyncStepProgress {
            action: action.to_owned(),
            path_text,
            message_width: self.message_width,
            bar,
        }
    }
}

pub struct SyncStepProgress {
    action: String,
    path_text: String,
    message_width: usize,
    bar: ProgressBar,
}

impl SyncStepProgress {
    pub fn set_stage(&self, stage: &str) {
        self.bar.set_message(format_sync_message(
            &self.action,
            &self.path_text,
            Some(stage),
            self.message_width,
        ));
    }

    pub fn advance(&self) {
        self.bar.inc(1);
    }

    pub fn finish(&self) {
        self.bar.set_message(format_sync_message(
            &self.action,
            &self.path_text,
            None,
            self.message_width,
        ));
        self.bar.finish();
    }

    pub fn fail(&self) {
        self.bar.set_style(sync_failed_style());
        self.bar.set_message(format_sync_message(
            &self.action,
            &self.path_text,
            Some("failed"),
            self.message_width,
        ));
        self.bar.abandon();
    }
}

fn detect_message_width() -> usize {
    env::var("COLUMNS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .map(|width| width.saturating_sub(BAR_RESERVED_WIDTH))
        .map(|width| width.clamp(MIN_MESSAGE_WIDTH, MAX_MESSAGE_WIDTH))
        .unwrap_or(DEFAULT_MESSAGE_WIDTH)
}

fn detect_sync_message_width() -> usize {
    env::var("COLUMNS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .map(|width| width.saturating_sub(SYNC_BAR_RESERVED_WIDTH))
        .map(|width| width.clamp(MIN_MESSAGE_WIDTH, MAX_MESSAGE_WIDTH))
        .unwrap_or(DEFAULT_MESSAGE_WIDTH)
}

fn format_message(action: &str, text: &str, message_width: usize) -> String {
    let prefix = format!("[{action:<ACTION_WIDTH$}] ");
    let path_width = message_width.saturating_sub(prefix.chars().count());
    let path_text = truncate_path(text, path_width);

    format!("{prefix}{path_text:<path_width$}")
}

fn format_sync_message(
    action: &str,
    text: &str,
    stage: Option<&str>,
    message_width: usize,
) -> String {
    let prefix = format!("[{action:<ACTION_WIDTH$}] ");
    let suffix = stage.map(|stage| format!(" ({stage})")).unwrap_or_default();
    let path_width = message_width
        .saturating_sub(prefix.chars().count())
        .saturating_sub(suffix.chars().count());
    let path_text = truncate_path(text, path_width);

    format!("{prefix}{path_text:<path_width$}{suffix}")
}

fn sync_progress_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner:.green} {msg} [{wide_bar:.cyan/blue}] {pos:>2}/{len:>2}")
        .expect("valid sync progress template")
        .tick_strings(&[".. ", ".o ", "oo ", " o.", " ..", "  ."])
        .progress_chars("=>-")
}

fn sync_failed_style() -> ProgressStyle {
    ProgressStyle::with_template("{msg} [{wide_bar:.red/white}] {pos:>2}/{len:>2}")
        .expect("valid failed sync progress template")
        .progress_chars("=>-")
}

fn truncate_path(path: &str, max_width: usize) -> String {
    let path_len = path.chars().count();
    if path_len <= max_width {
        return path.to_owned();
    }

    if max_width <= 3 {
        return ".".repeat(max_width);
    }

    let suffix = path
        .chars()
        .rev()
        .take(max_width - 3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();

    format!("...{suffix}")
}

#[cfg(test)]
mod tests {
    use super::{format_message, format_sync_message, truncate_path};

    #[test]
    fn truncates_long_paths_from_the_left() {
        assert_eq!(
            truncate_path("very/long/path/to/file.txt", 12),
            ".../file.txt"
        );
    }

    #[test]
    fn keeps_action_prefix_when_formatting_messages() {
        let message = format_message("create", "some/deeply/nested/file.txt", 24);

        assert!(message.starts_with("[create   ] "));
        assert!(message.ends_with("file.txt"));
        assert_eq!(message.chars().count(), 24);
    }

    #[test]
    fn pads_short_messages_to_a_fixed_width() {
        let short = format_message("scan", "a.txt", 18);
        let long = format_message("scan", "nested/path/file.txt", 18);

        assert_eq!(short.chars().count(), 18);
        assert_eq!(long.chars().count(), 18);
    }

    #[test]
    fn includes_stage_suffix_in_sync_messages() {
        let message = format_sync_message("create", "nested/file.txt", Some("writing"), 32);

        assert!(message.starts_with("[create   ] "));
        assert!(message.ends_with("(writing)"));
        assert_eq!(message.chars().count(), 32);
    }
}
