use std::path::PathBuf;

use anyhow::{Context, Result};
#[cfg(not(windows))]
use directories::ProjectDirs;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub journal_file: PathBuf,
    pub log_dir: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Result<Self> {
        let (config_dir, log_dir) = platform_dirs()?;
        Ok(Self {
            config_file: config_dir.join("config.json"),
            journal_file: config_dir.join("system-proxy-journal.json"),
            config_dir,
            log_dir,
        })
    }

    #[allow(dead_code)]
    pub fn for_test(root: PathBuf) -> Self {
        let config_dir = root.join("config");
        let log_dir = root.join("logs");
        Self {
            config_file: config_dir.join("config.json"),
            journal_file: config_dir.join("system-proxy-journal.json"),
            config_dir,
            log_dir,
        }
    }
}

#[cfg(windows)]
fn platform_dirs() -> Result<(PathBuf, PathBuf)> {
    let appdata = std::env::var_os("APPDATA").context("未设置 APPDATA 环境变量")?;
    let local_appdata = std::env::var_os("LOCALAPPDATA").context("未设置 LOCALAPPDATA 环境变量")?;
    Ok((
        PathBuf::from(appdata).join("SsClient"),
        PathBuf::from(local_appdata).join("SsClient").join("logs"),
    ))
}

#[cfg(target_os = "macos")]
fn platform_dirs() -> Result<(PathBuf, PathBuf)> {
    let dirs = ProjectDirs::from("", "", "SsClient").context("无法定位应用配置目录")?;
    Ok((
        dirs.config_dir().to_owned(),
        dirs.data_local_dir().join("logs"),
    ))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_dirs() -> Result<(PathBuf, PathBuf)> {
    let dirs = ProjectDirs::from("", "", "SsClient").context("无法定位应用配置目录")?;
    Ok((
        dirs.config_dir().to_owned(),
        dirs.data_local_dir().join("logs"),
    ))
}
