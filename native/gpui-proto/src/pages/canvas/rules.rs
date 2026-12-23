//! The rule tester: a small sheet over the canvas's lower right corner. A site or an address goes in, the core says
//! which way a card would send it (ev "rule_test"), and that way stays lit on the board beside the sheet until it
//! closes.

use std::{cell::Cell, net::IpAddr, rc::Rc};

use gpui::{
    AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Pixels, Role, SharedString, Styled, Subscription, Window, canvas, div, prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::CanvasPage;
use crate::{
    canvas::geom::Rect,
    theme::{Theme, shape, typescale},
    ui::{
        Button, ButtonStyle, IconButton, StyledExt, TextField, elevation, motion, select::Dropdown,
        text_field::TextChanged,
    },
};

/// its width where there is room, and the room around it
const WIDTH: f32 = 360.0;
const AROUND: f32 = 16.0;
/// from the canvas's bottom: over the toolbar
const BELOW: f32 = 96.0;
/// the canvas is wide enough for the board to show beside the sheet, not only over it
const BESIDE: f32 = 660.0;
/// the least room worth moving a way into
const LEAST: f32 = 160.0;

const HOST: usize = 0;
const PORT: usize = 1;
const PROGRAM: usize = 2;
const CLIENT: usize = 3;

pub(super) struct Rules {
    fields: [Entity<TextField>; 4],
    _typed: [Subscription; 4],
    /// the card asked about ("": the first)
    card: String,
    /// what the core said
    answer: String,
    /// on a narrow canvas: only the site and the answer show, for the way to have room over the sheet
    folded: bool,
    closing: bool,
    /// a menu that is still open opened it
    from_menu: bool,
    /// where the sheet is in the window
    at: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// What the site's box holds, as a host and maybe a port: an address copied from a browser is cut down to them.
fn site(text: &str) -> (String, Option<u16>) {
    let text = text.trim();
    let Some((scheme, rest)) = text.split_once("://") else { return (text.to_string(), None) };
    let place = rest.split(['/', '?', '#']).next().unwrap_or("");
    let place = place.rsplit('@').next().unwrap_or("");
    let port = match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => Some(80),
        _ => None,
    };
    if let Some((host, after)) = place.strip_prefix('[').and_then(|p| p.split_once(']')) {
        return (host.to_string(), after.strip_prefix(':').and_then(|p| p.parse().ok()).or(port));
    }
    match place.rsplit_once(':') {
        Some((host, p)) => (host.to_string(), p.parse().ok().or(port)),
        None => (place.to_string(), port),
    }
}

/// What to ask the core about `card`, or which box is wrong and why.
fn question(card: &str, [host, port, program, client]: [&str; 4]) -> Result<Value, (usize, String)> {
    let (host, its_port) = site(host);
    if host.is_empty() {
        return Err((HOST, tr("Type a site name or an address")));
    }
    let port = match port.trim() {
        "" => its_port.unwrap_or(443),
        p => match p.parse::<u16>() {
            Ok(n) if n > 0 => n,
            _ => return Err((PORT, tr("A port is a number from 1 to 65535"))),
        },
    };
    let client = client.trim();
    if !client.is_empty() && client.parse::<IpAddr>().is_err() {
        return Err((CLIENT, tr("Not an IP address: {value}").replace("{value}", client)));
    }
    Ok(json!({"cmd": "rule_test", "card": card, "host": host, "port": port.to_string(), "process": program.trim(),
        "source": client}))
}

impl CanvasPage {
    /// The core's cards (id, name), as it sends them with the board.
    pub fn core_cards(&mut self, cards: &Value) {
        let Some(cards) = cards.as_array() else { return };
        let s = |c: &Value, k: &str| c[k].as_str().unwrap_or("").to_string();
        self.cards = cards.iter().map(|c| (s(c, "id"), s(c, "name"))).collect();
    }

    pub(super) fn open_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rules.is_none() {
            let fields = ["Site or address", "Port", "Program (optional)", "Client address (optional)"]
                .map(|l| cx.new(|cx| TextField::new(tr(l), cx)));
            fields[PORT].update(cx, |f, cx| f.set_text("443", cx));
            let _typed = [HOST, PORT, PROGRAM, CLIENT].map(|i| {
                // (what was wrong with it is being put right)
                cx.subscribe(&fields[i], |_, f, _: &TextChanged, cx| f.update(cx, |f, _| f.set_supporting(None, false)))
            });
            let (card, answer) = Default::default();
            self.rules = Some(Rules {
                fields,
                _typed,
                card,
                answer,
                folded: false,
                closing: false,
                from_menu: false,
                at: Rc::default(),
            });
        }
        if let Some(r) = &mut self.rules {
            (r.closing, r.from_menu) = (false, self.menu.is_some());
            let host = r.fields[HOST].read(cx).focus_handle(cx);
            window.focus(&host, cx);
        }
        cx.notify();
    }

    /// The site's box, if the menu that closes now has opened the tester: the keyboard goes there.
    pub(super) fn rules_from_menu(&mut self, cx: &Context<Self>) -> Option<FocusHandle> {
        let r = self.rules.as_mut()?;
        std::mem::take(&mut r.from_menu).then(|| r.fields[HOST].read(cx).focus_handle(cx))
    }

    pub(super) fn toggle_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.testing_rules() { self.close_rules(window, cx) } else { self.open_rules(window, cx) }
    }

    pub(super) fn close_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.rules.as_mut().filter(|r| !r.closing) else { return };
        r.closing = true;
        self.end_way(cx);
        window.focus(&self.focus, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |p, cx| {
                if p.rules.as_ref().is_some_and(|r| r.closing) {
                    p.rules = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether the tester is open (a way it lit stays).
    pub(super) fn testing_rules(&self) -> bool {
        self.rules.as_ref().is_some_and(|r| !r.closing)
    }

    fn ask_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.rules else { return };
        let Some((card, _)) = self.cards.iter().find(|c| c.0 == r.card).or(self.cards.first()) else { return };
        let texts = r.fields.each_ref().map(|f| f.read(cx).text().to_string());
        match question(card, texts.each_ref().map(String::as_str)) {
            Ok(v) => self.send(v),
            Err((i, why)) => {
                let field = r.fields[i].clone();
                field.update(cx, |f, cx| {
                    f.set_supporting(Some(why.into()), true);
                    window.focus(&f.focus_handle(cx), cx);
                    cx.notify();
                });
            }
        }
    }

    /// The core's answer (ev "rule_test"): its words, and the links of the way.
    pub fn rules_answer(&mut self, v: &Value, cx: &mut Context<Self>) {
        if !self.testing_rules() {
            return;
        }
        let narrow = self.size().0 < BESIDE;
        if let Some(r) = &mut self.rules {
            r.folded = narrow;
            r.answer = v["text"].as_str().unwrap_or("").to_string();
        }
        let wires: Vec<usize> =
            v["links"].as_array().into_iter().flatten().filter_map(|l| Some(l.as_u64()? as usize)).collect();
        if !self.light(wires) {
            self.way = None;
        }
        cx.notify();
    }

    /// The part of the canvas (from its top left corner) that neither the toolbar nor the tester covers.
    pub(super) fn open_part(&self) -> (f32, f32) {
        let (w, h) = self.size();
        let whole = (w, (h - BELOW).max(h / 2.0));
        let (true, Some(at), Some(b)) =
            (self.testing_rules(), self.rules.as_ref().and_then(|r| r.at.get()), self.bounds)
        else {
            return whole;
        };
        let at = Rect::new(f32::from(at.left() - b.left()), f32::from(at.top() - b.top()), 0.0, 0.0);
        let part = if w >= BESIDE { (at.x, whole.1) } else { (w, at.y) };
        if part.0 < LEAST || part.1 < LEAST { whole } else { part }
    }

    pub(super) fn rules_sheet(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let r = self.rules.as_ref()?;
        let c = *Theme::colors(cx);
        let (w, h) = self.size();
        let narrow = w < BESIDE;
        let folded = narrow && r.folded;
        let names: Vec<SharedString> = self.cards.iter().map(|c| c.1.clone().into()).collect();
        let now = self.cards.iter().position(|c| c.0 == r.card).unwrap_or(0);
        let [host, port, program, client] = r.fields.clone();
        let place = r.at.clone();
        let words =
            {
                let mut lines = r.answer.lines().map(|l| SharedString::from(l.to_string()));
                lines.next().map(|first| {
                    div()
                        .id("rules-answer")
                        .debug_selector(|| "rules-answer".into())
                        .role(Role::Status)
                        .aria_label(r.answer.clone())
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().type_style(typescale::TITLE_SMALL).text_color(c.on_surface).child(first))
                        .children(lines.map(|l| {
                            div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(l)
                        }))
                })
            };
        let sheet = div()
            .id("rules-sheet")
            .debug_selector(|| "rules-sheet".into())
            .role(Role::Dialog)
            .aria_label(tr("Test rules"))
            .occlude()
            .w_full()
            .max_h(px((h - BELOW - AROUND).max(LEAST)))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(24.))
            .rounded(shape::LARGE)
            .bg(c.surface_container_low)
            .shadow(elevation(&c, 1))
            .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                // (Enter in a field; a focused button takes its own)
                "enter" if t.rules.as_ref().is_some_and(|r| r.fields.iter().any(|f| f.read(cx).is_focused(window))) => {
                    t.ask_rules(window, cx)
                }
                "escape" => {
                    cx.stop_propagation();
                    t.close_rules(window, cx)
                }
                _ => {}
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .type_style(typescale::TITLE_LARGE)
                            .text_color(c.on_surface)
                            .child(tr("Test rules")),
                    )
                    .when(narrow && !names.is_empty(), |d| {
                        let (icon, label) =
                            if folded { ("unfold_more", "Expand") } else { ("unfold_less", "Collapse") };
                        d.child(IconButton::new("rules-fold", icon, tr(label)).on_click(cx.listener(
                            |t, _: &ClickEvent, _, cx| {
                                if let Some(r) = &mut t.rules {
                                    r.folded = !r.folded;
                                    cx.notify();
                                }
                            },
                        )))
                    })
                    .child(
                        IconButton::new("rules-close", "close", tr("Close"))
                            .on_click(cx.listener(|t, _: &ClickEvent, window, cx| t.close_rules(window, cx))),
                    ),
            )
            .map(|d| {
                if names.is_empty() {
                    return d.child(
                        div()
                            .type_style(typescale::BODY_MEDIUM)
                            .text_color(c.on_surface_variant)
                            .child(tr("No cards yet")),
                    );
                }
                let card =
                    Dropdown::new("rules-card", tr("Card"), &names, now).on_pick(cx.listener(|t, i: &usize, _, cx| {
                        let id = t.cards.get(*i).map(|c| c.0.clone());
                        if let (Some(r), Some(id)) = (&mut t.rules, id) {
                            r.card = id;
                            cx.notify();
                        }
                    }));
                d.when(!folded, |d| d.child(card))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(div().flex_1().min_w(px(0.)).child(host))
                            .child(div().w(px(96.)).flex_none().child(port)),
                    )
                    .when(!folded, |d| d.child(program).child(client))
                    .children(words)
                    .child(
                        div().flex().justify_end().child(
                            Button::new("rules-run", tr("Test"))
                                .style(ButtonStyle::Filled)
                                .on_click(cx.listener(|t, _: &ClickEvent, window, cx| t.ask_rules(window, cx))),
                        ),
                    )
            });
        let measure = canvas(move |b, _, _| place.set(Some(b)), |_, _, _, _| {}).absolute().inset_0();
        Some(
            div()
                .absolute()
                .bottom(px(BELOW))
                .right(px(AROUND))
                .w(px(WIDTH.min(w - 2.0 * AROUND)))
                .child(measure)
                .child(motion::appear(sheet, "rules-in", !r.closing, motion::From::Below(24.0))),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, size};

    use super::*;

    #[test]
    fn a_browsers_address_is_cut_down_to_its_site() {
        let s = |t: &str| site(t);
        assert_eq!(s(" example.com "), ("example.com".into(), None));
        assert_eq!(s("https://user@example.com/a:b?c"), ("example.com".into(), None));
        assert_eq!(s("http://example.com"), ("example.com".into(), Some(80)));
        assert_eq!(s("https://example.com:8443/x"), ("example.com".into(), Some(8443)));
        assert_eq!(s("https://[2001:db8::1]:444/"), ("2001:db8::1".into(), Some(444)));
        assert_eq!(s("2001:db8::1"), ("2001:db8::1".into(), None));
    }

    #[test]
    fn what_is_wrong_is_said_at_its_box() {
        let ask = |t: [&str; 4]| question("a", t).map_err(|e| e.0);
        assert_eq!(ask(["", "", "", ""]), Err(HOST));
        assert_eq!(ask(["x.test", "0", "", ""]), Err(PORT));
        assert_eq!(ask(["x.test", "70000", "", ""]), Err(PORT));
        assert_eq!(ask(["x.test", "", "", "me"]), Err(CLIENT));
        let v = ask(["x.test", " 80 ", " app.exe ", "10.0.0.2"]).unwrap();
        assert_eq!(
            v,
            json!({"cmd": "rule_test", "card": "a", "host": "x.test", "port": "80", "process": "app.exe",
                "source": "10.0.0.2"})
        );
        assert_eq!(ask(["http://x.test/", "", "", ""]).unwrap()["port"], "80");
    }

    #[gpui::test]
    fn on_a_narrow_canvas_it_folds_and_the_way_is_over_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
        cx.simulate_resize(size(px(500.), px(690.)));
        let frames = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update(|window, cx| window.simulate_next_frame(cx));
            }
            cx.run_until_parked();
        };
        page.update_in(cx, |p, window, cx| {
            let node = |key: &str, y: i32| json!({"key": key, "kind": 1, "title": key, "y": y, "ins": 1, "outs": 1});
            let link = json!({"from": "a", "out": 0, "to": "b", "in": 0});
            p.core_canvas(&json!({"nodes": [node("a", 0), node("b", 900)], "links": [link]}), cx);
            p.core_cards(&json!([{"id": "a", "name": "A"}]));
            p.open_rules(window, cx);
        });
        frames(cx);
        let whole = cx.debug_bounds("rules-sheet").unwrap();
        page.update(cx, |p, cx| p.rules_answer(&json!({"text": "No rule\nmore", "links": [0]}), cx));
        frames(cx);
        let sheet = cx.debug_bounds("rules-sheet").unwrap();
        assert!(sheet.size.height < whole.size.height);
        page.read_with(cx, |p, _| {
            for n in &p.board.nodes {
                let r = p.view.rect_to_screen(&n.rect());
                assert!(r.y >= 0.0 && r.y + r.h <= f32::from(sheet.top()), "{r:?} {sheet:?}");
            }
        });
    }

    #[gpui::test]
    fn opened_from_a_menu_it_has_the_keyboard(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::ui::menu::bind_keys(cx);
            super::super::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
        page.update_in(cx, |p, window, cx| {
            p.core_cards(&json!([{"id": "a", "name": "A"}]));
            let page = cx.entity();
            let open =
                crate::ui::menu::MenuEntry::item("Test rules", move |window: &mut Window, cx: &mut gpui::App| {
                    page.update(cx, |p, cx| p.open_rules(window, cx))
                });
            p.show_menu(vec![open], gpui::point(px(50.), px(50.)), gpui::Anchor::TopLeft, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.simulate_input("x.test");
        page.read_with(cx, |p, cx| {
            assert!(p.menu.is_none());
            assert_eq!(p.rules.as_ref().unwrap().fields[HOST].read(cx).text(), "x.test");
        });
    }

    #[gpui::test]
    fn its_way_stays_lit_beside_it_until_it_closes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::ui::text_field::bind_keys(cx);
            super::super::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
        cx.simulate_resize(size(px(1000.), px(800.)));
        let frames = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update(|window, cx| window.simulate_next_frame(cx));
            }
            cx.run_until_parked();
        };
        page.update_in(cx, |p, window, cx| {
            let node = |key: &str, x: i32| json!({"key": key, "kind": 1, "title": key, "x": x, "ins": 1, "outs": 1});
            let link = json!({"from": "a", "out": 0, "to": "b", "in": 0});
            p.core_canvas(&json!({"nodes": [node("a", 0), node("b", 900)], "links": [link]}), cx);
            p.core_cards(&json!([{"id": "a", "name": "A"}]));
            p.open_rules(window, cx);
        });
        frames(cx);
        // the keys go to the site's box, not to the board
        cx.simulate_input("x");
        page.read_with(cx, |p, cx| assert_eq!(p.rules.as_ref().unwrap().fields[HOST].read(cx).text(), "x"));

        page.update(cx, |p, cx| p.rules_answer(&json!({"text": "No rule\nmore", "links": [0]}), cx));
        frames(cx);
        assert!(cx.debug_bounds("rules-answer").is_some());
        let sheet = cx.debug_bounds("rules-sheet").unwrap();
        page.read_with(cx, |p, _| {
            for n in &p.board.nodes {
                let r = p.view.rect_to_screen(&n.rect());
                assert!(r.x >= 0.0 && r.x + r.w <= f32::from(sheet.left()), "{r:?} {sheet:?}");
            }
        });
        // longer than a connection's way is lit, and a press on the board
        cx.executor().advance_clock(super::super::WAY_FOR * 2);
        cx.simulate_click(gpui::point(px(20.), px(700.)), Modifiers::default());
        frames(cx);
        page.read_with(cx, |p, _| assert!(p.way.is_some()));

        page.update_in(cx, |p, window, cx| p.close_rules(window, cx));
        cx.executor().advance_clock(motion::EXIT * 2);
        frames(cx);
        page.read_with(cx, |p, _| assert!(p.rules.is_none() && p.way.is_none()));
    }
}
