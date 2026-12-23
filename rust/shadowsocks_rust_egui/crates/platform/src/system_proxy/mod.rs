#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{RealRegistryBackend, RegState, RegistryBackend, WindowsSystemProxy};

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{
    AutoProxySettings, MacosProxyBackend, MacosSystemProxy, NetworksetupBackend, ProxyEndpoint,
    ServiceProxySettings,
};

#[cfg(not(any(windows, target_os = "macos")))]
use ss_client_core::{
    PlatformError, RestoreOutcome, SystemProxy, SystemProxyConfig, SystemProxySnapshot,
};

#[cfg(not(any(windows, target_os = "macos")))]
pub struct UnsupportedSystemProxy;

#[cfg(not(any(windows, target_os = "macos")))]
impl SystemProxy for UnsupportedSystemProxy {
    fn snapshot(&self) -> Result<SystemProxySnapshot, PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统代理"))
    }

    fn expected_applied(
        &self,
        _config: &SystemProxyConfig,
    ) -> Result<SystemProxySnapshot, PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统代理"))
    }

    fn apply(&self, _config: &SystemProxyConfig) -> Result<SystemProxySnapshot, PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统代理"))
    }

    fn restore(&self, _snapshot: &SystemProxySnapshot) -> Result<(), PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统代理"))
    }

    fn current(&self) -> Result<SystemProxySnapshot, PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统代理"))
    }

    fn restore_unless_modified(
        &self,
        _applied: &SystemProxySnapshot,
        _original: &SystemProxySnapshot,
    ) -> Result<RestoreOutcome, PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统代理"))
    }
}
