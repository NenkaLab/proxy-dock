//! Logs: what the app and its cards did, newest last, as the core tells it. A card, a kind of line or words pick
//! which show; lines are selected with the mouse or the keys and copied. At its end the list follows new lines;
//! scrolled up it stays where it is. The state is `work::logs`, this only draws it.

use std::ops::Range;

use gpui::{
    Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ListHorizontalSizingBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, Role, ScrollStrategy, SharedString, Styled,
    Subscription, UniformListScrollHandle, Window, anchored, deferred, div, point, prelude::*, px, uniform_list,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::settings::Tell;
use crate::{
    layout::SizeClass,
    theme::{ColorRoles, Theme, look::Look, look::tall, shape, state, typescale},
    ui::{
        Button, ButtonStyle, Dropdown, IconButton, SearchBar, StyledExt, TextField, focus, focus_ring,
        menu::{ContextMenu, MenuEntry},
        motion, scrollbar,
        text_field::TextChanged,
    },
    work::logs::{KINDS, Logs, Move},
};

pub struct LogsPage {
    logs: Logs,
    core: Option<crate::panel::link::Sender>,
    words: Entity<TextField>,
    scroll: UniformListScrollHandle,
    /// the list is one stop for Tab; the keys move the selection
    focus: FocusHandle,
    /// the mouse is held down since a line was pressed
    dragging: bool,
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    _words: Subscription,
}

impl gpui::EventEmitter<Tell> for LogsPage {}

impl LogsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| TextField::new(tr("Search"), cx).search());
        let sub = cx.subscribe(&words, |this, field, _: &TextChanged, cx| {
            let text = field.read(cx).text().to_string();
            this.refilter(cx, |l| l.search(&text));
        });
        Self {
            logs: Logs::default(),
            core: None,
            words,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            dragging: false,
            menu: None,
            _words: sub,
        }
    }

    pub fn attach_core(&mut self, core: crate::panel::link::Sender) {
        self.core = Some(core);
    }

    /// The list shows its last line (or all of it).
    fn at_end(&self) -> bool {
        let s = self.scroll.0.borrow();
        s.base_handle.max_offset().y + s.base_handle.offset().y < px(4.)
    }

    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let follow = self.at_end();
        let gone = self.logs.apply(v);
        if v["ev"] == "hello" {
            // (the field was made before the core said the language)
            self.words.update(cx, |f, _| f.set_label(tr("Search")));
        }
        if follow || v["ev"] == "hello" {
            self.scroll.scroll_to_bottom();
        } else if gone > 0 {
            // (the lines being read stay in place while old ones go)
            let base = self.scroll.0.borrow().base_handle.clone();
            let at = base.offset();
            base.set_offset(point(at.x, (at.y + row_height(cx) * gone as f32).min(px(0.))));
        }
        cx.notify();
    }

    /// Changes which lines show; the newest of them come into view.
    fn refilter(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Logs)) {
        f(&mut self.logs);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Ctrl+F.
    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.words.focus_handle(cx), cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some((text, said)) = self.logs.copy() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            cx.emit(Tell(json!({"ev": "info", "message": said})));
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        // (the core forgets them too: a window opened later does not get them back)
        if let Some(core) = &self.core {
            core.send(&json!({"cmd": "log_clear", "id": self.logs.card.clone().unwrap_or_default()}));
        }
        self.logs.clear();
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        // (a menu over the list has the keys)
        if !self.focus.is_focused(window) || m.alt {
            return;
        }
        let page = {
            let height = self.scroll.0.borrow().base_handle.bounds().size.height;
            ((height / row_height(cx)) as usize).saturating_sub(1).max(1)
        };
        let way = match e.keystroke.key.as_str() {
            "a" if m.secondary(cx) => {
                self.logs.select_all();
                None
            }
            "c" if m.secondary(cx) => return self.copy(cx),
            _ if m.secondary(cx) => return,
            "escape" => {
                self.logs.select_none();
                None
            }
            // the menu, at the line the keys are on
            "menu" => return self.menu_by_key(window, cx),
            "f10" if m.shift => return self.menu_by_key(window, cx),
            "up" => Some(Move::Up),
            "down" => Some(Move::Down),
            "home" => Some(Move::Home),
            "end" => Some(Move::End),
            "pageup" => Some(Move::PageUp(page)),
            "pagedown" => Some(Move::PageDown(page)),
            _ => return,
        };
        if let Some(way) = way {
            self.logs.go(way, m.shift);
            if let Some(i) = self.logs.cursor() {
                self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn open_menu(&mut self, i: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // on the selection when the line is in it, else on the line alone
        if self.logs.at(i).is_some_and(|l| !self.logs.selected.contains(&l.seq)) {
            self.logs.press(i, false, false);
        }
        let act = |f: fn(&mut Self, &mut Context<Self>)| {
            let page = cx.entity().downgrade();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, f);
            }
        };
        let mut entries = vec![
            MenuEntry::item(tr("Copy"), act(|this, cx| this.copy(cx))).icon("content_copy").shortcut("Ctrl+C"),
            MenuEntry::item(
                tr("Select all"),
                act(|this, cx| {
                    this.logs.select_all();
                    cx.notify();
                }),
            )
            .shortcut("Ctrl+A"),
        ];
        // (the core answers with the way, or why there is none: `AppView::core_event` "route")
        if let (Some(l), Some(core)) = (self.logs.at(i).filter(|l| l.has_way()), self.core.clone()) {
            let ask = json!({"cmd": "route_of", "id": l.card, "message": l.message});
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuEntry::item(tr("Show its way on the canvas"), move |_, _| core.send(&ask)).icon("account_tree"),
            );
        }
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx));
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, window, cx| {
            this.menu = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }

    fn menu_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.logs.cursor() else { return };
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        let base = self.scroll.0.borrow().base_handle.clone();
        let (list, row) = (base.bounds(), row_height(cx));
        // (under the line; the list may still have to scroll to it: then at its edge)
        let y = (row * (i + 1) as f32 + base.offset().y).clamp(px(0.), list.size.height);
        self.open_menu(i, list.origin + point(px(16.), y), window, cx);
        cx.stop_propagation();
    }

    // ---- drawing ----

    fn filters(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut cards = vec![tr("All (app + all proxies)")];
        cards.extend(self.logs.cards.iter().map(|c| c.1.clone()));
        let at = self.logs.cards.iter().position(|c| Some(&c.0) == self.logs.card.as_ref()).map_or(0, |i| i + 1);
        let card =
            Dropdown::new("log-card", tr("Source"), &cards, at).on_pick(cx.listener(|this, i: &usize, _, cx| {
                let card = i.checked_sub(1).and_then(|i| this.logs.cards.get(i)).map(|c| c.0.clone());
                this.refilter(cx, |l| l.show_card(card));
            }));
        let kinds = KINDS.map(|k| tr(k.0));
        let kind = Dropdown::new("log-kind", tr("Kind"), &kinds, self.logs.kind)
            .on_pick(cx.listener(|this, i: &usize, _, cx| this.refilter(cx, |l| l.show_kind(*i))));
        let search = SearchBar::new("log-search", self.words.clone()).on_clear(cx.listener(|this, _, window, cx| {
            // (the field says so itself, and the list follows)
            this.words.update(cx, |f, cx| f.set_text("", cx));
            this.refilter(cx, |l| l.search(""));
            this.search(window, cx);
        }));
        if wide {
            crate::ui::tiles(3, px(16.)).items_center().child(card).child(kind).child(search)
        } else {
            let pair = crate::ui::tiles(2, px(8.)).child(card).child(kind);
            crate::ui::tiles(1, px(12.)).child(search).child(pair)
        }
    }

    fn row(&self, i: usize, c: &ColorRoles, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let l = self.logs.at(i)?;
        let on = self.logs.selected.contains(&l.seq);
        let tone = match l.level.as_str() {
            "TCP" => c.primary,
            "UDP" => c.tertiary,
            "BLOCK" | "AUTH" | "FAIL" | "ERROR" | "WARN" => c.error,
            _ => c.on_surface_variant,
        };
        // (a warning is no failure: only its level stands out)
        let (text, dim) = match l.level.as_str() {
            _ if on => (c.on_secondary_container, c.on_secondary_container),
            "FAIL" | "ERROR" => (c.error, c.on_surface_variant),
            _ => (c.on_surface, c.on_surface_variant),
        };
        let over = c.on_surface.opacity(state::HOVER);
        Some(
            div()
                .id(SharedString::from(format!("log-{}", l.seq)))
                .role(Role::ListBoxOption)
                .debug_selector(|| format!("log-{}", l.seq))
                .aria_label(l.text())
                .aria_selected(on)
                .when(self.logs.cursor() == Some(i), |d| d.aria_active_descendant())
                .w_full()
                .h(row_height(cx))
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(8.))
                .whitespace_nowrap()
                .when(on, |d| d.bg(c.secondary_container))
                .when(!on, |d| d.hover(move |s| s.bg(over)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.logs.press(i, e.modifiers.shift, e.modifiers.secondary(cx));
                        this.dragging = true;
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                    this.dragging &= e.pressed_button == Some(MouseButton::Left);
                    if this.dragging && this.logs.cursor() != Some(i) {
                        this.logs.range_to(i);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| this.open_menu(i, e.position, window, cx)),
                )
                .child(div().flex_none().text_color(dim).child(l.time.clone()))
                .child(div().flex_none().text_color(if on { text } else { tone }).child(format!("{:<5}", l.level)))
                .child(div().flex_none().text_color(text).child(l.rest())),
        )
    }

    fn list(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let look = Look::get(cx);
        let bg = c.surface_container_low;
        let empty = self.logs.len() == 0;
        let rows = uniform_list(
            "log-lines",
            self.logs.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range.filter_map(|i| this.row(i, &c, cx)).collect::<Vec<_>>()
            }),
        )
        // (a long line is scrolled to its end sideways)
        .with_width_from_item(self.logs.longest())
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&self.scroll)
        .font_family(look.mono())
        .text_size(look.log)
        .line_height(row_height(cx))
        .size_full();
        let base = self.scroll.0.borrow().base_handle.clone();
        let at_end = self.at_end();
        let latest = !empty && !at_end;
        // (a scroll asked for is done while this is drawn: the button follows a frame later)
        let page = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = page.update(cx, |this, cx| {
                if this.at_end() != at_end {
                    cx.notify();
                }
            });
        });
        div()
            .id("log-list")
            .role(Role::ListBox)
            .aria_label(tr("Logs"))
            .track_focus(&self.focus.clone().tab_stop(true))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.key(e, window, cx)))
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(shape::MEDIUM)
            .bg(bg)
            .when(focus::shown(&self.focus, window), |d| d.shadow(focus_ring(&c, c.surface)))
            .child(div().size_full().py(px(8.)).rounded(shape::MEDIUM).overflow_hidden().child(rows))
            .child(scrollbar::over("log-list", &base).behind(bg))
            .when(empty, |d| {
                let text = tr(if self.logs.filtered() { "Nothing matches" } else { "No log lines yet" });
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .type_style(typescale::BODY_LARGE)
                        .text_color(c.on_surface_variant)
                        .child(text),
                )
            })
            .when(latest, |d| {
                let button = Button::new("log-latest", tr("Go to the latest"))
                    .icon("arrow_downward")
                    .style(ButtonStyle::Filled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    }));
                d.child(
                    div()
                        .absolute()
                        .right(px(16.))
                        .bottom(px(16.))
                        .debug_selector(|| "log-latest".into())
                        .child(motion::appear(div().child(button), "log-latest-in", true, motion::From::Below(16.))),
                )
            })
    }
}

