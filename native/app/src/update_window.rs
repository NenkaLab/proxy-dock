//! The small window of an in-place update (proxydock-update.exe): what it is doing and how far it is. Plain Win32,
//! with no toolkit: the updater replaces the program's files and puts them back when that fails, so it stays small
//! and needs no GPU. The texts are Windows' own (a screen reader reads them); the bar is
//! Material 3 Expressive's wavy progress indicator, drawn by the CPU. Other systems have no in-place update, and
//! no window.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::{Arc, Mutex};

/// the bar: its line, how far its wave goes from the middle, peak to peak, and between its two parts
const LINE: f32 = 4.0;
const AMPLITUDE: f32 = 3.0;
const WAVELENGTH: f32 = 40.0;
const GAP: f32 = 4.0;
/// the bar with its wave
const BAR_H: f32 = LINE + 2.0 * AMPLITUDE;
/// a new value is taken up in about half a second (this is the time constant)
const FOLLOW: f32 = 0.12;

#[derive(Clone, Default, Debug, PartialEq)]
struct State {
    heading: String,
    detail: String,
    step: String,
    progress: f32,
    failed: bool,
}

/// Tells the window what to show, from any thread. The default one has no window, and does nothing.
#[derive(Clone, Default)]
pub struct Updates(Option<(Arc<Mutex<State>>, isize)>);

impl Updates {
    fn set(&self, f: impl FnOnce(&mut State)) {
        if let Some((state, window)) = &self.0 {
            f(&mut state.lock().unwrap_or_else(|e| e.into_inner()));
            changed(*window);
        }
    }

    /// how far it is (0 … 1), and what it does now
    pub fn step(&self, progress: f32, step: String) {
        self.set(|s| (s.progress, s.step) = (progress.clamp(0.0, 1.0), step));
    }

    pub fn heading(&self, heading: String, detail: String) {
        self.set(|s| (s.heading, s.detail) = (heading, detail));
    }

    pub fn failed(&self, heading: String, step: String) {
        self.set(|s| (s.failed, s.heading, s.step) = (true, heading, step));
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

/// The bar in `w` x `BAR_H` (at `scale`), as pixels in Windows' order (B, G, R, 0).
fn bar(w: f32, scale: f32, progress: f32, wave: f32, phase: f32, colors: &Colors) -> Option<(i32, i32, Vec<u8>)> {
    use tiny_skia::{Color, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
    let color = |c: u32| Color::from_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
    let mut map = Pixmap::new((w * scale).round() as u32, (BAR_H * scale).round() as u32)?;
    map.fill(color(colors.surface));
    let at = Transform::from_scale(scale, scale);
    let paint = |c: u32| {
        let mut p = Paint { anti_alias: true, ..Paint::default() };
        p.set_color(color(c));
        p
    };
    let stroke = Stroke { width: LINE, line_cap: LineCap::Round, ..Stroke::default() };
    let (middle, half) = (BAR_H / 2.0, LINE / 2.0);
    let (end, track) = parts(w, progress);
    if let Some((from, to)) = track {
        let mut line = PathBuilder::new();
        line.move_to(from, middle);
        // (a line of no length has no round ends)
        line.line_to(to.max(from + 0.01), middle);
        map.stroke_path(&line.finish()?, &paint(colors.track), &stroke, at, None);
        // where it ends
        let stop = PathBuilder::from_circle(w - half, middle, half)?;
        map.fill_path(&stop, &paint(colors.active), Default::default(), at, None);
    }
    let y = |x: f32| middle + wave * AMPLITUDE * (std::f32::consts::TAU * (x / WAVELENGTH - phase)).sin();
    let mut line = PathBuilder::new();
    line.move_to(half, y(half));
    let mut x = half;
    while x < end {
        x = (x + 0.5).min(end);
        line.line_to(x, y(x));
    }
    if x == half {
        line.line_to(half + 0.01, y(half));
    }
    map.stroke_path(&line.finish()?, &paint(colors.active), &stroke, at, None);
    let pixels = map.data().as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 0]).collect();
    Some((map.width() as i32, map.height() as i32, pixels))
}

/// M3 colour roles of the app's own blue (0xRRGGBB)
#[derive(Clone, Copy)]
struct Colors {
    surface: u32,
    on_surface: u32,
    on_surface_variant: u32,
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
    match dark {
        false => Colors { surface: 0xf8f9ff, on_surface: 0x191c20, on_surface_variant: 0x43474e, active, track },
        true => Colors { surface: 0x111418, on_surface: 0xe1e2e8, on_surface_variant: 0xc3c7cf, active, track },
    }
}

#[cfg(windows)]
use system::changed;
#[cfg(windows)]
pub use system::run;

#[cfg(not(windows))]
fn changed(_: isize) {}

/// Runs `work` without a window.
#[cfg(not(windows))]
pub fn run<T: Send + 'static>(_: &str, _: &str, _: f32, work: impl FnOnce(Updates) -> T + Send + 'static) -> Shown<T> {
    Shown::Done(work(Updates::default()))
}

