use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::SystemProxyMode;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct PlatformError {
    pub message: String,
}

impl PlatformError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub system_proxy: bool,
    pub autostart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemProxyConfig {
    pub mode: SystemProxyMode,
    pub http_port: u16,
    pub bypass: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pac_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemProxySnapshot(pub serde_json::Value);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreOutcome {
    /// True when some managed values were changed externally to values other than the original
    /// snapshot, so they were left untouched and system state still differs from the original.
    pub external_change_kept: bool,
}

pub trait SecretStore: Send + Sync {
    fn set(&self, profile_id: Uuid, secret: &str) -> Result<(), PlatformError>;
    fn get(&self, profile_id: Uuid) -> Result<Option<String>, PlatformError>;
    fn delete(&self, profile_id: Uuid) -> Result<(), PlatformError>;
}

pub trait SystemProxy: Send + Sync {
    fn snapshot(&self) -> Result<SystemProxySnapshot, PlatformError>;
    /// Compute the snapshot that `apply` would produce without changing system state.
    fn expected_applied(
        &self,
        config: &SystemProxyConfig,
    ) -> Result<SystemProxySnapshot, PlatformError>;
    fn apply(&self, config: &SystemProxyConfig) -> Result<SystemProxySnapshot, PlatformError>;
    fn restore(&self, snapshot: &SystemProxySnapshot) -> Result<(), PlatformError>;
    fn current(&self) -> Result<SystemProxySnapshot, PlatformError>;
    /// Restore `original` for every managed value that still equals `applied`; values changed
    /// externally are left untouched so newer settings written by the user or other software
    /// are never overwritten.
    fn restore_unless_modified(
        &self,
        applied: &SystemProxySnapshot,
        original: &SystemProxySnapshot,
    ) -> Result<RestoreOutcome, PlatformError>;
}

pub trait Autostart: Send + Sync {
    fn is_enabled(&self) -> Result<bool, PlatformError>;
    fn set_enabled(&self, enabled: bool) -> Result<(), PlatformError>;
}
