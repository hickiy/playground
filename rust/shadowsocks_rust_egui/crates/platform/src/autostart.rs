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

#[cfg(target_os = "macos")]
const LAUNCH_AGENT_LABEL: &str = "com.ss-client.app";

#[cfg(target_os = "macos")]
pub struct MacosAutostart {
    plist_path: Option<std::path::PathBuf>,
}

#[cfg(target_os = "macos")]
impl MacosAutostart {
    pub fn new() -> Self {
        Self { plist_path: None }
    }

    #[cfg(test)]
    fn with_plist_path(plist_path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            plist_path: Some(plist_path.into()),
        }
    }

    fn plist_path(&self) -> Result<std::path::PathBuf, PlatformError> {
        if let Some(path) = &self.plist_path {
            return Ok(path.clone());
        }
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .ok_or_else(|| PlatformError::new("无法定位用户主目录"))?;
        Ok(std::path::PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist")))
    }
}

#[cfg(target_os = "macos")]
impl Default for MacosAutostart {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "macos")]
fn render_plist(executable: &std::path::Path) -> String {
    let executable = xml_escape(&executable.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
    <key>Label</key>\n\
    <string>{LAUNCH_AGENT_LABEL}</string>\n\
    <key>ProgramArguments</key>\n\
    <array>\n\
        <string>{executable}</string>\n\
    </array>\n\
    <key>RunAtLoad</key>\n\
    <true/>\n\
</dict>\n\
</plist>\n"
    )
}

#[cfg(target_os = "macos")]
impl Autostart for MacosAutostart {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        Ok(self.plist_path()?.exists())
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), PlatformError> {
        let path = self.plist_path()?;
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|err| PlatformError::new(format!("无法定位当前程序路径: {err}")))?;
            ss_client_core::write_atomic(&path, render_plist(&exe).as_bytes())
                .map_err(|err| PlatformError::new(format!("设置开机启动失败: {err}")))
        } else {
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(PlatformError::new(format!("取消开机启动失败: {err}"))),
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub struct UnsupportedAutostart;

#[cfg(not(any(windows, target_os = "macos")))]
impl Autostart for UnsupportedAutostart {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        Ok(false)
    }

    fn set_enabled(&self, _enabled: bool) -> Result<(), PlatformError> {
        Err(PlatformError::new("当前平台暂不支持开机启动"))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn launch_agent_plist_round_trips() {
        let dir = tempdir().unwrap();
        let path = dir
            .path()
            .join("LaunchAgents")
            .join("com.ss-client.app.plist");
        let autostart = MacosAutostart::with_plist_path(&path);

        assert!(!autostart.is_enabled().unwrap());
        autostart.set_enabled(true).unwrap();
        assert!(autostart.is_enabled().unwrap());
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("<key>Label</key>"));
        assert!(content.contains("<string>com.ss-client.app</string>"));
        assert!(content.contains("<key>RunAtLoad</key>"));
        assert!(
            content.contains(
                &std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .replace('&', "&amp;")
            )
        );

        autostart.set_enabled(false).unwrap();
        assert!(!autostart.is_enabled().unwrap());
        assert!(!path.exists());
        autostart.set_enabled(false).unwrap();
    }

    #[test]
    fn plist_escapes_executable_path() {
        let content = render_plist(std::path::Path::new("/Applications/A & B <x>/ss-client"));
        assert!(content.contains("/Applications/A &amp; B &lt;x&gt;/ss-client"));
    }
}
