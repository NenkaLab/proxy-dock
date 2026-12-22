//! The tray's status panel in GPUI: a small window by the icon with ProxyDock's switch, the rates of the last
//! minute, the switch blocks and the hand-picked groups. Same protocol and strings as the Slint panel
//! (proxydock-ui.rs `run_panel`), so the core starts either one. It closes when it loses the focus, on Esc, or
//! when it opens the window.

pub mod link;
pub mod place;
pub mod state;

use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, Context, FocusHandle, Hsla, IntoElement, KeyBinding, ParentElement, PathBuilder, Render,
    Role, SharedString, Styled, Task, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions, actions,
    canvas, div, point, prelude::*, px, size,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use self::{
    link::Link,
    state::{History, PanelState, axis_rate, rate},
};
use crate::{
    theme::{Mode, Seed, Theme, space, typescale},
    ui::{
        Button, ButtonGroup, ButtonSize, ButtonStyle, Icon, IconButton, ListItem, StyledExt, Switch,
        icon_button::IconButtonStyle, motion,
    },
};

actions!(panel, [Dismiss]);

/// The panel's size in logical pixels (as the Slint `Panel`).
pub const SIZE: (f32, f32) = (360.0, 600.0);

pub struct PanelView {
    link: Option<Link>,
    state: PanelState,
    history: History,
    tab: usize,
    focus: FocusHandle,
    was_active: bool,
    _pump: Task<()>,
}

impl PanelView {
    fn new(link: Option<Link>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // away once another window takes the focus (it had it first)
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.was_active = true;
            } else if this.was_active {
                cx.quit();
            }
        })
        .detach();
        // the core's events, read on the link's thread, applied here a frame at a time
        let pump = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let Ok(keep) = this.update(cx, |this, cx| this.drain(cx)) else { break };
                if !keep {
                    cx.update(|cx| cx.quit());
                    break;
                }
            }
        });
        Self {
            link,
            state: PanelState::default(),
            history: History::default(),
            tab: 0,
            focus,
            was_active: false,
            _pump: pump,
        }
    }

    /// Applies what the core sent; false = the panel should close.
    fn drain(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(link) = &self.link else { return true };
        let events: Vec<Value> = link.events.try_iter().collect();
        if events.is_empty() {
            return true;
        }
        for v in events {
            match v["ev"].as_str().unwrap_or("") {
                "hello" => {
                    proxydock_core::i18n::apply(&v);
                    apply_settings(&v["settings"], cx);
                    self.history = History::from_json(&v["history"]);
                    self.state = PanelState::from_json(&v["state"]);
                }
                "panel" => {
                    self.state = PanelState::from_json(&v["state"]);
                    self.history.push(self.state.up, self.state.down);
                }
                "settings" => apply_settings(&v["settings"], cx),
                "language" => proxydock_core::i18n::apply(&v),
                "close_window" => return false,
                _ => {}
            }
        }
        cx.notify();
        true
    }

    fn send(&self, v: Value) {
        if let Some(l) = &self.link {
            l.send(v);
        }
    }

    fn open(&mut self, page: i64, cx: &mut Context<Self>) {
        self.send(json!({"cmd": "open_window", "page": page}));
        cx.quit();
    }
}

/// The theme from the core's settings: theme 0 system / 1 light / 2 dark; theme_color "" (the app's blue),
/// "system" (the accent colour) or "#rrggbb".
fn apply_settings(s: &Value, cx: &mut App) {
    let vals = &s["values"];
    let mode = match vals["theme"].as_i64().unwrap_or(0) {
        1 => Mode::Light,
        2 => Mode::Dark,
        _ => Mode::System,
    };
    let seed = match vals["theme_color"].as_str().unwrap_or("") {
        "system" => Seed::System,
        c => u32::from_str_radix(c.trim_start_matches('#'), 16)
            .map(Seed::Fixed)
            .unwrap_or(Seed::Fixed(crate::theme::BRAND_SEED)),
    };
    Theme::update(cx, |t| {
        t.mode = mode;
        t.seed = seed;
    });
}

