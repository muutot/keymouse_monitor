use std::mem;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, atomic::AtomicUsize, OnceLock};
use std::thread;

use parking_lot::RwLock;
use rdev::{Button, EventType};
use tokio::sync::watch;
#[allow(clippy::wildcard_imports)]
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};

use crate::{
    tinfo, terror, data::MonitorData, listener::{common, keyboard},
    app_monitor::AppMonitor,
};

extern "system" {
    fn CallNextHookEx(hhk: HHOOK, code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn GetMessageA(msg: *mut MSG, hwnd: *mut std::ffi::c_void, msgfiltermin: u32, msgfiltermax: u32) -> i32;
}

// Hook handles are swapped only from the listener thread that installed them
// (the same thread the LL hooks invoke callbacks on); AtomicPtr keeps the
// Rust side free of `static mut` UB.
static KEYBOARD_HOOK: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
static MOUSE_HOOK: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());

static CB: OnceLock<common::CallbackData> = OnceLock::new();

unsafe extern "system" fn hook_callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        if let Some(et) = msg_to_event(wparam, lparam) {
            if let Some(cb) = CB.get() {
                common::process_event(&et, cb);
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

unsafe fn msg_to_event(wparam: WPARAM, lparam: LPARAM) -> Option<EventType> {
    let msg = wparam as u32;
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let key = keyboard::vk_to_key_with_ext(kb.vkCode, kb.flags & LLKHF_EXTENDED != 0);
            Some(EventType::KeyPress(key))
        }
        WM_KEYUP | WM_SYSKEYUP => {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let key = keyboard::vk_to_key_with_ext(kb.vkCode, kb.flags & LLKHF_EXTENDED != 0);
            Some(EventType::KeyRelease(key))
        }
        WM_LBUTTONDOWN => Some(EventType::ButtonPress(Button::Left)),
        WM_LBUTTONUP => Some(EventType::ButtonRelease(Button::Left)),
        WM_RBUTTONDOWN => Some(EventType::ButtonPress(Button::Right)),
        WM_RBUTTONUP => Some(EventType::ButtonRelease(Button::Right)),
        WM_MBUTTONDOWN => Some(EventType::ButtonPress(Button::Middle)),
        WM_MBUTTONUP => Some(EventType::ButtonRelease(Button::Middle)),
        WM_XBUTTONDOWN => {
            let mouse = &*(lparam as *const MSLLHOOKSTRUCT);
            let code = (mouse.mouseData >> 16) as u8;
            Some(EventType::ButtonPress(Button::Unknown(code)))
        }
        WM_XBUTTONUP => {
            let mouse = &*(lparam as *const MSLLHOOKSTRUCT);
            let code = (mouse.mouseData >> 16) as u8;
            Some(EventType::ButtonRelease(Button::Unknown(code)))
        }
        WM_MOUSEMOVE => None,
        WM_MOUSEWHEEL => {
            let mouse = &*(lparam as *const MSLLHOOKSTRUCT);
            let delta = (mouse.mouseData >> 16) as i16;
            Some(EventType::Wheel { delta_x: 0, delta_y: (delta / 120) as i64 })
        }
        WM_MOUSEHWHEEL => {
            let mouse = &*(lparam as *const MSLLHOOKSTRUCT);
            let delta = (mouse.mouseData >> 16) as i16;
            Some(EventType::Wheel { delta_x: (delta / 120) as i64, delta_y: 0 })
        }
        _ => None,
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_POWERBROADCAST {
        let event = wparam as u32;
        if event == PBT_APMRESUMEAUTOMATIC
            || event == PBT_APMRESUMESUSPEND
            || event == PBT_APMRESUMECRITICAL
        {
            // The system just woke up: low-level hooks are dead, re-arm them.
            rearm_hooks();
            return 0;
        }
        return DefWindowProcA(hwnd, msg, wparam, lparam);
    }
    DefWindowProcA(hwnd, msg, wparam, lparam)
}

/// Re-install the keyboard and mouse hooks. Called once at startup and again
/// on every system resume, where low-level input hooks stop firing.
unsafe fn rearm_hooks() {
    let old_kb = KEYBOARD_HOOK.swap(null_mut(), Ordering::AcqRel);
    if !old_kb.is_null() {
        UnhookWindowsHookEx(old_kb);
    }
    let old_mouse = MOUSE_HOOK.swap(null_mut(), Ordering::AcqRel);
    if !old_mouse.is_null() {
        UnhookWindowsHookEx(old_mouse);
    }
    let kb = SetWindowsHookExA(WH_KEYBOARD_LL, Some(hook_callback), null_mut(), 0);
    KEYBOARD_HOOK.store(kb, Ordering::Release);
    let mouse = SetWindowsHookExA(WH_MOUSE_LL, Some(hook_callback), null_mut(), 0);
    MOUSE_HOOK.store(mouse, Ordering::Release);
    tinfo!("native", "Input hooks armed.");
}

pub fn start(
    data: Arc<RwLock<MonitorData>>,
    change_tx: watch::Sender<()>,
    client_count: Arc<AtomicUsize>,
    app_monitor: Arc<AppMonitor>,
) {
    thread::spawn(move || {
        unsafe {
            let _ = CB.set(common::CallbackData { data, change_tx, client_count, app_monitor });

            // Build an invisible message window so we can receive
            // WM_POWERBROADCAST and re-arm hooks after system resume.
            let instance = null_mut();
            let class_name = b"KeyMouseNativeWnd\0";
            let wc = WNDCLASSEXA {
                cbSize: std::mem::size_of::<WNDCLASSEXA>() as u32,
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null_mut(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };
            if RegisterClassExA(&wc) == 0 {
                terror!("native", "Failed to register window class");
                return;
            }
            let hwnd = CreateWindowExA(
                0,
                class_name.as_ptr(),
                null_mut(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null_mut(),
            );
            if hwnd.is_null() {
                terror!("native", "Failed to create message window");
                return;
            }

            rearm_hooks();

            let mut msg = mem::zeroed();
            while GetMessageA(&mut msg, null_mut(), 0, 0) != 0 {
                TranslateMessage(&msg);
                DispatchMessageA(&msg);
            }
        }
    });

    tinfo!("native", "Native Windows listener started.");
}
