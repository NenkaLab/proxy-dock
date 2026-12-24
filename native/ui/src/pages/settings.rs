//! Settings: a tab for each kind, its groups in one or two columns, and a floating bar to apply what was changed or
//! take it back. What there is and what is changed is `work::settings`; the core keeps and saves it.

mod about;
mod actions;
mod bypass;
mod find;
mod remote;
mod updates;
pub mod window;

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Point, Render, Role, ScrollHandle,
    SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::{MAX_CONTENT, content_width};
use crate::{
    layout::{SizeClass, card_width},
    lock::{form::Send, settings::LockSettings},
    theme::{self, BRAND_SEED, Theme, look::Look, space, system, typescale},
    ui::{
        Button, ButtonStyle, Dropdown, FilterChip, Icon, IconButton, KeyField, ListItem, StyledExt, Tabs, TextField,
        color_picker::{ColorEvent, ColorPicker},
        elevation, field,
        list_item::list,
        mark,
        motion::{self, From},
        text_field::TextChanged,
    },
    work::{
        about::About,
        hotkeys::{self, Held, Pressed},
        settings::{COLOURS, Kind, Row, Section, Settings, Tab},
        updates::Stage,
    },
};

/// from this width the groups stand in two columns
const TWO_COLUMNS: f32 = 720.0;
/// from this width the search is beside the title
const SEARCH_BESIDE: f32 = 560.0;
/// the widest one column gets
const ONE_COLUMN: f32 = 720.0;

/// Something for the window to tell or show, as the core's news of the same kind ("error", "show_text", "show_qr").
pub struct Tell(pub Value);

impl gpui::EventEmitter<Tell> for SettingsPage {}

pub struct SettingsPage {
    settings: Settings,
    core: Option<Send>,
    tab: Tab,
    /// the text boxes by their value's key, made when first shown
    fields: HashMap<&'static str, (Entity<TextField>, Subscription)>,
    /// the app lock's tab
    pub lock: Entity<LockSettings>,
    /// the apply bar: shown, or on its way out
    bar: Option<bool>,
    /// a theme colour of one's own is being entered
    own_colour: bool,
    picking: Option<(Entity<ColorPicker>, Subscription)>,
    fonts_asked: bool,
    question: Option<actions::Ask>,
    vms: bypass::State,
    find: find::State,
    /// the update's dialog on its way out
    update_leaving: Option<Stage>,
    scroll: ScrollHandle,
    about: About,
    /// the how-to or a licence is read, in the settings' place
    reading: Option<about::Reading>,
}

