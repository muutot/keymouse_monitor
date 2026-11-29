use std::ptr::read_unaligned;

use windows_sys::Win32::Foundation::LPARAM;
use windows_sys::Win32::UI::Input::*;

/// Reads raw input data from a `WM_INPUT` message's `lParam`.
///
/// Reads standard mouse/keyboard packets in one system call into an aligned
/// stack buffer. Oversized HID packets are ignored (never registered here).
///
/// # Safety
///
/// `lparam` must be a valid `LPARAM` from a `WM_INPUT` message.
/// The caller must ensure the underlying `RAWINPUT` structure is
/// still valid for the duration of this call.
pub unsafe fn read_raw_input(lparam: LPARAM) -> Option<RAWINPUT> {
    #[repr(C, align(8))]
    struct Buffer([u8; 256]);
    let mut buf = Buffer([0; 256]);
    let mut size = 256u32;
    let written = GetRawInputData(
        lparam as _,
        RID_INPUT,
        buf.0.as_mut_ptr() as _,
        &mut size,
        size_of::<RAWINPUTHEADER>() as u32,
    );
    if written == u32::MAX || (written as usize) < size_of::<RAWINPUTHEADER>() {
        return None;
    }

    Some(read_unaligned(buf.0.as_ptr() as *const RAWINPUT))
}
