//! The program picker's helpers: a program file's icon as RGBA, and the program a shortcut (.lnk) opens.
//! Windows only; elsewhere there is no icon and a shortcut is not followed.

/// RouteDock.exe's icons besides its own: the number in app/app.rc, and the look in `routedock::icon`, which is the
/// name of the file in app/icons too. The last four are the kinds of a RouteDock file (`setfile::Content::key`).
pub const ICONS: [(i32, &str); 9] = [
    (2, "switch_on"),
    (3, "switch_off"),
    (4, "card_on"),
    (5, "card_off"),
    (6, "routine"),
    (7, "settings"),
    (8, "profile"),
    (9, "snippet"),
    (10, "prefab"),
];

/// The number of an icon in `ICONS` as Windows' shell takes it (negative: not its place in the exe); 0: the program's own.
pub fn icon_number(look: &str) -> i32 {
    ICONS.iter().find(|i| i.1 == look).map_or(0, |i| -i.0)
}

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

/// A COM object of Windows' shell, called through its table (windows-sys has no COM wrappers).
#[cfg(windows)]
type Raw = *mut *const usize;

#[cfg(windows)]
unsafe fn slot<F: Copy>(obj: Raw, n: usize) -> F {
    unsafe { std::mem::transmute_copy(&*(*obj).add(n)) }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Runs `f` with a new IShellLinkW and its IPersistFile. Runs COM on the calling thread, so call it from a thread
/// of its own.
#[cfg(windows)]
fn with_link<T>(f: impl FnOnce(Raw, Raw) -> Option<T>) -> Option<T> {
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::core::GUID;

    unsafe fn release(obj: Raw) {
        if !obj.is_null() {
            unsafe { slot::<unsafe extern "system" fn(Raw) -> u32>(obj, 2)(obj) };
        }
    }
    const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    const IID_SHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const IID_PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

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
            // IUnknown::QueryInterface (0) for IPersistFile
            let mut file: Raw = std::ptr::null_mut();
            let query = slot::<unsafe extern "system" fn(Raw, *const GUID, *mut Raw) -> i32>(link, 0);
            if query(link, &IID_PERSIST_FILE, &mut file) >= 0 && !file.is_null() {
                out = f(link, file);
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

/// IPersistFile::Load (5)
#[cfg(windows)]
fn load_link(file: Raw, lnk: &std::path::Path) -> Option<()> {
    const STGM_READ: u32 = 0;
    let path = wide(&lnk.to_string_lossy());
    let load = unsafe { slot::<unsafe extern "system" fn(Raw, *const u16, u32) -> i32>(file, 5) };
    (unsafe { load(file, path.as_ptr(), STGM_READ) } >= 0).then_some(())
}

/// IPersistFile::Save (6)
#[cfg(windows)]
fn save_link(file: Raw, lnk: &std::path::Path) -> i32 {
    let path = wide(&lnk.to_string_lossy());
    unsafe { slot::<unsafe extern "system" fn(Raw, *const u16, i32) -> i32>(file, 6)(file, path.as_ptr(), 1) }
}

/// IShellLinkW::SetIconLocation (17)
#[cfg(windows)]
fn set_icon(link: Raw, file: &std::path::Path, icon: i32) -> i32 {
    let file = wide(&file.to_string_lossy());
    unsafe { slot::<unsafe extern "system" fn(Raw, *const u16, i32) -> i32>(link, 17)(link, file.as_ptr(), icon) }
}

/// Gives a shortcut the icon `icon` of the program `exe`, and nothing else of it changes. Nothing is done to one that
/// has it already, or that was given an icon from another file. True: it was changed. (On a thread of its own:
/// `with_link`.)
#[cfg(windows)]
pub fn set_shortcut_icon(lnk: &std::path::Path, exe: &std::path::Path, icon: i32) -> bool {
    use windows_sys::Win32::UI::Shell::{SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify};
    let changed = with_link(|link, file| {
        load_link(file, lnk)?;
        let (from, now) = icon_of(link)?;
        if !(from.is_empty() || same_file(&from, exe)) || now == icon {
            return None;
        }
        (set_icon(link, exe, icon) >= 0 && save_link(file, lnk) >= 0).then_some(())
    });
    if changed.is_some() {
        // (the desktop draws it again)
        let path = wide(&lnk.to_string_lossy());
        unsafe { SHChangeNotify(SHCNE_UPDATEITEM as i32, SHCNF_PATHW, path.as_ptr() as _, std::ptr::null()) };
    }
    changed.is_some()
}

/// IShellLinkW::GetIconLocation (16): "" and 0 when it has none of its own
#[cfg(windows)]
fn icon_of(link: Raw) -> Option<(String, i32)> {
    let (mut buf, mut n) = ([0u16; 1024], 0i32);
    let get = unsafe { slot::<unsafe extern "system" fn(Raw, *mut u16, i32, *mut i32) -> i32>(link, 16) };
    (unsafe { get(link, buf.as_mut_ptr(), buf.len() as i32, &mut n) } >= 0).then(|| (text_of(&buf), n))
}

/// The file and number of a shortcut's own icon. (On a thread of its own: `with_link`.)
#[cfg(windows)]
pub fn shortcut_icon(lnk: &std::path::Path) -> Option<(String, i32)> {
    with_link(|link, file| {
        load_link(file, lnk)?;
        icon_of(link)
    })
}

#[cfg(windows)]
pub(crate) fn same_file(a: &str, b: &std::path::Path) -> bool {
    a.to_lowercase() == b.to_string_lossy().to_lowercase()
}

#[cfg(windows)]
fn text_of(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// The file a shortcut (.lnk) points at. (On a thread of its own: `with_link`.)
#[cfg(windows)]
pub fn shortcut_target(lnk: &std::path::Path) -> Option<std::path::PathBuf> {
    type GetPath = unsafe extern "system" fn(Raw, *mut u16, i32, *mut core::ffi::c_void, u32) -> i32;
    with_link(|link, file| {
        load_link(file, lnk)?;
        let mut buf = [0u16; 1024];
        let get = unsafe { slot::<GetPath>(link, 3) };
        let ok = unsafe { get(link, buf.as_mut_ptr(), buf.len() as i32, std::ptr::null_mut(), 0) } >= 0;
        Some(text_of(&buf)).filter(|t| ok && !t.is_empty()).map(Into::into)
    })
}

/// The arguments a shortcut gives to its program. (On a thread of its own: `with_link`.)
#[cfg(windows)]
pub fn shortcut_args(lnk: &std::path::Path) -> Option<String> {
    with_link(|link, file| {
        load_link(file, lnk)?;
        let mut buf = [0u16; 2048];
        let get = unsafe { slot::<unsafe extern "system" fn(Raw, *mut u16, i32) -> i32>(link, 10) };
        (unsafe { get(link, buf.as_mut_ptr(), buf.len() as i32) } >= 0).then(|| text_of(&buf))
    })
}

/// Writes a shortcut to `exe` with `args` and the program's icon `icon`; `note` is shown under the mouse. (On a thread
/// of its own: `with_link`.)
#[cfg(windows)]
pub fn write_shortcut(
    lnk: &std::path::Path,
    exe: &std::path::Path,
    args: &str,
    note: &str,
    icon: i32,
) -> Result<(), String> {
    type Set = unsafe extern "system" fn(Raw, *const u16) -> i32;
    let folder = exe.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let saved = with_link(|link, file| {
        // SetPath (20), SetArguments (11), SetWorkingDirectory (9), SetDescription (7)
        for (n, text) in [(20, &*exe.to_string_lossy()), (11, args), (9, &*folder), (7, note)] {
            let text = wide(text);
            let r = unsafe { slot::<Set>(link, n)(link, text.as_ptr()) };
            if r < 0 {
                return Some(r);
            }
        }
        let r = set_icon(link, exe, icon);
        Some(if r < 0 { r } else { save_link(file, lnk) })
    });
    match saved {
        Some(r) if r >= 0 => Ok(()),
        Some(r) => Err(std::io::Error::from_raw_os_error(r).to_string()),
        None => Err("IShellLink".into()),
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
