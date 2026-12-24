//! Home: ProxyDock's own switch, the traffic now, the cards (each with its switch) and the switch blocks, as the
//! core tells them. A press only asks the core: what is shown changes with its answer, so a change it refuses (or
//! that the app lock holds back) is never shown as done.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Context, Entity, EventEmitter, IntoElement, MouseMoveEvent, ParentElement, Pixels, Render, SharedString,
    Styled, Window, div, prelude::*, px,
};
use serde_json::{Value, json};

use proxydock_core::{i18n::tr, log::fmt_size};

use super::{page_title, profiles::ProfilesView, section};
use crate::{
    layout::columns,
    panel::{link::Sender, state::rate},
    theme::{ColorRoles, Theme, space, typescale},
    ui::{
        self, Button, ButtonSize, ButtonStyle, Card, CardStyle, Icon, ListItem, StyledExt,
        chart::{Axes, chart, cross, down_up, legend},
        list,
    },
    work::{
        home::{CardState, Home},
        settings::bypass::{Tone, Vms},
        stats::{ago, axis, times, top},
    },
};

pub struct HomePage {
    pub home: Home,
    core: Option<Sender>,
    profiles: Entity<ProfilesView>,
    /// how many routines there are, and those active now
    routines: (usize, Vec<String>),
    vms: Vms,
    /// where the graph is, and the second under the pointer
    chart: Rc<Cell<Option<Bounds<Pixels>>>>,
    hover: Option<usize>,
}

/// A page to go to (a narrow window has no place for these in its bar).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Open {
    Stats,
    Conns,
    Routines,
    /// the settings of the direct line VMs
    Vms,
    /// the steps of a new proxy
    NewProxy,
}

impl EventEmitter<Open> for HomePage {}

/// The mark of a card that leads to a page.
fn more_there(c: &ColorRoles) -> impl IntoElement + use<> {
    Icon::new("chevron_right").size(px(20.)).color(c.on_surface_variant)
}

