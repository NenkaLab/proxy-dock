//! The program picker's helpers: a program file's icon as RGBA, and the program a shortcut (.lnk) opens.
//! Windows only; elsewhere there is no icon and a shortcut is not followed.

/// The icon of the program file at `path`, about `size` px square: (width, height, RGBA with straight alpha)
#[cfg(windows)]
pub fn exe_icon(path: &str, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetDIBits, GetObjectW, HBITMAP,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW,
    };

    if path.is_empty() {
        return None;
    }
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    // PrivateExtractIconsW wants a MAX_PATH buffer
    wide.resize(wide.len().max(260) + 1, 0);
    let mut icon: HICON = std::ptr::null_mut();
    let mut id = 0u32;
    let n = unsafe { PrivateExtractIconsW(wide.as_ptr(), 0, size as i32, size as i32, &mut icon, &mut id, 1, 0) };
    if n == 0 || n == u32::MAX || icon.is_null() {
        return None;
    }
    // a bitmap's pixels, top-down BGRA
    let read = |dc, bmp: HBITMAP| -> Option<(u32, u32, Vec<u8>)> {
        let mut info: BITMAP = unsafe { std::mem::zeroed() };
        if unsafe { GetObjectW(bmp, std::mem::size_of::<BITMAP>() as i32, &mut info as *mut BITMAP as _) } == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth.max(0) as u32, info.bmHeight.max(0) as u32);
        if w == 0 || h == 0 {
            return None;
        }
        let mut bi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..unsafe { std::mem::zeroed() }
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let got = unsafe { GetDIBits(dc, bmp, 0, h, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS) };
        (got != 0).then_some((w, h, px))
    };
    let mut ii: ICONINFO = unsafe { std::mem::zeroed() };
    let mut out = None;
    if unsafe { GetIconInfo(icon, &mut ii) } != 0 {
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if !ii.hbmColor.is_null()
            && let Some((w, h, mut px)) = read(dc, ii.hbmColor)
        {
            if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                // an old icon without alpha: its mask says what is transparent (white = see-through)
                let mask = read(dc, ii.hbmMask).filter(|(mw, mh, _)| *mw == w && *mh >= h);
                for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    p[3] = match &mask {
                        Some((_, _, m)) if m[i * 4] != 0 => 0,
                        _ => 255,
                    };
                }
            }
            for p in px.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            out = Some((w, h, px));
        }
        unsafe {
            DeleteDC(dc);
            if !ii.hbmColor.is_null() {
                DeleteObject(ii.hbmColor);
            }
            if !ii.hbmMask.is_null() {
                DeleteObject(ii.hbmMask);
            }
        }
    }
    unsafe { DestroyIcon(icon) };
    out
}

#[cfg(not(windows))]
pub fn exe_icon(_path: &str, _size: u32) -> Option<(u32, u32, Vec<u8>)> {
    None
}

/// The file a shortcut (.lnk) points at, through Windows' IShellLink (called through its COM table: windows-sys
/// has no COM wrappers). Runs COM on the calling thread, so call it from a thread of its own.
#[cfg(windows)]
pub fn shortcut_target(lnk: &std::path::Path) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::core::GUID;

    type Raw = *mut *const usize;
    unsafe fn slot<F: Copy>(obj: Raw, n: usize) -> F {
        unsafe { std::mem::transmute_copy(&*(*obj).add(n)) }
    }
    unsafe fn release(obj: Raw) {
        if !obj.is_null() {
            unsafe { slot::<unsafe extern "system" fn(Raw) -> u32>(obj, 2)(obj) };
        }
    }
    const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    const IID_SHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const IID_PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
    const STGM_READ: u32 = 0;

    let wide: Vec<u16> = lnk.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    unsafe {
        let init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut out = None;
        let mut link: Raw = std::ptr::null_mut();
        if CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_SHELL_LINK_W,
            &mut link as *mut Raw as _,
        ) >= 0
            && !link.is_null()
        {
            // IUnknown::QueryInterface (0) for IPersistFile, then its Load (5); IShellLinkW::GetPath (3)
            let mut file: Raw = std::ptr::null_mut();
            if slot::<unsafe extern "system" fn(Raw, *const GUID, *mut Raw) -> i32>(link, 0)(
                link,
                &IID_PERSIST_FILE,
                &mut file,
            ) >= 0
                && !file.is_null()
            {
                if slot::<unsafe extern "system" fn(Raw, *const u16, u32) -> i32>(file, 5)(
                    file,
                    wide.as_ptr(),
                    STGM_READ,
                ) >= 0
                {
                    let mut buf = [0u16; 1024];
                    if slot::<unsafe extern "system" fn(Raw, *mut u16, i32, *mut core::ffi::c_void, u32) -> i32>(
                        link, 3,
                    )(link, buf.as_mut_ptr(), buf.len() as i32, std::ptr::null_mut(), 0)
                        >= 0
                    {
                        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                        if len > 0 {
                            out = Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                        }
                    }
                }
                release(file);
            }
            release(link);
        }
        if init >= 0 {
            CoUninitialize();
        }
        out
    }
}

#[cfg(not(windows))]
pub fn shortcut_target(_lnk: &std::path::Path) -> Option<std::path::PathBuf> {
    None
}

/// The program file a dropped or chosen file stands for: a program file itself, or the program a shortcut opens
/// (None: neither)
pub fn program_of(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let target = if ext == "lnk" { shortcut_target(path)? } else { path.to_path_buf() };
    let ext = target.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if cfg!(windows) { (ext == "exe").then_some(target) } else { target.is_file().then_some(target) }
}