impl Render for PanelView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let st = &self.state;
        let on = st.app_on;
        let mut status = tr("{running} of {total} proxies running")
            .replace("{running}", &st.running.to_string())
            .replace("{total}", &st.total.to_string());
        if st.errors > 0 {
            status += &format!(" · {}", tr("{n} with errors").replace("{n}", &st.errors.to_string()));
        }

        let header = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                Button::new("power", tr("ProxyDock"))
                    .icon("power_settings_new")
                    .size(ButtonSize::Medium)
                    .icon_only(true)
                    .selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.app_on = !on;
                        this.send(json!({"cmd": "home_power", "on": !on}));
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    // (rises in again when it turns on or off)
                    .child(motion::changed(
                        div().type_style(typescale::TITLE_LARGE.emphasized()).text_color(c.on_surface).child(if on {
                            tr("ProxyDock is on")
                        } else {
                            tr("ProxyDock is off")
                        }),
                        "panel-power-title",
                        if on { "on" } else { "off" },
                    ))
                    .child(
                        div()
                            .type_style(typescale::BODY_MEDIUM)
                            .text_color(if st.errors > 0 { c.error } else { c.on_surface_variant })
                            .child(status),
                    ),
            );

        let (top, down, up) = self.history.chart();
        let rates = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .rounded(crate::theme::shape::LARGE)
            .bg(c.surface_container_high)
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(rate_box("arrow_downward", tr("Download"), rate(st.down), c.primary, &c))
                    .child(rate_box("arrow_upward", tr("Upload"), rate(st.up), c.tertiary, &c)),
            )
            .child(chart(down, up, c.primary, c.tertiary).h(px(60.)).w_full())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .type_style(typescale::LABEL_SMALL)
                    .text_color(c.on_surface_variant)
                    .child(tr("Last 60 seconds"))
                    .child(axis_rate(top)),
            )
            .child(div().type_style(typescale::BODY_SMALL).text_color(c.on_surface_variant).child(format!(
                "{} · TCP {} · UDP {}",
                tr("Connections"),
                st.tcp,
                st.udp
            )));

        let tabs = ButtonGroup::new("panel-tabs", "", self.tab)
            .item(tr("Switches"), Some("swap_vert"))
            .item(tr("Groups"), Some("alt_route"))
            .on_select(cx.listener(|this, i: &usize, _, cx| {
                this.tab = *i;
                cx.notify();
            }));

        let list = if st.locked {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.))
                .py(px(24.))
                .child(Icon::new("lock").size(px(32.)).color(c.on_surface_variant))
                .child(
                    div().type_style(typescale::BODY_LARGE).text_color(c.on_surface).child(tr("ProxyDock is locked")),
                )
                .child(
                    Button::new("unlock", tr("Unlock"))
                        .icon("key")
                        .style(ButtonStyle::Tonal)
                        .on_click(cx.listener(|this, _, _, cx| this.open(0, cx))),
                )
                .into_any_element()
        } else if self.tab == 0 {
            if st.switches.is_empty() {
                empty(tr("No switch yet: an IF block set as a switch shows up here"), &c).into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .children(st.switches.iter().map(|s| {
                        let id = s.id.clone();
                        ListItem::new(SharedString::from(format!("sw-{}", s.id)), s.name.clone()).trailing(
                            Switch::new(SharedString::from(format!("swt-{}", s.id)), s.name.clone(), s.on).on_toggle(
                                cx.listener(move |this, on: &bool, _, cx| {
                                    if let Some(s) = this.state.switches.iter_mut().find(|s| s.id == id) {
                                        s.on = *on;
                                    }
                                    this.send(json!({"cmd": "set_switch", "id": id, "on": on}));
                                    cx.notify();
                                }),
                            ),
                        )
                    }))
                    .into_any_element()
            }
        } else if st.groups.is_empty() {
            empty(tr("No group yet: a group that picks its member by hand shows up here"), &c).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .children(st.groups.iter().map(|g| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px(px(16.))
                                .pt(px(12.))
                                .pb(px(4.))
                                .type_style(typescale::TITLE_SMALL)
                                .text_color(c.primary)
                                .child(g.name.clone()),
                        )
                        .children(g.members.iter().map(|(mid, name)| {
                            let current = g.current.as_deref() == Some(mid.as_str());
                            let (gid, mid2) = (g.id.clone(), mid.clone());
                            ListItem::new(SharedString::from(format!("m-{}-{mid}", g.id)), name.clone())
                                .selected(current)
                                .trailing(if current {
                                    Icon::new("check").color(c.primary).into_any_element()
                                } else {
                                    div().into_any_element()
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(g) = this.state.groups.iter_mut().find(|g| g.id == gid) {
                                        g.current = Some(mid2.clone());
                                    }
                                    this.send(json!({"cmd": "select_member", "group": gid, "member": mid2}));
                                    cx.notify();
                                }))
                        }))
                }))
                .into_any_element()
        };

        div()
            .id("panel")
            .role(Role::Dialog)
            .aria_label("ProxyDock")
            .key_context("Panel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.quit()))
            .on_action(cx.listener(|_, _: &crate::FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &crate::FocusPrev, window, cx| window.focus_prev(cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface_container_low)
            .text_color(c.on_surface)
            .font_family(".SystemUIFont")
            .type_style(typescale::BODY_MEDIUM)
            // (the parts rise in one after another as the panel opens: further for the later ones)
            .child(motion::appear(
                div().flex().flex_col().gap(space::L).p(px(16.)).child(header).child(rates).child(tabs),
                "panel-top-in",
                true,
                motion::From::Below(12.0),
            ))
            .child(motion::appear(
                div().id("panel-list").flex_1().min_h(px(0.)).overflow_y_scroll().child(list),
                SharedString::from(format!("panel-list-in-{}", self.tab)),
                true,
                motion::From::Below(24.0),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .p(px(16.))
                    .child(
                        div().flex_1().child(
                            Button::new("open", tr("Open ProxyDock"))
                                .icon("open_in_new")
                                .style(ButtonStyle::Tonal)
                                .on_click(cx.listener(|this, _, _, cx| this.open(0, cx))),
                        ),
                    )
                    .child(
                        IconButton::new("settings", "settings", tr("Settings"))
                            .style(IconButtonStyle::Standard)
                            .on_click(cx.listener(|this, _, _, cx| this.open(4, cx))),
                    ),
            )
    }
}

fn rate_box(
    icon: &'static str,
    label: String,
    value: String,
    color: Hsla,
    c: &crate::theme::ColorRoles,
) -> impl IntoElement {
    div().flex().flex_1().items_center().gap(px(8.)).child(Icon::new(icon).size(px(20.)).color(color)).child(
        div()
            .flex()
            .flex_col()
            .child(div().type_style(typescale::LABEL_MEDIUM).text_color(c.on_surface_variant).child(label))
            .child(div().type_style(typescale::TITLE_MEDIUM.emphasized()).text_color(c.on_surface).child(value)),
    )
}

fn empty(text: String, c: &crate::theme::ColorRoles) -> impl IntoElement {
    div().px(px(24.)).py(px(24.)).type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(text)
}

/// The last minute: download as a filled area with its line, upload as a line, on one scale.
fn chart(down: Vec<f32>, up: Vec<f32>, down_color: Hsla, up_color: Hsla) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |b: Bounds<gpui::Pixels>, _, window, _| {
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let pts = |vals: &[f32]| -> Vec<gpui::Point<gpui::Pixels>> {
                let step = w / (vals.len().max(2) - 1) as f32;
                vals.iter()
                    .enumerate()
                    .map(|(i, v)| point(b.origin.x + px(i as f32 * step), b.origin.y + px(h - h * v)))
                    .collect()
            };
            let d = pts(&down);
            if d.len() >= 2 {
                let mut area = PathBuilder::fill();
                let mut poly = d.clone();
                poly.push(point(b.origin.x + px(w), b.origin.y + px(h)));
                poly.push(point(b.origin.x, b.origin.y + px(h)));
                area.add_polygon(&poly, true);
                if let Ok(p) = area.build() {
                    window.paint_path(p, down_color.opacity(0.18));
                }
                for (line, color, width) in [(d, down_color, 2.0), (pts(&up), up_color, 1.5)] {
                    let mut s = PathBuilder::stroke(px(width));
                    s.add_polygon(&line, false);
                    if let Ok(p) = s.build() {
                        window.paint_path(p, color);
                    }
                }
            }
        },
    )
}

