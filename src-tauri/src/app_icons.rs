//! Resolve display icons for foreground apps by extracting the executable's
//! shell icon and encoding it as a PNG data URL. Only currently-running
//! processes can be resolved: the database stores exe basenames, never full
//! paths (reading or persisting paths would widen the privacy surface). Apps
//! that are not running, or whose icon extraction fails, return None and the
//! frontend keeps its letter avatar.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Mutex, OnceLock};

/// Extracted icons are displayed at 26 CSS px; 48 device px keeps them crisp
/// on 2x displays without extracting the (much larger) 256px variant.
const ICON_SIZE: i32 = 48;

/// Cache per exe name (lowercased). Only successful resolutions are cached:
/// a miss almost always means the process was not running yet, and freezing
/// that miss would leave the app iconless until the next Keymouse restart.
static ICON_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, String>> {
    ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// PNG data URL for `app`'s icon, or None when unavailable. Failures are NOT
/// cached: the next report refresh (focus/visibility change) retries, so an
/// app launched later picks up its icon without restarting Keymouse.
pub fn resolve(app: &str) -> Option<String> {
    if app.is_empty() {
        return None;
    }
    let key = app.to_ascii_lowercase();
    if let Some(hit) = cache().lock().unwrap().get(&key).cloned() {
        return Some(hit);
    }
    let resolved = resolve_uncached(&key);
    if let Some(url) = &resolved {
        cache().lock().unwrap().insert(key, url.clone());
    }
    resolved
}

fn resolve_uncached(exe_name: &str) -> Option<String> {
    let path = find_running_process_path(exe_name)?;
    extract_icon_data_url(&path)
}

/// Enumerate running processes and return the full image path of the first
/// process whose executable name matches `exe_name` case-insensitively.
fn find_running_process_path(exe_name: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found: Option<String> = None;
    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let name = String::from_utf16_lossy(&entry.szExeFile);
                let name = name.trim_end_matches('\0');
                if name.eq_ignore_ascii_case(exe_name) {
                    if let Some(path) = query_image_path(entry.th32ProcessID) {
                        found = Some(path);
                        break;
                    }
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    found
}

/// Query the full image path of a process. `PROCESS_QUERY_LIMITED_INFORMATION`
/// is enough for QueryFullProcessImageNameW and does not fail for elevated
/// processes, so UWP/terminal-admin windows still resolve.
unsafe fn query_image_path(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut size = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
    CloseHandle(handle);
    if ok != 0 && size > 0 {
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    } else {
        None
    }
}

/// Extract the executable's shell icon at ICON_SIZE and encode it as a PNG
/// data URL (`data:image/png;base64,...`) ready for <img src>.
fn extract_icon_data_url(exe_path: &str) -> Option<String> {
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetDC, ReleaseDC, BITMAPINFO,
        BITMAPINFOHEADER, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::UI::Shell::SHDefExtractIconW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

    let wide: Vec<u16> = exe_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hicon: HICON = std::ptr::null_mut();
    let ok = unsafe {
        SHDefExtractIconW(
            wide.as_ptr(),
            0,
            0,
            &mut hicon,
            std::ptr::null_mut(),
            ICON_SIZE as u32,
        )
    };
    if ok != 0 || hicon.is_null() {
        return None;
    }
    let result = (|| {
        let mut info: ICONINFO = unsafe { std::mem::zeroed() };
        if unsafe { GetIconInfo(hicon, &mut info) } == 0 {
            return None;
        }
        let drop_bitmaps = || unsafe {
            if !info.hbmColor.is_null() {
                DeleteObject(info.hbmColor);
            }
            if !info.hbmMask.is_null() {
                DeleteObject(info.hbmMask);
            }
        };
        // Monochrome icons have no color bitmap; nothing useful to show.
        if info.hbmColor.is_null() {
            drop_bitmaps();
            return None;
        }
        // Read the color bitmap as 32-bit top-down BGRA.
        let hdc_screen = unsafe { GetDC(std::ptr::null_mut()) };
        let hdc = unsafe { CreateCompatibleDC(hdc_screen) };
        let mut pixels = vec![0u8; (ICON_SIZE * ICON_SIZE * 4) as usize];
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ICON_SIZE,
                biHeight: -ICON_SIZE, // negative = top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0, // BI_RGB
                ..unsafe { std::mem::zeroed() }
            },
            ..unsafe { std::mem::zeroed() }
        };
        let got = unsafe {
            GetDIBits(
                hdc,
                info.hbmColor,
                0,
                ICON_SIZE as u32,
                pixels.as_mut_ptr().cast(),
                &mut bi,
                DIB_RGB_COLORS,
            )
        };
        unsafe {
            DeleteDC(hdc);
            ReleaseDC(std::ptr::null_mut(), hdc_screen);
        }
        drop_bitmaps();
        if got == 0 {
            return None;
        }
        // GDI delivers BGRA; PNG wants RGBA.
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        encode_png_data_url(&pixels, ICON_SIZE as u32, ICON_SIZE as u32)
    })();
    unsafe { DestroyIcon(hicon) };
    result
}

fn encode_png_data_url(rgba: &[u8], width: u32, height: u32) -> Option<String> {
    use base64::Engine;
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    let mut png = Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png.into_inner())
    ))
}
