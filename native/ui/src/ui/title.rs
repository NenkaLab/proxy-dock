//! What a window's own title bar needs on each system. Windows does it by itself from `window_control_area`; macOS
//! draws its buttons over the bar and wants the drag started; Linux leaves everything to the window: its buttons,
//! the drag, the menu, and the edges it is resized by.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, CursorStyle, Decorations, Div, MouseButton, Pixels, ResizeEdge, Role, Stateful, Window,
    WindowControlArea, div, prelude::*, px,
};
use routedock_core::i18n::tr;

use super::Icon;
use crate::theme::{ColorRoles, state};

const MAC: bool = cfg!(target_os = "macos");
const LINUX: bool = cfg!(target_os = "linux");
/// how far in from the window's edge it is resized
const EDGE: f32 = 5.0;
const CORNER: f32 = 14.0;

/// The window's frame is ours to draw (Linux; not where the desktop insists on its own).
fn ours(window: &Window) -> bool {
    LINUX && matches!(window.window_decorations(), Decorations::Client { .. })
}

/// Where the bar's content starts: after macOS's buttons, which are gone in full screen.
pub fn start(window: &Window) -> Pixels {
    px(if MAC && !window.is_fullscreen() { 92. } else { 16. })
}

/// Makes `el` the part of the bar the window is moved by; a double click zooms it, a right click opens its menu.
pub fn drag(el: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let el = el.window_control_area(WindowControlArea::Drag);
    if !(MAC || LINUX) {
        // (both halves of the click are ours: what Windows makes of them opens nothing)
        return el.on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()).on_mouse_up(
            MouseButton::Right,
            |_, window, cx| {
                cx.stop_propagation();
                crate::win::window_menu(window, cx);
            },
        );
    }
    // (moved only once the pointer moves, so that a double click stays one)
    let held = window.use_keyed_state("title-held", cx, |_, _| Rc::new(Cell::new(false))).read(cx).clone();
    let (down, up, out) = (held.clone(), held.clone(), held.clone());
    el.on_mouse_down(MouseButton::Left, move |e, window, _| {
        down.set(e.click_count == 1);
        if e.click_count == 2 {
            if MAC { window.titlebar_double_click() } else { window.zoom_window() }
        }
    })
    .on_mouse_up(MouseButton::Left, move |_, _, _| up.set(false))
    .on_mouse_up_out(MouseButton::Left, move |_, _, _| out.set(false))
    .on_mouse_move(move |e, window, _| {
        if held.replace(false) && e.pressed_button == Some(MouseButton::Left) {
            window.start_window_move();
        }
    })
    .when(LINUX, |d| d.on_mouse_down(MouseButton::Right, |e, window, _| window.show_window_menu(e.position)))
}

/// Minimize, maximize and close, where the system does not draw them.
pub fn captions(window: &Window, c: &ColorRoles) -> Vec<AnyElement> {
    if !cfg!(windows) && !ours(window) {
        return Vec::new();
    }
    let can = window.window_controls();
    let maximized = window.is_maximized();
    let fg = c.on_surface;
    let button = |id: &'static str, label: &str, area: WindowControlArea, glyph: AnyElement| {
        let close = matches!(area, WindowControlArea::Close);
        let hover = if close { gpui::Hsla::from(gpui::rgb(0xc42b1c)) } else { fg.opacity(state::HOVER) };
        div()
            .id(id)
            .debug_selector(|| id.into())
            // (the name gives way, not the buttons)
            .flex_none()
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .window_control_area(area)
            .hover(move |s| s.bg(hover))
            .child(glyph)
            .when(LINUX, |d| {
                d.role(Role::Button).aria_label(tr(label)).on_click(move |_, window, cx| match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    _ => window.dispatch_action(Box::new(crate::CloseWindow), cx),
                })
            })
            .into_any_element()
    };
    let line = div().w(px(10.)).h(px(1.)).bg(fg);
    let square = div().size(px(10.)).border_1().border_color(fg).when(maximized, |d| d.rounded(px(2.)));
    let cross = Icon::new("close").size(px(18.)).color(fg);
    let zoom = if maximized { "Restore size" } else { "Maximize" };
    let mut all = Vec::new();
    if can.minimize {
        all.push(button("min", "Minimize", WindowControlArea::Min, line.into_any_element()));
    }
    if can.maximize {
        all.push(button("max", zoom, WindowControlArea::Max, square.into_any_element()));
    }
    all.push(button("close", "Close", WindowControlArea::Close, cross.into_any_element()));
    all
}

/// The edges the window is resized by and its outline, over everything in it (Linux).
pub fn edges(window: &Window, c: &ColorRoles) -> Vec<AnyElement> {
    if !ours(window) || window.is_maximized() || window.is_fullscreen() {
        return Vec::new();
    }
    let (edge, corner) = (px(EDGE), px(CORNER));
    let grip = |to: ResizeEdge| {
        use ResizeEdge::*;
        let d = div().absolute().occlude().on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(to);
        });
        match to {
            Top => d.top_0().left(corner).right(corner).h(edge).cursor(CursorStyle::ResizeUpDown),
            Bottom => d.bottom_0().left(corner).right(corner).h(edge).cursor(CursorStyle::ResizeUpDown),
            Left => d.left_0().top(corner).bottom(corner).w(edge).cursor(CursorStyle::ResizeLeftRight),
            Right => d.right_0().top(corner).bottom(corner).w(edge).cursor(CursorStyle::ResizeLeftRight),
            TopLeft => d.top_0().left_0().size(corner).cursor(CursorStyle::ResizeUpLeftDownRight),
            BottomRight => d.bottom_0().right_0().size(corner).cursor(CursorStyle::ResizeUpLeftDownRight),
            TopRight => d.top_0().right_0().size(corner).cursor(CursorStyle::ResizeUpRightDownLeft),
            BottomLeft => d.bottom_0().left_0().size(corner).cursor(CursorStyle::ResizeUpRightDownLeft),
        }
        .into_any_element()
    };
    use ResizeEdge::*;
    let outline = div().absolute().inset_0().border_1().border_color(c.outline_variant).into_any_element();
    std::iter::once(outline)
        .chain([Top, Bottom, Left, Right, TopLeft, TopRight, BottomLeft, BottomRight].map(grip))
        .collect()
}
