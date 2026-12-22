//! Settings: a tab for each kind, its groups in one or two columns, and a floating bar to apply what was changed or
//! take it back. What there is and what is changed is `work::settings`; the core keeps and saves it.

use std::collections::HashMap;

use gpui::{
    AnyElement, Bounds, Context, Entity, Focusable, IntoElement, ParentElement, Pixels, Point, Render, Role,
    ScrollHandle, SharedString, Styled, Subscription, Window, anchored, deferred, div, prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::{MAX_CONTENT, content_width};
use crate::{
    layout::{SizeClass, card_width},
    theme::{Theme, space, typescale},
    ui::{
        Button, ButtonStyle, Icon, ListItem, Select, StyledExt, Tabs, TextField, elevation,
        list_item::list,
        menu::{ContextMenu, MenuEntry},
        motion::{self, From},
        text_field::TextChanged,
    },
    work::settings::{Kind, Row, Section, Settings, Tab},
};

/// from this width the groups stand in two columns
const TWO_COLUMNS: f32 = 720.0;
/// the widest one column gets
const ONE_COLUMN: f32 = 720.0;

pub struct SettingsPage {
    settings: Settings,
    core: Option<crate::panel::link::Sender>,
    tab: Tab,
    /// the text boxes by their value's key, made when first shown
    fields: HashMap<&'static str, (Entity<TextField>, Subscription)>,
    menu: Option<(&'static str, Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    /// the apply bar: shown, or on its way out
    bar: Option<bool>,
    scroll: ScrollHandle,
}

impl SettingsPage {
    pub fn new(_: &mut Context<Self>) -> Self {
        Self {
            settings: Settings::default(),
            core: None,
            tab: Tab::Proxy,
            fields: HashMap::new(),
            menu: None,
            bar: None,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn attach_core(&mut self, core: crate::panel::link::Sender) {
        self.core = Some(core);
    }

    /// The core's settings (its "hello" and "settings").
    pub fn core_settings(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.settings.read(v);
        self.refill(cx);
        self.edited(cx);
    }

    fn send(&self, v: Value) {
        if let Some(core) = &self.core {
            core.send(&v);
        }
    }

    /// The boxes show their values again (not those with a change of the user's in them).
    fn refill(&mut self, cx: &mut Context<Self>) {
        for (key, (field, _)) in &self.fields {
            if !self.settings.edited(key)
                && let Some(text) = self.settings.text(key)
            {
                field.update(cx, |f, cx| f.set_text(&text, cx));
            }
        }
    }

    /// Something changed or was put back: the bar comes or goes.
    fn edited(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        match (self.settings.changed(), self.bar) {
            (true, _) => self.bar = Some(true),
            (false, Some(true)) => {
                self.bar = Some(false);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(motion::EXIT).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.bar == Some(false) {
                            this.bar = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    /// Sends the changes; a number that is not one is shown instead (it may be on another tab).
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, key)) = self.settings.invalid() else {
            self.send(self.settings.save());
            return;
        };
        self.show(tab, cx);
        let field = self.field(&self.settings.row(tab, key).expect("the row it was found in"), cx);
        window.focus(&field.focus_handle(cx), cx);
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        self.settings.revert();
        self.refill(cx);
        self.edited(cx);
    }

    fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.menu = None;
            self.scroll.set_offset(Point::default());
            cx.notify();
        }
    }

    fn field(&mut self, row: &Row, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some((f, _)) = self.fields.get(row.key) {
            return f.clone();
        }
        let field = cx.new(|cx| TextField::new(row.label.clone(), cx));
        let text = self.settings.text(row.key).unwrap_or_default();
        field.update(cx, |f, cx| f.set_text(&text, cx));
        let of = row.clone();
        let sub = cx.subscribe(&field, move |this, _, e: &TextChanged, cx| {
            this.settings.typed(&of, &e.0);
            this.edited(cx);
        });
        self.fields.insert(row.key, (field.clone(), sub));
        field
    }

    fn choose(
        &mut self,
        key: &'static str,
        items: &[String],
        at: &Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.settings.value(key).as_u64().unwrap_or(0) as usize;
        let page = cx.entity().downgrade();
        let entries = items
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let page = page.clone();
                MenuEntry::item(name.clone(), move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.settings.set(key, json!(i));
                        p.edited(cx);
                    });
                })
                .checked(i == now)
            })
            .collect();
        let width = at.size.width;
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx).min_width(width).highlight(now));
        let sub = cx.subscribe(&menu, |this, _, _: &gpui::DismissEvent, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((key, menu, crate::ui::select::menu_at(at), sub));
        cx.notify();
    }

    fn switch(&self, row: Row, cx: &Context<Self>) -> ListItem {
        let on = self.settings.on(&row);
        let page = cx.entity().downgrade();
        let item = ListItem::new(format!("set-{}", row.key), row.label.clone()).wrap();
        let item = if row.desc.is_empty() { item } else { item.supporting(row.desc.clone()) };
        item.switch(on, row.enabled, move |on, _, cx| {
            let on = *on;
            let _ = page.update(cx, |p, cx| match row.kind {
                Kind::Now(_) => p.send(json!({"cmd": row.key, "on": on})),
                _ => {
                    p.settings.set(row.key, json!(on));
                    p.edited(cx);
                }
            });
        })
    }

    fn group(&mut self, section: Section, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        let mut out = div().w_full().flex().flex_col().gap(space::M).child(
            div()
                .id(SharedString::from(format!("group-{}", section.title)))
                .role(Role::Heading)
                .aria_level(2)
                .aria_label(section.title.clone())
                .type_style(typescale::TITLE_SMALL)
                .text_color(c.primary)
                .child(section.title),
        );
        // switches next to each other are one list
        let mut switches = Vec::new();
        for row in section.rows {
            if matches!(row.kind, Kind::Switch | Kind::Now(_)) {
                switches.push(self.switch(row, cx));
                continue;
            }
            if !switches.is_empty() {
                out = out.child(list(c.surface_container, std::mem::take(&mut switches)));
            }
            out = out.child(match &row.kind {
                Kind::Choice(items) => {
                    let now = self.settings.value(row.key).as_u64().unwrap_or(0) as usize;
                    let (key, page, all) = (row.key, cx.entity().downgrade(), items.clone());
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            Select::new(
                                format!("set-{key}"),
                                row.label.clone(),
                                items.get(now).cloned().unwrap_or_default(),
                            )
                            .open(self.menu.as_ref().is_some_and(|m| m.0 == key))
                            .on_open(move |at, window, cx| {
                                let _ = page.update(cx, |p, cx| p.choose(key, &all, at, window, cx));
                            }),
                        )
                        .when(!row.desc.is_empty(), |d| {
                            d.child(
                                div()
                                    .px(px(16.))
                                    .type_style(typescale::BODY_SMALL)
                                    .text_color(c.on_surface_variant)
                                    .child(row.desc.clone()),
                            )
                        })
                        .into_any_element()
                }
                kind => {
                    let field = self.field(&row, cx);
                    let wrong = self.settings.value(row.key).is_null();
                    let help = match kind {
                        Kind::Number { min, max } if wrong => format!("{min} – {max}"),
                        _ => row.desc.clone(),
                    };
                    field.update(cx, |f, _| {
                        f.set_label(row.label.clone());
                        f.set_supporting(Some(help.into()).filter(|h: &SharedString| !h.is_empty()), wrong);
                    });
                    field.into_any_element()
                }
            });
        }
        if !switches.is_empty() {
            out = out.child(list(c.surface_container, switches));
        }
        out.into_any_element()
    }

    /// "Settings have unsaved changes" with revert and apply, floating over the page's foot.
    fn bar(&self, shown: bool, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let bar = div()
            .id("settings-bar")
            .role(Role::Toolbar)
            .aria_label(tr("Settings have unsaved changes"))
            .occlude()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(64.))
            .p(px(8.))
            .rounded_full()
            .bg(c.surface_container)
            .shadow(elevation(&c, 3))
            .when(!narrow, |d| {
                d.child(
                    div()
                        .px(px(16.))
                        .type_style(typescale::BODY_MEDIUM)
                        .text_color(c.on_surface)
                        .child(tr("Settings have unsaved changes")),
                )
            })
            .child(
                Button::new("settings-revert", tr("Revert"))
                    .style(ButtonStyle::Text)
                    .icon("undo")
                    .on_click(cx.listener(|this, _, _, cx| this.revert(cx))),
            )
            .child(
                Button::new("settings-apply", tr("Apply"))
                    .style(ButtonStyle::Filled)
                    .icon("check")
                    .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
            );
        div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center().child(motion::appear(
            bar,
            "settings-bar-in",
            shown,
            From::Below(48.),
        ))
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let width = content_width(window);
        let margin = SizeClass::of(f32::from(window.viewport_size().width)).margin();
        let column = |el: gpui::Div| div().w_full().flex().justify_center().px(px(margin)).child(el);
        if !self.settings.loaded() {
            return div().size_full().flex().flex_col().items_center().justify_center().gap(px(16.)).children([
                Icon::new("settings").size(px(48.)).color(c.on_surface_variant).into_any_element(),
                div()
                    .type_style(typescale::BODY_LARGE)
                    .text_color(c.on_surface_variant)
                    .child("ProxyDock에 연결되면 설정이 여기에 보입니다")
                    .into_any_element(),
            ]);
        }

        let mut tabs = Tabs::new("settings-tabs", tr("Settings"), self.tab as usize)
            .on_select(cx.listener(|this, i: &usize, _, cx| this.show(Tab::ALL[*i], cx)));
        for tab in Tab::ALL {
            tabs = tabs.item(tab.label());
        }

        let sections = self.settings.sections(self.tab);
        let two = width >= TWO_COLUMNS && sections.len() > 1;
        // two columns: each group goes on the shorter one
        let mut columns: [(usize, Vec<AnyElement>); 2] = Default::default();
        for s in sections {
            let i = usize::from(two && columns[1].0 < columns[0].0);
            columns[i].0 += s.rows.len() + 1;
            columns[i].1.push(self.group(s, cx));
        }
        let one = if two { card_width(width, 2, f32::from(space::XL)) } else { width.min(ONE_COLUMN) };
        let groups = div().w_full().max_w(px(MAX_CONTENT)).flex().items_start().gap(space::XL).children(
            columns
                .into_iter()
                .filter(|(_, g)| !g.is_empty())
                .map(|(_, g)| div().w(px(one)).flex().flex_col().gap(space::XL).children(g)),
        );

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(
                column(div().w_full().max_w(px(MAX_CONTENT)).child(super::page_title(tr("Settings"), cx)))
                    .pt(px(margin))
                    .pb(px(8.)),
            )
            .child(column(div().w_full().max_w(px(MAX_CONTENT)).child(tabs)))
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    // (room for the bar under the last row)
                    .child(column(groups).pt(px(24.)).pb(px(104.))),
            )
            .when_some(self.bar, |d, shown| d.child(self.bar(shown, width < 480., cx)))
            .when_some(self.menu.as_ref(), |d, (_, menu, at, _)| {
                d.child(
                    deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                        .priority(1),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn page(cx: &mut TestAppContext) -> (Entity<SettingsPage>, &mut VisualTestContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::text_field::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| SettingsPage::new(cx));
        page.update(cx, |p, cx| {
            p.core_settings(&json!({"values": {"timeout": 300, "allowed_domains": "*", "block_private": false}}), cx)
        });
        cx.run_until_parked();
        (page, cx)
    }

    #[gpui::test]
    fn a_wrong_number_is_shown_instead_of_applied(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        page.update_in(cx, |p, window, cx| {
            let row = p.settings.row(Tab::Proxy, "timeout").unwrap();
            let field = p.field(&row, cx);
            window.focus(&field.focus_handle(cx), cx);
        });
        cx.simulate_input("x");
        page.update_in(cx, |p, window, cx| {
            assert_eq!((p.settings.invalid(), p.bar), (Some((Tab::Proxy, "timeout")), Some(true)));
            p.show(Tab::Logs, cx);
            p.apply(window, cx);
            assert!(p.tab == Tab::Proxy && p.fields["timeout"].0.read(cx).is_focused(window));
            p.revert(cx);
            assert_eq!(p.fields["timeout"].0.read(cx).text(), "300");
            assert_eq!(p.bar, Some(false));
        });
    }

    #[gpui::test]
    fn the_core_s_news_leaves_what_is_being_typed(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        page.update_in(cx, |p, window, cx| {
            let row = p.settings.row(Tab::Proxy, "allowed_domains").unwrap();
            let field = p.field(&row, cx);
            window.focus(&field.focus_handle(cx), cx);
        });
        cx.simulate_input(", a.com");
        page.update(cx, |p, cx| {
            p.core_settings(&json!({"values": {"timeout": 60, "allowed_domains": "*", "block_private": false}}), cx);
            assert_eq!(p.fields["allowed_domains"].0.read(cx).text(), "*, a.com");
            assert_eq!(p.fields["timeout"].0.read(cx).text(), "60");
        });
    }
}
