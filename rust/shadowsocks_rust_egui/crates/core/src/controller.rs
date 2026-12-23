use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    model::{Profile, Settings},
    platform::PlatformCapabilities,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub level: NoticeLevel,
    pub message: String,
    pub at: DateTime<Utc>,
}

impl Notice {
    pub fn new(level: NoticeLevel, message: impl Into<String>) -> Self {
        Self {
            level,
            message: message.into(),
            at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting {
        profile_id: Uuid,
    },
    Connected {
        profile_id: Uuid,
        socks_port: u16,
        http_port: u16,
        system_proxy_applied: bool,
    },
    Disconnecting {
        profile_id: Uuid,
    },
}

impl ConnectionState {
    pub fn active_profile(&self) -> Option<Uuid> {
        match self {
            Self::Disconnected => None,
            Self::Connecting { profile_id }
            | Self::Connected { profile_id, .. }
            | Self::Disconnecting { profile_id } => Some(*profile_id),
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Connecting { .. } | Self::Disconnecting { .. })
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Disconnected => "未连接",
            Self::Connecting { .. } => "连接中",
            Self::Connected { .. } => "已连接",
            Self::Disconnecting { .. } => "断开中",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeState {
    Idle,
    Testing {
        started_at: DateTime<Utc>,
    },
    Success {
        latency_ms: u64,
        status: u16,
        checked_at: DateTime<Utc>,
    },
    Failed {
        message: String,
        checked_at: DateTime<Utc>,
    },
}

impl ProbeState {
    pub fn is_testing(&self) -> bool {
        matches!(self, Self::Testing { .. })
    }
}

#[derive(Debug, Clone)]
pub struct AppSnapshot {
    pub profiles: Vec<Profile>,
    pub secret_configured: Vec<Uuid>,
    pub settings: Settings,
    pub selected_profile: Option<Uuid>,
    pub launch_at_login: bool,
    pub connection: ConnectionState,
    pub probe: ProbeState,
    pub system_proxy_warning: Option<String>,
    pub proxy_recovery_pending: bool,
    pub notice: Option<Notice>,
    pub platform: PlatformCapabilities,
    pub config_path: String,
    pub log_dir: String,
}

impl AppSnapshot {
    pub fn profile(&self, id: Uuid) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn has_secret(&self, id: Uuid) -> bool {
        self.secret_configured.contains(&id)
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        self.connection
            .active_profile()
            .and_then(|id| self.profile(id))
    }
}

pub enum Command {
    SaveProfile {
        profile: Profile,
        secret: Option<String>,
    },
    DeleteProfile {
        id: Uuid,
    },
    SelectProfile {
        id: Uuid,
    },
    ImportSip002 {
        uri: String,
    },
    ExportSip002 {
        id: Uuid,
    },
    Connect {
        id: Uuid,
    },
    Disconnect,
    Probe,
    UpdateSettings {
        settings: Settings,
    },
    RetryProxyRecovery,
    Shutdown,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SaveProfile { profile, secret } => f
                .debug_struct("SaveProfile")
                .field("profile", profile)
                .field("secret", &secret.as_ref().map(|_| "<redacted>"))
                .finish(),
            Self::DeleteProfile { id } => f.debug_struct("DeleteProfile").field("id", id).finish(),
            Self::SelectProfile { id } => f.debug_struct("SelectProfile").field("id", id).finish(),
            Self::ImportSip002 { .. } => f.write_str("ImportSip002 { uri: <redacted> }"),
            Self::ExportSip002 { id } => f.debug_struct("ExportSip002").field("id", id).finish(),
            Self::Connect { id } => f.debug_struct("Connect").field("id", id).finish(),
            Self::Disconnect => f.write_str("Disconnect"),
            Self::Probe => f.write_str("Probe"),
            Self::UpdateSettings { settings } => f
                .debug_struct("UpdateSettings")
                .field("settings", settings)
                .finish(),
            Self::RetryProxyRecovery => f.write_str("RetryProxyRecovery"),
            Self::Shutdown => f.write_str("Shutdown"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ControllerEvent {
    Snapshot(Box<AppSnapshot>),
    CopyText(String),
    Exit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_debug_output_redacts_secrets() {
        let profile = Profile::new("node", "example.com", 8388, "aes-256-gcm");
        let save = Command::SaveProfile {
            profile,
            secret: Some("super-secret-password".to_owned()),
        };
        let debug = format!("{save:?}");
        assert!(!debug.contains("super-secret-password"));
        assert!(debug.contains("<redacted>"));

        let import = Command::ImportSip002 {
            uri: "ss://method:super-secret-password@example.com:8388".to_owned(),
        };
        let debug = format!("{import:?}");
        assert!(!debug.contains("super-secret-password"));
        assert!(debug.contains("<redacted>"));
    }
}