#[cfg(windows)]
mod system {
    use std::{ptr::null_mut, time::Instant};

    use windows_sys::Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
        System::{LibraryLoader::GetModuleHandleW, Registry::*},
        UI::{Accessibility::NotifyWinEvent, HiDpi::*, WindowsAndMessaging::*},
    };

    use super::*;

    const CHANGED: u32 = WM_APP;
    const DONE: u32 = WM_APP + 1;
    /// the width inside the frame, around the content and between its lines
    const WIDTH: f32 = 400.0;
    const PAD: f32 = 24.0;
    const FRAME_MS: u32 = 16;
    const TIMER: usize = 1;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// a number of the current user's registry
    fn registry(key: &str, name: &str) -> Option<u32> {
        let (mut value, mut size) = (0u32, 4u32);
        let out = (&mut value as *mut u32).cast();
        // SAFETY: strings that end, and room for the 4 bytes asked for
        let rc = unsafe {
            let (key, name) = (wide(key), wide(name));
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, null_mut(), out, &mut size)
        };
        (rc == 0).then_some(value)
    }

    fn colorref(c: u32) -> COLORREF {
        ((c & 0xff) << 16) | (c & 0xff00) | (c >> 16)
    }

    /// One text: a control of Windows' own.
    struct Text {
        window: HWND,
        font: HFONT,
        shown: String,
        /// its size, line height and weight, and the space above it
        size: f32,
        line: f32,
        weight: i32,
        above: f32,
    }

    struct Window {
        state: Arc<Mutex<State>>,
        shown: State,
        texts: [Text; 3],
        brush: HBRUSH,
        colors: Colors,
        dark: bool,
        /// Settings > Accessibility > Text size, and whether things move
        text_scale: f32,
        moves: bool,
        scale: f32,
        bar_top: i32,
        progress: f32,
        wave: f32,
        start: Instant,
        last: Instant,
    }

    /// Tells window `w` that its state has changed.
    pub fn changed(w: isize) {
        // SAFETY: a window that is gone is only an error
        unsafe { PostMessageW(w as HWND, CHANGED, 0, 0) };
    }

    /// Runs `work` on a thread of its own and shows how far it is until it is done. Closing the window does not stop the work.
    pub fn run<T: Send + 'static>(
        title: &str,
        heading: &str,
        progress: f32,
        work: impl FnOnce(Updates) -> T + Send + 'static,
    ) -> Shown<T> {
        let state = State { heading: heading.into(), progress, ..State::default() };
        let state = Arc::new(Mutex::new(state));
        // SAFETY: the window lives on this thread, and what it points to until it is destroyed (WM_NCDESTROY)
        let Some(window) = (unsafe { open(title, state.clone()) }) else { return Shown::NoWindow };
        let window = window as isize;
        let updates = Updates(Some((state, window)));
        let work = std::thread::spawn(move || {
            // (the window goes even if the work panics)
            struct Done(isize);
            impl Drop for Done {
                fn drop(&mut self) {
                    // SAFETY: as `changed`
                    unsafe { PostMessageW(self.0 as HWND, DONE, 0, 0) };
                }
            }
            let _done = Done(window);
            work(updates)
        });
        // SAFETY: the plain message loop
        unsafe {
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        work.join().map_or(Shown::Panicked, Shown::Done)
    }

    unsafe fn open(title: &str, state: Arc<Mutex<State>>) -> Option<HWND> {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let module = GetModuleHandleW(null_mut());
            let class = wide("ProxyDockUpdate");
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
            let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            let title = wide(title);
            let at = CW_USEDEFAULT;
            let w = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                at,
                at,
                100,
                100,
                null_mut(),
                null_mut(),
                module,
                null_mut(),
            );
            if w.is_null() {
                return None;
            }
            let text = |size, line, weight, above| {
                let kind = wide("STATIC");
                // (SS_NOPREFIX: an "&" is an "&")
                let style = WS_CHILD | WS_VISIBLE | 0x80;
                let window =
                    CreateWindowExW(0, kind.as_ptr(), null_mut(), style, 0, 0, 0, 0, w, null_mut(), module, null_mut());
                Text { window, font: null_mut(), shown: String::new(), size, line, weight, above }
            };
            // title medium (emphasized), body medium, body small
            let texts = [text(16.0, 24.0, 700, 0.0), text(14.0, 20.0, 400, 4.0), text(12.0, 16.0, 400, 12.0)];
            let dark = registry(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme")
                == Some(0);
            let text_scale = registry(r"Software\Microsoft\Accessibility", "TextScaleFactor").unwrap_or(100);
            let mut moves: i32 = 1;
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut moves as *mut i32).cast(), 0);
            let colors = colors(dark, false);
            // the frame: dark or light with the content, and on Windows 11 of its colour
            for (what, value) in [(20, dark as u32), (35, colorref(colors.surface)), (36, colorref(colors.on_surface))]
            {
                DwmSetWindowAttribute(w, what, (&value as *const u32).cast(), 4);
            }
            let progress = state.lock().map_or(0.0, |s| s.progress);
            let it = Box::new(Window {
                state,
                shown: State::default(),
                texts,
                brush: CreateSolidBrush(colorref(colors.surface)),
                colors,
                dark,
                text_scale: text_scale.clamp(100, 225) as f32 / 100.0,
                moves: moves != 0,
                scale: GetDpiForWindow(w) as f32 / 96.0,
                bar_top: 0,
                progress,
                wave: 0.0,
                start: Instant::now(),
                last: Instant::now(),
            });
            SetWindowLongPtrW(w, GWLP_USERDATA, Box::into_raw(it) as isize);
            let it = &mut *(GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Window);
            it.fonts();
            it.take(w);
            center(w);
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
        fn px(&self, v: f32) -> i32 {
            (v * self.scale).round() as i32
        }

        /// The texts' fonts at the display's scale.
        unsafe fn fonts(&mut self) {
            let name = wide(match proxydock_core::i18n::current().as_str() {
                "ko" => "Malgun Gothic",
                "ja" => "Yu Gothic UI",
                "zh_CN" => "Microsoft YaHei UI",
                "zh_TW" => "Microsoft JhengHei UI",
                _ => "Segoe UI",
            });
            for t in &mut self.texts {
                let size = (t.size * self.text_scale * self.scale).round() as i32;
                // SAFETY: the old font is let go only once the control has the new one
                unsafe {
                    let old = t.font;
                    t.font = CreateFontW(
                        -size,
                        0,
                        0,
                        0,
                        t.weight,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET as u32,
                        0,
                        0,
                        CLEARTYPE_QUALITY as u32,
                        0,
                        name.as_ptr(),
                    );
                    SendMessageW(t.window, WM_SETFONT, t.font as WPARAM, 1);
                    if !old.is_null() {
                        DeleteObject(old);
                    }
                }
            }
        }

        /// Takes over what is to be shown.
        unsafe fn take(&mut self, w: HWND) {
            let new = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if new == self.shown {
                return;
            }
            self.colors = colors(self.dark, new.failed);
            let mut texts = false;
            for (t, s) in self.texts.iter_mut().zip([&new.heading, &new.detail, &new.step]) {
                if t.shown != *s {
                    t.shown = s.clone();
                    texts = true;
                    let s = wide(s);
                    // SAFETY: our own control and a string that ends; screen readers are told of the change
                    unsafe {
                        SetWindowTextW(t.window, s.as_ptr());
                        NotifyWinEvent(EVENT_OBJECT_LIVEREGIONCHANGED, t.window, OBJID_CLIENT, 0);
                    }
                }
            }
            self.shown = new;
            if texts {
                unsafe { self.place(w) };
            }
        }

        /// Puts everything in its place, each text as high as it needs, and makes the window fit.
        unsafe fn place(&mut self, w: HWND) {
            let (pad, width) = (self.px(PAD), self.px(WIDTH - 2.0 * PAD));
            // SAFETY: our own windows, and a DC that is given back
            unsafe {
                let dc = GetDC(w);
                let mut y = self.px(PAD - 4.0);
                for (i, t) in self.texts.iter().enumerate() {
                    if i == 2 {
                        y += (12.0 * self.scale).round() as i32;
                        self.bar_top = y;
                        y += (BAR_H * self.scale).round() as i32;
                    }
                    let mut r = RECT { left: 0, top: 0, right: width, bottom: 0 };
                    if !t.shown.is_empty() {
                        let old = SelectObject(dc, t.font);
                        let s = wide(&t.shown);
                        DrawTextW(dc, s.as_ptr(), -1, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
                        SelectObject(dc, old);
                    }
                    // (the step keeps its line while there is none; the detail takes no room without a text)
                    let least = if t.shown.is_empty() && i == 1 { 0.0 } else { t.line * self.text_scale };
                    let h = r.bottom.max((least * self.scale).round() as i32);
                    if h > 0 {
                        y += (t.above * self.scale).round() as i32;
                    }
                    MoveWindow(t.window, pad, y, width, h, 1);
                    y += h;
                }
                ReleaseDC(w, dc);
                let mut r = RECT { left: 0, top: 0, right: self.px(WIDTH), bottom: y + self.px(PAD - 4.0) };
                let style = GetWindowLongPtrW(w, GWL_STYLE) as u32;
                AdjustWindowRectExForDpi(&mut r, style, 0, 0, (self.scale * 96.0).round() as u32);
                let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(w, null_mut(), 0, 0, r.right - r.left, r.bottom - r.top, flags);
                InvalidateRect(w, null_mut(), 1);
            }
        }

        fn bar_rect(&self) -> RECT {
            let (left, right) = (self.px(PAD), self.px(WIDTH - PAD));
            RECT { left, top: self.bar_top, right, bottom: self.bar_top + self.px(BAR_H) }
        }

        /// One frame on: the bar follows its value and its wave goes on.
        unsafe fn tick(&mut self, w: HWND) {
            let dt = self.last.elapsed().as_secs_f32().min(0.1);
            self.last = Instant::now();
            let was = (self.progress, self.wave);
            let wave = if self.moves { waving(self.shown.progress, self.shown.failed) } else { 0.0 };
            let part = if self.moves { 1.0 - (-dt / FOLLOW).exp() } else { 1.0 };
            let toward = |a: f32, b: f32| if (b - a).abs() < 0.001 { b } else { a + (b - a) * part };
            self.progress = toward(self.progress, self.shown.progress);
            self.wave = toward(self.wave, wave);
            if self.wave > 0.0 || was != (self.progress, self.wave) {
                // SAFETY: our own window
                unsafe { InvalidateRect(w, &self.bar_rect(), 0) };
            }
        }

        unsafe fn paint(&self, w: HWND) {
            // SAFETY: a paint begun is ended, and the pixels are as many as their header says
            unsafe {
                let mut p: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(w, &mut p);
                let r = self.bar_rect();
                // (a wavelength a second)
                let phase = self.start.elapsed().as_secs_f32().fract();
                let width = (r.right - r.left) as f32 / self.scale;
                if let Some((bw, bh, pixels)) = bar(width, self.scale, self.progress, self.wave, phase, &self.colors) {
                    let mut info: BITMAPINFO = std::mem::zeroed();
                    info.bmiHeader = BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: bw,
                        // (from the top down)
                        biHeight: -bh,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..std::mem::zeroed()
                    };
                    let bits = pixels.as_ptr().cast();
                    SetDIBitsToDevice(
                        dc,
                        r.left,
                        r.top,
                        bw as u32,
                        bh as u32,
                        0,
                        0,
                        0,
                        bh as u32,
                        bits,
                        &info,
                        DIB_RGB_COLORS,
                    );
                }
                EndPaint(w, &p);
            }
        }
    }

    unsafe extern "system" fn procedure(w: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: the pointer is `open`'s until WM_NCDESTROY takes it back. A message sent while another is handled
        // (a control asking for its colours) gets here again: such a one only reads, so it takes no `&mut`.
        unsafe {
            let it = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Window;
            if it.is_null() {
                return DefWindowProcW(w, message, wp, lp);
            }
            match message {
                CHANGED => (*it).take(w),
                DONE => {
                    DestroyWindow(w);
                }
                WM_TIMER => (*it).tick(w),
                WM_PAINT => (*it).paint(w),
                WM_ERASEBKGND => {
                    let mut r: RECT = std::mem::zeroed();
                    GetClientRect(w, &mut r);
                    FillRect(wp as HDC, &r, (*it).brush);
                    return 1;
                }
                WM_CTLCOLORSTATIC => {
                    let heading = (*it).texts[0].window == lp as HWND;
                    let c = if heading { (*it).colors.on_surface } else { (*it).colors.on_surface_variant };
                    SetTextColor(wp as HDC, colorref(c));
                    SetBkColor(wp as HDC, colorref((*it).colors.surface));
                    return (*it).brush as LRESULT;
                }
                WM_DPICHANGED => {
                    let r = &*(lp as *const RECT);
                    (*it).scale = (wp & 0xffff) as f32 / 96.0;
                    SetWindowPos(w, null_mut(), r.left, r.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    (*it).fonts();
                    (*it).place(w);
                }
                WM_DESTROY => {
                    KillTimer(w, TIMER);
                    PostQuitMessage(0);
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(w, GWLP_USERDATA, 0);
                    let it = Box::from_raw(it);
                    for t in &it.texts {
                        DeleteObject(t.font);
                    }
                    DeleteObject(it.brush);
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
                let (w, h, pixels) = bar(352.0, scale, progress, 1.0, 0.3, &c).unwrap();
                assert_eq!(pixels.len(), (w * h * 4) as usize);
                let blue = [0xa4u8, 0x61, 0x00, 0];
                assert!(pixels.as_chunks::<4>().0.contains(&blue), "{scale} {progress}");
            }
        }
    }

    #[test]
    fn without_a_window_it_does_nothing() {
        Updates::default().step(0.5, "step".into());
    }
}
