//! The search in the settings: the bar beside the page's title, what it finds under it, and going there. A result
//! is a stop of its own: down from the bar goes to them, Enter in the bar takes the first.

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, ParentElement, Role,
    Styled, Subscription, Window, div, prelude::*, px, relative,
};
use routedock_core::i18n::tr;

use super::SettingsPage;
use crate::{
    theme::{Theme, shape, typescale},
    ui::{
        ListItem, SearchBar, StyledExt, TextField, focus,
        list_item::list,
        mark::{self, Mark},
        motion::{self, From},
        text_field::TextChanged,
    },
    work::settings::{
        Tab, bypass,
        find::{Hit, find, told},
    },
};

/// from the bar to its results: its focus ring reaches 5 past it
const BELOW: f32 = 6.0;

pub struct State {
    pub field: Entity<TextField>,
    hits: Vec<Hit>,
    /// put away with the text left in it (Escape, or a result was taken)
    shut: bool,
    /// what the results are in
    results: FocusHandle,
    scroll: gpui::ScrollHandle,
    /// they were shown when last drawn; leaving, they are drawn a little longer
    shown: Option<bool>,
    marked: Option<(String, Mark)>,
    marks: usize,
    _sub: Subscription,
}

impl State {
    pub fn new(cx: &mut Context<SettingsPage>) -> Self {
        let field = cx.new(|cx| TextField::new(tr("Search settings (Ctrl+F)"), cx).search());
        let sub = cx.subscribe(&field, |this, _, _: &TextChanged, cx| {
            this.find.shut = false;
            this.find.scroll.set_offset(Default::default());
            this.found(cx);
        });
        Self {
            field,
            hits: Vec::new(),
            shut: false,
            results: cx.focus_handle(),
            scroll: gpui::ScrollHandle::new(),
            shown: None,
            marked: None,
            marks: 0,
            _sub: sub,
        }
    }

    pub fn mark(&self, key: &str) -> Option<Mark> {
        self.marked.as_ref().filter(|(k, _)| k == key).map(|(_, m)| m.clone())
    }
}

