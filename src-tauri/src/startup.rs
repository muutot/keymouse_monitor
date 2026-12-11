//! Fail closed on unsupported low-integrity launches. No auto-elevation.
use flowdesk::security::{current_integrity, Integrity};
pub(crate) fn verify_permissions() -> Result<Integrity, String> {
    let integrity = current_integrity()?;
    integrity.require_desktop_access()?;
    Ok(integrity)
}
pub(crate) fn report_error(error: &str) {
    eprintln!("{error}");
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let message: Vec<u16> = error.encode_utf16().chain(Some(0)).collect();
        let title: Vec<u16> = "FlowDesk 启动失败".encode_utf16().chain(Some(0)).collect();
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
pub(crate) fn diagnostics() -> serde_json::Value {
    let integrity = current_integrity();
    let allowed = integrity.as_ref().is_ok_and(|i| i.desktop_access);
    serde_json::json!({
        "desktop_access": allowed,
        "integrity": integrity.as_ref().ok(),
        "permission_error": integrity.as_ref().err().cloned().or_else(|| integrity.as_ref().ok().and_then(|i| i.require_desktop_access().err())),
        "executable": std::env::current_exe().ok(),
        "data_dir": std::env::current_exe().ok().and_then(|p| p.parent().map(|d|d.to_path_buf())),
        "db_dir": std::env::current_exe().ok().and_then(|p| p.parent().map(|d|d.join("db"))),
        "action": if allowed { "可正常启动；如保存仍失败，请检查数据库所在目录写权限。" } else { "先将 exe 复制到普通目录，再从普通终端启动；来源目录的 Low 标签也会导致降权。没有自动提权。" },
    })
}

/// Boot entries always start in tray mode: a login must not flash a window,
/// and the collector only needs the tray until the user opens a surface.
pub(crate) fn autostart_command(exe: &std::path::Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

#[cfg(windows)]
mod autostart {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    };
    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE_NAME: &str = "FlowDesk";
    const LEGACY_VALUE_NAMES: [&str; 2] = ["InputDesktop", "Keymouse"];

    fn read_value_name(name: &str) -> Result<Option<String>, String> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(name);
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            // A missing Run key or value simply means autostart is off.
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            return Err(format!("读取自启动注册表失败（错误码 {status}）"));
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(Some(String::from_utf16_lossy(&buf[..len])))
    }

    fn to_wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub(super) fn enabled() -> Result<bool, String> {
        for name in std::iter::once(VALUE_NAME).chain(LEGACY_VALUE_NAMES) {
            if read_value_name(name)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn set(on: bool) -> Result<(), String> {
        if !on {
            let subkey = to_wide(RUN_SUBKEY);
            let mut hkey: HKEY = std::ptr::null_mut();
            let status = unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey)
            };
            if status != 0 {
                // Nothing registered (or the key is gone) is already "off".
                return if status == ERROR_FILE_NOT_FOUND {
                    Ok(())
                } else {
                    Err(format!("打开自启动注册表失败（错误码 {status}）"))
                };
            }
            for name in std::iter::once(VALUE_NAME).chain(LEGACY_VALUE_NAMES) {
                let name = to_wide(name);
                let status = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
                if status != 0 && status != ERROR_FILE_NOT_FOUND {
                    unsafe { RegCloseKey(hkey) };
                    return Err(format!("删除自启动注册表失败（错误码 {status}）"));
                }
            }
            unsafe { RegCloseKey(hkey) };
            return Ok(());
        }
        let exe = std::env::current_exe().map_err(|e| format!("无法定位程序：{e}"))?;
        let data = to_wide(&super::autostart_command(&exe));
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(format!("打开自启动注册表失败（错误码 {status}）"));
        }
        let status = unsafe {
            RegSetValueExW(
                hkey,
                name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast::<u8>(),
                (data.len() * 2) as u32,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if status != 0 {
            return Err(format!("写入自启动注册表失败（错误码 {status}）"));
        }
        Ok(())
    }

    const ERROR_FILE_NOT_FOUND: u32 = 2;
}

#[cfg(windows)]
pub(crate) fn autostart_enabled() -> Result<bool, String> {
    autostart::enabled()
}

#[cfg(windows)]
pub(crate) fn set_autostart(enabled: bool) -> Result<(), String> {
    autostart::set(enabled)
}

#[cfg(not(windows))]
pub(crate) fn autostart_enabled() -> Result<bool, String> {
    Ok(false)
}

#[cfg(not(windows))]
pub(crate) fn set_autostart(_enabled: bool) -> Result<(), String> {
    Err("开机自启动目前仅支持 Windows".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn autostart_entry_quotes_the_executable_and_boots_into_tray_mode() {
        let command = super::autostart_command(std::path::Path::new(
            "C:\\Program Files\\InputDesktop\\flowdesk-desktop.exe",
        ));
        assert_eq!(
            command,
            "\"C:\\Program Files\\InputDesktop\\flowdesk-desktop.exe\" --tray"
        );
    }
}
