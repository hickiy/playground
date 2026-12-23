use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CURRENT_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_LOCAL_SOCKS_PORT: u16 = 10808;
pub const DEFAULT_LOCAL_HTTP_PORT: u16 = 1080;
pub const DEFAULT_PROBE_URL: &str = "https://cp.cloudflare.com/generate_204";

pub const SUPPORTED_METHODS: &[&str] = &[
    "aes-128-gcm",
    "aes-256-gcm",
    "chacha20-ietf-poly1305",
    "2022-blake3-aes-128-gcm",
    "2022-blake3-aes-256-gcm",
    "2022-blake3-chacha20-poly1305",
];

pub fn default_bypass_list() -> Vec<String> {
    [
        "localhost",
        "127.*",
        "10.*",
        "172.16.*",
        "192.168.*",
        "<local>",
    ]
    .into_iter()
    .map(ToOwned::to_owned)
    .collect()
}

pub fn canonical_method(method: &str) -> Option<&'static str> {
    let method = method.trim();
    SUPPORTED_METHODS
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(method))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    pub server: String,
    pub port: u16,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

impl Profile {
    pub fn new(
        name: impl Into<String>,
        server: impl Into<String>,
        port: u16,
        method: impl Into<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            server: server.into(),
            port,
            method: method.into(),
            plugin: None,
        }
    }

    pub fn normalized(&self) -> Self {
        let mut profile = self.clone();
        profile.name = profile.name.trim().to_owned();
        profile.server = normalize_server(&profile.server);
        profile.method = canonical_method(&profile.method)
            .unwrap_or(profile.method.as_str())
            .to_owned();
        profile.plugin = profile
            .plugin
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        profile
    }
}

fn normalize_server(server: &str) -> String {
    let trimmed = server.trim();
    let without_brackets = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    without_brackets.to_owned()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyMode {
    #[default]
    Pac,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub local_socks_port: u16,
    pub local_http_port: u16,
    pub auto_system_proxy: bool,
    pub system_proxy_mode: SystemProxyMode,
    /// Hosts that should go through the proxy in PAC mode; everything else connects directly.
    pub pac_whitelist: Vec<String>,
    pub bypass_list: Vec<String>,
    pub probe_url: String,
    pub start_minimized: bool,
    pub launch_at_login: bool,
    pub close_to_tray: bool,
    pub last_selected_profile: Option<Uuid>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            local_socks_port: DEFAULT_LOCAL_SOCKS_PORT,
            local_http_port: DEFAULT_LOCAL_HTTP_PORT,
            auto_system_proxy: true,
            system_proxy_mode: SystemProxyMode::Pac,
            pac_whitelist: Vec::new(),
            bypass_list: default_bypass_list(),
            probe_url: DEFAULT_PROBE_URL.to_owned(),
            start_minimized: false,
            launch_at_login: false,
            close_to_tray: true,
            last_selected_profile: None,
        }
    }
}

impl Settings {
    pub fn normalized(&self) -> Self {
        let mut settings = self.clone();
        settings.pac_whitelist = normalize_bypass_list(&settings.pac_whitelist);
        settings.bypass_list = normalize_bypass_list(&settings.bypass_list);
        settings.probe_url = settings.probe_url.trim().to_owned();
        settings
    }

    /// Rules actually used by PAC mode: the probe host is always included first so latency
    /// tests go through the proxy, and cannot be removed by the user.
    pub fn effective_pac_whitelist(&self) -> Vec<String> {
        let mut rules = normalize_bypass_list(&self.pac_whitelist);
        if let Some(host) = probe_host(&self.probe_url) {
            rules.retain(|rule| !rule.eq_ignore_ascii_case(&host));
            rules.insert(0, host);
        }
        rules
    }
}

pub fn probe_host(probe_url: &str) -> Option<String> {
    let trimmed = probe_url.trim();
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))?;
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return None;
    }
    Some(host.to_lowercase())
}

pub fn normalize_bypass_list(items: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for item in items {
        for part in item.split([';', '\n', '\r']) {
            let part = part.trim();
            if !part.is_empty() && !result.iter().any(|existing| existing == part) {
                result.push(part.to_owned());
            }
        }
    }
    result
}

pub fn format_bypass_list(items: &[String]) -> String {
    items.join(";")
}

