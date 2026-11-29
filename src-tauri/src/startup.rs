//! Fail closed on unsupported low-integrity launches. No auto-elevation.
use keymouse_monitor::security::{current_integrity, Integrity};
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
        let title: Vec<u16> = "Keymouse 启动失败".encode_utf16().chain(Some(0)).collect();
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
