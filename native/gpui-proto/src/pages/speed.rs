//! Speed test: what to measure through and how (server, size, connections), the run as it goes (its steps, the
//! figure, a chart per direction with the point under the pointer), the result's cards and this session's runs.
//! The core measures (controller.rs `test_speed`); the run's state is `work::speed`, this only draws it.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Bounds, ClickEvent, Context, Entity, Focusable, Hsla, IntoElement, MouseMoveEvent, ParentElement, PathBuilder,
    Pixels, Point, Render, SharedString, Styled, Subscription, Window, anchored, canvas, deferred, div, point,
    prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::json;

use super::section;
use crate::{
    curve::{across, heights as smooth},
    layout::columns,
    theme::{ColorRoles, Theme, shape, typescale},
    ui::{
        Button, ButtonGroup, ButtonSize, ButtonStyle, Card, CardStyle, Icon, Select, StyledExt, TextField, curve, cut,
        dialog::Dialog,
        menu::{ContextMenu, MenuEntry},
        motion,
        text_field::TextChanged,
    },
    work::speed::{self, Ask, Morph, PLACES, Point as SpeedPoint, SpeedTest, Stage, UNITS},
};

/// The result went onto the clipboard (the window says so at the bottom).
pub struct Copied;

impl gpui::EventEmitter<Copied> for SpeedPage {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    Down,
    Up,
}

pub struct SpeedPage {
    test: SpeedTest,
    core: Option<crate::panel::link::Sender>,
    size: Entity<TextField>,
    /// the size box's unit (`UNITS`) and whether the user is typing in it (the core's size does not overwrite it)
    unit: usize,
    typed: bool,
    lines: [Morph; 2],
    /// each chart's place on screen (for the pointer), and the point under the pointer
    charts: [Rc<Cell<Option<Bounds<Pixels>>>>; 2],
    hover: Option<(Dir, usize)>,
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    /// which drop-down the menu belongs to ("target" / "server")
    menu_for: &'static str,
    /// the add-a-server dialog's fields (name, download, upload) while it is open, and whether it is leaving
    adding: Option<[Entity<TextField>; 3]>,
    adding_closing: bool,
    _size_sub: Subscription,
}