impl HomePage {
    pub fn new(core: Option<Sender>, profiles: Entity<ProfilesView>) -> Self {
        Self {
            home: Home::default(),
            core,
            profiles,
            routines: (0, vec![]),
            vms: Vms::default(),
            chart: Rc::default(),
            hover: None,
        }
    }

    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        if self.home.apply(v) {
            cx.notify();
        }
    }

    pub fn show_routines(&mut self, n: usize, active: Vec<String>, cx: &mut Context<Self>) {
        let new = (n, active);
        if self.routines != new {
            self.routines = new;
            cx.notify();
        }
    }

    pub fn show_vms(&mut self, vms: Vms, cx: &mut Context<Self>) {
        if self.vms != vms {
            self.vms = vms;
            cx.notify();
        }
    }

    /// The direct line VMs, each with its switch (none where there can be none).
    fn vms(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let c = *Theme::colors(cx);
        let vms = &self.vms;
        if vms.items.is_empty() && !vms.available {
            return None;
        }
        let mut rows: Vec<ListItem> = (vms.items.iter())
            .map(|vm| {
                let name = vm.name.clone();
                let (icon, color) = match vm.tone {
                    Tone::Bad => ("warning", c.error),
                    Tone::Good | Tone::Warn | Tone::Busy if vm.running && vm.enabled => ("memory", c.primary),
                    _ => ("memory", c.on_surface_variant),
                };
                ListItem::new(SharedString::from(format!("home-vm-{name}")), vm.label.clone())
                    .supporting(vm.short())
                    .leading_element(Icon::new(icon).size(px(20.)).color(color))
                    .waiting(vm.tone == Tone::Busy)
                    .switch(
                        vm.enabled && vm.ready,
                        vm.ready && vms.available && !vms.working,
                        cx.listener(move |this, on: &bool, _, _| {
                            this.send(json!({"cmd": "bypass_enable", "name": name, "on": on}))
                        }),
                    )
            })
            .collect();
        if rows.is_empty() {
            rows.push(
                ListItem::new("open-vms", tr("Make one"))
                    .supporting(tr("No VM yet"))
                    .leading("memory")
                    .trailing(Icon::new("chevron_right").size(px(20.)).color(c.on_surface_variant))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Open::Vms))),
            );
        }
        Some(section(tr("Direct line VMs"), cx).child(list(c.surface_container, rows)))
    }

    /// The last minute, down and up.
    fn graph(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (c, h) = (*Theme::colors(cx), &self.home);
        let colors = down_up(cx);
        let title = tr("Throughput (last 60 s)");
        let peak = tr("max {fmt_rate}").replace("{fmt_rate}", &rate(h.peak()));
        let names = [tr("Download"), tr("Upload")];
        let spoken = format!("{title}, {}: {}, {}: {}, {peak}", names[0], rate(h.down), names[1], rate(h.up));
        let quiet = |d: gpui::Div| d.type_style(typescale::BODY_MEDIUM).figures().text_color(c.on_surface_variant);
        let (lines, n, top) = (h.lines(), h.minute.len(), top(h.peak()));
        let axes = Axes::even(top, 4, |v| if n == 0 { String::new() } else { axis(v) }).along(times(n, 0));
        let tip = self.hover.filter(|i| *i < n && n > 1).map(|i| {
            let row = |k: usize| (Some(colors[k]), names[k].clone(), rate(lines[k][i]));
            cross(i as f32 / (n - 1) as f32, ago(n - 1 - i, 0), vec![row(0), row(1)], &c)
        });
        let legend = legend(names.clone().into_iter().zip(colors).map(|(name, color)| (name, color, false)), &c);
        let plot = chart(lines.into_iter().zip(colors), top, &axes, c.outline_variant, true, self.chart.clone());
        let plot = div()
            .id("home-chart")
            .debug_selector(|| "home-chart".into())
            .relative()
            .size_full()
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let Some(b) = this.chart.get().filter(|_| n > 1) else { return };
                let part = ((e.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                let at = Some((part * (n - 1) as f32).round() as usize);
                if this.hover != at {
                    this.hover = at;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if !on && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .child(plot.size_full())
            .children(tip);
        Card::new(CardStyle::Outlined)
            .on_click("home-graph", spoken, cx.listener(|_, _, _, cx| cx.emit(Open::Stats)))
            .w_full()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                quiet(div())
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .justify_between()
                            .gap_x(px(16.))
                            .child(div().type_style(typescale::LABEL_LARGE).child(title))
                            .child(peak),
                    )
                    .child(more_there(&c)),
            )
            .child(axes.around(plot, 128., None, cx))
            .child(legend)
    }

    fn routines(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let (n, active) = &self.routines;
        let (name, more) = match (n, active.is_empty()) {
            (0, _) => (tr("Add a routine"), String::new()),
            (_, true) => (tr("Routines"), tr("None is active")),
            _ => (tr("Routines"), format!("{}: {}", tr("Active"), active.join(", "))),
        };
        let row = ListItem::new("open-routines", name)
            .leading("bolt")
            .trailing(Icon::new("chevron_right").size(px(20.)).color(c.on_surface_variant))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Open::Routines)));
        list(c.surface_container, [if more.is_empty() { row } else { row.supporting(more) }])
    }

    fn send(&self, v: Value) {
        if let Some(c) = &self.core {
            c.send(&v);
        }
    }

    fn hero(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let on = self.home.app_on;
        let title = tr(if on { "ProxyDock is on" } else { "ProxyDock is off" });
        let more = tr(if on {
            "Each proxy runs as you set it"
        } else {
            "Every connection is refused (a kill switch). Each proxy keeps its own on / off"
        });
        let (fg, quiet) =
            if on { (c.on_primary_container, c.on_primary_container) } else { (c.on_surface, c.on_surface_variant) };
        Card::new(CardStyle::Filled)
            .bg(if on { c.primary_container } else { c.surface_container_highest })
            .w_full()
            .p(px(if compact { 20. } else { 32. }))
            .flex()
            .when(compact, |d| d.flex_col().items_start())
            .when(!compact, |d| d.items_center())
            .gap(px(24.))
            .child(
                Button::new("power", title.clone())
                    .icon("power_settings_new")
                    .size(if compact { ButtonSize::Large } else { ButtonSize::ExtraLarge })
                    .selected(on)
                    .icon_only(true)
                    .disabled(self.core.is_none())
                    .on_click(cx.listener(move |this, _, _, _| this.send(json!({"cmd": "home_power", "on": !on})))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .when(!compact, |d| d.flex_1())
                    .gap(px(4.))
                    .child(div().type_style(typescale::HEADLINE_MEDIUM.emphasized()).text_color(fg).child(title))
                    .child(div().type_style(typescale::BODY_LARGE).text_color(quiet).child(more))
                    .child(
                        div().type_style(typescale::BODY_MEDIUM).figures().text_color(quiet).child(self.home.status()),
                    ),
            )
    }

    fn tiles(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (c, h) = (*Theme::colors(cx), &self.home);
        // (a figure and its unit stay on one line)
        let total = |b: f64| tr("total {fmt_size}").replace("{fmt_size}", &fmt_size(b).replace(' ', "\u{a0}"));
        let tiles = [
            ("arrow_downward", "Download", rate(h.down), total(h.down_total), Open::Stats),
            ("arrow_upward", "Upload", rate(h.up), total(h.up_total), Open::Stats),
            (
                "devices",
                "Connections",
                (h.tcp + h.udp).to_string(),
                format!("TCP {} · UDP {}", h.tcp, h.udp),
                Open::Conns,
            ),
        ];
        let cols = columns(width, 200.0, 16.0, 3);
        // (one under the other, each is a row with its figure at the end: the cards stay within reach)
        let row = cols == 1;
        ui::tiles(cols, px(if row { 8. } else { 16. })).children(tiles.into_iter().map(
            |(icon, label, value, more, to)| {
                let spoken = format!("{}, {value}, {more}", tr(label));
                let badge = div()
                    .size(px(40.))
                    .flex_none()
                    .rounded_full()
                    .bg(c.secondary_container)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon).color(c.on_secondary_container));
                let id = SharedString::from(format!("home-{label}"));
                let label = div()
                    .flex_1()
                    .min_w_0()
                    .type_style(typescale::LABEL_LARGE)
                    .text_color(c.on_surface_variant)
                    .child(tr(label));
                let value = div()
                    .flex_none()
                    .type_style(if row { typescale::TITLE_LARGE } else { typescale::HEADLINE_SMALL }.emphasized())
                    .figures()
                    .text_color(c.on_surface)
                    .child(value);
                let more =
                    div().type_style(typescale::BODY_MEDIUM).figures().text_color(c.on_surface_variant).child(more);
                let card = Card::new(CardStyle::Outlined).p(px(16.)).flex().gap(px(12.)).on_click(
                    id,
                    spoken,
                    cx.listener(move |_, _, _, cx| cx.emit(to)),
                );
                if row {
                    let texts = div().flex_1().min_w_0().flex().flex_col().child(label).child(more);
                    card.items_center().child(badge).child(texts).child(value).child(more_there(&c))
                } else {
                    let head = div().flex().items_center().gap(px(12.)).child(badge).child(label).child(more_there(&c));
                    card.flex_col().child(head).child(value).child(more)
                }
            },
        ))
    }

    /// A proxy made step by step.
    fn new_proxy(&self, style: ButtonStyle, cx: &mut Context<Self>) -> Button {
        Button::new("new-proxy", tr("New proxy")).style(style).icon("add").on_click(cx.listener(|_, _, _, cx| {
            cx.emit(Open::NewProxy);
        }))
    }

    /// What is done with all proxies: stopping those that run (there is nothing to press while none does), a new one.
    fn proxy_buttons(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.home.cards.is_empty() {
            return None;
        }
        let new = self.new_proxy(ButtonStyle::Text, cx);
        Some(div().flex().gap(px(8.)).children(self.stop_all(cx)).child(new).into_any_element())
    }

    fn stop_all(&self, cx: &mut Context<Self>) -> Option<Button> {
        self.home.cards.iter().any(|c| c.state.on()).then(|| {
            Button::new("stop-all", tr("Stop all"))
                .style(ButtonStyle::Text)
                .icon("stop_circle")
                .on_click(cx.listener(|this, _, _, _| this.send(json!({"cmd": "stop_all"}))))
        })
    }

    fn cards(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        if self.home.cards.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.))
                .type_style(typescale::BODY_MEDIUM)
                .text_color(c.on_surface_variant)
                .child(tr("No proxy yet: make one here, or add blocks on the canvas"))
                .child(self.new_proxy(ButtonStyle::Filled, cx))
                .into_any_element();
        }
        list(
            c.surface_container,
            self.home.cards.iter().map(|card| {
                let id = card.id.clone();
                let failed = card.state == CardState::Error;
                let (icon, color) = match card.state {
                    CardState::Error => ("warning", c.error),
                    s if s.on() => ("dns", c.primary),
                    _ => ("dns", c.on_surface_variant),
                };
                let row = ListItem::new(SharedString::from(format!("card-{}", card.id)), card.name.clone())
                    .supporting(card.text())
                    .leading_element(Icon::new(icon).size(px(20.)).color(color))
                    .waiting(card.state == CardState::Starting)
                    .switch(
                        card.state.on(),
                        true,
                        cx.listener(move |this, on: &bool, _, _| {
                            this.send(json!({"cmd": if *on { "start" } else { "stop" }, "id": id}))
                        }),
                    );
                // (what went wrong is read whole)
                if failed { row.wrap() } else { row }
            }),
        )
        .into_any_element()
    }

    fn switches(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        list(
            Theme::colors(cx).surface_container,
            self.home.switches.iter().map(|s| {
                let id = s.id.clone();
                ListItem::new(SharedString::from(format!("switch-{}", s.id)), s.name.clone())
                    .supporting(format!("→ {}", s.to))
                    .leading("alt_route")
                    .switch(
                        s.on,
                        true,
                        cx.listener(move |this, on: &bool, _, _| {
                            this.send(json!({"cmd": "set_switch", "id": id, "on": on}))
                        }),
                    )
            }),
        )
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = super::content_width(window);
        div()
            .flex()
            .flex_col()
            .gap(space::XL)
            .child(page_title(tr("Home"), cx))
            .child(self.hero(width < 520.0, cx))
            .child(section(tr("Traffic"), cx).child(self.tiles(width, cx)).child(self.graph(cx)))
            .child(super::section_with(tr("Proxies"), self.proxy_buttons(cx), cx).child(self.cards(cx)))
            .when(!self.home.switches.is_empty(), |d| d.child(section(tr("Switches"), cx).child(self.switches(cx))))
            .children(self.vms(cx))
            .child(self.profiles.clone())
            .child(section(tr("Routines"), cx).child(self.routines(cx)))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    #[gpui::test]
    fn the_page_is_drawn_with_and_without_cards(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, cx| {
            let profiles = cx.new(|_| ProfilesView::new(None));
            HomePage::new(None, profiles)
        });
        cx.run_until_parked();
        page.update(cx, |p, cx| {
            p.core_event(
                &json!({"ev": "hello", "settings": {"app_on": true},
                    "cards": [{"id": "a", "name": "Mixed", "summary": "SOCKS5 :1", "state": "error", "error": "taken"}],
                    "canvas": {"nodes": [{"key": "s", "title": "Work", "switch": true, "switch_to": "Tokyo"}]}}),
                cx,
            )
        });
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.home.app_on && p.home.switches.len() == 1));
        page.update(cx, |p, cx| {
            assert!(p.stop_all(cx).is_none(), "none runs");
            p.core_event(&json!({"ev": "card", "card": {"id": "a", "state": "running"}}), cx);
            assert!(p.stop_all(cx).is_some());
        });
        // (no VM and none can be made: nothing of them)
        page.update(cx, |p, cx| {
            assert!(p.vms(cx).is_none());
            p.show_vms(Vms { available: true, ..Default::default() }, cx);
            assert!(p.vms(cx).is_some());
        });
        cx.run_until_parked();
    }

    struct Three;
    impl Render for Three {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            // (856 is no multiple of three: wrapped cards of a third each came out a pixel too wide)
            div().w(px(856.)).child(
                ui::tiles(3, px(16.))
                    .children(["one", "two", "three"].map(|n| div().h(px(20.)).debug_selector(move || n.into()))),
            )
        }
    }

    #[gpui::test]
    fn three_tiles_stay_in_one_row(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Three);
        cx.run_until_parked();
        let (one, three) = (cx.debug_bounds("one").unwrap(), cx.debug_bounds("three").unwrap());
        assert_eq!(one.top(), three.top());
        assert!(three.right() <= px(857.) && three.size.width > px(270.), "{three:?}");
    }
}
