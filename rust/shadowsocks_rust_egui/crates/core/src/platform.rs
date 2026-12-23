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
    /// Return whether all managed proxy values still equal the snapshot written by this client.
    /// Any external modification, including PAC or auto-detect related values, must be detected
    /// so that disconnect never overwrites the user's newer settings.
    fn current_matches(&self, applied: &SystemProxySnapshot) -> Result<bool, PlatformError>;
}

pub trait Autostart: Send + Sync {
    fn is_enabled(&self) -> Result<bool, PlatformError>;
    fn set_enabled(&self, enabled: bool) -> Result<(), PlatformError>;
}
