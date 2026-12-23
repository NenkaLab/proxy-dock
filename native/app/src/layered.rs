//! What the windows drawn by the CPU share (the tray menu, the update's window): a picture shown in a layered window,
//! and the user's settings they follow.

use std::ptr::null_mut;

use tiny_skia::Pixmap;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
};

/// a number of the current user's registry
pub fn registry(key: &str, name: &str) -> Option<u32> {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, name) = (wide(key), wide(name));
    let (mut value, mut size) = (0u32, 4u32);
    let out = (&mut value as *mut u32).cast();
    // SAFETY: strings that end, and room for the 4 bytes asked for
    let rc = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, null_mut(), out, &mut size)
    };
    (rc == 0).then_some(value)
}

/// Windows "app mode" is dark (Settings > Personalization > Colors)
pub fn apps_dark() -> bool {
    registry(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(0)
}

/// a 32-bit bitmap's header, from the top down
pub fn header(w: i32, h: i32) -> BITMAPINFO {
    // SAFETY: plain numbers
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    (info.bmiHeader.biWidth, info.bmiHeader.biHeight) = (w, -h);
    (info.bmiHeader.biPlanes, info.bmiHeader.biBitCount) = (1, 32);
    info.bmiHeader.biCompression = BI_RGB;
    info
}

/// Shows the picture in the layered window, as big as the picture is; `alpha`: how much of all of it (255: all).
///
/// # Safety
/// `hwnd` is a window of this process, or none any more.
pub unsafe fn show(hwnd: HWND, map: &Pixmap, alpha: u8) {
    let (w, h) = (map.width() as i32, map.height() as i32);
    // SAFETY: the bitmap is written while it is there, as many bytes as it was made with
    unsafe {
        let screen = GetDC(null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut bits = null_mut();
        let dib = CreateDIBSection(mem, &header(w, h), DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !dib.is_null() && !bits.is_null() {
            let to = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            for (d, s) in to.as_chunks_mut::<4>().0.iter_mut().zip(map.data().as_chunks::<4>().0) {
                *d = [s[2], s[1], s[0], s[3]];
            }
            let old = SelectObject(mem, dib);
            let (size, from) = (SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(hwnd, screen, null_mut(), &size, mem, &from, 0, &blend, ULW_ALPHA);
            SelectObject(mem, old);
            DeleteObject(dib);
        }
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
    }
}
