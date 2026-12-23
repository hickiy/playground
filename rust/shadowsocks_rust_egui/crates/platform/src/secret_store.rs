use ss_client_core::{PlatformError, SecretStore};
use uuid::Uuid;

#[cfg(any(windows, target_os = "macos"))]
pub struct KeyringSecretStore {
    service: String,
}

#[cfg(any(windows, target_os = "macos"))]
impl KeyringSecretStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn account(profile_id: Uuid) -> String {
        format!("profile-{profile_id}")
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl SecretStore for KeyringSecretStore {
    fn set(&self, profile_id: Uuid, secret: &str) -> Result<(), PlatformError> {
        let entry = keyring::Entry::new(&self.service, &Self::account(profile_id))
            .map_err(|err| PlatformError::new(format!("无法打开系统凭据库: {err}")))?;
        entry
            .set_password(secret)
            .map_err(|err| PlatformError::new(format!("保存节点密码到系统凭据库失败: {err}")))
    }

    fn get(&self, profile_id: Uuid) -> Result<Option<String>, PlatformError> {
        let entry = keyring::Entry::new(&self.service, &Self::account(profile_id))
            .map_err(|err| PlatformError::new(format!("无法打开系统凭据库: {err}")))?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(PlatformError::new(format!("读取节点密码失败: {err}"))),
        }
    }

    fn delete(&self, profile_id: Uuid) -> Result<(), PlatformError> {
        let entry = keyring::Entry::new(&self.service, &Self::account(profile_id))
            .map_err(|err| PlatformError::new(format!("无法打开系统凭据库: {err}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(PlatformError::new(format!("删除节点密码失败: {err}"))),
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct UnsupportedSecretStore;

#[cfg(not(any(windows, target_os = "macos")))]
impl SecretStore for UnsupportedSecretStore {
    fn set(&self, _profile_id: Uuid, _secret: &str) -> Result<(), PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统凭据库"))
    }

    fn get(&self, _profile_id: Uuid) -> Result<Option<String>, PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统凭据库"))
    }

    fn delete(&self, _profile_id: Uuid) -> Result<(), PlatformError> {
        Err(PlatformError::new("当前平台暂不支持系统凭据库"))
    }
}
