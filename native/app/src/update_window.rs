//! The window of an in-place update (routedock-update.exe): the icon, what is being done, a bar, more to know and a
//! button. No toolkit: the updater replaces the program's files and puts them back when that fails, so it stays
//! small and needs no GPU. A layered window is drawn by the CPU (tiny-skia; the texts by GDI, which has a font for
//! every language), to Material 3 Expressive's dialog, button, card and wavy progress indicator. Under the picture
//! lie Windows' own texts and button, unseen: a screen reader and the keyboard use those.
//!
//! Two processes show it one after the other (the one that replaces the files, which may be elevated, and the one
//! that restarts the app): the second opens where the first is, which closes then. Other systems have no in-place
//! update, and no window.
#![cfg_attr(not(windows), allow(dead_code))]

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

/// the bar: its line, how far its wave goes from the middle, peak to peak, and between its two parts
const LINE: f32 = 4.0;
const AMPLITUDE: f32 = 3.0;
const WAVELENGTH: f32 = 40.0;
const GAP: f32 = 4.0;
/// the bar with its wave
const BAR_H: f32 = LINE + 2.0 * AMPLITUDE;

/// What the button does.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum Button {
    /// too late to cancel: it is there, but cannot be pressed
    #[default]
    Off,
    Cancel,
    Close,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct State {
    heading: String,
    step: String,
    /// more to know, in a card (empty: no card)
    info: String,
    /// the files done and all of them (0: not known)
    files: (usize, usize),
    progress: f32,
    failed: bool,
    button: Button,
    cancelled: bool,
}

/// Tells the window what to show, from any thread. The default one has no window, and does nothing.
#[derive(Clone, Default)]
pub struct Updates(Option<(Arc<Mutex<State>>, isize)>);

impl Updates {
    fn set<T: Default>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let Some((state, window)) = &self.0 else { return T::default() };
        let out = f(&mut state.lock().unwrap_or_else(|e| e.into_inner()));
        changed(*window);
        out
    }

    /// how far it is (0 … 1), and what it does now
    pub fn step(&self, progress: f32, step: String) {
        self.set(|s| (s.progress, s.step) = (progress.clamp(0.0, 1.0), step));
    }

    pub fn files(&self, done: usize, all: usize) {
        self.set(|s| s.files = (done, all));
    }

    pub fn info(&self, info: String) {
        self.set(|s| s.info = info);
    }

    pub fn failed(&self, heading: String, step: String) {
        self.set(|s| (s.failed, s.heading, s.step) = (true, heading, step));
    }

    pub fn button(&self, button: Button) {
        self.set(|s| s.button = button);
    }

    /// whether the user cancelled
    pub fn cancelled(&self) -> bool {
        self.set(|s| s.cancelled)
    }

    /// From here on it cannot be cancelled any more; whether it was before.
    pub fn past_cancelling(&self) -> bool {
        self.set(|s| {
            s.button = Button::Off;
            s.cancelled
        })
    }

    /// Waits until the next process shows its window over this one (at most `timeout`).
    pub fn wait_for_next(&self, timeout: Duration) {
        if self.0.is_some() {
            next_window(timeout);
        }
    }
}

/// What came of `run`.
#[derive(Debug, PartialEq)]
pub enum Shown<T> {
    Done(T),
    /// the work panicked: it must not be begun again
    Panicked,
    /// no window could be made, and the work was not begun
    NoWindow,
}

/// A file's path short enough for `fits`: folders in its middle go first ("bin/…/sing-box.exe").
pub fn short_path(path: &Path, fits: impl Fn(&str) -> bool) -> String {
    let parts: Vec<_> = path.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    let whole = parts.join("/");
    if parts.len() < 3 || fits(&whole) {
        return whole;
    }
    let last = &parts[parts.len() - 1];
    (1..parts.len() - 1)
        .rev()
        .map(|n| format!("{}/…/{last}", parts[..n].join("/")))
        // (one that takes a folder out: "a/…/b" for "a/x/b")
        .find(|s| fits(s))
        .unwrap_or_else(|| format!("…/{last}"))
}

/// How much of its wave the bar has at `progress`: none at its two ends, nor once it failed.
fn waving(progress: f32, failed: bool) -> f32 {
    if failed || !(0.1..0.95).contains(&progress) { 0.0 } else { 1.0 }
}

/// The bar's parts in a width of `w`: where the active line ends, and where the track begins and ends (None: no room
/// left for it). The ends of both are round, so that their middles are half a line further in.
fn parts(w: f32, progress: f32) -> (f32, Option<(f32, f32)>) {
    let half = LINE / 2.0;
    let active = (w * progress).max(LINE);
    let track = (active + GAP + half, w - half);
    (active - half, (track.0 <= track.1).then_some(track))
}

mod draw {
    use tiny_skia::*;

    use super::{AMPLITUDE, BAR_H, Colors, LINE, WAVELENGTH, parts};

