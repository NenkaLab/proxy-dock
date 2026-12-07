//! Bringing a window to the front. Windows lets only the process the user last used take the foreground; one
//! started from the tray, the status panel or a second start usually has not, and SetForegroundWindow alone
//! then only flashes its taskbar button and leaves it behind the window in use. So: the input of the window now
//! in front is joined for the moment of the call (it may then hand the foreground over), and the window is lifted
//! to the top of the z-order either way.

/// Bring `hwnd` (a top-level window, as a number) to the front: restored if minimised, on top, with the focus.
/// `keep_topmost`: the window is pinned on top (left topmost).
#[cfg(windows)]
pub fn bring_to_front(hwnd: usize, keep_topmost: bool) {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if hwnd == 0 {
        return;
    }
    let h = hwnd as windows_sys::Win32::Foundation::HWND;
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        } else if IsWindowVisible(h) == 0 {
            ShowWindow(h, SW_SHOW);
        }
        let front = GetForegroundWindow();
        let me = GetCurrentThreadId();
        let theirs = if front.is_null() { 0 } else { GetWindowThreadProcessId(front, std::ptr::null_mut()) };
        let joined = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, 1) != 0;
        // (topmost for a moment lifts it over the window in front even when the foreground is refused)
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
        SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, flags);
        if !keep_topmost {
            SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        }
        BringWindowToTop(h);
        SetForegroundWindow(h);
        SetFocus(h);
        if joined {
            AttachThreadInput(me, theirs, 0);
        }
    }
}

#[cfg(not(windows))]
pub fn bring_to_front(_hwnd: usize, _keep_topmost: bool) {}

/// Let any process take the foreground once (this one has it now: the user just clicked or started it)
#[cfg(windows)]
pub fn allow_any() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

#[cfg(not(windows))]
pub fn allow_any() {}

/// Let process `pid` take the foreground once
#[cfg(windows)]
pub fn allow(pid: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    unsafe { AllowSetForegroundWindow(pid) };
}

#[cfg(not(windows))]
pub fn allow(_pid: u32) {}