impl SettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            settings: Settings::default(),
            core: None,
            tab: Tab::Proxy,
            fields: HashMap::new(),
            lock: cx.new(LockSettings::new),
            bar: None,
            own_colour: false,
            picking: None,
            fonts_asked: false,
            question: None,
            vms: Default::default(),
            find: find::State::new(cx),
            update_leaving: None,
            scroll: ScrollHandle::new(),
            about: About::default(),
            reading: None,
        }
    }

    pub fn attach_core(&mut self, core: crate::panel::link::Sender, cx: &mut Context<Self>) {
        let send: Send = std::rc::Rc::new(move |v| core.send(&v));
        self.lock.update(cx, |l, cx| l.attach(send.clone(), cx));
        self.core = Some(send);
    }

    /// The core's settings (its "hello" and "settings").
    pub fn core_settings(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.settings.read(v);
        self.refill(cx);
        self.vm_news(cx);
        self.found(cx);
        self.edited(cx);
    }

    /// The core's "about" (also in its "hello").
    pub fn core_about(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.about.read(v);
        cx.notify();
    }

    /// A dialog of the settings is over the page.
    fn asks(&self, cx: &gpui::App) -> bool {
        let update = self.settings.updates.stage.is_some();
        self.question.is_some() || update || self.consent_asks() || self.lock.read(cx).open()
    }

    fn send(&self, v: Value) {
        if let Some(core) = &self.core {
            core(v);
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

    /// The PC's fonts, looked up when their choices are first shown.
    fn ask_fonts(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.fonts_asked, true) {
            return;
        }
        let text = cx.text_system().clone();
        let found = cx.background_spawn(async move { system::fonts(&text) });
        cx.spawn(async move |this, cx| {
            let fonts = found.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.fonts = fonts;
                cx.notify();
            });
        })
        .detach();
    }

    /// Something changed or was put back: it shows at once in the app's look, and the bar comes or goes.
    fn edited(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.settings.loaded() {
            let values = self.settings.values();
            Theme::from_core(&values, cx);
            Look::from_core(&values, cx);
        }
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

    /// Ctrl+S.
    pub fn save_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.changed() {
            self.apply(window, cx);
        }
    }

    /// Sends the changes; a number that is not one is shown instead (it may be on another tab).
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, key)) = self.settings.invalid() else {
            self.settings.saving(true);
            self.send(self.settings.save());
            return;
        };
        self.show(tab, cx);
        let field = self.field(&self.settings.row(tab, key).expect("the row it was found in"), cx);
        window.focus(&field.focus_handle(cx), cx);
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        self.settings.revert();
        self.own_colour = false;
        self.refill(cx);
        self.edited(cx);
    }

    pub fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.reading = None;
        if self.tab != tab {
            self.tab = tab;
            if tab == Tab::Display {
                self.ask_fonts(cx);
            }
            if tab == Tab::Bypass {
                // (a network card may have come or gone)
                self.send(json!({"cmd": "bypass_refresh"}));
            }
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

    fn switch(&self, row: Row, cx: &Context<Self>) -> ListItem {
        let on = self.settings.on(&row);
        let page = cx.entity().downgrade();
        let item = ListItem::new(format!("set-{}", row.key), row.label.clone())
            .mark(self.find.mark(row.key))
            .wrap()
            .waiting(row.waiting);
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

    /// A hotkey's box, with a button that clears it.
    fn hotkey(&self, row: &Row, which: &'static str, keys: &str, error: &str, cx: &Context<Self>) -> AnyElement {
        let page = cx.entity().downgrade();
        let help = if error.is_empty() { row.desc.clone() } else { error.to_string() };
        let field = KeyField::new(
            format!("set-{}", row.key),
            row.label.clone(),
            if keys.is_empty() { tr("Not set") } else { keys.to_string() },
        )
        .waiting(tr("Press the keys…"))
        .supporting(help, !error.is_empty())
        .disabled(!row.enabled)
        .on_keys(move |k, _, cx| {
            let m = k.modifiers;
            let held = Held { ctrl: m.control, alt: m.alt, shift: m.shift, system: m.platform };
            let Pressed::Key(key) = hotkeys::pressed(&k.key, held) else { return false };
            let _ = page.update(cx, |p, _| p.send(json!({"cmd": "hotkey_set", "which": which, "key": key})));
            true
        });
        let clear = (!keys.is_empty()).then(|| {
            div().flex_none().h(field::height()).flex().items_center().child(
                IconButton::new(format!("clear-{}", row.key), "close", format!("{}: {}", tr("Clear"), row.label))
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.send(json!({"cmd": "hotkey_set", "which": which, "key": ""}))
                    })),
            )
        });
        let field = div().flex_1().min_w(px(0.)).child(field);
        div().flex().items_start().gap(px(8.)).child(field).children(clear).into_any_element()
    }

    /// The theme colour's choices, and the box for one of the user's own.
    fn colours(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        let now = self.settings.value(row.key).as_str().map(String::from);
        let known = |v: &str| v == "system" || COLOURS.iter().any(|(_, k)| *k == v);
        let own = self.own_colour || !now.as_deref().is_some_and(known);
        let accent = system::system_accent().unwrap_or(BRAND_SEED);
        let choices = std::iter::once((tr("System"), "system", accent))
            .chain(COLOURS.map(|(name, v)| (tr(name), v, theme::hex(v).unwrap_or(BRAND_SEED))));
        let key = row.key;
        let mut chips: Vec<_> = choices
            .map(|(name, value, color)| {
                FilterChip::new(format!("set-{key}-{value}"), name, !own && now.as_deref() == Some(value))
                    .swatch(gpui::rgb(color).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.own_colour = false;
                        this.settings.set(key, json!(value));
                        this.edited(cx);
                    }))
            })
            .collect();
        let of = row.clone();
        chips.push(FilterChip::new(format!("set-{key}-own"), tr("Custom"), own).on_click(cx.listener(
            move |this, _, window, cx| {
                // (it starts from the colour there is)
                let field = this.field(&of, cx);
                if !own {
                    this.own_colour = true;
                    let seed = format!("#{:06x}", Theme::get(cx).seed);
                    field.update(cx, |f, cx| f.set_text(&seed, cx));
                }
                window.focus(&field.focus_handle(cx), cx);
                cx.notify();
            },
        )));
        let field = own.then(|| {
            let field = self.field(row, cx);
            let wrong = self.settings.value(key).is_null();
            field.update(cx, |f, _| {
                f.set_label(row.label.clone());
                f.set_supporting(Some("#rrggbb".into()), wrong);
            });
            let pick = IconButton::new("own-colour-pick", "palette", tr("Custom colour…"))
                .on_click(cx.listener(|this, _, window, cx| this.pick_colour(window, cx)));
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(div().flex_1().min_w(px(0.)).child(field))
                .child(div().flex_none().h(field::height()).flex().items_center().child(pick))
        });
        div()
            .id(SharedString::from(format!("set-{key}")))
            .role(Role::Group)
            .aria_label(row.label.clone())
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().type_style(typescale::TITLE_SMALL).text_color(c.on_surface_variant).child(row.label.clone()))
            .child(crate::ui::chips(chips))
            .children(field)
            .into_any_element()
    }

    /// The colour picker for the theme's colour.
    fn pick_colour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((field, _)) = self.fields.get("theme_color") else { return };
        let field = field.clone();
        let back = field.focus_handle(cx);
        // (the box has the colour there is, also before one of the user's own is set)
        let now = field.read(cx).text().to_string();
        let dialog = cx.new(|cx| ColorPicker::new(tr("Theme colour"), &now, back, window, cx));
        let sub = cx.subscribe(&dialog, move |this, _, e: &ColorEvent, cx| {
            match e {
                ColorEvent::Picked(color) => {
                    // (one of the named ones too: it was chosen here)
                    this.own_colour = true;
                    field.update(cx, |f, cx| f.set_text(color, cx));
                    this.settings.set("theme_color", json!(color));
                    this.edited(cx);
                }
                ColorEvent::Gone => this.picking = None,
            }
            cx.notify();
        });
        let keys = dialog.focus_handle(cx);
        window.focus(&keys, cx);
        self.picking = Some((dialog, sub));
        cx.notify();
    }

    fn group(&mut self, section: Section, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        let mut out = super::group(section.title, None, cx);
        // switches, folders and buttons next to each other are one list
        let mut items = Vec::new();
        for row in section.rows {
            if matches!(row.kind, Kind::Switch | Kind::Now(_)) {
                items.push(self.switch(row, cx));
                continue;
            }
            if let Kind::Do(what) = row.kind {
                items.push(self.action(row, what, cx));
                continue;
            }
            if let Kind::Address(which) = row.kind {
                items.push(self.address(row, which, cx));
                continue;
            }
            if let Kind::KeyFile { set } = row.kind {
                items.push(self.key_file(row, set, cx));
                continue;
            }
            if let Kind::Folder(own) = &row.kind {
                let own = own.clone();
                items.push(self.folder(row, &own, cx));
                continue;
            }
            if !items.is_empty() {
                out = out.child(list(c.surface_container, std::mem::take(&mut items)));
            }
            let mark = self.find.mark(row.key);
            let el = match &row.kind {
                Kind::Colour => self.colours(&row, cx),
                Kind::Pick(picks) => self.picks(&row, picks, cx),
                Kind::Secret { clear, .. } => self.secret(&row, *clear, cx),
                Kind::File => self.file(&row, cx),
                Kind::Hotkey { which, keys, error } => self.hotkey(&row, which, keys, error, cx),
                Kind::Target { which, items, now } => {
                    let (which, page) = (*which, cx.entity().downgrade());
                    Dropdown::new(format!("set-{}", row.key), row.label.clone(), items, *now)
                        .on_pick(move |i, _, cx| {
                            let _ = page.update(cx, |p, _| {
                                p.send(json!({"cmd": "hotkey_set", "which": which, "index": i}));
                            });
                        })
                        .into_any_element()
                }
                Kind::Font(items) => {
                    let name = self.settings.value(row.key).as_str().unwrap_or("");
                    let now = if name.is_empty() { 0 } else { items.iter().position(|f| f == name).unwrap_or(0) };
                    let (key, page, names) = (row.key, cx.entity().downgrade(), items.clone());
                    Dropdown::new(format!("set-{key}"), row.label.clone(), items, now)
                        .supporting(row.desc.clone())
                        .on_pick(move |i, _, cx| {
                            let name = if *i == 0 { "" } else { names[*i].as_str() };
                            let _ = page.update(cx, |p, cx| {
                                p.settings.set(key, json!(name));
                                p.edited(cx);
                            });
                        })
                        .into_any_element()
                }
                Kind::Choice(items) => {
                    let now = self.settings.value(row.key).as_u64().unwrap_or(0) as usize;
                    let (key, page) = (row.key, cx.entity().downgrade());
                    Dropdown::new(format!("set-{key}"), row.label.clone(), items, now)
                        .supporting(row.desc.clone())
                        .on_pick(move |i, _, cx| {
                            let _ = page.update(cx, |p, cx| {
                                p.settings.set(key, json!(i));
                                p.edited(cx);
                            });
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
            };
            out = out.child(mark::around(el, mark, window, cx));
        }
        if !items.is_empty() {
            out = out.child(list(c.surface_container, items));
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
            .min_h(px(64.))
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
                    .child(tr("The settings show here once ProxyDock is connected"))
                    .into_any_element(),
            ]);
        }
        if let Some(page) = self.reading_page(width, window, cx) {
            return div().size_full().child(page);
        }

        let mut tabs = Tabs::new("settings-tabs", tr("Settings"), self.tab as usize)
            .on_select(cx.listener(|this, i: &usize, _, cx| this.show(Tab::ALL[*i], cx)));
        for tab in Tab::ALL {
            tabs = tabs.item(tab.label());
        }

        // (each group with how much it holds)
        let groups: Vec<(usize, AnyElement)> = if self.tab == Tab::Lock {
            self.lock.update(cx, |l, cx| l.groups(window, cx))
        } else if self.tab == Tab::Bypass {
            self.vm_groups(window, cx)
        } else if self.tab == Tab::About {
            self.about_groups(cx)
        } else {
            let sections = self.settings.sections(self.tab);
            let mut groups: Vec<_> = sections.into_iter().map(|s| (s.rows.len(), self.group(s, window, cx))).collect();
            if self.tab == Tab::Display {
                groups.extend(self.window_group(window, cx).map(|g| (3, g)));
            }
            groups
        };
        let two = width >= TWO_COLUMNS && groups.len() > 1;
        // two columns: each group goes on the shorter one
        let mut columns: [(usize, Vec<AnyElement>); 2] = Default::default();
        for (rows, group) in groups {
            let i = usize::from(two && columns[1].0 < columns[0].0);
            columns[i].0 += rows + 1;
            columns[i].1.push(group);
        }
        let one = if two { card_width(width, 2, f32::from(space::XL)) } else { width.min(ONE_COLUMN) };
        let groups = div().w_full().max_w(px(MAX_CONTENT)).flex().items_start().gap(space::XL).children(
            columns
                .into_iter()
                .filter(|(_, g)| !g.is_empty())
                .map(|(_, g)| div().w(px(one)).flex().flex_col().gap(space::XL).children(g)),
        );

        // the search beside the title, under it on a narrow window
        let title = super::page_title(tr("Settings"), cx).into_any_element();
        let beside = width >= SEARCH_BESIDE;
        // (used, the bar is 12 from the window's edge)
        let grow = margin - 12.;
        let search = self.search_bar(grow, cx);
        let head = div().w_full().max_w(px(MAX_CONTENT)).flex();
        let (head, docked) = if beside {
            let bar = (width * 0.45).clamp(360., 720.);
            let bar_box = div().flex_none().w(px(bar)).child(search);
            (head.items_center().justify_between().gap(px(16.)).child(title).child(bar_box), Some(bar))
        } else {
            (head.flex_col().gap(px(8.)).child(title).child(search), None)
        };
        let found = self.results(docked.map(|w| (w, margin, grow)), window, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(column(head).pt(px(margin)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .pt(px(8.))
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
                    .child(crate::ui::scrollbar::over("settings-scroll", &self.scroll))
                    .children(found),
            )
            .when_some(self.bar, |d, shown| d.child(self.bar(shown, width < 480., cx)))
            .children(self.picking.as_ref().map(|(p, _)| p.clone()))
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
    fn deleting_waits_for_the_answer(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        page.update_in(cx, |p, window, cx| {
            p.ask("?".into(), "Delete".into(), json!({"cmd": "log_files_delete"}), None, cx);
            assert!(p.dialog(cx).is_some());
            p.answer(false, Some(window), cx);
        });
        cx.executor().advance_clock(motion::EXIT * 2);
        cx.run_until_parked();
        page.update(cx, |p, cx| assert!(p.dialog(cx).is_none()));
    }

    #[gpui::test]
    fn a_look_shows_before_it_is_applied_and_goes_back(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        let core = json!({"values": {"text_size": 1, "theme_color": "", "theme": 0, "ui_font": ""}});
        page.update(cx, |p, cx| {
            p.core_settings(&core, cx);
            let (seed, scale) = (Theme::get(cx).seed, Look::get(cx).scale);
            p.settings.set("theme_color", json!("#386a20"));
            p.settings.set("text_size", json!(3));
            p.edited(cx);
            assert!(Theme::get(cx).seed == 0x386a20 && Look::get(cx).scale > scale);
            // (half a colour: the last one stays)
            p.settings.set("theme_color", Value::Null);
            p.edited(cx);
            assert_eq!(Theme::get(cx).seed, 0x386a20);
            p.revert(cx);
            assert_eq!((Theme::get(cx).seed, Look::get(cx).scale), (seed, scale));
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

    #[gpui::test]
    fn a_dashboard_password_leaves_its_box_once_saved(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        // (every kind of row is drawn: Let's Encrypt with a token, then files)
        let mut core = json!({"values": {"web_ui": true, "web_ui_login": true, "web_ui_pass_set": true, "web_ui_tls": 3,
            "web_ui_acme_challenge": 1, "web_ui_url": "http://x/", "web_ui_key_set": true, "web_ui_host": "0.0.0.0",
            "web_ui_port": 1, "sub_serve": true, "sub_serve_url": "http://y/", "sub_serve_port": 2}});
        page.update(cx, |p, cx| {
            p.core_settings(&core, cx);
            p.show(Tab::Remote, cx);
        });
        cx.run_until_parked();
        core["values"]["web_ui_tls"] = json!(2);
        page.update_in(cx, |p, window, cx| {
            p.core_settings(&core, cx);
            let field = p.fields["web_ui_password"].0.clone();
            window.focus(&field.focus_handle(cx), cx);
        });
        cx.simulate_input("long enough");
        let text = |p: &SettingsPage, cx: &gpui::App| p.fields["web_ui_password"].0.read(cx).text().to_string();
        page.update_in(cx, |p, window, cx| {
            assert!(p.fields.contains_key("web_ui_cert_file") && p.fields.contains_key("web_ui_acme_cf_token"));
            // (refused, then news of something else: it stays)
            p.apply(window, cx);
            p.save_refused();
            p.core_settings(&core, cx);
            assert_eq!(text(p, cx), "long enough");
            p.apply(window, cx);
            p.core_settings(&core, cx);
            assert_eq!((text(p, cx).as_str(), p.settings.changed()), ("", false));
        });
    }

    /// In every language, in the narrowest window and with the text twice as large: what a row with buttons says has
    /// room beside or over them, and they are in the row.
    #[gpui::test]
    fn a_row_with_buttons_can_be_read(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        page.update(cx, |p, cx| {
            let core = json!({"values": {"web_ui": true, "web_ui_login": true, "web_ui_tls": 3, "web_ui_url": "http://x/",
                "web_ui_key_set": true, "web_ui_host": "0.0.0.0", "web_ui_port": 1, "sub_serve": true,
                "sub_serve_url": "http://192.168.100.200:12345/a-long-secret", "sub_serve_port": 2, "log_to_file": true,
                "log_backup": true, "log_backup_dir": "C:/Backups/ProxyDock", "backup_auto": true}});
            p.core_settings(&core, cx);
        });
        let mut seen = 0;
        for (code, _) in proxydock_core::i18n::LANGUAGES {
            for (width, rem) in [(360., 16.), (360., 32.), (700., 16.), (1100., 16.)] {
                for tab in [Tab::Proxy, Tab::Display, Tab::System, Tab::Remote, Tab::Logs] {
                    proxydock_core::i18n::in_language(code, || {
                        cx.simulate_resize(gpui::size(px(width), px(9000.)));
                        page.update_in(cx, |p, window, cx| {
                            window.set_rem_size(px(rem));
                            p.show(tab, cx);
                        });
                        for _ in 0..3 {
                            cx.update(|window, cx| window.simulate_next_frame(cx));
                            cx.run_until_parked();
                        }
                        let rows = page.update(cx, |p, _| p.settings.sections(tab)).into_iter().flat_map(|s| s.rows);
                        for row in rows {
                            let id = |part: &str| -> &'static str { format!("{part}-set-{}", row.key).leak() };
                            let Some(texts) = cx.debug_bounds(id("texts")) else { continue };
                            let buttons = cx.debug_bounds(id("actions")).unwrap();
                            let case = format!("{code}, {width} wide, rem {rem}, {}: {texts:?} {buttons:?}", row.key);
                            assert!(texts.size.width >= px((9. * rem).min(width - 64.) - 1.), "{case}");
                            assert!(buttons.right() <= px(width - 32. + 1.), "{case}");
                            let apart = buttons.left() >= texts.right() || buttons.top() >= texts.bottom();
                            assert!(apart, "{case}");
                            seen += 1;
                        }
                    });
                }
            }
        }
        assert!(seen > 8 * 4 * 5, "{seen}");
    }
}