/// Opens the panel (PROXYDOCK_PANEL set): by the icon, no taskbar button, always on top.
pub fn open(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some("Panel"))]);
    let link = match Link::connect() {
        Ok(l) => Some(l),
        Err(e) => {
            eprintln!("panel: no core ({e}); showing an empty panel");
            None
        }
    };
    let scale = system_scale();
    let phys = ((SIZE.0 * scale).round() as i32, (SIZE.1 * scale).round() as i32);
    let at = place::anchor().unwrap_or((phys.0, phys.1));
    let (x, y) = place::place(at, phys, (12.0 * scale).round() as i32);
    let bounds = Bounds::new(point(px(x as f32 / scale), px(y as f32 / scale)), size(px(SIZE.0), px(SIZE.1)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("ProxyDock".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        focus: true,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        round_corners(window);
        cx.new(|cx| PanelView::new(link, window, cx))
    })
    .detach_and_log_err(cx);
    cx.activate(true);
}

fn system_scale() -> f32 {
    #[cfg(windows)]
    {
        // SAFETY: no arguments
        (unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() }) as f32 / 96.0
    }
    #[cfg(not(windows))]
    1.0
}

/// Windows 11: rounded corners and the system border, as its own flyouts have.
fn round_corners(window: &Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let round: u32 = 2; // DWMWCP_ROUND
        // SAFETY: a live window handle and a 4-byte attribute value
        unsafe { DwmSetWindowAttribute(h.hwnd.get() as _, 33, (&round as *const u32).cast(), 4) };
    }
    #[cfg(not(windows))]
    let _ = window;
}
