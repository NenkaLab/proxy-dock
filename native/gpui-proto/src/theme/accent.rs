//! The system accent colour, as the seed of "Material You" on the desktop.

/// The Windows accent colour (0xRRGGBB), if there is one.
#[cfg(windows)]
pub fn system_accent() -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide("Software\\Microsoft\\Windows\\DWM"), wide("AccentColor"));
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
    // stored as 0xAABBGGRR
    (rc == 0).then_some(((data & 0xff) << 16) | (data & 0xff00) | ((data >> 16) & 0xff))
}

#[cfg(not(windows))]
pub fn system_accent() -> Option<u32> {
    None
}
