#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{RealRegistryBackend, RegState, RegistryBackend, WindowsSystemProxy};

#[cfg(not(windows))]
use ss_client_core::{
    PlatformError, RestoreOutcome, SystemProxy, SystemProxyConfig, SystemProxySnapshot,
};

#[cfg(not(windows))]
pub struct UnsupportedSystemProxy;

#[cfg(not(windows))]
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
