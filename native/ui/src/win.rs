//! The window itself, beyond what GPUI gives: where it was last time, keep-on-top, and how see-through it is
//! (Windows). What is kept is `work::window_state`. Every call into Windows runs as a task of its own: it can call
//! our window straight back, which must not find the app in the middle of something.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{App, Global, Window};
use serde_json::{Map, Value, json};

use crate::work::window_state::{self as state, Place, Saved};

/// changes are written once nothing has changed for this long
const REST: Duration = Duration::from_millis(400);
/// how often it is looked where the mouse is
const LOOK: Duration = Duration::from_millis(30);
/// this long after the opacity was set, the window shows it even under the mouse
const SETTING: Duration = Duration::from_millis(1500);

/// The main window's look: a global, watched with `observe_global`.
#[derive(Default)]
pub struct WindowLook {
    hwnd: isize,
    /// window.json (None: started by hand, nothing is kept)
    file: Option<PathBuf>,
    saved: Saved,
    /// how opaque the window is now
    alpha: f32,
    set_at: Option<Instant>,
    following: bool,
    /// not written yet, and how many changes there have been
    unsaved: Map<String, Value>,
    changes: u64,
}

impl Global for WindowLook {}

impl WindowLook {
    /// Whether this system's windows can be put on top and made see-through by us.
    pub fn available() -> bool {
        cfg!(windows)
    }

    pub fn get(cx: &App) -> Saved {
        cx.try_global::<Self>().map(|l| l.saved).unwrap_or_default()
    }

