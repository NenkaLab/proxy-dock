//! What the system says about looks: its accent colour (the seed of "Material You" on the desktop), its text size
//! and the fonts there are.

/// A DWORD of the current user's registry.
#[cfg(windows)]
fn registry(key: &str, value: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(key), wide(value));
    let mut data: u32 = 0;
    let mut len = 4u32;
    // SAFETY: valid NUL-terminated strings and a 4-byte buffer for a REG_DWORD
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(data)
}

#[cfg(not(windows))]
fn registry(_: &str, _: &str) -> Option<u32> {
    None
}

/// The Windows accent colour (0xRRGGBB), if there is one.
pub fn system_accent() -> Option<u32> {
    // stored as 0xAABBGGRR
    let c = registry("Software\\Microsoft\\Windows\\DWM", "AccentColor")?;
    Some(((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff))
}

/// Windows' "Text size" (Settings > Accessibility) in percent: 100 … 225.
pub fn text_size() -> u32 {
    registry("Software\\Microsoft\\Accessibility", "TextScaleFactor").unwrap_or(100).clamp(100, 225)
}

/// The names of the font families there are: all, and those of one width (for the log).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fonts {
    pub all: Vec<String>,
    pub mono: Vec<String>,
}

#[cfg(windows)]
pub fn fonts(_: &gpui::TextSystem) -> Fonts {
    use windows_sys::Win32::Graphics::Gdi::{
        DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW,
    };
    unsafe extern "system" fn each(lf: *const LOGFONTW, _tm: *const TEXTMETRICW, _ty: u32, data: isize) -> i32 {
        // SAFETY: `data` is the list given below, alive through the call; `lf` is GDI's
        let (out, lf) = unsafe { (&mut *(data as *mut Vec<(String, bool)>), &*lf) };
        let n = lf.lfFaceName.iter().position(|c| *c == 0).unwrap_or(32);
        let name = String::from_utf16_lossy(&lf.lfFaceName[..n]);
        // (@: the same font for vertical text)
        if !name.starts_with('@') && !name.is_empty() {
            out.push((name, lf.lfPitchAndFamily & 3 == 1));
        }
        1
    }
    let mut found: Vec<(String, bool)> = vec![];
    // SAFETY: the screen's DC, given back; the callback gets a list that outlives the call
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let mut lf: LOGFONTW = std::mem::zeroed();
        lf.lfCharSet = DEFAULT_CHARSET;
        EnumFontFamiliesExW(dc, &lf, Some(each), &mut found as *mut _ as isize, 0);
        ReleaseDC(std::ptr::null_mut(), dc);
    }
    found.sort_by_key(|(n, _)| n.to_lowercase());
    found.dedup_by(|a, b| a.0 == b.0);
    let mono = found.iter().filter(|(_, m)| *m).map(|(n, _)| n.clone()).collect();
    Fonts { all: found.into_iter().map(|(n, _)| n).collect(), mono }
}

#[cfg(not(windows))]
pub fn fonts(text: &gpui::TextSystem) -> Fonts {
    // (a leading dot: the system's own, not to be asked for by name)
    let mut all: Vec<String> = text.all_font_names().into_iter().filter(|n| !n.starts_with('.')).collect();
    all.sort_by_key(|n| n.to_lowercase());
    let one_width = |name: &&String| {
        let id = text.resolve_font(&gpui::font(name.to_string()));
        let wide = |c| text.advance(id, gpui::px(100.), c).map(|s| f32::from(s.width));
        matches!((wide('i'), wide('M')), (Ok(i), Ok(m)) if i > 0.0 && (i - m).abs() < 0.5)
    };
    let mono = all.iter().filter(one_width).cloned().collect();
    Fonts { all, mono }
}
