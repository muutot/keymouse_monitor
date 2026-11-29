//! Read-only startup permission check. Never elevates or changes an ACL.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Integrity {
    pub rid: u32,
    pub label: &'static str,
    pub desktop_access: bool,
}
impl Integrity {
    pub fn from_rid(rid: u32) -> Self {
        Self {
            rid,
            label: match rid {
                0..=0xfff => "untrusted",
                0x1000..=0x1fff => "low",
                0x2000..=0x2fff => "medium",
                0x3000..=0x3fff => "high",
                _ => "system",
            },
            desktop_access: rid >= 0x2000,
        }
    }
    pub fn require_desktop_access(&self) -> Result<(), String> {
        if self.desktop_access {
            return Ok(());
        }
        Err(format!("Keymouse 当前运行权限为 {}（低完整性）。Windows 会阻止键盘监听、数据库写入及托盘注册。请先备份旧进程中的数据，再将 exe 复制到普通目录（例如下载目录）后从普通终端启动。若 exe 或其来源目录继承了 Low 标签，单纯换终端仍会以低完整性运行。程序不会自动提权或修改文件权限。", self.label))
    }
}
#[cfg(windows)]
pub fn current_integrity() -> Result<Integrity, String> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
            TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(format!(
                "读取进程权限失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        // Pointer-aligned storage for the variable-sized TOKEN_MANDATORY_LABEL.
        let result = (|| {
            let mut size = 0;
            GetTokenInformation(
                token,
                TokenIntegrityLevel,
                std::ptr::null_mut(),
                0,
                &mut size,
            );
            if size < std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
                return Err("读取进程完整性标签失败".into());
            }
            let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(
                token,
                TokenIntegrityLevel,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            ) == 0
            {
                return Err(format!(
                    "读取进程完整性标签失败：{}",
                    std::io::Error::last_os_error()
                ));
            }
            let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
            let count = GetSidSubAuthorityCount(label.Label.Sid);
            if count.is_null() || *count == 0 {
                return Err("进程完整性 SID 无效".into());
            }
            let rid = GetSidSubAuthority(label.Label.Sid, u32::from(*count - 1));
            if rid.is_null() {
                return Err("进程完整性 RID 无效".into());
            }
            Ok(Integrity::from_rid(*rid))
        })();
        CloseHandle(token);
        result
    }
}
#[cfg(not(windows))]
pub fn current_integrity() -> Result<Integrity, String> {
    Ok(Integrity::from_rid(0x2000))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sandbox_permissions_fail_before_capture_or_database_start() {
        for rid in [0, 0x1000, 0x1fff] {
            assert!(Integrity::from_rid(rid)
                .require_desktop_access()
                .unwrap_err()
                .contains("不会自动提权"));
        }
        for rid in [0x2000, 0x2100, 0x3000, 0x4000] {
            assert!(Integrity::from_rid(rid).require_desktop_access().is_ok());
        }
    }
    #[test]
    fn reads_real_process_integrity_without_mutation() {
        let integrity = current_integrity().unwrap();
        assert_eq!(integrity.desktop_access, integrity.rid >= 0x2000);
    }
}