impl SettingsPage {
    /// Ctrl+F.
    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // (not behind a dialog)
        if !self.settings.loaded() || self.asks(cx) {
            return;
        }
        self.reading = None;
        if self.panes.no_search() {
            // (the bar is with the list)
            self.panes.turn(false);
        }
        self.find.shut = false;
        window.focus(&self.find.field.focus_handle(cx), cx);
        cx.notify();
    }

    /// Looks again: other words, or other settings.
    pub(super) fn found(&mut self, cx: &mut Context<Self>) {
        let typed = self.find.field.read(cx).text().to_string();
        if typed.trim().is_empty() {
            self.find.hits.clear();
        } else {
            let mut all = self.settings.all();
            all.extend(self.window_finds());
            all.extend(self.lock.read(cx).finds());
            all.extend(self.about_finds());
            all.sort_by_key(|h| h.tab as usize);
            self.find.hits = find(&typed, &all);
        }
        let says = (!typed.trim().is_empty()).then(|| told(self.find.hits.len()).into());
        self.find.field.update(cx, |f, _| {
            // (the language is known only once the settings are read)
            f.set_label(tr("Search settings (Ctrl+F)"));
            f.set_says(says);
        });
        cx.notify();
    }

    pub(super) fn go(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        self.show(hit.tab, cx);
        self.find.shut = true;
        // (a VM's setting: the first VM's, or where one is added)
        let of_vm = bypass::ROWS.iter().any(|r| r.of_vm && r.key == hit.key);
        let key = if hit.tab == Tab::Bypass && of_vm && self.settings.vms().items.is_empty() {
            "vm-add".into()
        } else {
            self.settings.shown_for(hit)
        };
        self.find.marks += 1;
        let n = self.find.marks;
        let mark = Mark::new(n, &self.scroll, cx);
        self.lock.update(cx, |l, cx| l.mark(Some((key.clone(), mark.clone())), cx));
        self.find.marked = Some((key, mark));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(mark::LIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.find.marks == n {
                    this.find.marked = None;
                    this.lock.update(cx, |l, cx| l.mark(None, cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.field.update(cx, |f, cx| f.set_text("", cx));
        window.focus(&self.find.field.focus_handle(cx), cx);
        self.found(cx);
    }

    pub(super) fn search_bar(&self, grow: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bar = SearchBar::new("settings-search", self.find.field.clone())
            .grow(grow)
            .on_clear(cx.listener(|this, _, window, cx| this.clear_search(window, cx)));
        div()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let f = &mut this.find;
                if !f.field.read(cx).is_focused(window) {
                    return;
                }
                let open = f.shown == Some(true);
                match e.keystroke.key.as_str() {
                    "enter" if open && !f.hits.is_empty() => {
                        let hit = f.hits[0].clone();
                        this.go(&hit, cx);
                    }
                    "enter" => f.shut = false,
                    "down" if open && !f.hits.is_empty() => {
                        let results = f.results.clone();
                        focus::first(&results, window, cx);
                    }
                    "down" => f.shut = false,
                    "escape" if open => f.shut = true,
                    "escape" if !f.field.read(cx).text().is_empty() => this.clear_search(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            // (Tab from the bar goes to what it found)
            .on_action(cx.listener(|this, _: &crate::FocusNext, window, cx| {
                let f = &this.find;
                if f.shown == Some(true) && !f.hits.is_empty() && f.field.read(cx).is_focused(window) {
                    let results = f.results.clone();
                    focus::first(&results, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .child(bar)
    }

    /// The keyboard is in the bar or in its results.
    pub(super) fn searching(&self, window: &Window, cx: &gpui::App) -> bool {
        self.find.field.read(cx).is_focused(window) || self.find.results.contains_focused(window, cx)
    }

    /// The results, over the page under the bar while the keyboard is in either. `docked`: as wide as the bar
    /// (its width, the page's margin, how much it reaches past on each side, the widest the page gets), else over all of the page.
    pub(super) fn results(
        &mut self,
        docked: Option<(f32, f32, f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let used = self.searching(window, cx);
        let f = &self.find;
        let open = used && !f.shut && !f.field.read(cx).text().trim().is_empty();
        match (open, f.shown) {
            (true, _) => self.find.shown = Some(true),
            (false, Some(true)) => {
                self.find.shown = Some(false);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(motion::EXIT).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.find.shown == Some(false) {
                            this.find.shown = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            _ => {}
        }
        let shown = self.find.shown?;
        let c = *Theme::colors(cx);
        let items = self.find.hits.iter().enumerate().map(|(i, hit)| {
            let to = hit.clone();
            ListItem::new(format!("hit-{i}"), hit.label.clone())
                .supporting(hit.place())
                .on_click(cx.listener(move |this, _, _, cx| this.go(&to, cx)))
        });
        let items: Vec<_> = items.collect();
        let none = items.is_empty().then(|| {
            div()
                .p(px(16.))
                .type_style(typescale::BODY_LARGE)
                .text_color(c.on_surface_variant)
                .child(tr("No setting matches"))
        });
        let view = f32::from(window.viewport_size().height);
        let panel = div()
            .id("settings-found")
            .debug_selector(|| "settings-found".into())
            .role(Role::Group)
            .aria_label(tr("Search settings (Ctrl+F)"))
            .track_focus(&self.find.results)
            .occlude()
            // (a click beside a result leaves the keyboard where it is)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.find.shut = true;
                    window.focus(&this.find.field.focus_handle(cx), cx);
                    cx.notify();
                }
            }))
            .p(px(4.))
            .bg(c.surface_container_low)
            .overflow_y_scroll()
            .track_scroll(&self.find.scroll)
            .children(none)
            .child(list(c.surface_container_high, items).scroll(&self.find.scroll));
        let on_page = docked.is_none();
        // (under the bar's focus ring, not over it)
        let layer = div().absolute().inset_0().when(docked.is_none(), |d| d.top(px(BELOW)));
        let layer = match docked {
            Some((width, margin, grow, most)) => layer
                .child(motion::scrim(
                    div().absolute().inset_0().occlude().bg(c.scrim.opacity(0.32)),
                    "settings-found-scrim",
                    shown,
                ))
                .child(
                    div().absolute().top(px(BELOW)).left_0().right_0().px(px(margin)).flex().justify_center().child(
                        div().w_full().max_w(px(most)).flex().justify_end().child(motion::appear(
                            panel
                                .w(px(width + 2. * grow))
                                .mr(px(-grow))
                                .min_h(px(240.))
                                .max_h(px(view * 2. / 3.))
                                .rounded(shape::MEDIUM),
                            "settings-found-in",
                            shown,
                            From::Above(16.),
                        )),
                    ),
                ),
            None => layer.child(motion::appear(
                panel.w_full().h(relative(1.)),
                "settings-found-in",
                shown,
                From::Below(24.),
            )),
        };
        let bar = crate::ui::scrollbar::over("settings-found", &self.find.scroll);
        let bar = bar.behind(c.surface_container_low).rounded(if on_page { px(0.) } else { shape::MEDIUM });
        Some(layer.when(shown, |d| d.child(bar)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;

    use super::*;

    fn page(cx: &mut TestAppContext) -> (Entity<SettingsPage>, &mut VisualTestContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::text_field::bind_keys(cx);
        });
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        let (page, cx) = cx.add_window_view(|_, cx| SettingsPage::new(cx));
        page.update_in(cx, |p, window, cx| {
            let core =
                json!({"values": {"timeout": 300, "allowed_domains": "*", "log_mask": false, "log_backup": false}});
            p.core_settings(&core, cx);
            p.search(window, cx);
        });
        cx.run_until_parked();
        (page, cx)
    }

    fn shown(page: &Entity<SettingsPage>, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        page.update(cx, |p, _| p.find.shown == Some(true))
    }

    #[gpui::test]
    fn enter_goes_to_the_first_and_gives_it_the_keys(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        assert!(!shown(&page, cx));
        cx.simulate_input(&tr("Idle timeout (s)"));
        assert!(shown(&page, cx));
        page.update(cx, |p, _| assert_eq!(p.find.hits[0].key, "timeout"));
        cx.simulate_keystrokes("enter");
        assert!(!shown(&page, cx));
        // (two frames: drawn, then focused)
        for _ in 0..2 {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        page.update_in(cx, |p, window, cx| {
            assert!(p.tab == Tab::Proxy && p.find.mark("timeout").is_some());
            assert!(p.fields["timeout"].0.read(cx).is_focused(window));
        });
        cx.executor().advance_clock(mark::LIT * 2);
        cx.run_until_parked();
        page.update(cx, |p, _| assert!(p.find.mark("timeout").is_none()));
    }

    #[gpui::test]
    fn the_results_leave_the_bar_s_ring_free(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        cx.simulate_input(&tr("Logs and backup"));
        for width in [460., 1100.] {
            cx.simulate_resize(gpui::size(px(width), px(900.)));
            assert!(shown(&page, cx));
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            let bar = cx.debug_bounds("settings-search").unwrap();
            let found = cx.debug_bounds("settings-found").unwrap();
            assert!(found.top() - bar.bottom() >= px(5.), "{width}: {bar:?} {found:?}");
        }
    }

    #[gpui::test]
    fn down_goes_through_the_results_and_escape_back(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        cx.simulate_input(&tr("Logs and backup"));
        assert!(shown(&page, cx));
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        page.update_in(cx, |p, window, cx| {
            assert!(p.find.results.contains_focused(window, cx) && !p.find.field.read(cx).is_focused(window));
        });
        cx.simulate_keystrokes("escape");
        assert!(!shown(&page, cx));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        page.update_in(cx, |p, window, cx| {
            let field = p.find.field.read(cx);
            assert!(field.text().is_empty() && field.is_focused(window));
        });
    }

    #[gpui::test]
    fn everything_found_has_a_mark(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        let all = page.update(cx, |p, _| p.settings.all());
        for hit in all {
            page.update(cx, |p, cx| p.go(&hit, cx));
            cx.run_until_parked();
            page.update(cx, |p, _| {
                let (key, mark) = p.find.marked.as_ref().unwrap();
                assert!(mark.seen(), "nothing is marked for {} ({key})", hit.key);
            });
        }
    }
}