impl SpeedPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let size = cx.new(|cx| TextField::new(tr("Size each way"), cx));
        let sub = cx.subscribe(&size, |this, _, _: &TextChanged, _| this.typed = true);
        Self {
            test: SpeedTest::default(),
            core: None,
            size,
            unit: 1,
            typed: false,
            lines: [Morph::default(), Morph::default()],
            charts: [Rc::default(), Rc::default()],
            hover: None,
            menu: None,
            menu_for: "",
            adding: None,
            adding_closing: false,
            _size_sub: sub,
        }
    }

    /// The canvas message came: its running cards can be measured through.
    pub fn core_canvas(&mut self, canvas: &serde_json::Value, cx: &mut Context<Self>) {
        self.test.set_running(canvas);
        cx.notify();
    }

    /// One card started or stopped: it can be measured through, or no longer.
    pub fn core_card(&mut self, card: &serde_json::Value, cx: &mut Context<Self>) {
        self.test.set_card(card);
        cx.notify();
    }

    pub fn attach_core(&mut self, core: crate::panel::link::Sender) {
        self.core = Some(core);
    }

    /// (servers, bytes, connections)
    #[cfg(test)]
    pub fn choices(&self) -> (usize, u64, usize) {
        (self.test.servers.len(), self.test.bytes, self.test.streams)
    }

    fn send(&self, v: serde_json::Value) {
        if let Some(c) = &self.core {
            c.send(&v);
        }
    }

    /// The core's speed test news; true when the page should come to the front.
    pub fn core_event(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let ask = self.test.apply(v, now);
        // (the field was made before the core said the language)
        if v["ev"] == "speed_info" {
            self.size.update(cx, |f, _| f.set_label(tr("Size each way")));
        }
        if v["ev"] == "speed_info" && !self.typed {
            let (text, unit) = speed::size_parts(self.test.bytes);
            self.unit = unit;
            self.size.update(cx, |f, cx| f.set_text(&text, cx));
            self.typed = false;
        }
        if v["ev"] == "speed_start" {
            self.hover = None;
        }
        self.aim(now);
        // (the cool-down counts down once a second)
        if v["ev"] == "speed_result" {
            self.tick(cx);
        }
        cx.notify();
        ask == Some(Ask::Open)
    }

    /// Both lines toward their points now.
    fn aim(&mut self, now: Instant) {
        for (i, pts) in [&self.test.down, &self.test.up].into_iter().enumerate() {
            let top = speed::top(pts.iter().map(|p| p.mbps).fold(0.0, f64::max));
            let norm = speed::line(pts, 1.0, 1.0, top);
            self.lines[i].aim(smooth(&norm, PLACES), now);
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go_on = this.update(cx, |this, cx| {
                    cx.notify();
                    this.test.cooldown(Instant::now()) > 0
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.test.target.clone() else { return };
        // (a size typed and not yet saved goes first)
        if let Some(bytes) = speed::size_bytes(self.size.read(cx).text(), self.unit).filter(|b| *b != self.test.bytes) {
            self.send(SpeedTest::settings(None, Some(bytes), None));
            self.test.bytes = bytes;
        }
        self.typed = false;
        self.send(json!({"cmd": "speed_test", "target": target}));
    }

    /// Opens a drop-down's menu under its field (`field`), as wide as it.
    fn open_menu(
        &mut self,
        entries: Vec<MenuEntry>,
        current: Option<usize>,
        field: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = crate::ui::select::menu_at(&field);
        let height = (f32::from(window.viewport_size().height) - f32::from(at.y) - 16.0).max(200.0);
        let menu = cx.new(|cx| {
            let m = ContextMenu::new(entries, window, cx).max_height(px(height.min(480.))).min_width(field.size.width);
            match current {
                Some(i) => m.highlight(i),
                None => m,
            }
        });
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, _, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }

    fn target_menu(&mut self, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_for = "target";
        let page = cx.entity().downgrade();
        let targets = self.test.targets();
        let entries = targets
            .iter()
            .map(|(id, name)| {
                let (page, id2) = (page.clone(), id.clone());
                MenuEntry::item(name.clone(), move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.test.target = Some(id2.clone());
                        cx.notify();
                    });
                })
                .checked(self.test.target.as_ref() == Some(id))
            })
            .collect();
        let current = targets.iter().position(|e| Some(&e.0) == self.test.target.as_ref());
        self.open_menu(entries, current, at, window, cx);
    }

    fn server_menu(&mut self, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_for = "server";
        let page = cx.entity().downgrade();
        let pick = |id: String| {
            let page = page.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| {
                    p.send(SpeedTest::settings(Some(&id), None, None));
                    p.test.server = id.clone();
                    cx.notify();
                });
            }
        };
        let mut entries = vec![
            MenuEntry::item(tr("Auto (the nearest server)"), pick("auto".into())).checked(self.test.server == "auto"),
        ];
        let mut current = (self.test.server == "auto").then_some(0);
        let mut group = String::new();
        for s in &self.test.servers {
            if s.group != group {
                entries.push(MenuEntry::caption(s.group.clone()));
                group = s.group.clone();
            }
            if s.id == self.test.server {
                current = Some(entries.len());
            }
            let name = if s.upload { s.name.clone() } else { format!("{} ({})", s.name, tr("download only")) };
            entries.push(MenuEntry::item(name, pick(s.id.clone())).checked(s.id == self.test.server));
        }
        // your own servers: add one; remove the chosen one
        entries.push(MenuEntry::Separator);
        let p = page.clone();
        entries.push(
            MenuEntry::item(tr("Add server"), move |window, cx| {
                let _ = p.update(cx, |p, cx| p.open_add(window, cx));
            })
            .icon("add"),
        );
        if self.test.custom_chosen() {
            let id = self.test.server.clone();
            entries.push(
                MenuEntry::item(tr("Remove server"), move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.send(json!({"cmd": "speed_server_remove", "id": id}));
                        cx.notify();
                    });
                })
                .icon("delete")
                .danger(),
            );
        }
        self.open_menu(entries, current, at, window, cx);
    }

    /// The "Add a speed test server" dialog: a name, the download address, the upload address.
    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = |label: &str, cx: &mut Context<Self>| cx.new(|cx| TextField::new(tr(label), cx));
        let fields =
            [field("Name (optional)", cx), field("Download address", cx), field("Upload address (optional)", cx)];
        let focus = fields[1].read(cx).focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
        self.adding = Some(fields);
        self.adding_closing = false;
        cx.notify();
    }

    fn close_add(&mut self, save: bool, cx: &mut Context<Self>) {
        if self.adding_closing {
            return;
        }
        if let (true, Some(f)) = (save, &self.adding) {
            let text = |i: usize| f[i].read(cx).text().trim().to_string();
            if text(1).is_empty() {
                return;
            }
            self.send(json!({"cmd": "speed_server_add", "name": text(0), "download": text(1), "upload": text(2)}));
        }
        self.adding_closing = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.adding_closing {
                    this.adding = None;
                    this.adding_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The add dialog over the window, while it is open (Enter adds, Escape closes).
    fn add_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let fields = self.adding.as_ref()?;
        let c = *Theme::colors(cx);
        let page = cx.entity().downgrade();
        let done = move |save: bool| {
            let page = page.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| p.close_add(save, cx));
            }
        };
        let size = window.viewport_size();
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .w(size.width)
                        .h(size.height)
                        .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                            // (Enter in a field; a focused button takes its own)
                            let typing =
                                this.adding.iter().flatten().any(|f| f.read(cx).focus_handle(cx).is_focused(window));
                            match e.keystroke.key.as_str() {
                                "enter" if typing => this.close_add(true, cx),
                                "escape" => this.close_add(false, cx),
                                _ => {}
                            }
                        }))
                        .child(
                            Dialog::new("speed-add", tr("Add a speed test server"))
                                .child(
                                    div()
                                        .w(px(400.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(16.))
                                        .child(
                                            div()
                                                .type_style(typescale::BODY_MEDIUM)
                                                .text_color(c.on_surface_variant)
                                                .child(tr("The download address is read up to the size chosen ({bytes} in it becomes that size). The upload address, if any, gets a POST of that many bytes. http:// or https://.")),
                                        )
                                        .children(fields.iter().cloned()),
                                )
                                .action(tr("Cancel"), done(false))
                                .action(tr("Add"), done(true))
                                .on_dismiss(done(false))
                                .shown(!self.adding_closing),
                        ),
                ),
            )
            .priority(2),
        )
    }

    fn server_name(&self) -> String {
        if self.test.server == "auto" {
            return tr("Auto (the nearest server)");
        }
        self.test.servers.iter().find(|s| s.id == self.test.server).map_or(self.test.server.clone(), |s| s.name.clone())
    }

    // ---- drawing ----

    fn controls(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let now = Instant::now();
        let busy = self.test.busy;
        let target_name = self.test.target_name().unwrap_or_default();
        let (label, enabled) = self.test.button(now);
        let streams = speed::STREAMS_SHOWN.iter().position(|n| *n == self.test.streams).unwrap_or(1);
        let field = |el: gpui::AnyElement| div().flex_1().min_w(px(if wide { 200. } else { 0. })).child(el);
        Card::new(CardStyle::Outlined)
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .when(wide, |d| d.flex_row())
                    .when(!wide, |d| d.flex_col())
                    .gap(px(16.))
                    .child(field(
                        Select::new("speed-target", tr("Measure through"), target_name)
                            .disabled(busy || self.test.targets().is_empty())
                            .open(self.menu.is_some() && self.menu_for == "target")
                            .on_open(
                                cx.listener(|this, b: &Bounds<Pixels>, window, cx| this.target_menu(*b, window, cx)),
                            )
                            .into_any_element(),
                    ))
                    .child(field(
                        Select::new("speed-server", tr("Speed test server"), self.server_name())
                            .disabled(busy)
                            .open(self.menu.is_some() && self.menu_for == "server")
                            .on_open(
                                cx.listener(|this, b: &Bounds<Pixels>, window, cx| this.server_menu(*b, window, cx)),
                            )
                            .into_any_element(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(16.))
                    // (wide enough for its label, and wider alone in its line)
                    .child(div().flex_1().min_w(px(180.)).max_w(px(240.)).child(self.size.clone()))
                    .child(
                        UNITS
                            .iter()
                            .fold(ButtonGroup::new("speed-unit", tr("Unit"), self.unit), |g, u| g.item(u.0, None))
                            .on_select(cx.listener(|this, i: &usize, _, cx| {
                                this.unit = *i;
                                if let Some(b) = speed::size_bytes(this.size.read(cx).text(), *i) {
                                    this.send(SpeedTest::settings(None, Some(b), None));
                                    this.test.bytes = b;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        // (in a narrow card the choices go under their name)
                        div()
                            .max_w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .type_style(typescale::LABEL_LARGE)
                                    .text_color(c.on_surface_variant)
                                    .child(tr("Connections at once")),
                            )
                            .child(
                                speed::STREAMS_SHOWN
                                    .iter()
                                    .fold(
                                        ButtonGroup::new("speed-streams", tr("Connections at once"), streams),
                                        |g, n| g.item(n.to_string(), None),
                                    )
                                    .on_select(cx.listener(|this, i: &usize, _, cx| {
                                        let n = speed::STREAMS_SHOWN[*i];
                                        this.send(SpeedTest::settings(None, None, Some(n)));
                                        this.test.streams = n;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .when(wide, |d| d.items_center())
                    .when(!wide, |d| d.flex_col().items_start())
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .type_style(typescale::BODY_MEDIUM)
                            .text_color(c.on_surface_variant)
                            .child(if busy { self.test.heading.clone() } else { self.test.summary() }),
                    )
                    .child(
                        Button::new("speed-start", label)
                            .icon("speed")
                            .size(ButtonSize::Medium)
                            .disabled(!enabled)
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    ),
            )
    }

    /// The run's steps (server, ping, download, upload), the figure and the line under it.
    fn figure(&self, c: &ColorRoles) -> impl IntoElement + use<> {
        let step = self.test.stage.step();
        let started = self.test.stage != Stage::Ready;
        let steps = Stage::STEPS.iter().enumerate().map(|(i, name)| {
            let (done, here) = (started && i < step, started && i == step && self.test.busy);
            let (bg, fg) = match (done, here) {
                (true, _) => (c.secondary_container, c.on_secondary_container),
                (_, true) => (c.primary, c.on_primary),
                _ => (c.surface_container_highest, c.on_surface_variant),
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_h(px(32.))
                .px(px(12.))
                .rounded_full()
                .bg(bg)
                .text_color(fg)
                .type_style(typescale::LABEL_LARGE)
                .child(motion::reveal(
                    Icon::new("check").size(px(18.)).color(fg),
                    SharedString::from(format!("speed-step-{i}")),
                    done,
                    px(18.),
                    Some(px(6.)),
                ))
                .child(tr(name))
        });
        let now = &self.test.now;
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex().flex_wrap().gap(px(8.)).children(steps))
            // (no figure before the first run; while one goes on it is only rewritten, and a new step's rises in)
            .when(started, |d| {
                d.child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.))
                        .child(motion::changed(
                            div()
                                .type_style(typescale::DISPLAY_LARGE.emphasized())
                                .figures()
                                .text_color(c.on_surface)
                                .child(now.value.clone()),
                            "speed-now",
                            &if self.test.busy { step.to_string() } else { now.value.clone() },
                        ))
                        .child(
                            div()
                                .pb(px(10.))
                                .type_style(typescale::TITLE_LARGE)
                                .text_color(c.on_surface_variant)
                                .child(now.unit.clone()),
                        ),
                )
            })
            .child(
                div()
                    .type_style(typescale::BODY_MEDIUM)
                    .figures()
                    .text_color(c.on_surface_variant)
                    .child(now.sub.clone()),
            )
    }

    /// A direction's chart: its line morphing to its points, the top's figure, the point under the pointer.
    fn chart(&self, dir: Dir, w: f32, c: &ColorRoles, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (title, pts, color, i) = match dir {
            Dir::Down => (tr("Download"), &self.test.down, c.primary, 0),
            Dir::Up => (tr("Upload"), &self.test.up, c.tertiary, 1),
        };
        let now = Instant::now();
        let heights = self.lines[i].at(now);
        let moving = self.lines[i].moving(now);
        let top = speed::top(pts.iter().map(|p| p.mbps).fold(0.0, f64::max));
        let empty =
            if pts.is_empty() { Some(if i == 1 { self.test.up_empty.clone() } else { String::new() }) } else { None };
        let hover = self.hover.filter(|h| h.0 == dir).and_then(|h| pts.get(h.1).map(|p| (h.1, *p)));
        let slot = self.charts[i].clone();
        let total = self.test.bytes;
        let h = 160.0;
        let (n, pts2) = (pts.len(), pts.clone());
        Card::new(CardStyle::Filled)
            .w(px(w))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(div().type_style(typescale::TITLE_MEDIUM).text_color(c.on_surface).child(title))
                    .child(
                        div()
                            .type_style(typescale::LABEL_MEDIUM)
                            .figures()
                            .text_color(c.on_surface_variant)
                            .child(if pts.is_empty() { String::new() } else { speed::mbps(top) }),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("speed-chart-{i}")))
                    .relative()
                    .h(px(h))
                    .w_full()
                    .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                        let Some(b) = this.charts[i].get() else { return };
                        let x = f32::from(e.position.x - b.origin.x);
                        let at = speed::nearest(&pts2, x, f32::from(b.size.width)).map(|k| (dir, k));
                        if this.hover != at {
                            this.hover = at;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if !on && this.hover.is_some_and(|h| h.0 == dir) {
                            this.hover = None;
                            cx.notify();
                        }
                    }))
                    .child(
                        canvas(
                            move |b, _, _| slot.set(Some(b)),
                            move |b, _, window, _| {
                                // the grid: the top, the middle, the floor
                                for f in [0.0, 0.5, 1.0] {
                                    let y = b.origin.y + b.size.height * f;
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(point(b.origin.x, y), gpui::size(b.size.width, px(1.))),
                                        color.opacity(0.0).blend(Hsla { a: 0.12, ..color }),
                                    ));
                                }
                                if heights.len() < 2 {
                                    return;
                                }
                                let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                                let pts = across(&heights, w, h);
                                // the area under it, then the line
                                let mut area = PathBuilder::fill();
                                curve::area(&mut area, b.origin, &pts, h);
                                if let Ok(p) = area.build() {
                                    window.paint_path(p, color.opacity(0.12));
                                }
                                let mut line = PathBuilder::stroke(px(2.));
                                curve::line(&mut line, b.origin, &pts, false);
                                if let Ok(p) = line.build() {
                                    window.paint_path(p, color);
                                }
                                if moving {
                                    window.request_animation_frame();
                                }
                            },
                        )
                        .size_full(),
                    )
                    .when_some(empty.filter(|e| !e.is_empty()), |d, e| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .type_style(typescale::BODY_MEDIUM)
                                .text_color(c.on_surface_variant)
                                .child(e),
                        )
                    })
                    .when_some(hover, |d, (k, p)| d.child(Self::tip(k, n, &p, top, total, h, color, c))),
            )
    }

    /// The point under the pointer: a dot on the line and what it shows beside it.
    #[allow(clippy::too_many_arguments)]
    fn tip(
        k: usize,
        n: usize,
        p: &SpeedPoint,
        top: f64,
        total: u64,
        h: f32,
        color: Hsla,
        c: &ColorRoles,
    ) -> impl IntoElement + use<> {
        let x = if n < 2 { 1.0 } else { k as f32 / (n - 1) as f32 };
        let y = h - (p.mbps / top).clamp(0.0, 1.0) as f32 * h;
        let lines = speed::tip(p, total);
        let right = x > 0.5;
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .left(gpui::relative(x))
                    .top(px(y - 5.))
                    .ml(px(-5.))
                    .size(px(10.))
                    .rounded_full()
                    .bg(color)
                    .border_2()
                    .border_color(c.surface_container_highest),
            )
            .child(
                div()
                    .absolute()
                    .top(px((y - 40.).clamp(0.0, h - 80.)))
                    .when(!right, |d| d.left(gpui::relative(x)).ml(px(12.)))
                    .when(right, |d| d.right(gpui::relative(1.0 - x)).mr(px(12.)))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(shape::EXTRA_SMALL)
                    .bg(c.inverse_surface)
                    .text_color(c.inverse_on_surface)
                    .type_style(typescale::BODY_SMALL)
                    .figures()
                    .whitespace_nowrap()
                    .child(div().type_style(typescale::LABEL_LARGE).child(lines[1].clone()))
                    .children(
                        lines
                            .into_iter()
                            .enumerate()
                            .filter(|(i, l)| *i != 1 && !l.is_empty())
                            .map(|(_, l)| div().child(l)),
                    ),
            )
    }

    fn results(&self, width: f32, c: &ColorRoles) -> impl IntoElement + use<> {
        let gap = 16.0;
        let cols = columns(width, 220.0, gap, 3);
        let cards = self.test.cards.iter().enumerate().map(|(i, card)| {
            let (bg, fg) = if card.failed {
                (c.error_container, c.on_error_container)
            } else {
                (c.surface_container_high, c.on_surface)
            };
            motion::appear(
                Card::new(CardStyle::Filled)
                    .bg(bg)
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().type_style(typescale::TITLE_SMALL).text_color(fg).child(card.title.clone()))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(6.))
                            .child(
                                div()
                                    .type_style(typescale::DISPLAY_SMALL.emphasized())
                                    .text_color(fg)
                                    .child(card.value.clone()),
                            )
                            .child(
                                div()
                                    .pb(px(6.))
                                    .type_style(typescale::TITLE_SMALL)
                                    .text_color(fg)
                                    .child(card.unit.clone()),
                            ),
                    )
                    .children(card.lines.iter().map(|l| {
                        div()
                            .type_style(typescale::BODY_SMALL)
                            .text_color(if card.failed { fg } else { c.on_surface_variant })
                            .child(l.clone())
                    })),
                format!("speed-card-{i}"),
                true,
                motion::From::Below(16.0),
            )
        });
        // the latency's parts as one bar
        let total: f32 = self.test.phases.iter().sum();
        let tones = [c.primary, c.secondary, c.tertiary, c.outline];
        let bar = (total > 0.0).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div().flex().h(px(8.)).rounded_full().overflow_hidden().gap(px(2.)).children(
                        self.test
                            .phases
                            .iter()
                            .zip(tones)
                            .map(|(p, t)| div().h_full().flex_basis(gpui::relative(p / total)).bg(t)),
                    ),
                )
                .child(
                    div()
                        .type_style(typescale::BODY_SMALL)
                        .text_color(c.on_surface_variant)
                        .child(self.test.phases_text.clone()),
                )
        });
        div().flex().flex_col().gap(px(16.)).child(crate::ui::tiles(cols, px(gap)).children(cards)).children(bar).when(
            !self.test.server_text.is_empty(),
            |d| {
                d.child(
                    div()
                        .type_style(typescale::BODY_SMALL)
                        .text_color(c.on_surface_variant)
                        .child(self.test.server_text.clone()),
                )
            },
        )
    }

    fn history(&self, c: &ColorRoles) -> impl IntoElement + use<> {
        let row = |at: usize, cells: [String; 5], head: bool| {
            div()
                .flex()
                .gap(px(12.))
                .py(px(8.))
                .border_b_1()
                .border_color(c.outline_variant)
                .type_style(if head { typescale::LABEL_MEDIUM } else { typescale::BODY_MEDIUM })
                .figures()
                .text_color(if head { c.on_surface_variant } else { c.on_surface })
                .children(cells.into_iter().enumerate().map(|(i, t)| {
                    div()
                        .when(i < 2, |d| d.flex_1())
                        .when(i >= 2, |d| d.w(px(96.)))
                        .min_w(px(0.))
                        .child(cut(format!("speed-was-{at}-{i}"), t))
                }))
        };
        div()
            .flex()
            .flex_col()
            .child(row(0, [tr("Through"), tr("Server"), tr("Ping"), tr("Download"), tr("Upload")], true))
            .children(self.test.history.iter().enumerate().map(|(i, r)| {
                row(i + 1, [r.target.clone(), r.server.clone(), r.ping.clone(), r.down.clone(), r.up.clone()], false)
            }))
    }
}

impl Render for SpeedPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let width = super::content_width(window);
        let wide = width >= 640.0;
        let gap = 16.0;
        let chart_w = if wide { (width - gap) / 2.0 } else { width };
        // (the window scrolls and centres the page)
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(self.controls(wide, cx))
            .child(self.figure(&c))
            .child(
                div().flex().flex_wrap().gap(px(gap)).child(self.chart(Dir::Down, chart_w, &c, cx)).child(self.chart(
                    Dir::Up,
                    chart_w,
                    &c,
                    cx,
                )),
            )
            .when(!self.test.cards.is_empty(), |d| d.child(self.results(width, &c)))
            // the result as text, for a message or a report
            .when(!self.test.text.is_empty() && !self.test.busy, |d| {
                d.child(
                    div().flex().child(
                        Button::new("speed-copy", tr("Copy result"))
                            .style(ButtonStyle::Tonal)
                            .icon("content_copy")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(this.test.text.clone()));
                                cx.emit(Copied);
                            })),
                    ),
                )
            })
            .when(!self.test.history.is_empty(), |d| d.child(section(tr("This session"), cx).child(self.history(&c))))
            .children(self.add_dialog(window, cx))
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                        .priority(1),
                )
            })
    }
}
