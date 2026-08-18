use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use parking_lot::RwLock;

#[cfg(windows)]
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageA, MSG, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

/// Tracks the currently focused application (its executable name) so that
/// every key/click can be attributed to the app it happened in.  This mirrors
/// keyStats' process-PID based attribution: we only record the exe name
/// (e.g. `code.exe`, `chrome.exe`), never the window title or key content.
///
/// On Windows the foreground window is tracked **in real time** via a
/// `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` hook: the cache updates the
/// instant the focused window changes, so there is no attribution lag on a
/// focus switch and almost no CPU cost (the callback only runs on actual
/// switches).  Off Windows we fall back to a light ~1s poll, since no such
/// hook exists.
///
/// Every input event reads the cached foreground window via `current_app()`.
///
/// When the process can't be opened (elevated/UAC/system UI) we fall back to
/// the window class / title for a best-effort label instead of "unknown".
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

    /// Spawn the background tracker.  Uses `Arc<Self>` so the real-time hook
    /// (or the fallback poller) can keep the latest foreground app cached.
    pub fn start_polling(self: &Arc<Self>) {
        // Expose this instance to the (static) WinEvent callback so it can
        // update the shared foreground cache.
        let _ = INSTANCE.set(Arc::clone(self));
        let this = Arc::clone(self);
        thread::spawn(move || {
            // Seed with the current foreground window before tracking starts.
            *this.current.write() = Self::query_foreground_app();
            #[cfg(windows)]
            unsafe {
                let hook = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    std::ptr::null_mut(),
                    Some(foreground_callback),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                if hook.is_null() {
                    // Hook unavailable (unexpected) — degrade to polling.
                    loop {
                        thread::sleep(Duration::from_millis(1000));
                        *this.current.write() = Self::query_foreground_app();
                    }
                }
                // WINEVENT_OUTOFCONTEXT delivers foreground-change events to
                // this thread, which must pump messages.  The callback fires
                // synchronously as messages are retrieved, so a bare pump loop
                // is all we need (no Translate/Dispatch required).
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0) != 0 {
                    // hook subsystem invokes `foreground_callback` here.
                }
                let _ = UnhookWinEvent(hook);
            }
            #[cfg(not(windows))]
            {
                loop {
                    thread::sleep(Duration::from_millis(1000));
                    *this.current.write() = Self::query_foreground_app();
                }
            }
        });
    }

    #[cfg(windows)]
    fn query_foreground_app() -> String {
        use windows_sys::Win32::Foundation::{CloseHandle, HWND};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ, QueryFullProcessImageNameW,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };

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
            // Preferred: resolve the process image name via its PID.
            let handle =
                OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
            if !handle.is_null() {
                let mut buf = [0u16; 1024];
                let mut size: u32 = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
                CloseHandle(handle);
                if ok != 0 && size > 0 {
                    let path = String::from_utf16_lossy(&buf[..size as usize]);
                    if let Some(name) = std::path::Path::new(&path)
                        .file_name()
                        .and_then(|s| s.to_str())
                    {
                        return name.to_string();
                    }
                }
            }
            // Fallback: OpenProcess failed (e.g. elevated process, UAC prompt,
            // desktop / taskbar / start-menu).  Rather than collapsing every
            // such window into "unknown", use the window class (a stable,
            // non-sensitive identifier) for a best-effort label.
            Self::fallback_window_label(hwnd)
        }
    }

    /// Best-effort label for a foreground window whose owning process could not
    /// be opened.  Uses the window class — a constrained, non-sensitive set —
    /// and only falls back to the (usually app-naming) title for generic UWP
    /// host windows whose class carries no useful identity.
    #[cfg(windows)]
    fn fallback_window_label(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetWindowTextW,
        };

        unsafe {
            let mut class = [0u16; 256];
            let class_len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            let class_name = if class_len > 0 {
                String::from_utf16_lossy(&class[..class_len as usize])
            } else {
                String::new()
            };

            // Friendly labels for well-known shell / system windows.
            match class_name.as_str() {
                "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => return "taskbar".to_string(),
                "Progman" | "WorkerW" => return "desktop".to_string(),
                _ => {}
            }

            // UWP / modern-app hosts don't expose a useful class; the window
            // title usually carries the real app name (e.g. "Mail", "Photos").
            if matches!(
                class_name.as_str(),
                "ApplicationFrameWindow"
                    | "Windows.UI.Core.CoreWindow"
                    | "Windows.UI.Xaml.Window"
            ) {
                let mut title = [0u16; 256];
                let title_len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
                if title_len > 0 {
                    let t = String::from_utf16_lossy(&title[..title_len as usize]).trim().to_string();
                    if !t.is_empty() {
                        return t;
                    }
                }
            }

            if class_name.is_empty() {
                Self::unknown().to_string()
            } else {
                class_name
            }
        }
    }


    #[cfg(not(windows))]
    fn query_foreground_app() -> String {
        Self::unknown().to_string()
    }
}

#[cfg(windows)]
static INSTANCE: OnceLock<Arc<AppMonitor>> = OnceLock::new();

/// WinEvent callback for `EVENT_SYSTEM_FOREGROUND`: the focused window just
/// changed, so re-resolve and cache its owning app.  Runs on the hook thread
/// (the one pumping messages in `start_polling`).
#[cfg(windows)]
unsafe extern "system" fn foreground_callback(
    _hhook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: windows_sys::Win32::Foundation::HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if let Some(inst) = INSTANCE.get() {
        *inst.current.write() = AppMonitor::query_foreground_app();
    }
}

impl Default for AppMonitor {
    fn default() -> Self {
        Self::new()
    }
}
