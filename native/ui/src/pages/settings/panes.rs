//! The settings' two panes: the categories, and what is in the chosen one. Side by side where there is room for
//! both; else one at a time: a category opens in the list's place, and Back (the button, Escape, Alt+Left, the mouse's
//! back button) leads to the list again.

use gpui::{
    AnyElement, Context, FocusHandle, IntoElement, KeyDownEvent, MouseButton, NavigationDirection, ParentElement, Role,
    ScrollHandle, SharedString, Styled, Window, div, prelude::*, px,
};
use routedock_core::i18n::tr;

use super::{MAX_CONTENT, SettingsPage, content_width};
use crate::{
    layout::SizeClass,
    theme::{Theme, typescale},
    ui::{
        Icon, IconButton, ListItem, StyledExt, focus,
        list_item::list,
        motion::{self, From},
        nav, scrollbar,
    },
    work::settings::Tab,
};

/// the list beside what is in a category (M3's fixed pane)
const LIST: f32 = 360.0;
/// between the two
const GAP: f32 = 24.0;
/// the least a category needs beside the list
const DETAIL: f32 = 520.0;
/// the widest one pane alone gets
const ONE_PANE: f32 = 720.0;
/// from this width the search is beside the title
const SEARCH_BESIDE: f32 = 560.0;
/// how far a pane comes from the side as it takes the other's place
const SLIDE: f32 = 48.0;
/// room under the last row for the apply bar
const FOOT: f32 = 104.0;

/// Which panes there are, and what is still to be done as they are drawn.
pub(super) struct Panes {
    /// both are shown (when last drawn)
    two: bool,
    /// one at a time: the category, not the list
    inside: bool,
    /// the panes changed places this many times, the last time into a category or out of it (None: the window's
    /// width did it, and nothing moves)
    turned: usize,
    came: Option<From>,
    /// the pane that comes takes the keys
    keys: bool,
    list: FocusHandle,
    detail: FocusHandle,
    list_scroll: ScrollHandle,
}

impl Panes {
    pub fn new(cx: &mut Context<SettingsPage>) -> Self {
        Self {
            two: false,
            inside: false,
            turned: 0,
            came: None,
            keys: false,
            list: cx.focus_handle(),
            detail: cx.focus_handle(),
            list_scroll: ScrollHandle::new(),
        }
    }

    /// A category is shown (`inside`), or the list.
    pub fn turn(&mut self, inside: bool) {
        if self.inside != inside {
            self.inside = inside;
            self.turned += 1;
            self.came = Some(if inside { From::Right(SLIDE) } else { From::Left(SLIDE) });
        }
    }

    /// How wide a category is.
    pub fn detail_width(&self, window: &Window) -> f32 {
        let width = content_width(window);
        if self.two { width - LIST - GAP } else { width.min(ONE_PANE) }
    }

    /// The search bar is not there now.
    pub fn no_search(&self) -> bool {
        self.inside && !self.two
    }
}