pub fn parse_bypass_list(text: &str) -> Vec<String> {
    normalize_bypass_list(&[text.to_owned()])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "current_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub settings: Settings,
}

fn current_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            profiles: Vec::new(),
            settings: Settings::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("节点名称不能为空")]
    EmptyName,
    #[error("服务器地址不能为空")]
    EmptyServer,
    #[error("服务器地址不能包含空白、协议前缀或路径")]
    InvalidServer,
    #[error("服务器端口必须在 1-65535 之间")]
    InvalidPort,
    #[error("不支持的加密方式: {0}")]
    UnsupportedMethod(String),
    #[error("当前版本不支持插件节点")]
    UnsupportedPlugin,
    #[error("节点密码不能为空")]
    EmptySecret,
    #[error("SOCKS5 端口必须在 1-65535 之间")]
    InvalidSocksPort,
    #[error("HTTP 端口必须在 1-65535 之间")]
    InvalidHttpPort,
    #[error("SOCKS5 端口与 HTTP 端口不能相同")]
    DuplicateLocalPort,
    #[error("探测 URL 必须以 http:// 或 https:// 开头，且不能包含空白")]
    InvalidProbeUrl,
}

pub fn validate_profile(profile: &Profile) -> Result<(), ValidationError> {
    let profile = profile.normalized();
    if profile.name.is_empty() {
        return Err(ValidationError::EmptyName);
    }
    if profile.server.is_empty() {
        return Err(ValidationError::EmptyServer);
    }
    if profile.server.chars().any(char::is_whitespace)
        || profile.server.contains("://")
        || profile.server.contains('/')
        || profile.server.contains('\\')
        || profile.server.parse::<std::net::Ipv6Addr>().is_err() && profile.server.contains(':')
    {
        return Err(ValidationError::InvalidServer);
    }
    if profile.port == 0 {
        return Err(ValidationError::InvalidPort);
    }
    if canonical_method(&profile.method).is_none() {
        return Err(ValidationError::UnsupportedMethod(profile.method));
    }
    if profile.plugin.is_some() {
        return Err(ValidationError::UnsupportedPlugin);
    }
    Ok(())
}

pub fn validate_secret(secret: &str) -> Result<(), ValidationError> {
    if secret.is_empty() {
        return Err(ValidationError::EmptySecret);
    }
    Ok(())
}

