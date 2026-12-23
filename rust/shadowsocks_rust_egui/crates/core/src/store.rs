use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    model::{AppConfig, CURRENT_SCHEMA_VERSION},
    platform::SystemProxySnapshot,
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("创建目录失败 {path}: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("读取文件失败 {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("解析文件失败 {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("写入文件失败 {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("不支持的配置版本 {found}，当前最高支持 {supported}")]
    UnsupportedVersion { found: u32, supported: u32 },
}

pub trait ConfigStore: Send + Sync {
    fn load(&self) -> Result<AppConfig, StoreError>;
    fn save(&self, config: &AppConfig) -> Result<(), StoreError>;
}

#[derive(Debug, Clone)]
pub struct FileConfigStore {
    path: PathBuf,
}

impl FileConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> Result<AppConfig, StoreError> {
        let content = match fs::read_to_string(&self.path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(AppConfig::default()),
            Err(source) => {
                return Err(StoreError::Read {
                    path: self.path.clone(),
                    source,
                });
            }
        };

        let mut config: AppConfig =
            serde_json::from_str(&content).map_err(|source| StoreError::Parse {
                path: self.path.clone(),
                source,
            })?;

        if config.schema_version > CURRENT_SCHEMA_VERSION {
            return Err(StoreError::UnsupportedVersion {
                found: config.schema_version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }

        // Version 0 is treated as the initial schema. Future migrations plug in here.
        if config.schema_version == 0 {
            config.schema_version = CURRENT_SCHEMA_VERSION;
        }

        Ok(config)
    }

    fn save(&self, config: &AppConfig) -> Result<(), StoreError> {
        let mut config = config.clone();
        config.schema_version = CURRENT_SCHEMA_VERSION;
        let data = serde_json::to_vec_pretty(&config).map_err(|source| StoreError::Parse {
            path: self.path.clone(),
            source,
        })?;
        write_atomic(&self.path, &data).map_err(|source| StoreError::Write {
            path: self.path.clone(),
            source,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreJournal {
    pub version: u32,
    pub created_at: DateTime<Utc>,
    pub original: SystemProxySnapshot,
    pub applied: SystemProxySnapshot,
}

impl RestoreJournal {
    pub const VERSION: u32 = 1;

    pub fn new(original: SystemProxySnapshot, applied: SystemProxySnapshot) -> Self {
        Self {
            version: Self::VERSION,
            created_at: Utc::now(),
            original,
            applied,
        }
    }
}

pub trait JournalStore: Send + Sync {
    fn load(&self) -> Result<Option<RestoreJournal>, StoreError>;
    fn save(&self, journal: &RestoreJournal) -> Result<(), StoreError>;
    fn clear(&self) -> Result<(), StoreError>;
}

#[derive(Debug, Clone)]
pub struct FileJournalStore {
    path: PathBuf,
}

impl FileJournalStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl JournalStore for FileJournalStore {
    fn load(&self) -> Result<Option<RestoreJournal>, StoreError> {
        let content = match fs::read_to_string(&self.path) {
            Ok(content) => content,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(StoreError::Read {
                    path: self.path.clone(),
                    source,
                });
            }
        };

        let journal: RestoreJournal =
            serde_json::from_str(&content).map_err(|source| StoreError::Parse {
                path: self.path.clone(),
                source,
            })?;
        if journal.version > RestoreJournal::VERSION {
            return Err(StoreError::UnsupportedVersion {
                found: journal.version,
                supported: RestoreJournal::VERSION,
            });
        }
        Ok(Some(journal))
    }

    fn save(&self, journal: &RestoreJournal) -> Result<(), StoreError> {
        let data = serde_json::to_vec_pretty(journal).map_err(|source| StoreError::Parse {
            path: self.path.clone(),
            source,
        })?;
        write_atomic(&self.path, &data).map_err(|source| StoreError::Write {
            path: self.path.clone(),
            source,
        })
    }

    fn clear(&self) -> Result<(), StoreError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(StoreError::Write {
                path: self.path.clone(),
                source,
            }),
        }
    }
}

pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    let temp_name = format!(".{file_name}.{}.tmp", Uuid::new_v4());
    let temp_path = parent.unwrap_or_else(|| Path::new(".")).join(temp_name);

    let write_result = (|| -> io::Result<()> {
        let mut file = File::create(&temp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }

    write_result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Profile, Settings};
    use tempfile::tempdir;

    #[test]
    fn missing_config_returns_default() {
        let dir = tempdir().unwrap();
        let store = FileConfigStore::new(dir.path().join("config.json"));
        assert_eq!(store.load().unwrap(), AppConfig::default());
    }

    #[test]
    fn config_round_trips_atomically() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join("config.json");
        let store = FileConfigStore::new(&path);

        let mut config = AppConfig::default();
        config
            .profiles
            .push(Profile::new("Tokyo", "example.com", 8388, "aes-256-gcm"));
        config.settings = Settings {
            local_socks_port: 2080,
            bypass_list: vec!["localhost".to_owned()],
            ..Settings::default()
        };
        config.settings.last_selected_profile = Some(config.profiles[0].id);
        store.save(&config).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(loaded, config);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files should be renamed away"
        );
    }

    #[test]
    fn rejects_future_config_version() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, r#"{"schema_version": 99, "profiles": []}"#).unwrap();
        let err = FileConfigStore::new(&path).load().unwrap_err();
        assert!(matches!(
            err,
            StoreError::UnsupportedVersion { found: 99, .. }
        ));
    }

    #[test]
    fn corrupt_config_is_reported_not_replaced() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{not-json").unwrap();
        let store = FileConfigStore::new(&path);
        assert!(matches!(
            store.load().unwrap_err(),
            StoreError::Parse { .. }
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{not-json");
    }

    #[test]
    fn journal_round_trips_and_clears() {
        let dir = tempdir().unwrap();
        let store = FileJournalStore::new(dir.path().join("journal.json"));
        assert!(store.load().unwrap().is_none());

        let journal = RestoreJournal::new(
            SystemProxySnapshot(serde_json::json!({"ProxyEnable": 0})),
            SystemProxySnapshot(serde_json::json!({"ProxyEnable": 1})),
        );
        store.save(&journal).unwrap();
        assert_eq!(store.load().unwrap(), Some(journal));
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
        store.clear().unwrap();
    }
}