    /// Takes `window` as the main one and puts it as it was (its place only if `place`).
    pub fn init(window: &Window, place: bool, cx: &mut App) {
        // (without the core it is a window by itself: the real app's window.json is not its)
        let file =
            std::env::var_os(crate::panel::link::ENV).map(|_| routedock_core::paths::app_dir().join("window.json"));
        let saved = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| state::read(&t));
        let saved = saved.unwrap_or_default();
        let hwnd = crate::lock::device::owner(window);
        cx.set_global(Self { hwnd, file, saved, alpha: saved.opacity, ..Default::default() });
        cx.spawn(async move |_| {
            if let Some(p) = saved.place.filter(|_| place) {
                system::place(hwnd, p);
            }
            if saved.pinned {
                system::pin(hwnd, true);
            }
            if saved.opacity < 1.0 {
                system::alpha(hwnd, saved.opacity);
            }
        })
        .detach();
        Self::follow(cx);
    }

    /// The window was moved or resized (or is closing: `now`).
    pub fn moved(now: bool, cx: &mut App) {
        let Some(place) = cx.try_global::<Self>().and_then(|l| system::placed(l.hwnd)) else { return };
        Self::keep(place.json(), cx);
        if now {
            cx.global_mut::<Self>().save();
        }
    }

    pub fn set_pinned(on: bool, cx: &mut App) {
        let hwnd = Self::change(cx, |s| s.pinned = on);
        cx.spawn(async move |_| system::pin(hwnd, on)).detach();
        Self::keep(json!({"pinned": on}), cx);
    }

    pub fn set_opacity(value: f32, cx: &mut App) {
        let value = state::opacity(value);
        let hwnd = Self::change(cx, |s| s.opacity = value);
        let look = cx.global_mut::<Self>();
        look.alpha = value;
        look.set_at = Some(Instant::now());
        cx.spawn(async move |_| system::alpha(hwnd, value)).detach();
        Self::keep(json!({"opacity": (value as f64 * 100.0).round() / 100.0}), cx);
        Self::follow(cx);
    }

    pub fn set_opaque_hover(on: bool, cx: &mut App) {
        Self::change(cx, |s| s.opaque_hover = on);
        Self::keep(json!({"opaque_hover": on}), cx);
        Self::follow(cx);
    }

    pub fn set_log_wrap(on: bool, cx: &mut App) {
        Self::change(cx, |s| s.log_wrap = on);
        Self::keep(json!({"log_wrap": on}), cx);
    }

    fn change(cx: &mut App, f: impl FnOnce(&mut Saved)) -> isize {
        let look = cx.default_global::<Self>();
        f(&mut look.saved);
        look.hwnd
    }

    /// Writes `changes`, with those that come right after.
    fn keep(changes: Value, cx: &mut App) {
        let look = cx.default_global::<Self>();
        if look.file.is_none() {
            return;
        }
        look.unsaved.extend(changes.as_object().cloned().unwrap_or_default());
        look.changes += 1;
        let at = look.changes;
        cx.spawn(async move |cx| {
            cx.background_executor().timer(REST).await;
            cx.update(|cx| {
                let last = cx.global::<Self>().changes == at;
                if last {
                    cx.global_mut::<Self>().save();
                }
            });
        })
        .detach();
    }

    fn save(&mut self) {
        let Some(file) = self.file.as_ref().filter(|_| !self.unsaved.is_empty()) else { return };
        let text = state::write(&std::fs::read_to_string(file).unwrap_or_default(), &self.unsaved);
        // (whole or not at all)
        let part = file.with_extension("json.tmp");
        let _ = file.parent().map(std::fs::create_dir_all);
        if std::fs::write(&part, text).is_ok() && std::fs::rename(&part, file).is_ok() {
            self.unsaved.clear();
        }
    }

    /// "Opaque under the mouse": while it is on and the window see-through, looks where the mouse is and fades the
    /// window to and from fully opaque.
    fn follow(cx: &mut App) {
        let look = cx.default_global::<Self>();
        let wanted = |l: &Self| l.saved.opaque_hover && l.saved.opacity < 1.0;
        if !Self::available() || look.hwnd == 0 || look.following || !wanted(look) {
            return;
        }
        look.following = true;
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let over = system::mouse_over_us();
                let (hwnd, alpha, go_on) = cx.update(|cx| {
                    let l = cx.global_mut::<Self>();
                    let go_on = wanted(l);
                    l.following = go_on;
                    let setting = l.set_at.is_some_and(|t| t.elapsed() < SETTING);
                    let next = match go_on {
                        true => state::toward(l.alpha, l.saved.opacity, over, setting),
                        // (switched off with the mouse over it: back at once)
                        false => Some(l.saved.opacity),
                    };
                    l.alpha = next.unwrap_or(l.alpha);
                    (l.hwnd, next, go_on)
                });
                if let Some(a) = alpha {
                    system::alpha(hwnd, a);
                }
                if !go_on {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Keeps `window` above every other, or lets it down among them.
pub fn on_top(window: &Window, on: bool, cx: &App) {
    let hwnd = crate::lock::device::owner(window);
    cx.spawn(async move |_| system::pin(hwnd, on)).detach();
}

/// `window` over the whole display the mouse is on, in front and with the keyboard.
pub fn cover_display(window: &Window, cx: &App) {
    let hwnd = crate::lock::device::owner(window);
    cx.spawn(async move |_| system::cover(hwnd)).detach();
}

/// The system's window menu (Restore, Move, Size … Close) at the mouse (Windows: GPUI does not open it).
pub fn window_menu(window: &Window, cx: &App) {
    let hwnd = crate::lock::device::owner(window);
    cx.spawn(async move |_| system::menu(hwnd)).detach();
}

#[cfg(windows)]
mod system {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
            MonitorFromRect,
        },
        System::Threading::GetCurrentProcessId,
        System::Threading::{AttachThreadInput, GetCurrentThreadId},
        UI::WindowsAndMessaging::{
            EnableMenuItem, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow, GetSystemMenu,
            GetWindowLongPtrW, GetWindowPlacement, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsZoomed,
            LWA_ALPHA, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED, PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MOVE, SC_RESTORE,
            SC_SIZE, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SetForegroundWindow, SetLayeredWindowAttributes, SetMenuDefaultItem, SetWindowLongPtrW, SetWindowPlacement,
            SetWindowPos, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOWPLACEMENT, WM_SYSCOMMAND, WS_CAPTION,
            WS_EX_LAYERED, WS_THICKFRAME, WindowFromPoint,
        },
    };

    use super::Place;

    fn placement(hwnd: isize) -> Option<WINDOWPLACEMENT> {
        let mut p: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        p.length = size_of::<WINDOWPLACEMENT>() as u32;
        (hwnd != 0 && unsafe { GetWindowPlacement(hwnd as _, &mut p) } != 0).then_some(p)
    }

    /// where it is, unless it is minimized or hidden; a maximized one's normal place is where it goes back to
    pub fn placed(hwnd: isize) -> Option<Place> {
        let p = placement(hwnd)?;
        let maximized = p.showCmd == SW_SHOWMAXIMIZED as u32;
        let r = p.rcNormalPosition;
        (maximized || p.showCmd == SW_SHOWNORMAL as u32).then_some(Place {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
            maximized,
        })
    }

    pub fn place(hwnd: isize, at: Place) {
        let Some(mut p) = placement(hwnd) else { return };
        let to = RECT { left: at.left, top: at.top, right: at.right, bottom: at.bottom };
        if unsafe { MonitorFromRect(&to, MONITOR_DEFAULTTONULL) }.is_null() {
            // (off every screen now: only its size)
            let now = p.rcNormalPosition;
            p.rcNormalPosition =
                RECT { right: now.left + (to.right - to.left), bottom: now.top + (to.bottom - to.top), ..now };
        } else {
            p.rcNormalPosition = to;
        }
        p.showCmd = if at.maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL } as u32;
        unsafe { SetWindowPlacement(hwnd as _, &p) };
    }

    pub fn pin(hwnd: isize, on: bool) {
        if hwnd != 0 {
            let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
            unsafe { SetWindowPos(hwnd as _, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
    }

    pub fn cover(hwnd: isize) {
        unsafe {
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if hwnd == 0 || GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY), &mut info) == 0 {
                return;
            }
            let r = info.rcMonitor;
            // (a caption, even one not drawn, leaves a line in the accent colour along the top)
            let style = GetWindowLongPtrW(hwnd as _, GWL_STYLE);
            SetWindowLongPtrW(hwnd as _, GWL_STYLE, style & !((WS_CAPTION | WS_THICKFRAME) as isize));
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            SetWindowPos(hwnd as _, HWND_TOPMOST, r.left, r.top, w, h, SWP_FRAMECHANGED);
            // (Windows lets the user's own program take the front only: the input of the window in front is joined
            // for the moment, as the core does it)
            let front = GetForegroundWindow();
            let me = GetCurrentThreadId();
            let theirs = if front.is_null() { 0 } else { GetWindowThreadProcessId(front, std::ptr::null_mut()) };
            let joined = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, 1) != 0;
            SetForegroundWindow(hwnd as _);
            if joined {
                AttachThreadInput(me, theirs, 0);
            }
            // no system border, no round corners at the display's edges
            for (what, value) in [(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE), (DWMWA_WINDOW_CORNER_PREFERENCE, 1)] {
                DwmSetWindowAttribute(hwnd as _, what as u32, (&raw const value).cast(), 4);
            }
        }
    }

    pub fn alpha(hwnd: isize, value: f32) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let style = GetWindowLongPtrW(hwnd as _, GWL_EXSTYLE);
            // (once layered it stays so: taking the style off and on again flashes the window)
            if style & WS_EX_LAYERED as isize == 0 {
                if value >= 1.0 {
                    return;
                }
                SetWindowLongPtrW(hwnd as _, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
            }
            SetLayeredWindowAttributes(hwnd as _, 0, (value * 255.0).round() as u8, LWA_ALPHA);
        }
    }

    /// Returns once it is closed; what was chosen goes to the window as the system's own menu sends it.
    pub fn menu(hwnd: isize) {
        unsafe {
            let menu = GetSystemMenu(hwnd as _, 0);
            let mut at = POINT { x: 0, y: 0 };
            if hwnd == 0 || menu.is_null() || GetCursorPos(&mut at) == 0 {
                return;
            }
            let maximized = IsZoomed(hwnd as _) != 0;
            for (item, on) in
                [(SC_RESTORE, maximized), (SC_MOVE, !maximized), (SC_SIZE, !maximized), (SC_MAXIMIZE, !maximized)]
            {
                EnableMenuItem(menu, item, MF_BYCOMMAND | if on { MF_ENABLED } else { MF_GRAYED });
            }
            SetMenuDefaultItem(menu, SC_CLOSE, 0);
            // (a menu of a window that is not in front does not stay open)
            SetForegroundWindow(hwnd as _);
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
            let chosen = TrackPopupMenu(menu, flags, at.x, at.y, 0, hwnd as _, std::ptr::null());
            if chosen != 0 {
                PostMessageW(hwnd as _, WM_SYSCOMMAND, chosen as _, 0);
            }
        }
    }

    pub fn mouse_over_us() -> bool {
        unsafe {
            let mut at = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut at) == 0 {
                return false;
            }
            let (w, mut pid) = (WindowFromPoint(at), 0);
            !w.is_null() && {
                GetWindowThreadProcessId(w, &mut pid);
                pid == GetCurrentProcessId()
            }
        }
    }
}

#[cfg(not(windows))]
mod system {
    use super::Place;

    pub fn placed(_: isize) -> Option<Place> {
        None
    }
    pub fn place(_: isize, _: Place) {}
    pub fn pin(_: isize, _: bool) {}
    pub fn cover(_: isize) {}
    pub fn alpha(_: isize, _: f32) {}
    pub fn menu(_: isize) {}
    pub fn mouse_over_us() -> bool {
        false
    }
}
