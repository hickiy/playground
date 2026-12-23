use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};
use ss_client_core::{
    PlatformError, RestoreOutcome, SystemProxy, SystemProxyConfig, SystemProxyMode,
    SystemProxySnapshot,
};

const NETWORKSETUP_PATH: &str = "/usr/sbin/networksetup";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyEndpoint {
    pub enabled: bool,
    pub server: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoProxySettings {
    pub enabled: bool,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceProxySettings {
    pub web_proxy: ProxyEndpoint,
    pub secure_web_proxy: ProxyEndpoint,
    pub auto_proxy: AutoProxySettings,
    pub auto_discovery: bool,
    pub bypass_domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MacosProxySnapshot {
    services: BTreeMap<String, ServiceProxySettings>,
}

fn validate_service_name(service: &str) -> Result<(), PlatformError> {
    if service.trim().is_empty() || service.starts_with('-') || service.contains(['\0', '\n', '\r'])
    {
        return Err(PlatformError::new("恢复快照包含无效的网络服务名称"));
    }
    Ok(())
}

fn validate_snapshot_values(settings: &ServiceProxySettings) -> Result<(), PlatformError> {
    let values = [
        settings.web_proxy.server.as_str(),
        settings.secure_web_proxy.server.as_str(),
        settings.auto_proxy.url.as_str(),
    ]
    .into_iter()
    .chain(settings.bypass_domains.iter().map(String::as_str));
    for value in values {
        if value.starts_with('-') || value.contains(['\0', '\n', '\r']) {
            return Err(PlatformError::new("恢复快照包含无效的代理参数"));
        }
    }
    Ok(())
}

impl MacosProxySnapshot {
    fn to_core(&self) -> Result<SystemProxySnapshot, PlatformError> {
        serde_json::to_value(self)
            .map(SystemProxySnapshot)
            .map_err(|err| PlatformError::new(format!("序列化系统代理快照失败: {err}")))
    }

    fn from_core(snapshot: &SystemProxySnapshot) -> Result<Self, PlatformError> {
        let snapshot: Self = serde_json::from_value(snapshot.0.clone())
            .map_err(|err| PlatformError::new(format!("恢复快照格式无效: {err}")))?;
        if snapshot.services.is_empty() {
            return Err(PlatformError::new("恢复快照缺少网络服务"));
        }
        for (service, settings) in &snapshot.services {
            validate_service_name(service)?;
            validate_snapshot_values(settings)?;
        }
        Ok(snapshot)
    }
}

pub trait MacosProxyBackend: Send + Sync {
    fn list_services(&self) -> Result<Vec<String>, PlatformError>;
    fn read_service(&self, service: &str) -> Result<ServiceProxySettings, PlatformError>;
    fn write_web_proxy(&self, service: &str, proxy: &ProxyEndpoint) -> Result<(), PlatformError>;
    fn write_secure_web_proxy(
        &self,
        service: &str,
        proxy: &ProxyEndpoint,
    ) -> Result<(), PlatformError>;
    fn write_auto_proxy(
        &self,
        service: &str,
        auto: &AutoProxySettings,
    ) -> Result<(), PlatformError>;
    fn write_auto_discovery(&self, service: &str, enabled: bool) -> Result<(), PlatformError>;
    fn write_bypass_domains(&self, service: &str, domains: &[String]) -> Result<(), PlatformError>;
    fn notify(&self) -> Result<(), PlatformError>;
}

impl<B: MacosProxyBackend + ?Sized> MacosProxyBackend for &B {
    fn list_services(&self) -> Result<Vec<String>, PlatformError> {
        (**self).list_services()
    }

    fn read_service(&self, service: &str) -> Result<ServiceProxySettings, PlatformError> {
        (**self).read_service(service)
    }

    fn write_web_proxy(&self, service: &str, proxy: &ProxyEndpoint) -> Result<(), PlatformError> {
        (**self).write_web_proxy(service, proxy)
    }

    fn write_secure_web_proxy(
        &self,
        service: &str,
        proxy: &ProxyEndpoint,
    ) -> Result<(), PlatformError> {
        (**self).write_secure_web_proxy(service, proxy)
    }

    fn write_auto_proxy(
        &self,
        service: &str,
        auto: &AutoProxySettings,
    ) -> Result<(), PlatformError> {
        (**self).write_auto_proxy(service, auto)
    }

    fn write_auto_discovery(&self, service: &str, enabled: bool) -> Result<(), PlatformError> {
        (**self).write_auto_discovery(service, enabled)
    }

    fn write_bypass_domains(&self, service: &str, domains: &[String]) -> Result<(), PlatformError> {
        (**self).write_bypass_domains(service, domains)
    }

    fn notify(&self) -> Result<(), PlatformError> {
        (**self).notify()
    }
}

pub struct NetworksetupBackend {
    command: PathBuf,
}

impl NetworksetupBackend {
    pub fn new() -> Self {
        Self {
            command: PathBuf::from(NETWORKSETUP_PATH),
        }
    }

    fn run(&self, args: &[&str]) -> Result<String, PlatformError> {
        let output = Command::new(&self.command)
            .args(args)
            .output()
            .map_err(|err| PlatformError::new(format!("无法执行 networksetup: {err}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            return Err(PlatformError::new(format!(
                "networksetup {} 执行失败: {detail}",
                args.first().copied().unwrap_or("")
            )));
        }
        String::from_utf8(output.stdout)
            .map_err(|err| PlatformError::new(format!("networksetup 输出编码无效: {err}")))
    }

    fn set_proxy(
        &self,
        set_command: &str,
        state_command: &str,
        service: &str,
        proxy: &ProxyEndpoint,
    ) -> Result<(), PlatformError> {
        let port = proxy.port.to_string();
        self.run(&[set_command, service, &proxy.server, &port])?;
        let state = if proxy.enabled { "on" } else { "off" };
        self.run(&[state_command, service, state]).map(|_| ())
    }
}

impl Default for NetworksetupBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_key_values(output: &str) -> BTreeMap<String, String> {
    output
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "on" | "true" | "1" => Some(true),
        "no" | "off" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn parse_services(output: &str) -> Vec<String> {
    let mut services = Vec::new();
    let mut seen = BTreeSet::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() || line.contains("denotes that a network service is disabled") {
            continue;
        }
        let service = line.strip_prefix('*').unwrap_or(line).trim();
        if !service.is_empty() && seen.insert(service.to_owned()) {
            services.push(service.to_owned());
        }
    }
    services
}

fn parse_proxy_endpoint(output: &str, label: &str) -> Result<ProxyEndpoint, PlatformError> {
    let fields = parse_key_values(output);
    let enabled = fields
        .get("Enabled")
        .and_then(|value| parse_bool(value))
        .ok_or_else(|| PlatformError::new(format!("无法解析 {label} 代理启用状态")))?;
    let port = fields
        .get("Port")
        .ok_or_else(|| PlatformError::new(format!("无法解析 {label} 代理端口")))?
        .parse::<u16>()
        .map_err(|_| PlatformError::new(format!("{label} 代理端口无效")))?;
    let server = fields
        .get("Server")
        .map(|value| {
            if value == "(null)" {
                String::new()
            } else {
                value.clone()
            }
        })
        .unwrap_or_default();
    Ok(ProxyEndpoint {
        enabled,
        server,
        port,
    })
}

fn parse_auto_proxy(output: &str) -> Result<AutoProxySettings, PlatformError> {
    let fields = parse_key_values(output);
    let url = fields
        .get("URL")
        .map(|value| {
            if value == "(null)" {
                String::new()
            } else {
                value.clone()
            }
        })
        .ok_or_else(|| PlatformError::new("无法解析自动代理脚本地址"))?;
    let enabled = fields
        .get("Enabled")
        .and_then(|value| parse_bool(value))
        .ok_or_else(|| PlatformError::new("无法解析自动代理脚本启用状态"))?;
    Ok(AutoProxySettings { enabled, url })
}

fn parse_auto_discovery(output: &str) -> Result<bool, PlatformError> {
    let value = output
        .lines()
        .find_map(|line| line.split_once(':').map(|(_, value)| value))
        .ok_or_else(|| PlatformError::new("无法解析自动代理发现状态"))?;
    parse_bool(value).ok_or_else(|| PlatformError::new("自动代理发现状态无效"))
}

fn parse_bypass_domains(output: &str) -> Result<Vec<String>, PlatformError> {
    let trimmed = output.trim();
    if trimmed.is_empty() || trimmed.contains("There aren't any bypass domains") {
        return Ok(Vec::new());
    }
    Ok(trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect())
}

impl MacosProxyBackend for NetworksetupBackend {
    fn list_services(&self) -> Result<Vec<String>, PlatformError> {
        let services = parse_services(&self.run(&["-listallnetworkservices"])?);
        if services.is_empty() {
            return Err(PlatformError::new("未找到可配置的网络服务"));
        }
        Ok(services)
    }

    fn read_service(&self, service: &str) -> Result<ServiceProxySettings, PlatformError> {
        let with_service = |err: PlatformError| {
            PlatformError::new(format!(
                "读取网络服务 {service} 的代理设置失败: {}",
                err.message
            ))
        };
        let web_proxy = parse_proxy_endpoint(&self.run(&["-getwebproxy", service])?, "Web")
            .map_err(with_service)?;
        let secure_web_proxy =
            parse_proxy_endpoint(&self.run(&["-getsecurewebproxy", service])?, "安全 Web")
                .map_err(with_service)?;
        let auto_proxy =
            parse_auto_proxy(&self.run(&["-getautoproxyurl", service])?).map_err(with_service)?;
        let auto_discovery = parse_auto_discovery(&self.run(&["-getproxyautodiscovery", service])?)
            .map_err(with_service)?;
        let bypass_domains = parse_bypass_domains(&self.run(&["-getproxybypassdomains", service])?)
            .map_err(with_service)?;
        Ok(ServiceProxySettings {
            web_proxy,
            secure_web_proxy,
            auto_proxy,
            auto_discovery,
            bypass_domains,
        })
    }

    fn write_web_proxy(&self, service: &str, proxy: &ProxyEndpoint) -> Result<(), PlatformError> {
        self.set_proxy("-setwebproxy", "-setwebproxystate", service, proxy)
    }

    fn write_secure_web_proxy(
        &self,
        service: &str,
        proxy: &ProxyEndpoint,
    ) -> Result<(), PlatformError> {
        self.set_proxy(
            "-setsecurewebproxy",
            "-setsecurewebproxystate",
            service,
            proxy,
        )
    }

    fn write_auto_proxy(
        &self,
        service: &str,
        auto: &AutoProxySettings,
    ) -> Result<(), PlatformError> {
        if auto.url.trim().is_empty() {
            // networksetup rejects an empty URL; disabling keeps the stored URL inactive.
            return self
                .run(&["-setautoproxystate", service, "off"])
                .map(|_| ());
        }
        self.run(&["-setautoproxyurl", service, &auto.url])?;
        if !auto.enabled {
            self.run(&["-setautoproxystate", service, "off"])?;
        }
        Ok(())
    }

    fn write_auto_discovery(&self, service: &str, enabled: bool) -> Result<(), PlatformError> {
        let state = if enabled { "on" } else { "off" };
        self.run(&["-setproxyautodiscovery", service, state])
            .map(|_| ())
    }

    fn write_bypass_domains(&self, service: &str, domains: &[String]) -> Result<(), PlatformError> {
        if domains.is_empty() {
            self.run(&["-setproxybypassdomains", service, "Empty"])
                .map(|_| ())
        } else {
            let mut args = vec!["-setproxybypassdomains", service];
            args.extend(domains.iter().map(String::as_str));
            self.run(&args).map(|_| ())
        }
    }

    fn notify(&self) -> Result<(), PlatformError> {
        Ok(())
    }
}

pub struct MacosSystemProxy<B = NetworksetupBackend> {
    backend: B,
}

impl MacosSystemProxy<NetworksetupBackend> {
    pub fn new() -> Self {
        Self {
            backend: NetworksetupBackend::new(),
        }
    }
}

impl Default for MacosSystemProxy<NetworksetupBackend> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
enum Field {
    AutoProxy,
    WebProxy,
    SecureWebProxy,
    AutoDiscovery,
    BypassDomains,
}

const MANAGED_FIELDS: [Field; 5] = [
    Field::AutoProxy,
    Field::WebProxy,
    Field::SecureWebProxy,
    Field::AutoDiscovery,
    Field::BypassDomains,
];

impl Field {
    fn matches(self, left: &ServiceProxySettings, right: &ServiceProxySettings) -> bool {
        match self {
            Self::AutoProxy => left.auto_proxy == right.auto_proxy,
            Self::WebProxy => left.web_proxy == right.web_proxy,
            Self::SecureWebProxy => left.secure_web_proxy == right.secure_web_proxy,
            Self::AutoDiscovery => left.auto_discovery == right.auto_discovery,
            Self::BypassDomains => left.bypass_domains == right.bypass_domains,
        }
    }

    fn write<B: MacosProxyBackend>(
        self,
        backend: &B,
        service: &str,
        settings: &ServiceProxySettings,
    ) -> Result<(), PlatformError> {
        match self {
            Self::AutoProxy => backend.write_auto_proxy(service, &settings.auto_proxy),
            Self::WebProxy => backend.write_web_proxy(service, &settings.web_proxy),
            Self::SecureWebProxy => {
                backend.write_secure_web_proxy(service, &settings.secure_web_proxy)
            }
            Self::AutoDiscovery => backend.write_auto_discovery(service, settings.auto_discovery),
            Self::BypassDomains => backend.write_bypass_domains(service, &settings.bypass_domains),
        }
    }
}

impl<B: MacosProxyBackend> MacosSystemProxy<B> {
    pub fn with_backend(backend: B) -> Self {
        Self { backend }
    }

    fn snapshot_inner(&self) -> Result<MacosProxySnapshot, PlatformError> {
        let mut services = BTreeMap::new();
        for service in self.backend.list_services()? {
            let settings = self.backend.read_service(&service)?;
            services.insert(service, settings);
        }
        if services.is_empty() {
            return Err(PlatformError::new("未找到可配置的网络服务"));
        }
        Ok(MacosProxySnapshot { services })
    }

    fn restore_inner(&self, snapshot: &MacosProxySnapshot) -> Result<(), PlatformError> {
        let existing: BTreeSet<String> = self.backend.list_services()?.into_iter().collect();
        let mut first_error = None;
        for (service, settings) in &snapshot.services {
            if !existing.contains(service) {
                continue;
            }
            for field in MANAGED_FIELDS {
                if let Err(err) = field.write(&self.backend, service, settings)
                    && first_error.is_none()
                {
                    first_error = Some(err);
                }
            }
        }
        if let Some(err) = first_error {
            return Err(err);
        }
        self.backend.notify()
    }

    fn apply_changes(
        &self,
        service: &str,
        before: &ServiceProxySettings,
        desired: &ServiceProxySettings,
    ) -> Result<(), PlatformError> {
        if desired.bypass_domains != before.bypass_domains {
            self.backend
                .write_bypass_domains(service, &desired.bypass_domains)?;
        }
        if desired.web_proxy != before.web_proxy {
            self.backend.write_web_proxy(service, &desired.web_proxy)?;
        }
        if desired.secure_web_proxy != before.secure_web_proxy {
            self.backend
                .write_secure_web_proxy(service, &desired.secure_web_proxy)?;
        }
        if desired.auto_discovery != before.auto_discovery {
            self.backend
                .write_auto_discovery(service, desired.auto_discovery)?;
        }
        // Write the auto proxy last so PAC activation happens after everything else is ready.
        if desired.auto_proxy != before.auto_proxy {
            self.backend
                .write_auto_proxy(service, &desired.auto_proxy)?;
        }
        Ok(())
    }

    fn desired_snapshot(
        &self,
        config: &SystemProxyConfig,
        current: &MacosProxySnapshot,
    ) -> Result<MacosProxySnapshot, PlatformError> {
        if config.http_port == 0 {
            return Err(PlatformError::new("本地 HTTP 端口无效"));
        }
        let proxy = ProxyEndpoint {
            enabled: true,
            server: "127.0.0.1".to_owned(),
            port: config.http_port,
        };
        let mut desired = current.clone();
        match config.mode {
            SystemProxyMode::Manual => {
                for settings in desired.services.values_mut() {
                    settings.web_proxy = proxy.clone();
                    settings.secure_web_proxy = proxy.clone();
                    settings.bypass_domains = config.bypass.clone();
                }
            }
            SystemProxyMode::Pac => {
                let pac_url = config
                    .pac_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|url| {
                        url.starts_with("http://127.0.0.1:")
                            && !url.chars().any(char::is_whitespace)
                    })
                    .ok_or_else(|| PlatformError::new("PAC 模式需要有效的本地 PAC 地址"))?;
                for settings in desired.services.values_mut() {
                    settings.web_proxy = proxy.clone();
                    settings.secure_web_proxy = proxy.clone();
                    settings.bypass_domains = config.bypass.clone();
                    settings.auto_discovery = false;
                    settings.auto_proxy = AutoProxySettings {
                        enabled: true,
                        url: pac_url.to_owned(),
                    };
                }
            }
        }
        Ok(desired)
    }

    fn check_existing_pac(
        config: &SystemProxyConfig,
        snapshot: &MacosProxySnapshot,
    ) -> Result<(), PlatformError> {
        if config.mode == SystemProxyMode::Manual
            && snapshot.services.values().any(|settings| {
                settings.auto_proxy.enabled && !settings.auto_proxy.url.trim().is_empty()
            })
        {
            return Err(PlatformError::new(
                "检测到系统已配置自动代理脚本 (PAC)。请在设置中选择 PAC 模式，或先在 macOS 网络设置中关闭自动代理配置",
            ));
        }
        Ok(())
    }
}

impl<B: MacosProxyBackend> SystemProxy for MacosSystemProxy<B> {
    fn snapshot(&self) -> Result<SystemProxySnapshot, PlatformError> {
        self.snapshot_inner()?.to_core()
    }

    fn expected_applied(
        &self,
        config: &SystemProxyConfig,
    ) -> Result<SystemProxySnapshot, PlatformError> {
        let current = self.snapshot_inner()?;
        Self::check_existing_pac(config, &current)?;
        self.desired_snapshot(config, &current)?.to_core()
    }

    fn apply(&self, config: &SystemProxyConfig) -> Result<SystemProxySnapshot, PlatformError> {
        let before = self.snapshot_inner()?;
        Self::check_existing_pac(config, &before)?;
        let desired = self.desired_snapshot(config, &before)?;

        let apply_result = (|| -> Result<(), PlatformError> {
            for (service, desired_settings) in &desired.services {
                let Some(before_settings) = before.services.get(service) else {
                    continue;
                };
                self.apply_changes(service, before_settings, desired_settings)?;
            }
            self.backend.notify()
        })();

        if let Err(err) = apply_result {
            let _ = self.restore_inner(&before);
            return Err(err);
        }

        self.snapshot_inner()?.to_core()
    }

    fn restore(&self, snapshot: &SystemProxySnapshot) -> Result<(), PlatformError> {
        let snapshot = MacosProxySnapshot::from_core(snapshot)?;
        self.restore_inner(&snapshot)
    }

    fn current(&self) -> Result<SystemProxySnapshot, PlatformError> {
        self.snapshot_inner()?.to_core()
    }

    fn restore_unless_modified(
        &self,
        applied: &SystemProxySnapshot,
        original: &SystemProxySnapshot,
    ) -> Result<RestoreOutcome, PlatformError> {
        let applied = MacosProxySnapshot::from_core(applied)?;
        let original = MacosProxySnapshot::from_core(original)?;
        let current = self.snapshot_inner()?;
        let mut wrote = false;
        let mut external_change_kept = false;
        for (service, applied_settings) in &applied.services {
            let Some(original_settings) = original.services.get(service) else {
                continue;
            };
            let Some(current_settings) = current.services.get(service) else {
                external_change_kept = true;
                continue;
            };
            for field in MANAGED_FIELDS {
                let same_as_applied = field.matches(current_settings, applied_settings);
                let same_as_original = field.matches(current_settings, original_settings);
                if same_as_applied {
                    if !same_as_original {
                        field.write(&self.backend, service, original_settings)?;
                        wrote = true;
                    }
                } else if !same_as_original {
                    external_change_kept = true;
                }
            }
        }
        if wrote {
            self.backend.notify()?;
        }
        Ok(RestoreOutcome {
            external_change_kept,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    #[derive(Default)]
    struct MemoryBackend {
        services: Mutex<BTreeMap<String, ServiceProxySettings>>,
        notifications: AtomicUsize,
        fail_write_on: Mutex<Option<(String, &'static str)>>,
    }

    impl MemoryBackend {
        fn with_service(service: &str, settings: ServiceProxySettings) -> Self {
            let backend = Self::default();
            backend
                .services
                .lock()
                .unwrap()
                .insert(service.to_owned(), settings);
            backend
        }

        fn service(&self, service: &str) -> ServiceProxySettings {
            self.services.lock().unwrap().get(service).cloned().unwrap()
        }

        fn update(&self, service: &str, update: impl FnOnce(&mut ServiceProxySettings)) {
            let mut services = self.services.lock().unwrap();
            update(services.get_mut(service).unwrap());
        }

        fn set_fail_write(&self, service: &str, method: &'static str) {
            *self.fail_write_on.lock().unwrap() = Some((service.to_owned(), method));
        }

        fn check_fail(&self, service: &str, method: &'static str) -> Result<(), PlatformError> {
            if self
                .fail_write_on
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(target, target_method)| {
                    target == service && *target_method == method
                })
            {
                return Err(PlatformError::new("模拟写入失败"));
            }
            Ok(())
        }
    }

    impl MacosProxyBackend for MemoryBackend {
        fn list_services(&self) -> Result<Vec<String>, PlatformError> {
            Ok(self.services.lock().unwrap().keys().cloned().collect())
        }

        fn read_service(&self, service: &str) -> Result<ServiceProxySettings, PlatformError> {
            self.services
                .lock()
                .unwrap()
                .get(service)
                .cloned()
                .ok_or_else(|| PlatformError::new("网络服务不存在"))
        }

        fn write_web_proxy(
            &self,
            service: &str,
            proxy: &ProxyEndpoint,
        ) -> Result<(), PlatformError> {
            self.check_fail(service, "web")?;
            self.update(service, |settings| settings.web_proxy = proxy.clone());
            Ok(())
        }

        fn write_secure_web_proxy(
            &self,
            service: &str,
            proxy: &ProxyEndpoint,
        ) -> Result<(), PlatformError> {
            self.check_fail(service, "secure")?;
            self.update(service, |settings| {
                settings.secure_web_proxy = proxy.clone()
            });
            Ok(())
        }

        fn write_auto_proxy(
            &self,
            service: &str,
            auto: &AutoProxySettings,
        ) -> Result<(), PlatformError> {
            self.check_fail(service, "auto")?;
            self.update(service, |settings| {
                if !auto.url.trim().is_empty() {
                    settings.auto_proxy.url = auto.url.clone();
                }
                settings.auto_proxy.enabled = auto.enabled;
            });
            Ok(())
        }

        fn write_auto_discovery(&self, service: &str, enabled: bool) -> Result<(), PlatformError> {
            self.check_fail(service, "discovery")?;
            self.update(service, |settings| settings.auto_discovery = enabled);
            Ok(())
        }

        fn write_bypass_domains(
            &self,
            service: &str,
            domains: &[String],
        ) -> Result<(), PlatformError> {
            self.check_fail(service, "bypass")?;
            self.update(service, |settings| {
                settings.bypass_domains = domains.to_vec()
            });
            Ok(())
        }

        fn notify(&self) -> Result<(), PlatformError> {
            self.notifications.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn service_settings() -> ServiceProxySettings {
        ServiceProxySettings {
            web_proxy: ProxyEndpoint {
                enabled: false,
                server: "old.proxy".to_owned(),
                port: 8080,
            },
            secure_web_proxy: ProxyEndpoint {
                enabled: false,
                server: "old.secure".to_owned(),
                port: 8443,
            },
            auto_proxy: AutoProxySettings {
                enabled: false,
                url: "http://corp.example/proxy.pac".to_owned(),
            },
            auto_discovery: true,
            bypass_domains: vec!["old-bypass".to_owned()],
        }
    }

    fn config() -> SystemProxyConfig {
        SystemProxyConfig {
            mode: SystemProxyMode::Manual,
            http_port: 1080,
            bypass: vec!["localhost".to_owned(), "127.*".to_owned()],
            pac_url: None,
        }
    }

    fn pac_config() -> SystemProxyConfig {
        SystemProxyConfig {
            mode: SystemProxyMode::Pac,
            http_port: 1080,
            bypass: vec!["localhost".to_owned(), "127.*".to_owned()],
            pac_url: Some("http://127.0.0.1:45321/proxy.pac".to_owned()),
        }
    }

    #[test]
    fn apply_and_restore_exactly_preserves_previous_state() {
        let backend = MemoryBackend::with_service("Wi-Fi", service_settings());
        let proxy = MacosSystemProxy::with_backend(&backend);

        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&config()).unwrap();
        assert_ne!(applied, original);

        let settings = backend.service("Wi-Fi");
        assert_eq!(
            settings.web_proxy,
            ProxyEndpoint {
                enabled: true,
                server: "127.0.0.1".to_owned(),
                port: 1080,
            }
        );
        assert_eq!(settings.secure_web_proxy, settings.web_proxy);
        assert_eq!(
            settings.bypass_domains,
            vec!["localhost".to_owned(), "127.*".to_owned()]
        );
        assert!(settings.auto_discovery);
        assert_eq!(settings.auto_proxy, service_settings().auto_proxy);
        assert_eq!(backend.notifications.load(Ordering::SeqCst), 1);

        proxy.restore(&original).unwrap();
        assert_eq!(proxy.snapshot().unwrap(), original);
        assert_eq!(backend.notifications.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn apply_refuses_to_override_pac() {
        let mut settings = service_settings();
        settings.auto_proxy.enabled = true;
        let backend = MemoryBackend::with_service("Wi-Fi", settings);
        let proxy = MacosSystemProxy::with_backend(&backend);

        let snapshot = proxy.snapshot().unwrap();
        let err = proxy.apply(&config()).unwrap_err();
        assert!(err.message.contains("PAC"));
        assert_eq!(proxy.snapshot().unwrap(), snapshot);
        assert_eq!(backend.notifications.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn pac_mode_replaces_existing_pac_and_restores_it() {
        let mut settings = service_settings();
        settings.auto_proxy.enabled = true;
        let backend = MemoryBackend::with_service("Wi-Fi", settings.clone());
        let proxy = MacosSystemProxy::with_backend(&backend);

        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&pac_config()).unwrap();
        assert_ne!(applied, original);
        let applied_settings = backend.service("Wi-Fi");
        assert_eq!(
            applied_settings.auto_proxy,
            AutoProxySettings {
                enabled: true,
                url: "http://127.0.0.1:45321/proxy.pac".to_owned(),
            }
        );
        assert!(!applied_settings.auto_discovery);
        assert_eq!(proxy.current().unwrap(), applied);

        proxy.restore(&original).unwrap();
        assert_eq!(proxy.snapshot().unwrap(), original);
        assert_eq!(backend.service("Wi-Fi").auto_proxy, settings.auto_proxy);
    }

    #[test]
    fn pac_mode_without_previous_pac_restores_inactive_state() {
        let mut settings = service_settings();
        settings.auto_proxy = AutoProxySettings {
            enabled: false,
            url: String::new(),
        };
        let backend = MemoryBackend::with_service("Wi-Fi", settings);
        let proxy = MacosSystemProxy::with_backend(&backend);

        let original = proxy.snapshot().unwrap();
        proxy.apply(&pac_config()).unwrap();
        proxy.restore(&original).unwrap();

        let restored = backend.service("Wi-Fi");
        assert!(!restored.auto_proxy.enabled);
        // networksetup cannot clear a stored PAC URL, only disable it; manual mode remains usable.
        assert_eq!(restored.web_proxy, original_service(&original).web_proxy);
        assert!(proxy.apply(&config()).is_ok());
    }

    fn original_service(snapshot: &SystemProxySnapshot) -> ServiceProxySettings {
        serde_json::from_value(snapshot.0["services"]["Wi-Fi"].clone()).unwrap()
    }

    #[test]
    fn apply_covers_all_services_and_rolls_back_on_failure() {
        let backend = MemoryBackend::with_service("Wi-Fi", service_settings());
        backend.services.lock().unwrap().insert(
            "USB Ethernet".to_owned(),
            ServiceProxySettings {
                web_proxy: ProxyEndpoint {
                    enabled: false,
                    server: String::new(),
                    port: 0,
                },
                secure_web_proxy: ProxyEndpoint {
                    enabled: false,
                    server: String::new(),
                    port: 0,
                },
                auto_proxy: AutoProxySettings {
                    enabled: false,
                    url: String::new(),
                },
                auto_discovery: false,
                bypass_domains: Vec::new(),
            },
        );
        let proxy = MacosSystemProxy::with_backend(&backend);
        let original = proxy.snapshot().unwrap();

        backend.set_fail_write("USB Ethernet", "secure");
        assert!(proxy.apply(&config()).is_err());
        assert_eq!(proxy.snapshot().unwrap(), original);

        *backend.fail_write_on.lock().unwrap() = None;
        let applied = proxy.apply(&config()).unwrap();
        assert_ne!(applied, original);
        assert_eq!(backend.service("Wi-Fi").web_proxy.port, 1080);
        assert_eq!(backend.service("USB Ethernet").web_proxy.port, 1080);
        proxy.restore(&original).unwrap();
        assert_eq!(proxy.snapshot().unwrap(), original);
    }

    #[test]
    fn restore_unless_modified_accepts_external_values_already_equal_to_original() {
        let backend = MemoryBackend::with_service("Wi-Fi", service_settings());
        let proxy = MacosSystemProxy::with_backend(&backend);
        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&pac_config()).unwrap();

        backend.update("Wi-Fi", |settings| {
            settings.auto_discovery = true;
            settings.web_proxy = service_settings().web_proxy;
        });

        let outcome = proxy.restore_unless_modified(&applied, &original).unwrap();
        assert!(!outcome.external_change_kept);
        assert_eq!(
            backend.service("Wi-Fi").web_proxy,
            service_settings().web_proxy
        );
        assert!(backend.service("Wi-Fi").auto_discovery);
        assert_eq!(
            backend.service("Wi-Fi").auto_proxy,
            service_settings().auto_proxy
        );
    }

    #[test]
    fn restore_unless_modified_keeps_real_external_changes() {
        let backend = MemoryBackend::with_service("Wi-Fi", service_settings());
        let proxy = MacosSystemProxy::with_backend(&backend);
        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&pac_config()).unwrap();

        backend.update("Wi-Fi", |settings| {
            settings.bypass_domains = vec!["external-bypass".to_owned()];
        });

        let outcome = proxy.restore_unless_modified(&applied, &original).unwrap();
        assert!(outcome.external_change_kept);
        let settings = backend.service("Wi-Fi");
        assert_eq!(settings.bypass_domains, vec!["external-bypass".to_owned()]);
        assert_eq!(settings.web_proxy, service_settings().web_proxy);
        assert_eq!(
            settings.secure_web_proxy,
            service_settings().secure_web_proxy
        );
        assert_eq!(settings.auto_proxy, service_settings().auto_proxy);
        assert!(settings.auto_discovery);
    }

    #[test]
    fn snapshot_validation_rejects_unexpected_data() {
        let err = MacosProxySnapshot::from_core(&SystemProxySnapshot(serde_json::json!({
            "services": {}
        })))
        .unwrap_err();
        assert!(err.message.contains("缺少网络服务"));

        let err = MacosProxySnapshot::from_core(&SystemProxySnapshot(serde_json::json!({
            "services": {
                "-evil": {
                    "web_proxy": {"enabled": false, "server": "", "port": 0},
                    "secure_web_proxy": {"enabled": false, "server": "", "port": 0},
                    "auto_proxy": {"enabled": false, "url": ""},
                    "auto_discovery": false,
                    "bypass_domains": []
                }
            }
        })))
        .unwrap_err();
        assert!(err.message.contains("无效的网络服务名称"));

        let err = MacosProxySnapshot::from_core(&SystemProxySnapshot(serde_json::json!({
            "services": {
                "Wi-Fi": {
                    "web_proxy": {"enabled": false, "server": "", "port": 0},
                    "secure_web_proxy": {"enabled": false, "server": "", "port": 0},
                    "auto_proxy": {"enabled": false, "url": ""},
                    "auto_discovery": false,
                    "bypass_domains": [],
                    "extra": 1
                }
            }
        })))
        .unwrap_err();
        assert!(err.message.contains("格式无效"));

        let err = MacosProxySnapshot::from_core(&SystemProxySnapshot(serde_json::json!({
            "services": {
                "Wi-Fi": {
                    "web_proxy": {"enabled": false, "server": "-evil", "port": 0},
                    "secure_web_proxy": {"enabled": false, "server": "", "port": 0},
                    "auto_proxy": {"enabled": false, "url": ""},
                    "auto_discovery": false,
                    "bypass_domains": []
                }
            }
        })))
        .unwrap_err();
        assert!(err.message.contains("无效的代理参数"));
    }

    #[test]
    fn apply_rejects_zero_port() {
        let backend = MemoryBackend::with_service("Wi-Fi", service_settings());
        let proxy = MacosSystemProxy::with_backend(&backend);
        let mut cfg = config();
        cfg.http_port = 0;
        let before = proxy.snapshot().unwrap();
        assert!(proxy.apply(&cfg).is_err());
        assert_eq!(proxy.snapshot().unwrap(), before);
    }

    #[test]
    fn pac_mode_requires_loopback_pac_url() {
        let backend = MemoryBackend::with_service("Wi-Fi", service_settings());
        let proxy = MacosSystemProxy::with_backend(&backend);
        let mut cfg = pac_config();
        cfg.pac_url = Some("http://evil.example/proxy.pac".to_owned());
        assert!(proxy.apply(&cfg).is_err());
        cfg.pac_url = None;
        assert!(proxy.expected_applied(&cfg).is_err());
        let before = proxy.snapshot().unwrap();
        assert!(proxy.apply(&cfg).is_err());
        assert_eq!(proxy.snapshot().unwrap(), before);
    }

    #[test]
    fn parses_networksetup_outputs() {
        assert_eq!(
            parse_services(
                "An asterisk (*) denotes that a network service is disabled.\n*USB Ethernet\nWi-Fi\nThunderbolt Bridge\n"
            ),
            vec![
                "USB Ethernet".to_owned(),
                "Wi-Fi".to_owned(),
                "Thunderbolt Bridge".to_owned()
            ]
        );
        assert_eq!(
            parse_proxy_endpoint(
                "Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0\n",
                "Web"
            )
            .unwrap(),
            ProxyEndpoint {
                enabled: false,
                server: String::new(),
                port: 0,
            }
        );
        assert_eq!(
            parse_proxy_endpoint("Enabled: Yes\nServer: 127.0.0.1\nPort: 1080\n", "Web").unwrap(),
            ProxyEndpoint {
                enabled: true,
                server: "127.0.0.1".to_owned(),
                port: 1080,
            }
        );
        assert_eq!(
            parse_auto_proxy("URL: (null)\nEnabled: No\n").unwrap(),
            AutoProxySettings {
                enabled: false,
                url: String::new(),
            }
        );
        assert_eq!(
            parse_auto_proxy("URL: http://127.0.0.1:1/proxy.pac\nEnabled: Yes\n").unwrap(),
            AutoProxySettings {
                enabled: true,
                url: "http://127.0.0.1:1/proxy.pac".to_owned(),
            }
        );
        assert!(!parse_auto_discovery("Auto Proxy Discovery: Off\n").unwrap());
        assert!(parse_auto_discovery("Auto Proxy Discovery: On\n").unwrap());
        assert!(
            parse_bypass_domains("There aren't any bypass domains set on Wi-Fi.\n")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            parse_bypass_domains("localhost\n127.*\n<local>\n").unwrap(),
            vec![
                "localhost".to_owned(),
                "127.*".to_owned(),
                "<local>".to_owned()
            ]
        );
    }
}
