use ss_client_core::{Autostart, PlatformError};

#[cfg(windows)]
pub struct WindowsAutostart;

#[cfg(windows)]
impl Autostart for WindowsAutostart {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        use winreg::{RegKey, enums::*};

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            KEY_QUERY_VALUE,
        ) {
            Ok(key) => key,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(PlatformError::new(format!("读取开机启动设置失败: {err}"))),
        };

        match key.get_value::<String, _>("SsClient") {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(PlatformError::new(format!("读取开机启动设置失败: {err}"))),
        }
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), PlatformError> {
        use winreg::{RegKey, enums::*};

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = hkcu
            .open_subkey_with_flags(
                r"Software\Microsoft\Windows\CurrentVersion\Run",
                KEY_QUERY_VALUE | KEY_SET_VALUE,
            )
            .map_err(|err| PlatformError::new(format!("打开开机启动注册表项失败: {err}")))?;

        if enabled {
            let exe = std::env::current_exe()
                .map_err(|err| PlatformError::new(format!("无法定位当前程序路径: {err}")))?;
            let command = format!("\"{}\"", exe.display());
            key.set_value("SsClient", &command)
                .map_err(|err| PlatformError::new(format!("设置开机启动失败: {err}")))
        } else {
            match key.delete_value("SsClient") {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(PlatformError::new(format!("取消开机启动失败: {err}"))),
            }
        }
    }
}

#[cfg(not(windows))]
pub struct UnsupportedAutostart;

#[cfg(not(windows))]
impl Autostart for UnsupportedAutostart {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        Ok(false)
    }

    fn set_enabled(&self, _enabled: bool) -> Result<(), PlatformError> {
        Err(PlatformError::new("当前平台暂不支持开机启动"))
    }
}