fn row_height(cx: &gpui::App) -> Pixels {
    (Look::get(cx).log * 1.65).max(px(20.)).round()
}

impl Render for LogsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let margin = SizeClass::of(f32::from(window.viewport_size().width)).margin();
        let wide = px(super::content_width(window)) >= tall(720., cx);
        let none = self.logs.len() == 0;
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(super::page_title(tr("Logs"), cx)))
            .child(
                IconButton::new("log-copy", "content_copy", tr("Copy"))
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                IconButton::new("log-clear", "delete", tr("Clear"))
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            );
        div()
            .size_full()
            .flex()
            .justify_center()
            .p(px(margin))
            .child(
                div()
                    .w_full()
                    .max_w(px(super::MAX_CONTENT))
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(head)
                    .child(self.filters(wide, cx))
                    .child(self.list(window, cx)),
            )
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                        .priority(1),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn entries(from: usize, n: usize) -> Vec<Value> {
        let one = |i| json!({"time": "1", "level": "INFO", "message": format!("line {i}"), "name": "", "id": ""});
        (from..from + n).map(one).collect()
    }

    #[gpui::test]
    fn lines_are_selected_by_mouse_and_keys(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, cx| LogsPage::new(cx));
        page.update(cx, |p, cx| p.core_event(&json!({"ev": "hello", "logs": entries(0, 200)}), cx));
        cx.run_until_parked();
        let chosen = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |p, _| p.logs.selected.iter().copied().collect::<Vec<_>>())
        };
        // dragged over three lines; then the button is up and the mouse only passes
        let (none, at) = (gpui::Modifiers::default(), cx.debug_bounds("log-195").unwrap().center());
        let to = cx.debug_bounds("log-197").unwrap().center();
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.simulate_mouse_move(at, None, none);
        assert_eq!(chosen(cx), [195, 196, 197]);
        // the keys go on from there
        cx.simulate_keystrokes("down");
        assert_eq!(chosen(cx), [198]);
        cx.simulate_keystrokes("shift-up shift-up");
        assert_eq!(chosen(cx), [196, 197, 198]);
        assert!(cx.debug_bounds("log-latest").is_none());
        // to the top (it comes into view, with the way back), and back to the end
        cx.simulate_keystrokes("home");
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("log-0").is_some());
        let back = cx.debug_bounds("log-latest").unwrap().center();
        cx.simulate_click(back, none);
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.at_end()));
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("log-latest").is_none());
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_keystrokes("secondary-a");
        assert_eq!(chosen(cx).len(), 200);
        cx.simulate_keystrokes("secondary-c");
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap().lines().count(), 200);
        cx.simulate_keystrokes("escape");
        assert!(chosen(cx).is_empty());
        // the right button takes the line under it, and opens the menu
        cx.simulate_mouse_down(at, MouseButton::Right, none);
        assert_eq!(chosen(cx), [195]);
        page.update(cx, |p, _| assert!(p.menu.take().is_some()));
        // so does its key
        cx.update(|window, cx| window.focus(&page.read(cx).focus.clone(), cx));
        cx.simulate_keystrokes("shift-f10");
        page.read_with(cx, |p, _| assert!(p.menu.is_some()));
    }

    #[gpui::test]
    fn it_follows_at_the_end_and_stays_when_scrolled_up(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, cx| LogsPage::new(cx));
        page.update(cx, |p, cx| p.core_event(&json!({"ev": "hello", "logs": entries(0, 200)}), cx));
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.at_end()));
        page.update(cx, |p, cx| p.core_event(&json!({"ev": "log", "entries": entries(200, 50)}), cx));
        cx.run_until_parked();
        let base = page.read_with(cx, |p, _| p.scroll.0.borrow().base_handle.clone());
        page.read_with(cx, |p, _| assert!(p.at_end()));
        // up a little: what comes does not move it, and what goes at the top moves it along
        base.set_offset(point(px(0.), px(-2000.)));
        page.update(cx, |p, cx| p.core_event(&json!({"ev": "log", "entries": entries(250, 50)}), cx));
        cx.run_until_parked();
        assert_eq!(base.offset().y, px(-2000.));
        page.update(cx, |p, cx| {
            p.core_event(&json!({"ev": "log", "entries": entries(300, crate::work::logs::CAP - 290)}), cx)
        });
        cx.run_until_parked();
        page.read_with(cx, |_, cx| assert_eq!(base.offset().y, px(-2000.) + row_height(cx) * 10.));
    }
}
