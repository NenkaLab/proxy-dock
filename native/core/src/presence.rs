//! Whether the user is at the computer, for the app lock: how long since the last key or mouse input anywhere
//! (Windows `GetLastInputInfo`, macOS `CGEventSourceSecondsSinceLastEventType`; not known on Linux, where the lock
//! counts the time since the window was last used) and whether the OS session is locked (Windows: the input desktop
//! is the sign-in one; Linux: logind's `LockedHint`; macOS: the session's `CGSSessionScreenIsLocked`).

/// seconds since the last keyboard or mouse input in this session (None = not known here)
pub fn idle_seconds() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetTickCount;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return None;
        }
        // (both wrap every 49.7 days: the difference still holds)
        Some(u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime)) / 1000)
    }
    #[cfg(target_os = "macos")]
    {
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
        }
        // kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType
        let s = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
        (s.is_finite() && s >= 0.0).then_some(s as u64)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

/// whether the OS session is locked now (None = not known here)
pub fn screen_locked() -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop};
        // (while the session is locked the input desktop is Winlogon's, which a user's program cannot open)
        let desk = unsafe { OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP) };
        if desk.is_null() {
            return Some(true);
        }
        unsafe { CloseDesktop(desk) };
        Some(false)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let session = std::env::var("XDG_SESSION_ID").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "auto".into());
        let out = std::process::Command::new("loginctl")
            .args(["show-session", &session, "-p", "LockedHint", "--value"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        match String::from_utf8_lossy(&out.stdout).trim() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_void};
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGSessionCopyCurrentDictionary() -> *const c_void;
        }
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFStringCreateWithCString(alloc: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
            fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
            fn CFGetTypeID(obj: *const c_void) -> usize;
            fn CFBooleanGetTypeID() -> usize;
            fn CFBooleanGetValue(b: *const c_void) -> u8;
            fn CFRelease(obj: *const c_void);
        }
        const UTF8: u32 = 0x0800_0100;
        // (the key is there, true, only while the screen is locked; no dictionary = not in a GUI session)
        unsafe {
            let dict = CGSessionCopyCurrentDictionary();
            if dict.is_null() {
                return None;
            }
            let key = CFStringCreateWithCString(std::ptr::null(), c"CGSSessionScreenIsLocked".as_ptr(), UTF8);
            let value = if key.is_null() { std::ptr::null() } else { CFDictionaryGetValue(dict, key) };
            let locked =
                !value.is_null() && CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value) != 0;
            if !key.is_null() {
                CFRelease(key);
            }
            CFRelease(dict);
            Some(locked)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn idle_and_lock_answer() {
        // (on a desktop session: an answer, not a crash; CI runners may have no input desktop)
        let _ = super::idle_seconds();
        let _ = super::screen_locked();
        #[cfg(windows)]
        assert!(super::idle_seconds().is_some());
    }
}
