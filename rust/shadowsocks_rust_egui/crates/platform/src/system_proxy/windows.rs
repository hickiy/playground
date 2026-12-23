use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ss_client_core::{
    PlatformError, RestoreOutcome, SystemProxy, SystemProxyConfig, SystemProxyMode,
    SystemProxySnapshot,
};
use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, RegType},
};

const INTERNET_SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const MANAGED_VALUES: [&str; 5] = [
    "ProxyEnable",
    "ProxyServer",
    "ProxyOverride",
    "AutoConfigURL",
    "AutoDetect",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RegState {
    Missing,
    Present { vtype: u32, bytes: Vec<u8> },
}

impl RegState {
    fn dword(value: u32) -> Self {
        Self::Present {
            vtype: RegType::REG_DWORD as u32,
            bytes: value.to_le_bytes().to_vec(),
        }
    }

    fn string(value: &str) -> Self {
        let mut bytes = Vec::with_capacity((value.len() + 1) * 2);
        for unit in value.encode_utf16().chain(std::iter::once(0)) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        Self::Present {
            vtype: RegType::REG_SZ as u32,
            bytes,
        }
    }

    fn as_string(&self) -> Option<String> {
        let Self::Present { vtype, bytes } = self else {
            return None;
        };
        if *vtype != RegType::REG_SZ as u32 && *vtype != RegType::REG_EXPAND_SZ as u32 {
            return None;
        }
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .take_while(|unit| *unit != 0)
            .collect();
        String::from_utf16(&units).ok()
    }
}

fn reg_type_from_u32(value: u32) -> Option<RegType> {
    let candidates = [
        RegType::REG_NONE,
        RegType::REG_SZ,
        RegType::REG_EXPAND_SZ,
        RegType::REG_BINARY,
        RegType::REG_DWORD,
        RegType::REG_DWORD_BIG_ENDIAN,
        RegType::REG_LINK,
        RegType::REG_MULTI_SZ,
        RegType::REG_RESOURCE_LIST,
        RegType::REG_FULL_RESOURCE_DESCRIPTOR,
        RegType::REG_RESOURCE_REQUIREMENTS_LIST,
        RegType::REG_QWORD,
    ];
    candidates
        .into_iter()
        .find(|candidate| candidate.clone() as u32 == value)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WindowsProxySnapshot {
    values: BTreeMap<String, RegState>,
}

impl WindowsProxySnapshot {
    fn to_core(&self) -> Result<SystemProxySnapshot, PlatformError> {
        serde_json::to_value(self)
            .map(SystemProxySnapshot)
            .map_err(|err| PlatformError::new(format!("序列化系统代理快照失败: {err}")))
    }

    fn from_core(snapshot: &SystemProxySnapshot) -> Result<Self, PlatformError> {
        let snapshot: Self = serde_json::from_value(snapshot.0.clone())
            .map_err(|err| PlatformError::new(format!("恢复快照格式无效: {err}")))?;
        for key in snapshot.values.keys() {
            if !MANAGED_VALUES.contains(&key.as_str()) {
                return Err(PlatformError::new("恢复快照包含不受支持的注册表项"));
            }
        }
        for key in MANAGED_VALUES {
            if !snapshot.values.contains_key(key) {
                return Err(PlatformError::new("恢复快照缺少必要的注册表项"));
            }
        }
        Ok(snapshot)
    }

    fn auto_config_url(&self) -> Option<String> {
        self.values
            .get("AutoConfigURL")
            .and_then(RegState::as_string)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }
}

pub trait RegistryBackend: Send + Sync {
    fn read(&self, name: &str) -> Result<RegState, PlatformError>;
    fn write(&self, name: &str, state: &RegState) -> Result<(), PlatformError>;
    fn notify(&self) -> Result<(), PlatformError>;
}

impl<B: RegistryBackend + ?Sized> RegistryBackend for &B {
    fn read(&self, name: &str) -> Result<RegState, PlatformError> {
        (**self).read(name)
    }

    fn write(&self, name: &str, state: &RegState) -> Result<(), PlatformError> {
        (**self).write(name, state)
    }

    fn notify(&self) -> Result<(), PlatformError> {
        (**self).notify()
    }
}

pub struct RealRegistryBackend;

impl RealRegistryBackend {
    fn open_key() -> Result<RegKey, PlatformError> {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(INTERNET_SETTINGS_KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)
            .map_err(|err| PlatformError::new(format!("打开 Windows 系统代理注册表项失败: {err}")))
    }
}

impl RegistryBackend for RealRegistryBackend {
    fn read(&self, name: &str) -> Result<RegState, PlatformError> {
        let key = Self::open_key()?;
        match key.get_raw_value(name) {
            Ok(value) => Ok(RegState::Present {
                vtype: value.vtype as u32,
                bytes: value.bytes,
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(RegState::Missing),
            Err(err) => Err(PlatformError::new(format!(
                "读取系统代理设置 {name} 失败: {err}"
            ))),
        }
    }

    fn write(&self, name: &str, state: &RegState) -> Result<(), PlatformError> {
        let key = Self::open_key()?;
        match state {
            RegState::Missing => match key.delete_value(name) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(PlatformError::new(format!(
                    "删除系统代理设置 {name} 失败: {err}"
                ))),
            },
            RegState::Present { vtype, bytes } => {
                let vtype = reg_type_from_u32(*vtype)
                    .ok_or_else(|| PlatformError::new("系统代理恢复日志包含无效的注册表值类型"))?;
                let value = RegValue {
                    vtype,
                    bytes: bytes.clone(),
                };
                key.set_raw_value(name, &value).map_err(|err| {
                    PlatformError::new(format!("写入系统代理设置 {name} 失败: {err}"))
                })
            }
        }
    }

    fn notify(&self) -> Result<(), PlatformError> {
        use windows_sys::Win32::Networking::WinInet::{
            INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
        };

        for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
            let ok = unsafe { InternetSetOptionW(std::ptr::null(), option, std::ptr::null(), 0) };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                return Err(PlatformError::new(format!(
                    "通知系统刷新代理设置失败: {err}"
                )));
            }
        }
        Ok(())
    }
}

pub struct WindowsSystemProxy<B = RealRegistryBackend> {
    backend: B,
}

impl WindowsSystemProxy<RealRegistryBackend> {
    pub fn new() -> Self {
        Self {
            backend: RealRegistryBackend,
        }
    }
}

impl Default for WindowsSystemProxy<RealRegistryBackend> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: RegistryBackend> WindowsSystemProxy<B> {
    pub fn with_backend(backend: B) -> Self {
        Self { backend }
    }

    fn snapshot_inner(&self) -> Result<WindowsProxySnapshot, PlatformError> {
        let mut values = BTreeMap::new();
        for name in MANAGED_VALUES {
            values.insert(name.to_owned(), self.backend.read(name)?);
        }
        Ok(WindowsProxySnapshot { values })
    }

    fn restore_inner(&self, snapshot: &WindowsProxySnapshot) -> Result<(), PlatformError> {
        for (name, state) in &snapshot.values {
            self.backend.write(name, state)?;
        }
        self.backend.notify()
    }

    fn desired_values(
        config: &SystemProxyConfig,
    ) -> Result<Vec<(&'static str, RegState)>, PlatformError> {
        if config.http_port == 0 {
            return Err(PlatformError::new("本地 HTTP 端口无效"));
        }
        match config.mode {
            SystemProxyMode::Manual => {
                let proxy_server =
                    format!("http=127.0.0.1:{0};https=127.0.0.1:{0}", config.http_port);
                let bypass = config.bypass.join(";");
                Ok(vec![
                    ("ProxyEnable", RegState::dword(1)),
                    ("ProxyServer", RegState::string(&proxy_server)),
                    ("ProxyOverride", RegState::string(&bypass)),
                ])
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
                // Write the manual proxy as a fallback for apps that ignore AutoConfigURL, and
                // write AutoConfigURL last so the PAC activates only after other values are set.
                let proxy_server =
                    format!("http=127.0.0.1:{0};https=127.0.0.1:{0}", config.http_port);
                let bypass = config.bypass.join(";");
                Ok(vec![
                    ("AutoConfigURL", RegState::string(pac_url)),
                    ("ProxyEnable", RegState::dword(1)),
                    ("ProxyServer", RegState::string(&proxy_server)),
                    ("ProxyOverride", RegState::string(&bypass)),
                    ("AutoDetect", RegState::dword(0)),
                ])
            }
        }
    }

    fn check_existing_pac(
        config: &SystemProxyConfig,
        snapshot: &WindowsProxySnapshot,
    ) -> Result<(), PlatformError> {
        if config.mode == SystemProxyMode::Manual && snapshot.auto_config_url().is_some() {
            return Err(PlatformError::new(
                "检测到系统已配置自动代理脚本 (PAC)。请在设置中选择 PAC 模式，或先在 Windows 设置中关闭自动代理脚本",
            ));
        }
        Ok(())
    }
}

impl<B: RegistryBackend> SystemProxy for WindowsSystemProxy<B> {
    fn snapshot(&self) -> Result<SystemProxySnapshot, PlatformError> {
        self.snapshot_inner()?.to_core()
    }

    fn expected_applied(
        &self,
        config: &SystemProxyConfig,
    ) -> Result<SystemProxySnapshot, PlatformError> {
        let mut snapshot = self.snapshot_inner()?;
        Self::check_existing_pac(config, &snapshot)?;
        for (name, state) in Self::desired_values(config)? {
            snapshot.values.insert(name.to_owned(), state);
        }
        snapshot.to_core()
    }

    fn apply(&self, config: &SystemProxyConfig) -> Result<SystemProxySnapshot, PlatformError> {
        let before = self.snapshot_inner()?;
        Self::check_existing_pac(config, &before)?;
        let desired = Self::desired_values(config)?;

        let apply_result = (|| -> Result<(), PlatformError> {
            // Write the less significant values first so the proxy only becomes active last.
            for (name, state) in desired.iter().rev() {
                self.backend.write(name, state)?;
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
        let snapshot = WindowsProxySnapshot::from_core(snapshot)?;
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
        let applied = WindowsProxySnapshot::from_core(applied)?;
        let original = WindowsProxySnapshot::from_core(original)?;
        let current = self.snapshot_inner()?;
        let mut wrote = false;
        let mut external_change_kept = false;
        for name in MANAGED_VALUES {
            let (Some(current_value), Some(applied_value), Some(original_value)) = (
                current.values.get(name),
                applied.values.get(name),
                original.values.get(name),
            ) else {
                continue;
            };
            if current_value == applied_value {
                if current_value != original_value {
                    self.backend.write(name, original_value)?;
                    wrote = true;
                }
            } else if current_value != original_value {
                external_change_kept = true;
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
        values: Mutex<BTreeMap<String, RegState>>,
        notifications: AtomicUsize,
    }

    impl MemoryBackend {
        fn set(&self, name: &str, state: RegState) {
            self.values.lock().unwrap().insert(name.to_owned(), state);
        }

        fn get(&self, name: &str) -> RegState {
            self.values
                .lock()
                .unwrap()
                .get(name)
                .cloned()
                .unwrap_or(RegState::Missing)
        }
    }

    impl RegistryBackend for MemoryBackend {
        fn read(&self, name: &str) -> Result<RegState, PlatformError> {
            Ok(self.get(name))
        }

        fn write(&self, name: &str, state: &RegState) -> Result<(), PlatformError> {
            if matches!(state, RegState::Missing) {
                self.values.lock().unwrap().remove(name);
            } else {
                self.set(name, state.clone());
            }
            Ok(())
        }

        fn notify(&self) -> Result<(), PlatformError> {
            self.notifications.fetch_add(1, Ordering::SeqCst);
            Ok(())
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
        let backend = MemoryBackend::default();
        backend.set("ProxyEnable", RegState::dword(0));
        backend.set("ProxyServer", RegState::string("old:8080"));
        backend.set("AutoDetect", RegState::dword(1));
        let proxy = WindowsSystemProxy::with_backend(&backend);

        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&config()).unwrap();
        assert_ne!(applied, original);

        assert_eq!(backend.get("ProxyEnable"), RegState::dword(1));
        assert_eq!(
            backend.get("ProxyServer"),
            RegState::string("http=127.0.0.1:1080;https=127.0.0.1:1080")
        );
        let server = backend.get("ProxyServer").as_string().unwrap();
        assert!(!server.contains("socks="));
        assert_eq!(
            backend.get("ProxyOverride"),
            RegState::string("localhost;127.*")
        );
        assert_eq!(backend.get("AutoConfigURL"), RegState::Missing);
        assert_eq!(backend.get("AutoDetect"), RegState::dword(1));
        assert_eq!(backend.notifications.load(Ordering::SeqCst), 1);

        proxy.restore(&original).unwrap();
        assert_eq!(proxy.snapshot().unwrap(), original);
        assert_eq!(backend.get("ProxyEnable"), RegState::dword(0));
        assert_eq!(backend.get("ProxyServer"), RegState::string("old:8080"));
        assert_eq!(backend.get("ProxyOverride"), RegState::Missing);
        assert_eq!(backend.get("AutoDetect"), RegState::dword(1));
        assert_eq!(backend.notifications.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn apply_refuses_to_override_pac() {
        let backend = MemoryBackend::default();
        backend.set("ProxyEnable", RegState::dword(0));
        backend.set(
            "AutoConfigURL",
            RegState::string("http://pac.example/proxy.pac"),
        );
        let proxy = WindowsSystemProxy::with_backend(&backend);

        let snapshot = proxy.snapshot().unwrap();
        let err = proxy.apply(&config()).unwrap_err();
        assert!(err.message.contains("PAC"));
        assert_eq!(proxy.snapshot().unwrap(), snapshot);
        assert_eq!(backend.notifications.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn restore_unless_modified_accepts_external_values_already_equal_to_original() {
        let backend = MemoryBackend::default();
        backend.set("ProxyEnable", RegState::dword(0));
        backend.set("AutoDetect", RegState::dword(1));
        let proxy = WindowsSystemProxy::with_backend(&backend);
        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&pac_config()).unwrap();

        // Another program resets some values back to what existed before the client applied.
        backend.set("AutoDetect", RegState::dword(1));
        backend.set("ProxyOverride", RegState::Missing);

        let outcome = proxy.restore_unless_modified(&applied, &original).unwrap();
        assert!(!outcome.external_change_kept);
        assert_eq!(proxy.snapshot().unwrap(), original);
        assert_eq!(backend.get("AutoConfigURL"), RegState::Missing);
        assert_eq!(backend.get("ProxyEnable"), RegState::dword(0));
        assert_eq!(backend.get("ProxyServer"), RegState::Missing);
        assert_eq!(backend.get("ProxyOverride"), RegState::Missing);
        assert_eq!(backend.get("AutoDetect"), RegState::dword(1));
    }

    #[test]
    fn restore_unless_modified_keeps_real_external_changes() {
        let backend = MemoryBackend::default();
        backend.set("AutoDetect", RegState::dword(1));
        let proxy = WindowsSystemProxy::with_backend(&backend);
        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&pac_config()).unwrap();

        backend.set("ProxyOverride", RegState::string("external-bypass"));

        let outcome = proxy.restore_unless_modified(&applied, &original).unwrap();
        assert!(outcome.external_change_kept);
        assert_eq!(
            backend.get("ProxyOverride"),
            RegState::string("external-bypass")
        );
        assert_eq!(backend.get("AutoConfigURL"), RegState::Missing);
        assert_eq!(backend.get("ProxyServer"), RegState::Missing);
        assert_eq!(backend.get("ProxyEnable"), RegState::Missing);
        assert_eq!(backend.get("AutoDetect"), RegState::dword(1));
    }

    #[test]
    fn restore_rejects_unexpected_keys() {
        let err = WindowsProxySnapshot::from_core(&SystemProxySnapshot(serde_json::json!({
            "values": {
                "Evil": {"state": "missing"}
            }
        })))
        .unwrap_err();
        assert!(err.message.contains("不受支持"));
    }

    #[test]
    fn apply_rejects_zero_port() {
        let backend = MemoryBackend::default();
        let proxy = WindowsSystemProxy::with_backend(&backend);
        let mut cfg = config();
        cfg.http_port = 0;
        let before = proxy.snapshot().unwrap();
        assert!(proxy.apply(&cfg).is_err());
        assert_eq!(proxy.snapshot().unwrap(), before);
    }

    #[test]
    fn pac_mode_replaces_existing_pac_and_restores_it() {
        let backend = MemoryBackend::default();
        backend.set("ProxyEnable", RegState::dword(1));
        backend.set("ProxyServer", RegState::string("old:8080"));
        backend.set(
            "AutoConfigURL",
            RegState::string("http://corp.example/proxy.pac"),
        );
        backend.set("AutoDetect", RegState::dword(1));
        let proxy = WindowsSystemProxy::with_backend(&backend);

        let original = proxy.snapshot().unwrap();
        let applied = proxy.apply(&pac_config()).unwrap();
        assert_ne!(applied, original);
        assert_eq!(
            backend.get("AutoConfigURL"),
            RegState::string("http://127.0.0.1:45321/proxy.pac")
        );
        assert_eq!(backend.get("ProxyEnable"), RegState::dword(1));
        assert_eq!(
            backend.get("ProxyServer"),
            RegState::string("http=127.0.0.1:1080;https=127.0.0.1:1080")
        );
        assert_eq!(
            backend.get("ProxyOverride"),
            RegState::string("localhost;127.*")
        );
        assert_eq!(backend.get("AutoDetect"), RegState::dword(0));
        assert_eq!(proxy.current().unwrap(), applied);

        proxy.restore(&original).unwrap();
        assert_eq!(proxy.snapshot().unwrap(), original);
        assert_eq!(
            backend.get("AutoConfigURL"),
            RegState::string("http://corp.example/proxy.pac")
        );
        assert_eq!(backend.get("ProxyEnable"), RegState::dword(1));
        assert_eq!(backend.get("AutoDetect"), RegState::dword(1));
        assert_eq!(backend.get("ProxyServer"), RegState::string("old:8080"));
    }

    #[test]
    fn pac_mode_requires_loopback_pac_url() {
        let backend = MemoryBackend::default();
        let proxy = WindowsSystemProxy::with_backend(&backend);
        let mut cfg = pac_config();
        cfg.pac_url = Some("http://evil.example/proxy.pac".to_owned());
        assert!(proxy.apply(&cfg).is_err());
        cfg.pac_url = None;
        assert!(proxy.expected_applied(&cfg).is_err());
        let before = proxy.snapshot().unwrap();
        assert!(proxy.apply(&cfg).is_err());
        assert_eq!(proxy.snapshot().unwrap(), before);
    }
}