    pub fn paint(c: u32, alpha: f32) -> Paint<'static> {
        let mut p = Paint { anti_alias: true, ..Paint::default() };
        p.set_color(Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, (alpha * 255.0).round() as u8));
        p
    }

    /// a rectangle (left, top, width, height) with round corners
    pub fn rounded((x, y, w, h): (f32, f32, f32, f32), r: f32) -> Option<Path> {
        let r = r.min(w / 2.0).min(h / 2.0);
        let k = r * 0.447_715_2;
        let (right, bottom) = (x + w, y + h);
        let mut b = PathBuilder::new();
        b.move_to(x + r, y);
        b.line_to(right - r, y);
        b.cubic_to(right - k, y, right, y + k, right, y + r);
        b.line_to(right, bottom - r);
        b.cubic_to(right, bottom - k, right - k, bottom, right - r, bottom);
        b.line_to(x + r, bottom);
        b.cubic_to(x + k, bottom, x, bottom - k, x, bottom - r);
        b.line_to(x, y + r);
        b.cubic_to(x, y + k, x + k, y, x + r, y);
        b.close();
        b.finish()
    }

    pub fn fill(map: &mut Pixmap, path: Option<Path>, paint: &Paint, at: Transform) {
        if let Some(path) = path {
            map.fill_path(&path, paint, FillRule::Winding, at, None);
        }
    }

    /// The bar, `w` wide, with its left end at `(x, y)`.
    pub fn bar(map: &mut Pixmap, (x, y): (f32, f32), scale: f32, w: f32, look: super::Bar, colors: &Colors) {
        let at = Transform::from_scale(scale, scale).pre_translate(x, y);
        let stroke = Stroke { width: LINE, line_cap: LineCap::Round, ..Stroke::default() };
        let (middle, half) = (BAR_H / 2.0, LINE / 2.0);
        let (end, track) = parts(w, look.progress);
        let mut line = |points: PathBuilder, c: u32| {
            if let Some(p) = points.finish() {
                map.stroke_path(&p, &paint(c, 1.0), &stroke, at, None);
            }
        };
        if let Some((from, to)) = track {
            let mut b = PathBuilder::new();
            b.move_to(from, middle);
            // (a line of no length has no round ends)
            b.line_to(to.max(from + 0.01), middle);
            line(b, colors.track);
        }
        let wave =
            |x: f32| middle + look.wave * AMPLITUDE * (std::f32::consts::TAU * (x / WAVELENGTH - look.phase)).sin();
        let mut b = PathBuilder::new();
        b.move_to(half, wave(half));
        let mut x = half;
        while x < end {
            x = (x + 0.5).min(end);
            b.line_to(x, wave(x));
        }
        if x == half {
            b.line_to(half + 0.01, wave(half));
        }
        line(b, colors.active);
        if track.is_some() {
            // where it ends
            fill(map, PathBuilder::from_circle(w - half, middle, half), &paint(colors.active, 1.0), at);
        }
    }
}

#[derive(Clone, Copy)]
struct Bar {
    progress: f32,
    wave: f32,
    phase: f32,
}

/// M3 colour roles of the app's own blue (0xRRGGBB)
#[derive(Clone, Copy)]
struct Colors {
    /// surface-container-high, and the card's surface-container-highest
    surface: u32,
    card: u32,
    on_surface: u32,
    on_surface_variant: u32,
    primary: u32,
    secondary: u32,
    active: u32,
    track: u32,
}

fn colors(dark: bool, failed: bool) -> Colors {
    let (active, track) = match (dark, failed) {
        (false, false) => (0x0061a4, 0xd7e3f7),
        (true, false) => (0x9ecaff, 0x3b4858),
        (false, true) => (0xba1a1a, 0xffdad6),
        (true, true) => (0xffb4ab, 0x93000a),
    };
    if dark {
        Colors {
            surface: 0x282a2f,
            card: 0x33353a,
            on_surface: 0xe1e2e8,
            on_surface_variant: 0xc3c7cf,
            primary: 0x9ecaff,
            secondary: 0xbbc7db,
            active,
            track,
        }
    } else {
        Colors {
            surface: 0xe6e8ee,
            card: 0xe1e2e8,
            on_surface: 0x191c20,
            on_surface_variant: 0x43474e,
            primary: 0x0061a4,
            secondary: 0x535f70,
            active,
            track,
        }
    }
}

#[cfg(windows)]
pub use system::run;
#[cfg(windows)]
use system::{changed, next_window};

#[cfg(not(windows))]
fn changed(_: isize) {}
#[cfg(not(windows))]
fn next_window(_: Duration) {}

/// Runs `work` without a window.
#[cfg(not(windows))]
pub fn run<T: Send + 'static>(_: &str, _: f32, work: impl FnOnce(Updates) -> T + Send + 'static) -> Shown<T> {
    Shown::Done(work(Updates::default()))
}

#[cfg(windows)]
mod system {
    use std::{ptr::null_mut, time::Instant};

