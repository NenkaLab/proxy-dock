//! Connections: what is open through the cards now, filtered by words, one or all that are shown closed. The core
//! is asked once a second while the page is drawn. The state is `work::conns`, this only draws it.

use std::{
    ops::Range,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Role, SharedString, Styled,
    Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use crate::{
    layout::SizeClass,
    panel::link::Sender,
    theme::{ColorRoles, Theme, look::tall, shape, state, typescale},
    ui::{
        Button, ButtonStyle, IconButton, ListItem, SearchBar, StyledExt, TextField, scrollbar::scrollbar,
        text_field::TextChanged,
    },
    work::conns::Conns,
};

pub struct ConnsPage {
    conns: Conns,
    core: Option<Sender>,
    words: Entity<TextField>,
    scroll: UniformListScrollHandle,
    /// when the core was last asked
    asked: Option<Instant>,
    _words: Subscription,
}

impl ConnsPage {
    pub fn new(core: Option<Sender>, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| TextField::new(tr("Filter (site, program, card, exit…)"), cx).search());
        let sub = cx.subscribe(&words, |this, field, _: &TextChanged, cx| {
            let text = field.read(cx).text().to_string();
            this.conns.search(&text);
            cx.notify();
        });
        Self { conns: Conns::default(), core, words, scroll: UniformListScrollHandle::new(), asked: None, _words: sub }
    }

    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        self.conns.apply(&v["list"], now);
        cx.notify();
    }

    fn send(&self, v: Value) {
        if let Some(c) = &self.core {
            c.send(&v);
        }
    }

    /// Asks for the list (each second while the page is shown).
    pub fn ask(&mut self) {
        self.asked = Some(Instant::now());
        self.send(json!({"cmd": "connections"}));
    }

    /// Ctrl+F.
    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.words.focus_handle(cx), cx);
    }

    /// Closes the connection in row `i` (None: all that are shown).
    fn close(&mut self, i: Option<usize>) {
        let one = i.and_then(|i| self.conns.at(i));
        if i.is_some() && one.is_none() {
            return;
        }
        self.send(self.conns.close(one));
        self.ask();
    }

    fn row(&self, i: usize, wide: bool, c: &ColorRoles, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let conn = self.conns.at(i)?;
        let key = conn.key();
        let (kind, bg, fg) = if conn.udp {
            ("UDP", c.tertiary_container, c.on_tertiary_container)
        } else {
            ("TCP", c.secondary_container, c.on_secondary_container)
        };
        let badge = div()
            .flex_none()
            .size(tall(40., cx))
            .rounded_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .type_style(typescale::LABEL_SMALL)
            .text_color(fg)
            .child(kind);
        let rate = conn.rate();
        // (a narrow row has its traffic before the rest)
        let more = if wide || rate.is_empty() { conn.detail.clone() } else { format!("{rate} · {}", conn.detail) };
        let shown_rate = div()
            .flex_none()
            .type_style(typescale::LABEL_MEDIUM)
            .figures()
            .text_color(c.on_surface_variant)
            .child(rate);
        let close = IconButton::new(format!("conn-close-{key}"), "close", tr("Close the connection"))
            .disabled(conn.over)
            .on_click(cx.listener(move |this, _, _, _| this.close(Some(i))));
        let end = div().flex_none().flex().items_center().gap(px(8.)).when(wide, |d| d.child(shown_rate)).child(close);
        let item = ListItem::new(SharedString::from(format!("conn-{key}")), conn.target.clone())
            .supporting(more)
            .leading_element(badge)
            .trailing(end)
            .segment(c.surface_container, i == 0, i + 1 == self.conns.len());
        Some(
            div()
                .w_full()
                .pb(px(2.))
                .debug_selector(|| format!("conn-row-{i}"))
                .when(conn.over, |d| d.opacity(state::DISABLED_CONTENT))
                .child(item),
        )
    }

    fn list(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let rows = uniform_list(
            "conn-rows",
            self.conns.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range.filter_map(|i| this.row(i, wide, &c, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let base = self.scroll.0.borrow().base_handle.clone();
        let empty = if self.conns.len() == 0 { self.conns.empty() } else { String::new() };
        div()
            .id("conn-list")
            .role(Role::List)
            .aria_label(tr("Connections"))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_hover(cx.listener(|this, on: &bool, _, _| {
                if this.conns.hold(*on) {
                    this.ask();
                }
            }))
            .child(div().size_full().rounded(shape::LARGE).overflow_hidden().child(rows))
            .child(scrollbar(&c, &base, 0.))
            .when(!empty.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .type_style(typescale::BODY_LARGE)
                        .text_color(c.on_surface_variant)
                        .child(empty),
                )
            })
    }
}

impl Render for ConnsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // (the page was just opened: not only with the next second)
        if self.asked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.ask();
        }
        let c = *Theme::colors(cx);
        let margin = SizeClass::of(f32::from(window.viewport_size().width)).margin();
        let wide = px(super::content_width(window)) >= tall(560., cx);
        let button = Button::new("conn-close-shown", tr("Close shown"))
            .icon("close")
            .style(ButtonStyle::Tonal)
            .icon_only(!wide)
            .disabled(!self.conns.any_open())
            .on_click(cx.listener(|this, _, _, _| this.close(None)));
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(super::page_title(tr("Connections"), cx)))
            .child(button);
        let search = SearchBar::new("conn-search", self.words.clone()).on_clear(cx.listener(|this, _, window, cx| {
            this.words.update(cx, |f, cx| f.set_text("", cx));
            this.conns.search("");
            this.search(window, cx);
            cx.notify();
        }));
        let summary = div()
            .min_h(tall(20., cx))
            .type_style(typescale::BODY_MEDIUM)
            .figures()
            .text_color(c.on_surface_variant)
            .when(self.conns.known, |d| d.child(self.conns.summary()));
        div().size_full().flex().justify_center().p(px(margin)).child(
            div()
                .w_full()
                .max_w(px(super::MAX_CONTENT))
                .h_full()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(head)
                .child(search)
                .child(summary)
                .child(self.list(wide, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};

    use super::*;

    #[gpui::test]
    fn the_rows_wait_for_the_pointer_to_leave(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, cx| ConnsPage::new(None, cx));
        let told = |cx: &mut gpui::VisualTestContext, ids: Range<u32>| {
            let list: Vec<Value> =
                ids.map(|i| json!({"card": "a", "id": i.to_string(), "target": i.to_string()})).collect();
            page.update(cx, |p, cx| p.core_event(&json!({"ev": "connections", "list": list}), cx));
            cx.run_until_parked();
        };
        let first = |cx: &mut gpui::VisualTestContext| page.read_with(cx, |p, _| p.conns.at(0).unwrap().target.clone());
        told(cx, 0..200);
        assert!(cx.debug_bounds("conn-row-150").is_none(), "only the rows in view are drawn");
        let at = cx.debug_bounds("conn-row-0").unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        told(cx, 5..200);
        assert_eq!(first(cx), "0");
        cx.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, Modifiers::default());
        told(cx, 5..200);
        assert_eq!(first(cx), "5");
    }
}
