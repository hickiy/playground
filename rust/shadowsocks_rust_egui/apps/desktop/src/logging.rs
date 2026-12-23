use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset, Utc};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{
    filter::LevelFilter,
    fmt::{format::Writer, time::FormatTime},
};

const UTC_PLUS_8_OFFSET_SECONDS: i32 = 8 * 60 * 60;

struct UtcPlus8Timer;

impl FormatTime for UtcPlus8Timer {
    fn format_time(&self, writer: &mut Writer<'_>) -> std::fmt::Result {
        write!(writer, "{}", format_utc_plus_8(Utc::now()))
    }
}

fn format_utc_plus_8(now: DateTime<Utc>) -> String {
    let offset = FixedOffset::east_opt(UTC_PLUS_8_OFFSET_SECONDS).expect("UTC+8 offset is valid");
    now.with_timezone(&offset)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

pub struct LogGuard {
    _guard: WorkerGuard,
    log_dir: PathBuf,
}

impl LogGuard {
    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }
}

pub fn init_logging(log_dir: &Path) -> Result<LogGuard> {
    std::fs::create_dir_all(log_dir)
        .with_context(|| format!("无法创建日志目录 {}", log_dir.display()))?;

    let file_appender = tracing_appender::rolling::daily(log_dir, "ss-client.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    // Keep the global level at INFO. Upstream emits a TRACE line that contains
    // the full server configuration, including the password.
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::INFO)
        .with_ansi(false)
        .with_target(false)
        .with_timer(UtcPlus8Timer)
        .with_writer(non_blocking)
        .try_init()
        .map_err(|err| anyhow::anyhow!("初始化日志失败: {err}"))?;

    Ok(LogGuard {
        _guard: guard,
        log_dir: log_dir.to_owned(),
    })
}

pub fn read_recent_logs(log_dir: &Path, max_lines: usize) -> Vec<String> {
    let entries = match std::fs::read_dir(log_dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };

    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("ss-client.log"))
        })
        .collect();
    files.sort();

    let mut lines = Vec::new();
    for file in files.iter().rev().take(3) {
        if let Ok(content) = std::fs::read_to_string(file) {
            let mut file_lines: Vec<String> = content.lines().map(ToOwned::to_owned).collect();
            file_lines.append(&mut lines);
            lines = file_lines;
        }
    }

    if lines.len() > max_lines {
        lines.split_off(lines.len() - max_lines)
    } else {
        lines
    }
}

pub fn open_directory(path: &Path) {
    #[cfg(windows)]
    let result = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = std::process::Command::new("xdg-open").arg(path).spawn();

    if let Err(err) = result {
        tracing::warn!("打开目录失败 ({}): {err}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn formats_log_timestamps_in_utc_plus_8() {
        let utc = Utc.with_ymd_and_hms(2026, 12, 23, 9, 7, 26).unwrap();
        assert_eq!(format_utc_plus_8(utc), "2026-12-23T17:07:26.000000+08:00");
    }
}
