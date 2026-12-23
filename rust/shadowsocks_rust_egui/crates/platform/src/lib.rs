pub mod autostart;
pub mod secret_store;
pub mod single_instance;
pub mod system_proxy;

use std::sync::Arc;

use ss_client_core::{Autostart, PlatformCapabilities, SecretStore, SystemProxy};

pub fn capabilities() -> PlatformCapabilities {
    #[cfg(any(windows, target_os = "macos"))]
    {
        PlatformCapabilities {
            system_proxy: true,
            autostart: true,
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        PlatformCapabilities {
            system_proxy: false,
            autostart: false,
        }
    }
}

pub fn default_system_proxy() -> Arc<dyn SystemProxy> {
    #[cfg(windows)]
    {
        Arc::new(system_proxy::WindowsSystemProxy::new())
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(system_proxy::MacosSystemProxy::new())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Arc::new(system_proxy::UnsupportedSystemProxy)
    }
}

pub fn default_secret_store() -> Arc<dyn SecretStore> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        Arc::new(secret_store::KeyringSecretStore::new("ss-client"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Arc::new(secret_store::UnsupportedSecretStore)
    }
}

pub fn default_autostart() -> Arc<dyn Autostart> {
    #[cfg(windows)]
    {
        Arc::new(autostart::WindowsAutostart)
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(autostart::MacosAutostart::new())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Arc::new(autostart::UnsupportedAutostart)
    }
}
