use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::RwLock;

/// Tracks the currently focused application (its executable name) so that
/// every key/click can be attributed to the app it happened in.  This mirrors
/// keyStats' process-PID based attribution: we only record the exe name
/// (e.g. `code.exe`, `chrome.exe`), never the window title or key content.
///
/// The foreground window is polled on a background thread (~1s) rather than
/// queried on every key event, because resolving a process path per keypress
/// would be far too expensive.  `current_app()` is a cheap lock-free-ish read
/// that the input listeners call on each event.
pub struct AppMonitor {
    current: RwLock<String>,
}

impl AppMonitor {
    pub fn new() -> Self {
        AppMonitor {
            current: RwLock::new(Self::unknown().to_string()),
        }
    }

    /// Cheap snapshot of the exe name of the foreground window right now.
    pub fn current_app(&self) -> String {
        self.current.read().clone()
    }

    fn unknown() -> &'static str {
        "unknown"
    }

    /// Spawn the background poller.  Uses `Arc<Self>` so the thread can hold a
    /// clone and keep the latest foreground app cached.
    pub fn start_polling(self: &Arc<Self>) {
        let this = Arc::clone(self);
        thread::spawn(move || {
            loop {
                let app = Self::query_foreground_app();
                *this.current.write() = app;
                thread::sleep(Duration::from_millis(1000));
            }
        });
    }

    #[cfg(windows)]
    fn query_foreground_app() -> String {
        use windows_sys::Win32::Foundation::{CloseHandle, HWND};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ, QueryFullProcessImageNameW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

        unsafe {
            let hwnd: HWND = GetForegroundWindow();
            if hwnd.is_null() {
                return Self::unknown().to_string();
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return Self::unknown().to_string();
            }
            let handle = OpenProcess(
                PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
                0,
                pid,
            );
            if handle.is_null() {
                return Self::unknown().to_string();
            }
            let mut buf = [0u16; 1024];
            let mut size: u32 = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(handle);
            if ok == 0 || size == 0 {
                return Self::unknown().to_string();
            }
            let path = String::from_utf16_lossy(&buf[..size as usize]);
            std::path::Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| Self::unknown().to_string())
        }
    }

    #[cfg(not(windows))]
    fn query_foreground_app() -> String {
        Self::unknown().to_string()
    }
}

impl Default for AppMonitor {
    fn default() -> Self {
        Self::new()
    }
}