/// Alt+Left (Cmd+[ on a Mac, where Option+Left goes back a word).
fn is_back(e: &KeyDownEvent) -> bool {
    let (k, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
    if cfg!(target_os = "macos") {
        k == "[" && m.platform && !(m.alt || m.control || m.shift)
    } else {
        k == "left" && m.alt && !(m.platform || m.control || m.shift)
    }
}

/// The back button and the title of what it leads back from.
pub(super) fn head(
    id: &'static str,
    title: SharedString,
    back: impl Fn(&mut SettingsPage, &mut Window, &mut Context<SettingsPage>) + 'static,
    cx: &mut Context<SettingsPage>,
) -> gpui::Div {
    let c = *Theme::colors(cx);
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        // (the button's picture, not its edge, is at the page's edge)
        .ml(px(-12.))
        .child(
            IconButton::new(format!("{id}-back"), "arrow_back", tr("Back"))
                .on_click(cx.listener(move |this, _, window, cx| back(this, window, cx))),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id}-title")))
                .role(Role::Heading)
                .aria_level(1)
                .aria_label(title.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .type_style(typescale::HEADLINE_SMALL.emphasized())
                .text_color(c.on_surface)
                .child(title),
        )
}

impl SettingsPage {
    /// A category was chosen in the list.
    fn choose(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.show(tab, cx);
        self.panes.keys = !self.panes.two;
        cx.notify();
    }

    /// One step back: from what is read, or from a category to the list. False: there is none.
    pub(super) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.picking.is_some() {
            return false;
        }
        if self.reading.is_some() {
            self.stop_reading(window, cx);
            return true;
        }
        if self.panes.two || !self.panes.inside {
            return false;
        }
        self.panes.turn(false);
        self.panes.keys = true;
        cx.notify();
        true
    }

    /// `el` (the whole page) with the ways back that are not a button.
    pub(super) fn ways_back(&self, el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        el.on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            let escape = e.keystroke.key == "escape" && !e.keystroke.modifiers.modified();
            if (escape || is_back(e)) && this.back(window, cx) {
                cx.stop_propagation();
            }
        }))
        .on_mouse_down(
            MouseButton::Navigate(NavigationDirection::Back),
            cx.listener(|this, _, window, cx| {
                this.back(window, cx);
            }),
        )
    }

    fn categories(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let changed = self.settings.changed_tabs();
        let two = self.panes.two;
        let rows = Tab::ALL.into_iter().map(|tab| {
            let more = if changed.contains(&tab) { tr("Settings have unsaved changes") } else { tab.holds() };
            let row = ListItem::new(format!("settings-tab-{}", tab as usize), tab.label())
                .supporting(more)
                .leading(tab.icon())
                .on_click(cx.listener(move |this, _, _, cx| this.choose(tab, cx)));
            if two {
                row.selected(tab == self.tab)
            } else {
                row.start(tab == self.tab)
                    .trailing(Icon::new("chevron_right").size(px(24.)).color(c.on_surface_variant))
            }
        });
        div()
            .id("settings-list")
            .debug_selector(|| "settings-list".into())
            .role(Role::Group)
            .aria_label(tr("Settings"))
            .track_focus(&self.panes.list)
            .child(list(c.surface_container, rows.collect::<Vec<_>>()).scroll(&self.panes.list_scroll))
    }

    pub(super) fn panes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let width = content_width(window);
        let view = f32::from(window.viewport_size().width);
        let class = SizeClass::of(view);
        let margin = class.margin();
        let two = width >= LIST + GAP + DETAIL;
        if std::mem::replace(&mut self.panes.two, two) && !two && self.searching(window, cx) {
            // (made narrower while something is searched: the bar is with the list)
            self.panes.inside = false;
        }
        if two {
            // (made narrower, the window goes on showing the category)
            (self.panes.inside, self.panes.came) = (true, None);
        }
        let inside = self.panes.inside;
        if std::mem::take(&mut self.panes.keys) {
            // (asked for as it is drawn: a frame earlier there would be nothing to focus)
            focus::enter_page(if inside { &self.panes.detail } else { &self.panes.list }, window);
        }
        let most = if two { MAX_CONTENT } else { ONE_PANE };
        let column = |el: gpui::Div| {
            div().w_full().flex().justify_center().px(px(margin)).child(el.w_full().min_w_0().max_w(px(most)))
        };

        // the search beside the title, under it on a narrow window
        let beside = width >= SEARCH_BESIDE;
        // (used, the bar is 12 from the window's edge)
        let grow = margin - 12.;
        let docked = beside.then(|| (width.min(most) * 0.45).clamp(320., 720.));
        let top = if self.panes.no_search() {
            let back = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.back(window, cx);
            };
            head("settings", self.tab.label().into(), back, cx)
        } else {
            let title = super::super::page_title(tr("Settings"), cx).into_any_element();
            let search = self.search_bar(grow, cx);
            match docked {
                Some(bar) => {
                    let bar = div().flex_none().w(px(bar)).child(search);
                    div().flex().items_center().justify_between().gap(px(16.)).child(title).child(bar)
                }
                None => div().flex().flex_col().gap(px(8.)).child(title).child(search),
            }
        };
        let found = self.results(docked.map(|w| (w, margin, grow, most)), window, cx);

        // (each pane scrolls on its own; what is beside them scrolls too)
        let scrolls = |id: &'static str, scroll: &ScrollHandle, el: AnyElement| {
            div()
                .relative()
                .h_full()
                .min_w_0()
                .child(div().id(id).size_full().overflow_y_scroll().track_scroll(scroll).child(el))
                .child(scrollbar::over(id, scroll))
        };
        // (the list all but fits: no more room than there is something over it)
        let list_foot = if self.bar.is_some() { FOOT } else { margin };
        let (list_scroll, scroll) = (self.panes.list_scroll.clone(), self.scroll.clone());
        let body = if two {
            let side = ((view - nav::width(class.nav()) - width) / 2.).max(margin);
            let wide = self.panes.detail_width(window);
            let list = div().pl(px(side)).pr(px(GAP / 2.)).pt(px(16.)).pb(px(list_foot)).child(self.categories(cx));
            let groups = div().w(px(wide)).child(self.groups(window, cx));
            let groups = div().pl(px(GAP / 2.)).pt(px(16.)).pb(px(FOOT)).child(groups);
            div()
                .size_full()
                .flex()
                .child(
                    scrolls("settings-list-scroll", &list_scroll, list.into_any_element())
                        .flex_none()
                        .w(px(side + LIST + GAP / 2.)),
                )
                .child(scrolls("settings-scroll", &scroll, groups.into_any_element()).flex_1())
        } else if inside {
            let groups = column(div().child(self.groups(window, cx))).pt(px(16.)).pb(px(FOOT));
            div().size_full().child(scrolls("settings-scroll", &scroll, groups.into_any_element()))
        } else {
            let list = column(div().child(self.categories(cx))).pt(px(16.)).pb(px(list_foot));
            div().size_full().child(scrolls("settings-list-scroll", &list_scroll, list.into_any_element()))
        };

        let page = div()
            .size_full()
            .flex()
            .flex_col()
            .when(inside && !two, |d| d.track_focus(&self.panes.detail))
            .child(column(top).pt(px(margin)))
            .child(div().relative().flex_1().min_h(px(0.)).child(body).children(found));
        let page = match self.panes.came {
            Some(from) => {
                let id = SharedString::from(format!("settings-pane-{}", self.panes.turned));
                motion::appear(page, id, true, from).into_any_element()
            }
            None => page.into_any_element(),
        };
        div().relative().size_full().overflow_hidden().child(page)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, size};
    use serde_json::json;

    use super::*;

    fn page(width: f32, cx: &mut TestAppContext) -> (Entity<SettingsPage>, &mut VisualTestContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::text_field::bind_keys(cx);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| SettingsPage::new(cx));
        cx.simulate_resize(size(px(width), px(700.)));
        page.update(cx, |p, cx| {
            let core = json!({"values": {"timeout": 300, "allowed_domains": "*", "block_private": false, "theme": 0},
                "themes": ["System", "Light", "Dark"]});
            p.core_settings(&core, cx)
        });
        settle(cx);
        (page, cx)
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..4 {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
    }

    fn press(key: &'static str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(key);
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse(key).unwrap() });
        settle(cx);
        // (a menu that shuts is there a little longer)
        cx.executor().advance_clock(motion::EXIT * 2);
        settle(cx);
    }

    /// (both panes, a category)
    fn now(page: &Entity<SettingsPage>, cx: &mut VisualTestContext) -> (bool, bool) {
        page.read_with(cx, |p, _| (p.panes.two, p.panes.inside))
    }

    #[gpui::test]
    fn a_narrow_window_goes_into_a_category_and_back(cx: &mut TestAppContext) {
        let (page, cx) = page(420., cx);
        assert_eq!(now(&page, cx), (false, false));
        assert!(cx.debug_bounds("settings-list").is_some());
        page.update_in(cx, |p, window, cx| focus::first(&p.panes.list, window, cx));
        press("down", cx);
        press("enter", cx);
        assert_eq!(now(&page, cx), (false, true));
        page.update_in(cx, |p, window, cx| {
            assert!(p.tab == Tab::Display && p.panes.detail.contains_focused(window, cx));
        });
        // each way back; the keys are on the category again, so Enter goes into the same one
        for way in ["escape", if cfg!(target_os = "macos") { "cmd-[" } else { "alt-left" }] {
            press(way, cx);
            assert_eq!(now(&page, cx), (false, false), "{way}");
            page.update_in(cx, |p, window, cx| assert!(p.panes.list.contains_focused(window, cx)));
            press("enter", cx);
            assert_eq!(now(&page, cx), (false, true), "{way}");
            page.read_with(cx, |p, _| assert!(p.tab == Tab::Display));
        }
        let back = MouseButton::Navigate(NavigationDirection::Back);
        cx.simulate_mouse_down(gpui::point(px(200.), px(400.)), back, Default::default());
        settle(cx);
        assert_eq!(now(&page, cx), (false, false));
    }

    #[gpui::test]
    fn the_width_changes_the_panes_and_keeps_the_category(cx: &mut TestAppContext) {
        let (page, cx) = page(1100., cx);
        assert_eq!(now(&page, cx), (true, true));
        page.update(cx, |p, cx| p.choose(Tab::Logs, cx));
        cx.simulate_resize(size(px(500.), px(700.)));
        settle(cx);
        assert_eq!(now(&page, cx), (false, true));
        page.update_in(cx, |p, window, cx| assert!(p.tab == Tab::Logs && p.panes.came.is_none() && p.back(window, cx)));
        cx.simulate_resize(size(px(1100.), px(700.)));
        settle(cx);
        assert_eq!(now(&page, cx), (true, true));
        page.update_in(cx, |p, window, cx| assert!(p.tab == Tab::Logs && !p.back(window, cx)));
    }

    #[gpui::test]
    fn a_change_stays_while_the_list_is_shown(cx: &mut TestAppContext) {
        let (page, cx) = page(420., cx);
        page.update(cx, |p, cx| p.show(Tab::Proxy, cx));
        settle(cx);
        page.update_in(cx, |p, window, cx| window.focus(&p.fields["timeout"].0.focus_handle(cx), cx));
        cx.simulate_input("1");
        press("escape", cx);
        page.update_in(cx, |p, window, cx| {
            assert!(!p.panes.inside && p.bar == Some(true));
            assert_eq!(p.settings.changed_tabs(), [Tab::Proxy]);
            // Ctrl+F from inside a category: the bar is with the list
            p.show(Tab::Logs, cx);
            p.search(window, cx);
            assert!(!p.panes.inside && p.find.field.read(cx).is_focused(window));
        });
    }

    /// How long backups are kept: one row, its number and unit beside its name or, in a narrow window, under it.
    #[gpui::test]
    fn a_number_and_its_unit_are_one_row(cx: &mut TestAppContext) {
        let (page, cx) = page(1100., cx);
        page.update(cx, |p, cx| {
            let core = json!({"values": {"log_backup": true, "log_backup_keep": 3, "log_backup_unit": 1}});
            p.core_settings(&core, cx);
            p.show(Tab::Logs, cx);
        });
        for (code, _) in routedock_core::i18n::LANGUAGES {
            routedock_core::i18n::in_language(code, || {
                for (width, rem) in [(360., 16.), (360., 20.), (700., 16.), (1100., 16.), (1100., 32.)] {
                    cx.simulate_resize(size(px(width), px(3000.)));
                    cx.update(|window, _| window.set_rem_size(px(rem)));
                    page.update(cx, |_, cx| cx.notify());
                    settle(cx);
                    let both = cx.debug_bounds("amount-log_backup_unit").unwrap();
                    assert!(both.right() <= px(width - 32. + 1.), "{code}, {width} wide, rem {rem}: {both:?}");
                }
            });
        }
        cx.update(|window, _| window.set_rem_size(px(16.)));
        page.update_in(cx, |p, window, cx| window.focus(&p.fields["log_backup_keep"].0.focus_handle(cx), cx));
        // (Tab goes from the number to its unit)
        cx.update(|window, cx| window.focus_next(cx));
        settle(cx);
        press("enter", cx);
        press("down", cx);
        press("enter", cx);
        page.read_with(cx, |p, _| {
            assert_eq!(p.settings.value("log_backup_unit"), &json!(2));
            assert_eq!(p.settings.value("log_backup_keep"), &json!(3));
        });
    }

    #[gpui::test]
    fn a_choice_is_picked_from_its_row(cx: &mut TestAppContext) {
        for width in [420., 1100.] {
            let (page, cx) = page(width, cx);
            page.update(cx, |p, cx| {
                p.show(Tab::Display, cx);
                let hit = p.settings.all().into_iter().find(|h| h.key == "theme").unwrap();
                p.go(&hit, cx);
            });
            settle(cx);
            press("enter", cx);
            // (Escape shuts the menu, and stays in the category)
            press("escape", cx);
            assert!(now(&page, cx).1);
            press("enter", cx);
            press("down", cx);
            press("enter", cx);
            page.read_with(cx, |p, _| assert_eq!(p.settings.value("theme"), &json!(1), "{width}"));
        }
    }
}