pub fn validate_settings(settings: &Settings) -> Result<(), ValidationError> {
    if settings.local_socks_port == 0 {
        return Err(ValidationError::InvalidSocksPort);
    }
    if settings.local_http_port == 0 {
        return Err(ValidationError::InvalidHttpPort);
    }
    if settings.local_socks_port == settings.local_http_port {
        return Err(ValidationError::DuplicateLocalPort);
    }
    let probe_url = settings.probe_url.trim();
    if !(probe_url.starts_with("http://") || probe_url.starts_with("https://"))
        || probe_url.chars().any(char::is_whitespace)
    {
        return Err(ValidationError::InvalidProbeUrl);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_expected_local_proxy_ports() {
        let settings = Settings::default();
        assert_eq!(settings.local_socks_port, 10808);
        assert_eq!(settings.local_http_port, 1080);
        assert_eq!(settings.system_proxy_mode, SystemProxyMode::Pac);
        assert!(settings.pac_whitelist.is_empty());
    }

    #[test]
    fn settings_from_v1_config_default_to_pac_mode() {
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "local_socks_port": 10808,
            "local_http_port": 1080,
            "auto_system_proxy": true,
            "bypass_list": ["localhost"],
            "probe_url": DEFAULT_PROBE_URL,
        }))
        .unwrap();
        assert_eq!(settings.system_proxy_mode, SystemProxyMode::Pac);
        assert!(settings.pac_whitelist.is_empty());

        let manual: Settings = serde_json::from_value(serde_json::json!({
            "system_proxy_mode": "manual",
            "pac_whitelist": [" *.example.com ", "example.org;*.example.com"],
        }))
        .unwrap();
        assert_eq!(manual.system_proxy_mode, SystemProxyMode::Manual);
        assert_eq!(
            manual.normalized().pac_whitelist,
            vec!["*.example.com".to_owned(), "example.org".to_owned()]
        );
    }

    #[test]
    fn normalizes_profile_inputs() {
        let profile = Profile::new("  Tokyo  ", " [2001:db8::1] ", 8388, "AES-256-GCM");
        let normalized = profile.normalized();
        assert_eq!(normalized.name, "Tokyo");
        assert_eq!(normalized.server, "2001:db8::1");
        assert_eq!(normalized.method, "aes-256-gcm");
        assert_eq!(validate_profile(&profile), Ok(()));
    }

    #[test]
    fn splits_bypass_lists_on_newlines_and_semicolons() {
        assert_eq!(
            parse_bypass_list("*.github.com\r\ngithub.*.com\n;example.org"),
            vec![
                "*.github.com".to_owned(),
                "github.*.com".to_owned(),
                "example.org".to_owned()
            ]
        );
        let settings: Settings = serde_json::from_value(serde_json::json!({
            "pac_whitelist": ["*github.com\ngithub.*.com"],
        }))
        .unwrap();
        assert_eq!(
            settings.normalized().pac_whitelist,
            vec!["*github.com".to_owned(), "github.*.com".to_owned()]
        );
    }

    #[test]
    fn rejects_invalid_profiles() {
        let mut profile = Profile::new("node", "example.com", 8388, "aes-256-gcm");
        profile.plugin = Some("v2ray-plugin".to_owned());
        assert_eq!(
            validate_profile(&profile),
            Err(ValidationError::UnsupportedPlugin)
        );

        let mut profile = Profile::new("node", "example.com", 8388, "rc4-md5");
        assert_eq!(
            validate_profile(&profile),
            Err(ValidationError::UnsupportedMethod("rc4-md5".to_owned()))
        );

        profile.method = "aes-256-gcm".to_owned();
        profile.server = "ss://example.com".to_owned();
        assert_eq!(
            validate_profile(&profile),
            Err(ValidationError::InvalidServer)
        );
    }

    #[test]
    fn validates_settings_and_bypass_list() {
        let mut settings = Settings::default();
        assert_eq!(validate_settings(&settings), Ok(()));

        settings.bypass_list = vec![" localhost;127.* ".to_owned(), "127.*;10.*".to_owned()];
        assert_eq!(
            settings.normalized().bypass_list,
            vec![
                "localhost".to_owned(),
                "127.*".to_owned(),
                "10.*".to_owned()
            ]
        );

        settings.local_http_port = settings.local_socks_port;
        assert_eq!(
            validate_settings(&settings),
            Err(ValidationError::DuplicateLocalPort)
        );

        settings.local_http_port = 1080;
        settings.probe_url = "ftp://example.com".to_owned();
        assert_eq!(
            validate_settings(&settings),
            Err(ValidationError::InvalidProbeUrl)
        );
    }

    #[test]
    fn extracts_probe_host() {
        assert_eq!(
            probe_host("https://cp.cloudflare.com/generate_204"),
            Some("cp.cloudflare.com".to_owned())
        );
        assert_eq!(
            probe_host("http://User:Pass@127.0.0.1:8080/path?q=1"),
            Some("127.0.0.1".to_owned())
        );
        assert_eq!(
            probe_host("https://[2001:db8::1]:8443/generate_204"),
            Some("2001:db8::1".to_owned())
        );
        assert_eq!(probe_host("ftp://example.com"), None);
        assert_eq!(probe_host("https:///path"), None);
    }

    #[test]
    fn effective_pac_whitelist_always_includes_probe_host() {
        let settings = Settings {
            pac_whitelist: vec!["*.example.com".to_owned()],
            ..Settings::default()
        };
        assert_eq!(
            settings.effective_pac_whitelist(),
            vec!["cp.cloudflare.com".to_owned(), "*.example.com".to_owned()]
        );

        let settings = Settings {
            pac_whitelist: vec!["*.example.com".to_owned(), "CP.Cloudflare.com".to_owned()],
            ..Settings::default()
        };
        assert_eq!(
            settings.effective_pac_whitelist(),
            vec!["cp.cloudflare.com".to_owned(), "*.example.com".to_owned()]
        );
    }

    #[test]
    fn validates_secret() {
        assert_eq!(validate_secret(""), Err(ValidationError::EmptySecret));
        assert_eq!(validate_secret("s3cret"), Ok(()));
    }
}