    use routedock_core::i18n::tr;
    use tiny_skia::{FilterQuality, Pattern, Pixmap, SpreadMode, Transform};
    use windows_sys::Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentProcessId},
        UI::{
            Accessibility::NotifyWinEvent,
            HiDpi::*,
            Input::KeyboardAndMouse::GetFocus,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    };

    use super::{Button, *};
    use crate::layered;

    const CHANGED: u32 = WM_APP;
    const DONE: u32 = WM_APP + 1;
    const FRAME_MS: u32 = 16;
    const TIMER: usize = 1;
    const CLASS: &str = "RouteDockUpdate";

    // (logical px) the window without its shadow, its corners and the space inside; M3's dialog
    const WIDTH: f32 = 400.0;
    const RADIUS: f32 = 28.0;
    const PAD: f32 = 24.0;
    const SHADOW: f32 = 24.0;
    const ICON: f32 = 72.0;
    const CARD_PAD: f32 = 16.0;
    const BUTTON_H: f32 = 40.0;
    const BUTTON_PAD: f32 = 16.0;
    /// time constants: of the bar, and of the button's colours and corners
    const FOLLOW: f32 = 0.12;
    const QUICK: f32 = 0.05;
    /// the window comes and goes
    const FADE: f32 = 0.15;

    /// size, line height and weight of the texts: headline small, body medium, label medium, label large
    #[derive(Clone, Copy)]
    enum Type {
        Heading,
        Body,
        Small,
        Label,
    }

    const TYPES: [(f32, f32, i32); 4] = [(24.0, 32.0, 600), (14.0, 20.0, 400), (12.0, 16.0, 500), (14.0, 20.0, 500)];

    /// what lies unseen under the picture, for screen readers and the keyboard
    const HEADING: usize = 0;
    const STEP: usize = 1;
    const COUNT: usize = 2;
    const INFO: usize = 3;
    const BUTTON: usize = 4;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    struct Window {
        state: Arc<Mutex<State>>,
        shown: State,
        controls: [HWND; 5],
        spoken: [String; 5],
        fonts: [HFONT; 4],
        icon: Pixmap,
        dark: bool,
        /// Settings > Accessibility > Text size, and whether things move
        text_scale: f32,
        moves: bool,
        scale: f32,
        /// where everything is (logical px, from the picture's corner), and the picture's size
        places: [Area; 5],
        bar_top: f32,
        card: Option<Area>,
        size: (f32, f32),
        /// all but the bar, until something else changes
        still: Option<Pixmap>,
        progress: f32,
        wave: f32,
        /// the button's state layer and how far its corners have changed
        layer: f32,
        press: f32,
        ring: bool,
        alpha: f32,
        leaving: bool,
        last: Instant,
    }

    /// left, top, width, height
    type Area = (f32, f32, f32, f32);

    /// Tells window `w` that its state has changed.
    pub fn changed(w: isize) {
        // SAFETY: a window that is gone is only an error
        unsafe { PostMessageW(w as HWND, CHANGED, 0, 0) };
    }

    /// The window another process shows.
    fn other_window() -> Option<HWND> {
        let class = wide(CLASS);
        let mut w: HWND = null_mut();
        loop {
            // SAFETY: a string that ends and a place for the process id
            unsafe {
                w = FindWindowExW(null_mut(), w, class.as_ptr(), null_mut());
                if w.is_null() {
                    return None;
                }
                let mut process = 0;
                GetWindowThreadProcessId(w, &mut process);
                if process != GetCurrentProcessId() && IsWindowVisible(w) != 0 {
                    return Some(w);
                }
            }
        }
    }

    pub fn next_window(timeout: Duration) {
        let until = Instant::now() + timeout;
        while Instant::now() < until && other_window().is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        // (it has drawn itself by then)
        std::thread::sleep(Duration::from_millis(60));
    }

    /// Runs `work` on a thread of its own and shows how far it is until it is done. Closing the window does not stop
    /// the work (while it can be cancelled, that is what closing does).
    pub fn run<T: Send + 'static>(
        heading: &str,
        progress: f32,
        work: impl FnOnce(Updates) -> T + Send + 'static,
    ) -> Shown<T> {
        let state = State { heading: heading.into(), progress, ..State::default() };
        let state = Arc::new(Mutex::new(state));
        // SAFETY: the window lives on this thread, and what it points to until it is destroyed (WM_NCDESTROY)
        let Some(window) = (unsafe { open(state.clone()) }) else { return Shown::NoWindow };
        let handle = window as isize;
        let updates = Updates(Some((state, handle)));
        let work = std::thread::spawn(move || {
            // (the window goes even if the work panics)
            struct Done(isize);
            impl Drop for Done {
                fn drop(&mut self) {
                    // SAFETY: as `changed`
                    unsafe { PostMessageW(self.0 as HWND, DONE, 0, 0) };
                }
            }
            let _done = Done(handle);
            work(updates)
        });
        // SAFETY: the plain message loop (IsDialogMessage: Tab, Space and Escape for the button)
        unsafe {
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                if IsDialogMessageW(window, &m) == 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
        }
        work.join().map_or(Shown::Panicked, Shown::Done)
    }

    unsafe fn open(state: Arc<Mutex<State>>) -> Option<HWND> {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let module = GetModuleHandleW(null_mut());
            let class = wide(CLASS);
            let made = RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: module,
                // (app.rc)
                hIcon: LoadIconW(module, 1 as _),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            });
            if made == 0 {
                return None;
            }
            // (before this one is there)
            let before = other_window().map(|b| {
                let mut r: RECT = std::mem::zeroed();
                GetWindowRect(b, &mut r);
                (r.left, r.top)
            });
            let make = |ex, class: &[u16], title: &str, style, (x, y), parent, id: isize| {
                let title = wide(title);
                CreateWindowExW(
                    ex,
                    class.as_ptr(),
                    title.as_ptr(),
                    style,
                    x,
                    y,
                    1,
                    1,
                    parent,
                    id as HMENU,
                    module,
                    null_mut(),
                )
            };
            let title = tr("RouteDock update");
            let style = WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX;
            // (on the first window's display from the start: its scale)
            let at = before.unwrap_or((0, 0));
            let w = make(WS_EX_LAYERED | WS_EX_APPWINDOW, &class, &title, style, at, null_mut(), 0);
            if w.is_null() {
                return None;
            }
            let (text, button) = (wide("STATIC"), wide("BUTTON"));
            // (0x80, SS_NOPREFIX: an "&" is an "&")
            let control = |i: usize| match i {
                BUTTON => {
                    let style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_DISABLED | BS_OWNERDRAW as u32;
                    make(0, &button, "", style, (0, 0), w, IDCANCEL as isize)
                }
                _ => make(0, &text, "", WS_CHILD | WS_VISIBLE | 0x80, (0, 0), w, 0),
            };
            let mut moves: i32 = 1;
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut moves as *mut i32).cast(), 0);
            let text_scale = layered::registry(r"Software\Microsoft\Accessibility", "TextScaleFactor").unwrap_or(100);
            let first = state.lock().map(|s| s.clone()).unwrap_or_default();
            let it = Box::new(Window {
                state,
                progress: first.progress,
                wave: if moves != 0 { waving(first.progress, false) } else { 0.0 },
                shown: State::default(),
                controls: std::array::from_fn(control),
                spoken: Default::default(),
                fonts: [null_mut(); 4],
                icon: Pixmap::new(1, 1)?,
                // (a debug build can be looked at in the other theme)
                dark: layered::apps_dark()
                    != (cfg!(debug_assertions) && std::env::var_os("ROUTEDOCK_OTHER_THEME").is_some()),
                text_scale: text_scale.clamp(100, 225) as f32 / 100.0,
                moves: moves != 0,
                scale: GetDpiForWindow(w) as f32 / 96.0,
                places: Default::default(),
                bar_top: 0.0,
                card: None,
                size: (0.0, 0.0),
                still: None,
                layer: 0.0,
                press: 0.0,
                ring: false,
                alpha: if before.is_some() || moves == 0 { 1.0 } else { 0.0 },
                leaving: false,
                last: Instant::now(),
            });
            for c in it.controls {
                SetWindowSubclass(c, Some(unseen), 0, 0);
            }
            SetWindowLongPtrW(w, GWLP_USERDATA, Box::into_raw(it) as isize);
            let it = &mut *(GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Window);
            it.rescale();
            it.take(w);
            if before.is_none() {
                center(w);
            }
            it.draw(w);
            // (twice: the first call may be overruled by how the process was started, hidden)
            ShowWindow(w, SW_SHOWNORMAL);
            ShowWindow(w, SW_SHOWNORMAL);
            SetTimer(w, TIMER, FRAME_MS, None);
            Some(w)
        }
    }

    /// Puts the window in the middle of its display's work area.
    unsafe fn center(w: HWND) {
        unsafe {
            let (mut r, mut m): (RECT, MONITORINFO) = std::mem::zeroed();
            m.cbSize = size_of::<MONITORINFO>() as u32;
            GetWindowRect(w, &mut r);
            GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTOPRIMARY), &mut m);
            let a = m.rcWork;
            let x = (a.left + a.right - (r.right - r.left)) / 2;
            let y = (a.top + a.bottom - (r.bottom - r.top)) / 2;
            SetWindowPos(w, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    impl Window {
        /// The fonts and the icon at the display's scale.
        unsafe fn rescale(&mut self) {
            let name = wide(match routedock_core::i18n::current().as_str() {
                "ko" => "Malgun Gothic",
                "ja" => "Yu Gothic UI",
                "zh_CN" => "Microsoft YaHei UI",
                "zh_TW" => "Microsoft JhengHei UI",
                _ => "Segoe UI",
            });
            for (font, (size, _, weight)) in self.fonts.iter_mut().zip(TYPES) {
                let size = (size * self.text_scale * self.scale).round() as i32;
                // SAFETY: the old font is in no device context here
                unsafe {
                    if !font.is_null() {
                        DeleteObject(*font);
                    }
                    *font = CreateFontW(
                        -size,
                        0,
                        0,
                        0,
                        weight,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET as u32,
                        0,
                        0,
                        ANTIALIASED_QUALITY as u32,
                        0,
                        name.as_ptr(),
                    );
                }
            }
            let px = (ICON * self.scale).round() as u32;
            // (every pixel of it is opaque, so that it is premultiplied as it is)
            let size = tiny_skia::IntSize::from_wh(px, px);
            if let Some(icon) = size.and_then(|s| Pixmap::from_vec(crate::icon::rgba(px), s)) {
                self.icon = icon;
            }
            self.still = None;
        }

        fn line(&self, t: Type) -> f32 {
            TYPES[t as usize].1 * self.text_scale
        }

        /// The size a text takes (logical px), in lines no longer than `width`.
        fn measure(&self, text: &str, t: Type, width: f32) -> (f32, f32) {
            if text.is_empty() {
                return (0.0, self.line(t));
            }
            let mut r = RECT { left: 0, top: 0, right: (width * self.scale) as i32, bottom: 0 };
            // SAFETY: a memory device context, let go again with its own font back in it
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                let old = SelectObject(dc, self.fonts[t as usize]);
                let s = wide(text);
                DrawTextW(dc, s.as_ptr(), -1, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(dc, old);
                DeleteDC(dc);
            }
            (r.right as f32 / self.scale, (r.bottom as f32 / self.scale).max(self.line(t)))
        }

        fn label(&self) -> String {
            tr(if self.shown.button == Button::Close { "Close" } else { "Cancel update" })
        }

        fn percent(&self) -> String {
            format!("{}%", (self.shown.progress * 100.0).round())
        }

        fn count(&self) -> String {
            match self.shown.files {
                (_, 0) => String::new(),
                (done, all) => format!("{done}/{all}"),
            }
        }

        /// Takes over what is to be shown.
        unsafe fn take(&mut self, w: HWND) {
            let new = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if new == self.shown {
                return;
            }
            self.shown = new;
            self.still = None;
            self.place(w);
            let s = &self.shown;
            let count = format!("{} {}", self.percent(), self.count());
            let texts = [s.heading.clone(), s.step.clone(), count, s.info.clone(), self.label()];
            for (i, text) in texts.into_iter().enumerate() {
                if self.spoken[i] != text {
                    let c = self.controls[i];
                    let s = wide(&text);
                    self.spoken[i] = text;
                    // SAFETY: our own control and a string that ends; screen readers are told of the step
                    unsafe {
                        SetWindowTextW(c, s.as_ptr());
                        if i == STEP || i == HEADING {
                            NotifyWinEvent(EVENT_OBJECT_LIVEREGIONCHANGED, c, OBJID_CLIENT, 0);
                        }
                    }
                }
            }
            let on = self.shown.button != Button::Off;
            // SAFETY: our own control
            unsafe {
                SetWindowLongPtrW(self.controls[BUTTON], GWL_STYLE, {
                    let style = GetWindowLongPtrW(self.controls[BUTTON], GWL_STYLE);
                    if on { style & !(WS_DISABLED as isize) } else { style | WS_DISABLED as isize }
                })
            };
        }

        /// Puts everything in its place, each text as high as it needs, and makes the window fit.
        fn place(&mut self, w: HWND) {
            let (left, width) = (SHADOW + PAD, WIDTH - 2.0 * PAD);
            let mut y = SHADOW + PAD + ICON + 16.0;
            let h = self.measure(&self.shown.heading, Type::Heading, width).1;
            self.places[HEADING] = (left, y, width, h);
            y += h + 16.0;
            let h = self.line(Type::Body);
            self.places[STEP] = (left, y, width, h);
            y += h + 8.0;
            self.bar_top = y;
            y += BAR_H + 8.0;
            let h = self.line(Type::Small);
            self.places[COUNT] = (left, y, width, h);
            y += h;
            self.card = None;
            self.places[INFO] = (left, y, width, 0.0);
            if !self.shown.info.is_empty() {
                y += 16.0;
                let h = self.measure(&self.shown.info, Type::Body, width - 2.0 * CARD_PAD).1;
                self.places[INFO] = (left + CARD_PAD, y + CARD_PAD, width - 2.0 * CARD_PAD, h);
                self.card = Some((left, y, width, h + 2.0 * CARD_PAD));
                y += h + 2.0 * CARD_PAD;
            }
            y += 24.0;
            let button = self.measure(&self.label(), Type::Label, width).0 + 2.0 * BUTTON_PAD;
            let h = BUTTON_H.max(self.line(Type::Label) + 12.0);
            self.places[BUTTON] = (left + width - button, y, button, h);
            self.size = (WIDTH + 2.0 * SHADOW, y + h + PAD + SHADOW);
            let px = |v: f32| (v * self.scale).round() as i32;
            // SAFETY: our own windows
            unsafe {
                for (c, (x, y, cw, ch)) in self.controls.iter().zip(self.places) {
                    MoveWindow(*c, px(x), px(y), px(cw), px(ch), 0);
                }
                let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(w, null_mut(), 0, 0, px(self.size.0), px(self.size.1), flags);
            }
        }

        /// Draws a text: GDI's, white on black, is how much of the colour each pixel takes.
        fn text(&self, map: &mut Pixmap, text: &str, t: Type, r: Area, how: u32, (color, alpha): (u32, f32)) {
            let px = |v: f32| (v * self.scale).round() as i32;
            let (x, y, w, h) = (px(r.0), px(r.1), px(r.2), px(r.3));
            if text.is_empty() || w <= 0 || h <= 0 {
                return;
            }
            let how = if how & DT_SINGLELINE != 0 { how | DT_VCENTER | DT_END_ELLIPSIS } else { how | DT_WORDBREAK };
            // SAFETY: the bitmap is read while it is there, as many bytes as it was made with
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                let mut bits = null_mut();
                let bitmap = CreateDIBSection(dc, &layered::header(w, h), DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if !bitmap.is_null() && !bits.is_null() {
                    let old = (SelectObject(dc, bitmap), SelectObject(dc, self.fonts[t as usize]));
                    SetTextColor(dc, 0xff_ffff);
                    SetBkMode(dc, TRANSPARENT as i32);
                    let mut r = RECT { left: 0, top: 0, right: w, bottom: h };
                    let s = wide(text);
                    DrawTextW(dc, s.as_ptr(), -1, &mut r, how | DT_NOPREFIX);
                    GdiFlush();
                    let cover = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                    let rgb = [(color >> 16) as u8, (color >> 8) as u8, color as u8];
                    let (mw, mh) = (map.width() as i32, map.height() as i32);
                    let data = map.data_mut().as_chunks_mut::<4>().0;
                    for (i, c) in cover.as_chunks::<4>().0.iter().enumerate() {
                        let (tx, ty) = (x + i as i32 % w, y + i as i32 / w);
                        if c[1] == 0 || tx < 0 || ty < 0 || tx >= mw || ty >= mh {
                            continue;
                        }
                        let a = c[1] as f32 / 255.0 * alpha;
                        let p = &mut data[(ty * mw + tx) as usize];
                        for (v, c) in p.iter_mut().zip(rgb.into_iter().chain([255])) {
                            *v = (c as f32 * a + *v as f32 * (1.0 - a)).round() as u8;
                        }
                    }
                    SelectObject(dc, old.0);
                    SelectObject(dc, old.1);
                }
                DeleteObject(bitmap);
                DeleteDC(dc);
            }
        }

        /// All but the bar.
        fn still(&self) -> Option<Pixmap> {
            let s = self.scale;
            let c = colors(self.dark, self.shown.failed);
            let mut map = Pixmap::new((self.size.0 * s).round() as u32, (self.size.1 * s).round() as u32)?;
            let at = Transform::from_scale(s, s);
            let (w, h) = (self.size.0 - 2.0 * SHADOW, self.size.1 - 2.0 * SHADOW);
            // the shadow: thin layers, a little lower than the window
            const LAYERS: usize = 16;
            for i in 1..=LAYERS {
                let spread = i as f32 * (SHADOW - 4.0) / LAYERS as f32;
                let r = (SHADOW - spread, SHADOW - spread + 4.0, w + 2.0 * spread, h + 2.0 * spread);
                let alpha = if self.dark { 0.05 } else { 0.022 } * (1.0 - i as f32 / (LAYERS + 1) as f32);
                draw::fill(&mut map, draw::rounded(r, RADIUS + spread), &draw::paint(0, alpha), at);
            }
            draw::fill(&mut map, draw::rounded((SHADOW, SHADOW, w, h), RADIUS), &draw::paint(c.surface, 1.0), at);
            // the icon
            let (x, y) = (SHADOW + PAD, SHADOW + PAD);
            let look = Transform::from_translate((x * s).round(), (y * s).round());
            let icon = tiny_skia::Paint {
                shader: Pattern::new(self.icon.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, 1.0, look),
                anti_alias: true,
                ..Default::default()
            };
            let px = (ICON * s).round();
            let shape = draw::rounded(((x * s).round(), (y * s).round(), px, px), 28.0 * s);
            draw::fill(&mut map, shape, &icon, Transform::identity());
            // the texts
            let state = &self.shown;
            let line = DT_SINGLELINE;
            self.text(&mut map, &state.heading, Type::Heading, self.places[HEADING], 0, (c.on_surface, 1.0));
            self.text(&mut map, &state.step, Type::Body, self.places[STEP], line, (c.on_surface_variant, 1.0));
            let r = self.places[COUNT];
            self.text(&mut map, &self.percent(), Type::Small, r, line, (c.on_surface_variant, 1.0));
            self.text(&mut map, &self.count(), Type::Small, r, line | DT_RIGHT, (c.on_surface_variant, 1.0));
            if let Some(card) = self.card {
                draw::fill(&mut map, draw::rounded(card, 12.0), &draw::paint(c.card, 1.0), at);
                self.text(&mut map, &state.info, Type::Body, self.places[INFO], 0, (c.on_surface_variant, 1.0));
            }
            // the button: a text button, whose corners tighten while it is pressed
            let r = self.places[BUTTON];
            let corner = r.3 / 2.0 + (8.0 - r.3 / 2.0) * self.press;
            if self.layer > 0.0 {
                draw::fill(&mut map, draw::rounded(r, corner), &draw::paint(c.primary, self.layer), at);
            }
            if self.ring {
                let out = 3.5;
                let r = (r.0 - out, r.1 - out, r.2 + 2.0 * out, r.3 + 2.0 * out);
                if let Some(path) = draw::rounded(r, corner + out) {
                    let stroke = tiny_skia::Stroke { width: 3.0, ..Default::default() };
                    map.stroke_path(&path, &draw::paint(c.secondary, 1.0), &stroke, at, None);
                }
            }
            let color = if state.button == Button::Off { (c.on_surface, 0.38) } else { (c.primary, 1.0) };
            self.text(&mut map, &self.label(), Type::Label, r, line | DT_CENTER, color);
            Some(map)
        }

        fn draw(&mut self, w: HWND) {
            if self.still.is_none() {
                self.still = self.still();
            }
            let Some(mut map) = self.still.clone() else { return };
            // (a wavelength a second, by the clock: the next process's window goes on with it)
            // SAFETY: no arguments
            let phase = (unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } % 1000) as f32;
            let look = Bar { progress: self.progress, wave: self.wave, phase: phase / 1000.0 };
            let at = (SHADOW + PAD, self.bar_top);
            draw::bar(&mut map, at, self.scale, WIDTH - 2.0 * PAD, look, &colors(self.dark, self.shown.failed));
            // SAFETY: our own window
            unsafe { layered::show(w, &map, (self.alpha * 255.0).round() as u8) };
        }

        /// One frame on: the bar follows its value, its wave goes on, and the button answers.
        unsafe fn tick(&mut self, w: HWND) {
            let dt = self.last.elapsed().as_secs_f32().min(0.1);
            self.last = Instant::now();
            let moves = self.moves;
            let toward = |a: f32, b: f32, time: f32| {
                if !moves || (b - a).abs() < 0.002 { b } else { a + (b - a) * (1.0 - (-dt / time).exp()) }
            };
            let was = (self.progress, self.wave, self.alpha);
            let wave = if moves { waving(self.shown.progress, self.shown.failed) } else { 0.0 };
            self.progress = toward(self.progress, self.shown.progress, FOLLOW);
            self.wave = toward(self.wave, wave, FOLLOW);
            let step = if moves { dt / FADE } else { 1.0 };
            self.alpha = (self.alpha + if self.leaving { -step } else { step }).clamp(0.0, 1.0);

            let b = self.controls[BUTTON];
            let on = self.shown.button != Button::Off;
            // SAFETY: our own control, and places for the answers
            let (over, down, ring) = unsafe {
                let mut p: POINT = std::mem::zeroed();
                GetCursorPos(&mut p);
                let hidden = SendMessageW(b, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize != 0;
                let down = SendMessageW(b, BM_GETSTATE, 0, 0) & BST_PUSHED as isize != 0;
                (WindowFromPoint(p) == b, down, GetFocus() == b && !hidden)
            };
            let layer = match (on, down, over) {
                (true, true, _) => 0.10,
                (true, false, true) => 0.08,
                _ => 0.0,
            };
            let button = (self.layer, self.press, self.ring);
            self.layer = toward(self.layer, layer, QUICK);
            self.press = toward(self.press, if on && down { 1.0 } else { 0.0 }, QUICK);
            self.ring = on && ring;
            let button = button != (self.layer, self.press, self.ring);
            if button {
                self.still = None;
            }
            if self.leaving && self.alpha == 0.0 {
                // SAFETY: the last thing done with it here
                unsafe { PostMessageW(w, WM_CLOSE, 1, 0) };
            } else if button || self.still.is_none() || self.wave > 0.0 || was != (self.progress, self.wave, self.alpha)
            {
                self.draw(w);
            }
        }

        /// The button, Escape or closing the window: cancels while that is possible. Whether the window may go.
        fn press(&mut self) -> bool {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.button == Button::Cancel {
                (s.button, s.cancelled) = (Button::Off, true);
                return false;
            }
            s.button == Button::Close
        }
    }

    /// The texts and the button under the picture: they are there, but never draw (a layered window's children would
    /// draw over it).
    unsafe extern "system" fn unseen(w: HWND, m: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
        // SAFETY: what Windows hands over goes on to it
        unsafe {
            match m {
                WM_PAINT => {
                    ValidateRect(w, null_mut());
                    0
                }
                WM_ERASEBKGND => 1,
                WM_PRINT | WM_PRINTCLIENT => 0,
                // (the controls' own handling draws at once)
                WM_SETTEXT => DefWindowProcW(w, m, wp, lp),
                _ => DefSubclassProc(w, m, wp, lp),
            }
        }
    }

    unsafe extern "system" fn procedure(w: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: the pointer is `open`'s until WM_NCDESTROY takes it back
        unsafe {
            let it = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Window;
            if it.is_null() {
                return DefWindowProcW(w, message, wp, lp);
            }
            match message {
                CHANGED => (*it).take(w),
                DONE => {
                    // (at once when the next process's window is there)
                    if other_window().is_some() {
                        DestroyWindow(w);
                    } else {
                        (*it).leaving = true;
                    }
                }
                WM_TIMER => (*it).tick(w),
                // the window is moved by any part of it (the button is a window of its own)
                WM_NCHITTEST => return HTCAPTION as LRESULT,
                WM_COMMAND if wp & 0xffff == IDCANCEL as usize => {
                    if (*it).press() {
                        (*it).leaving = true;
                    }
                    (*it).take(w);
                }
                WM_CLOSE => {
                    // (1: from `tick`, faded out)
                    if wp == 1 {
                        DestroyWindow(w);
                    } else {
                        let cancels = (*it).shown.button == Button::Cancel;
                        (*it).press();
                        (*it).take(w);
                        (*it).leaving |= !cancels;
                    }
                }
                WM_DPICHANGED => {
                    let r = &*(lp as *const RECT);
                    (*it).scale = (wp & 0xffff) as f32 / 96.0;
                    SetWindowPos(w, null_mut(), r.left, r.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    (*it).rescale();
                    (*it).place(w);
                    (*it).draw(w);
                }
                WM_DESTROY => {
                    KillTimer(w, TIMER);
                    PostQuitMessage(0);
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(w, GWLP_USERDATA, 0);
                    let it = Box::from_raw(it);
                    for font in it.fonts {
                        DeleteObject(font);
                    }
                    return DefWindowProcW(w, message, wp, lp);
                }
                _ => return DefWindowProcW(w, message, wp, lp),
            }
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_track_leaves_a_gap_and_goes_at_the_end() {
        let (end, track) = parts(352.0, 0.5);
        let (from, to) = track.unwrap();
        // (between the round ends)
        assert_eq!((from - LINE / 2.0) - (end + LINE / 2.0), GAP);
        assert_eq!(to, 350.0);
        assert_eq!(parts(352.0, 1.0), (350.0, None));
        // a bar at nothing is still a dot
        assert_eq!(parts(352.0, 0.0).0, LINE / 2.0);
    }

    #[test]
    fn the_wave_rests_at_both_ends_and_when_it_failed() {
        assert_eq!([0.05, 0.5, 1.0].map(|p| waving(p, false)), [0.0, 1.0, 0.0]);
        assert_eq!(waving(0.5, true), 0.0);
    }

    #[test]
    fn the_bar_is_drawn_at_every_value_and_scale() {
        let c = colors(false, false);
        for scale in [1.0, 1.25, 2.0] {
            for progress in [0.0, 0.01, 0.5, 0.985, 1.0] {
                let mut map = tiny_skia::Pixmap::new((352.0 * scale) as u32, (BAR_H * scale) as u32).unwrap();
                draw::bar(&mut map, (0.0, 0.0), scale, 352.0, Bar { progress, wave: 1.0, phase: 0.3 }, &c);
                let blue = [0x00, 0x61, 0xa4, 0xff];
                assert!(map.data().as_chunks::<4>().0.contains(&blue), "{scale} {progress}");
            }
        }
    }

    #[test]
    fn a_long_path_loses_the_folders_in_its_middle() {
        let p = Path::new("bin").join("windows-amd64").join("cronet").join("libcronet.dll");
        let within = |n: usize| short_path(&p, |s| s.chars().count() <= n);
        assert_eq!(within(99), "bin/windows-amd64/cronet/libcronet.dll");
        assert_eq!(within(35), "bin/windows-amd64/…/libcronet.dll");
        assert_eq!(within(20), "bin/…/libcronet.dll");
        assert_eq!(within(3), "…/libcronet.dll");
        assert_eq!(short_path(Path::new("RouteDock.exe"), |_| false), "RouteDock.exe");
    }

    #[test]
    fn it_can_be_cancelled_until_it_is_too_late() {
        let state = Arc::new(Mutex::new(State { button: Button::Cancel, ..State::default() }));
        let updates = Updates(Some((state.clone(), 0)));
        assert!(!updates.cancelled());
        state.lock().unwrap().cancelled = true;
        assert!(updates.past_cancelling());
        assert_eq!(state.lock().unwrap().button, Button::Off);
        // without a window nothing is cancelled
        assert!(!Updates::default().past_cancelling());
    }
}
