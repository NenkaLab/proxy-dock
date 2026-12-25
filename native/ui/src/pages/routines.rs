//! Routines: what starts one, what it does step by step, and what is done when it is over. A list with a switch each,
//! and one opened to edit, put together from menus: its starts, its conditions (in groups) and its steps. Nothing
//! runs from a draft: it is saved, or left behind. The rules are `work::routines`.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, IntoElement, ParentElement, Pixels, Point,
    Render, ScrollHandle, SharedString, Styled, Subscription, Window, anchored, canvas, deferred, div, prelude::*, px,
};
use routedock_core::{
    i18n::tr,
    routines::{Cond, CondKind, End, Group, Start, Step, title},
};
use serde_json::{Value, json};

use crate::{
    layout::SizeClass,
    panel::link::Sender,
    theme::{Theme, look::tall, shape, typescale},
    ui::{
        self, Button, ButtonStyle, Dropdown, Icon, IconButton, ListItem, StyledExt, Switch, TextField,
        chip::{FilterChip, chips},
        dialog::question,
        focus, list,
        menu::{ContextMenu, MenuEntry},
        motion::{self, From},
        scrollbar,
        text_field::TextChanged,
    },
    work::routines::{
        At, DAYS, Draft, Field, Pick, Root, Routines, Steps, all_conds, all_moments, all_steps, cond_name, end_kind,
        new_group, start_name, step_name,
    },
};

#[derive(Clone, PartialEq, Debug)]
enum Ask {
    /// the draft's changes are given up
    Discard,
    /// a routine's id and name
    Delete(String, String),
}

pub struct RoutinesPage {
    pub routines: Routines,
    core: Option<Sender>,
    /// the draft's text fields (made again when its rows change places)
    fields: HashMap<Field, (Entity<TextField>, Subscription)>,
    ask: Option<Ask>,
    closing: bool,
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    back: Option<FocusHandle>,
    /// where the buttons with a menu were last drawn
    more: HashMap<String, Rc<Cell<Option<Bounds<Pixels>>>>>,
    /// around the list or the editor: the keyboard goes to its first control when it is opened
    within: FocusHandle,
    scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
}

impl RoutinesPage {
    pub fn new(core: Option<Sender>, cx: &mut Context<Self>) -> Self {
        Self {
            routines: Routines::default(),
            core,
            fields: HashMap::new(),
            ask: None,
            closing: false,
            menu: None,
            back: None,
            more: HashMap::new(),
            within: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
        }
    }

    pub fn core_settings(&mut self, v: &Value, cx: &mut Context<Self>) {
        if self.routines.apply(v) {
            self.fields.clear();
        }
        cx.notify();
    }

    pub fn profiles(&mut self, v: &Value, cx: &mut Context<Self>) {
        let list = v["list"].as_array().into_iter().flatten();
        self.routines.targets.profiles = list.filter_map(|n| n.as_str().map(String::from)).collect();
        cx.notify();
    }

    /// Whether an address answers (the editor asked).
    pub fn reached(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.routines.checked(v);
        cx.notify();
    }

    fn send(&self, v: Option<Value>) {
        if let (Some(c), Some(v)) = (&self.core, v) {
            c.send(&v);
        }
    }

    fn open(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.routines.edit(id);
        self.fields.clear();
        self.editor_scroll = ScrollHandle::new();
        focus::enter(&self.within, window);
        cx.notify();
    }

    /// Back to the list (asked first when something was changed).
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.routines.draft.as_ref().is_some_and(Draft::changed) {
            return self.question(Ask::Discard, window, cx);
        }
        self.drop_draft(window, cx);
    }

    fn drop_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.routines.draft = None;
        self.fields.clear();
        focus::enter(&self.within, window);
        cx.notify();
    }

    /// Saves the draft: the editor closes once the core has it (a refusal leaves it open).
    /// Ctrl+S.
    pub fn save_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.routines.draft.as_ref().is_some_and(Draft::changed) {
            self.save(window, cx);
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.routines.save() {
            None => self.drop_draft(window, cx),
            v => self.send(v),
        }
    }

    /// Changes the draft in a way that its rows are others afterwards.
    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Draft)) {
        if let Some(d) = &mut self.routines.draft {
            f(d);
        }
        self.fields.clear();
        cx.notify();
    }

    // ---- questions ----

    fn question(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_none() {
            self.back = window.focused(cx);
        }
        (self.ask, self.closing) = (Some(ask), false);
        cx.notify();
    }

    fn answer(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.ask.clone().filter(|_| !self.closing) else { return };
        self.closing = true;
        if let Some(back) = self.back.take() {
            window.focus(&back, cx);
        }
        match ask {
            Ask::Discard if yes => self.drop_draft(window, cx),
            Ask::Delete(id, _) if yes => self.send(Some(self.routines.delete(&id))),
            _ => {}
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.closing {
                    this.drop_question();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The question goes at once, unanswered (the window was locked).
    pub fn drop_question(&mut self) {
        (self.ask, self.closing) = (None, false);
    }

    /// The open question, drawn by the window over everything.
    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, yes) = match self.ask.as_ref()? {
            Ask::Discard => (tr("Discard the changes to this routine?"), tr("Discard")),
            Ask::Delete(_, name) => (tr("Delete the routine '{name}'?").replace("{name}", name), tr("Delete")),
        };
        let page = cx.entity().downgrade();
        Some(question("routine-ask", text, yes, !self.closing, move |yes, window, cx| {
            let _ = page.update(cx, |p, cx| p.answer(yes, window, cx));
        }))
    }

    // ---- the list ----

    fn open_menu(&mut self, i: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.routines.list.get(i) else { return };
        let page = cx.entity().downgrade();
        let send = |v: Option<Value>| {
            let page = page.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |this, _| this.send(v.clone()));
            }
        };
        let (up, down) = (self.routines.moved(i, true), self.routines.moved(i, false));
        let ask = Ask::Delete(r.id.clone(), title(r));
        let run = Some(json!({"cmd": "routine_run", "id": r.id}));
        let shortcut = Some(json!({"cmd": "shortcut_make", "kind": "routine", "id": r.id}));
        let mut entries = vec![
            MenuEntry::item(tr("Run now"), send(run)).icon("play_arrow"),
            MenuEntry::Separator,
            MenuEntry::item(tr("Move up"), send(up.clone())).icon("arrow_upward").disabled(up.is_none()),
            MenuEntry::item(tr("Move down"), send(down.clone())).icon("arrow_downward").disabled(down.is_none()),
            MenuEntry::Separator,
            MenuEntry::item(tr("Delete"), {
                let page = page.clone();
                move |window, cx| {
                    let _ = page.update(cx, |this, cx| this.question(ask.clone(), window, cx));
                }
            })
            .icon("delete")
            .danger(),
        ];
        if cfg!(windows) {
            entries.insert(1, MenuEntry::item(tr("Make a desktop shortcut"), send(shortcut)).icon("open_in_new"));
        }
        self.show_menu(entries, at, window, cx);
    }

    fn show_menu(&mut self, entries: Vec<MenuEntry>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.back = window.focused(cx);
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx));
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, window, cx| {
            this.menu = None;
            // (a question it opened has the keyboard now, and gives it back)
            if (this.ask.is_none() || this.closing)
                && let Some(back) = this.back.take()
            {
                window.focus(&back, cx);
            }
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }

    fn row(&mut self, i: usize, cx: &mut Context<Self>) -> ListItem {
        let c = *Theme::colors(cx);
        let r = self.routines.list[i].clone();
        let (id, name, on) = (r.id.clone(), title(&r), r.on);
        let (active, wrong) = (self.routines.active(&r), self.routines.wrong(&r));
        let place = self.more.entry(id.clone()).or_default().clone();
        let slot = place.clone();
        let (icon, color) = match (wrong.is_empty(), active) {
            (false, _) => ("warning", c.error),
            (_, true) => ("bolt", c.primary),
            _ => ("bolt", c.on_surface_variant),
        };
        let text = match (wrong.first(), self.routines.running(&r), active) {
            (Some(w), ..) => w.clone(),
            (_, true, _) => format!("{} · {}", tr("Doing its steps"), self.routines.summary(&r)),
            (_, _, true) => format!("{} · {}", tr("Active"), self.routines.summary(&r)),
            _ => self.routines.summary(&r),
        };
        let turned = id.clone();
        let end = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            // (a press here is the switch's or the button's, not the row's)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Switch::new(format!("routine-on-{id}"), name.clone(), on).on_toggle(
                    cx.listener(move |this, on: &bool, _, _| this.send(Some(this.routines.turn(&turned, *on)))),
                ),
            )
            .child(
                div()
                    .relative()
                    .debug_selector(|| format!("routine-more-{i}"))
                    .child(canvas(move |b, _, _| slot.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                    .child(IconButton::new(format!("routine-more-{id}"), "more_vert", tr("More options")).on_click(
                        cx.listener(move |this, _, window, cx| {
                            if let Some(b) = place.get() {
                                this.open_menu(i, ui::select::menu_at(&b), window, cx);
                            }
                        }),
                    )),
            );
        ListItem::new(SharedString::from(format!("routine-{id}")), name)
            .supporting(text)
            .leading_element(Icon::new(icon).size(px(20.)).color(color))
            .trailing(end)
            .on_click(cx.listener(move |this, _, window, cx| this.open(Some(&id), window, cx)))
    }

    fn list(&mut self, compact: bool, cx: &mut Context<Self>) -> gpui::Div {
        let c = *Theme::colors(cx);
        let rows: Vec<_> = (0..self.routines.list.len()).map(|i| self.row(i, cx)).collect();
        let quiet = |t: String| div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(t);
        let network = &self.routines.network;
        let add = Button::new("routine-add", tr("Add a routine"))
            .icon("add")
            .style(ButtonStyle::Filled)
            .icon_only(compact)
            .on_click(cx.listener(|this, _, window, cx| this.open(None, window, cx)));
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(super::page_title(tr("Routines"), cx)))
            .child(add);
        let intro = "A routine does its steps in order when something starts it: a network, a time, a card, an address that answers, or you.";
        let none = "No routines yet. Add one: for example, while the office Wi-Fi is connected, load the Work profile, and put the board back when it is gone.";
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(head)
            .child(div().flex().flex_col().gap(px(8.)).child(quiet(tr(intro))).when(!network.is_empty(), |d| {
                d.child(quiet(format!("{} {network}", tr("Network now:"))).text_color(c.on_surface))
            }))
            .map(|d| if rows.is_empty() { d.child(quiet(tr(none))) } else { d.child(list(c.surface_container, rows)) })
    }

    // ---- the editor ----

    /// The field of `f`, holding what the draft has.
    fn field(&mut self, f: Field, label: String, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some((e, _)) = self.fields.get(&f) {
            return e.clone();
        }
        let text = self.routines.draft.as_mut().map_or(String::new(), |d| d.text(&f));
        let e = cx.new(|cx| {
            let mut e = TextField::new(label, cx);
            e.set_text(&text, cx);
            e
        });
        let key = f.clone();
        let sub = cx.subscribe(&e, move |this, e, _: &TextChanged, cx| {
            let text = e.read(cx).text().to_string();
            if let Some(d) = &mut this.routines.draft {
                d.set_text(&key, &text);
            }
            cx.notify();
        });
        self.fields.insert(f, (e.clone(), sub));
        e
    }

    /// A box around one start, condition or step (outlined: the fields in it have the color a filled one would).
    fn part(cx: &App) -> gpui::Div {
        let c = Theme::colors(cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(shape::LARGE)
            .border_1()
            .border_color(c.outline_variant)
            .bg(c.surface)
    }

    /// A part's first line: what it is, and its buttons.
    fn first_line(name: String, icon: &'static str, buttons: Vec<AnyElement>, cx: &App) -> gpui::Div {
        let c = Theme::colors(cx);
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(Icon::new(icon).size(px(20.)).color(c.on_surface_variant))
            .child(div().flex_1().min_w_0().type_style(typescale::TITLE_SMALL).text_color(c.on_surface).child(name))
            .child(div().flex_none().flex().items_center().gap(px(4.)).children(buttons))
    }

    fn note(text: String, cx: &App) -> gpui::Div {
        div().type_style(typescale::BODY_MEDIUM).text_color(Theme::colors(cx).on_surface_variant).child(text)
    }

    /// A button that opens a menu of things to add.
    fn add_button(
        &mut self,
        id: String,
        label: &str,
        style: ButtonStyle,
        entries: impl Fn(&mut Context<Self>) -> Vec<MenuEntry> + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let place = self.more.entry(id.clone()).or_default().clone();
        let slot = place.clone();
        let test = id.clone();
        div().flex().child(
            div()
                .relative()
                .debug_selector(move || test.clone())
                .child(canvas(move |b, _, _| slot.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                .child(Button::new(id, tr(label)).icon("add").style(style).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if let Some(b) = place.get() {
                            let entries = entries(cx);
                            this.show_menu(entries, ui::select::menu_at(&b), window, cx);
                        }
                    },
                ))),
        )
    }

    /// A menu row that changes the draft.
    fn adds((name, icon): (&str, &'static str), cx: &mut Context<Self>, f: impl Fn(&mut Draft) + 'static) -> MenuEntry {
        let page = cx.entity().downgrade();
        MenuEntry::item(tr(name), move |_, cx| {
            let _ = page.update(cx, |this, cx| this.change(cx, &f));
        })
        .icon(icon)
    }

    /// The conditions to add, a menu each for what they are about; `add` puts one in the draft.
    fn cond_menu(cx: &mut Context<Self>, add: impl Fn(&mut Draft, CondKind) + Clone + 'static) -> Vec<MenuEntry> {
        all_conds()
            .into_iter()
            .map(|(about, icon, kinds)| {
                let rows = kinds.into_iter().map(|k| {
                    let add = add.clone();
                    Self::adds(cond_name(&k), cx, move |d| add(d, k.clone()))
                });
                MenuEntry::submenu(tr(about), rows.collect()).icon(icon)
            })
            .collect()
    }

    fn remove(id: &str, at: &At, cx: &mut Context<Self>) -> AnyElement {
        let at = at.clone();
        IconButton::new(format!("remove-{id}"), "delete", tr("Delete"))
            .on_click(cx.listener(move |this, _, _, cx| this.change(cx, |d| d.remove(&at))))
            .into_any_element()
    }

    /// Fields beside each other, under each other where it is narrow
    fn beside(items: Vec<AnyElement>) -> gpui::Div {
        let each = items.into_iter().map(|i| div().flex_1().min_w(px(200.)).child(i));
        div().flex().flex_wrap().items_start().gap(px(8.)).children(each)
    }

    fn pick(id: &str, at: &At, n: usize, p: Pick, cx: &mut Context<Self>) -> AnyElement {
        let at = at.clone();
        let ids = p.ids;
        Dropdown::new(format!("pick-{n}-{id}"), tr(p.label), &p.names, p.at)
            .disabled(p.names.is_empty())
            .on_pick(cx.listener(move |this, k: &usize, _, cx| {
                if let Some(id) = ids.get(*k) {
                    this.routines.picked(&at, n, id);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn days(id: &str, at: &At, days: u8, cx: &mut Context<Self>) -> AnyElement {
        chips((0..7).map(|d| {
            let at = at.clone();
            FilterChip::new(format!("day-{d}-{id}"), tr(DAYS[d]), days & (1 << d) != 0).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(x) = &mut this.routines.draft {
                        x.turn_day(&at, d);
                    }
                    cx.notify();
                },
            ))
        }))
        .into_any_element()
    }

    /// Whether all of the conditions there have to hold, or one
    fn all_or_any(id: &str, root: &Root, path: &[usize], all: bool, cx: &mut Context<Self>) -> gpui::Div {
        let (root, path) = (root.clone(), path.to_vec());
        let kinds = [tr("All of these"), tr("Any of these")];
        let pick = Dropdown::new(format!("all-{id}"), tr("Conditions"), &kinds, !all as usize).on_pick(cx.listener(
            move |this, k: &usize, _, cx| {
                if let Some(g) = this.routines.draft.as_mut().and_then(|d| d.group(&root, &path)) {
                    g.all = *k == 0;
                }
                cx.notify();
            },
        ));
        div().w_full().max_w(px(320.)).child(pick)
    }

    /// The conditions of the group at `path`, and the button that adds to it.
    fn conds(&mut self, g: &Group, root: &Root, path: &[usize], cx: &mut Context<Self>) -> gpui::Div {
        let id = format!("{root:?}{path:?}");
        let mut out = div().w_full().flex().flex_col().gap(px(8.));
        if g.items.len() > 1 {
            out = out.child(Self::all_or_any(&id, root, path, g.all, cx));
        }
        for (k, c) in g.items.iter().enumerate() {
            let mut at = path.to_vec();
            at.push(k);
            out = out.child(self.cond(c, root, at, cx));
        }
        let (root, path) = (root.clone(), path.to_vec());
        let entries = move |cx: &mut Context<Self>| {
            let (r, p) = (root.clone(), path.clone());
            let mut all = Self::cond_menu(cx, move |d, k| d.add_cond(&r, &p, k));
            let (r, p) = (root.clone(), path.clone());
            all.push(MenuEntry::Separator);
            all.push(Self::adds(("Group of conditions", "account_tree"), cx, move |d| {
                d.add_cond(&r, &p, new_group(false))
            }));
            all
        };
        out.child(self.add_button(format!("add-cond-{id}"), "Add a condition", ButtonStyle::Text, entries, cx))
    }

    fn cond(&mut self, cond: &Cond, root: &Root, path: Vec<usize>, cx: &mut Context<Self>) -> gpui::Div {
        let id = format!("{root:?}{path:?}");
        let at = At::Cond(root.clone(), path.clone());
        let not = {
            let (root, path) = (root.clone(), path.clone());
            FilterChip::new(format!("not-{id}"), tr("Not"), cond.not)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(c) = this.routines.draft.as_mut().and_then(|d| d.cond(&root, &path)) {
                        c.not = !c.not;
                    }
                    cx.notify();
                }))
                .into_any_element()
        };
        let (name, icon) = cond_name(&cond.kind);
        let name = if matches!(cond.kind, CondKind::Group { .. }) { "Group of conditions" } else { name };
        let line = Self::first_line(tr(name), icon, vec![not, Self::remove(&id, &at, cx)], cx);
        if let CondKind::Group { group } = &cond.kind {
            let c = *Theme::colors(cx);
            return div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(12.))
                .rounded(shape::LARGE)
                .bg(c.surface_container_low)
                .child(line)
                .child(self.conds(group, root, &path, cx));
        }
        Self::part(cx).child(line).children(self.cond_more(&cond.kind, &id, at, cx))
    }

    /// What there is to say about a condition
    fn cond_more(&mut self, kind: &CondKind, id: &str, at: At, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(match kind {
            CondKind::Wired | CondKind::Offline | CondKind::NoOther | CondKind::Group { .. } => return None,
            CondKind::Wifi { .. } | CondKind::Network { .. } | CondKind::Range { .. } | CondKind::Gateway { .. } => {
                let (label, more) = match kind {
                    CondKind::Range { .. } => ("Address range", Some(("e.g. {value}", "192.168.0.0/24"))),
                    CondKind::Gateway { .. } => ("Gateway address", Some(("e.g. {value}", "192.168.0.1"))),
                    CondKind::Wifi { .. } => ("Wi-Fi or network name", Some(("Empty: any Wi-Fi", ""))),
                    _ => ("Wi-Fi or network name", None),
                };
                let field = self.field(Field::Of(at.clone(), false), tr(label), cx);
                let more = more.map(|(text, value)| tr(text).replace("{value}", value).into());
                field.update(cx, |f, _| f.set_supporting(more, false));
                let now = Button::new(format!("now-{id}"), tr("This network"))
                    .style(ButtonStyle::Text)
                    .disabled(!self.routines.has_now(kind))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.routines.use_now(&at);
                        this.change(cx, |_| {});
                    }));
                Self::field_and(field.into_any_element(), now).into_any_element()
            }
            CondKind::Reach { target, via } => {
                let field = self.field(Field::Of(at.clone(), false), tr("Address"), cx);
                let help = tr(
                    "An IP or a name (a ping), host:port, or https://, tls://, ssh://, rdp://, dns://… Checked every 30 seconds.",
                );
                field.update(cx, |f, _| f.set_supporting(Some(help.into()), false));
                let through = self.routines.cond_pick(kind).map(|p| Self::pick(id, &at, 0, p, cx));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(field)
                    .children(through.map(|t| self.check_line(id, Some(target), via, t, cx)))
                    .into_any_element()
            }
            CondKind::GatewayUp { via } => {
                let through = Self::pick(id, &at, 0, self.routines.cond_pick(kind)?, cx);
                self.check_line(id, None, via, through, cx).into_any_element()
            }
            CondKind::Time { .. } => {
                let from = self.field(Field::Of(at.clone(), false), tr("From (HH:MM)"), cx);
                let to = self.field(Field::Of(at, true), tr("Until (HH:MM)"), cx);
                let half = |f| div().flex_1().min_w(px(120.)).child(f);
                div().flex().flex_wrap().gap(px(8.)).child(half(from)).child(half(to)).into_any_element()
            }
            CondKind::Days { days } => Self::days(id, &at, *days, cx),
            CondKind::Adapter { .. } | CondKind::Card { .. } | CondKind::Switch { .. } | CondKind::Routine { .. } => {
                Self::pick(id, &at, 0, self.routines.cond_pick(kind)?, cx)
            }
        })
    }

    /// A field with a button beside it (beside the field's box, not its supporting text)
    fn field_and(field: AnyElement, button: Button) -> gpui::Div {
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(8.))
            .child(div().flex_1().min_w(px(200.)).child(field))
            .child(div().h(px(56.)).flex().items_center().child(button))
    }

    /// The adapter it goes through (to an address, or to its gateway), "Check now" and what came of it
    fn check_line(
        &mut self,
        id: &str,
        target: Option<&str>,
        via: &str,
        through: AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let c = *Theme::colors(cx);
        let answer = self.routines.answer(target.unwrap_or(""), via).cloned();
        let ask = (target.unwrap_or("").to_string(), via.to_string());
        let check = Button::new(format!("check-{id}"), tr("Check now"))
            .icon("network_check")
            .style(ButtonStyle::Text)
            .disabled(answer == Some(None) || target == Some(""))
            .on_click(cx.listener(move |this, _, _, cx| {
                let v = this.routines.check(&ask.0, &ask.1);
                this.send(v);
                cx.notify();
            }));
        let said = answer.map(|a| match a {
            None => (tr("Checking..."), "sync", c.on_surface_variant),
            Some((true, t)) => (t, "check", c.primary),
            Some((false, t)) => (t, "close", c.error),
        });
        let line = Self::field_and(through, check);
        div().flex().flex_col().gap(px(8.)).child(line).children(said.map(|(text, icon, color)| {
            div()
                .id(SharedString::from(format!("checked-{id}")))
                .role(gpui::Role::Status)
                .aria_label(text.clone())
                .flex()
                .items_center()
                .gap(px(8.))
                .child(Icon::new(icon).size(px(20.)).color(color))
                .child(Self::note(text, cx).flex_1().min_w_0())
        }))
    }

    fn start(&mut self, s: &Start, i: usize, cx: &mut Context<Self>) -> gpui::Div {
        if let Start::While { cond } = s {
            return self.cond(cond, &Root::Start(i), vec![], cx);
        }
        let (id, at) = (format!("start-{i}"), At::Start(i));
        let (name, icon) = start_name(s);
        let out = Self::part(cx).child(Self::first_line(tr(name), icon, vec![Self::remove(&id, &at, cx)], cx));
        if let Start::Time { days, .. } = s {
            let time = self.field(Field::Of(at.clone(), false), tr("Time (HH:MM)"), cx);
            return out.child(div().w_full().max_w(px(200.)).child(time)).child(Self::days(&id, &at, *days, cx));
        }
        out.children(self.routines.start_pick(s).map(|p| Self::pick(&id, &at, 0, p, cx)))
    }

    fn starts(&mut self, all: &[Start], cx: &mut Context<Self>) -> gpui::Div {
        let note = if all.is_empty() {
            "With nothing here it runs only when you run it by hand."
        } else {
            "Any one of these starts it."
        };
        let mut out = super::section(tr("When"), cx).gap(px(8.)).child(Self::note(tr(note), cx));
        for (i, s) in all.iter().enumerate() {
            out = out.child(self.start(s, i, cx));
        }
        let entries = |cx: &mut Context<Self>| {
            let state = |kind| Start::While { cond: Cond::new(kind) };
            let mut all = vec![MenuEntry::caption(tr("At a moment"))];
            all.extend(
                all_moments().into_iter().map(|s| Self::adds(start_name(&s), cx, move |d| d.add_start(s.clone()))),
            );
            all.push(MenuEntry::caption(tr("For as long as")));
            all.extend(Self::cond_menu(cx, move |d, k| d.add_start(state(k))));
            all.push(Self::adds(("Several conditions together", "account_tree"), cx, move |d| {
                d.add_start(state(new_group(true)))
            }));
            all
        };
        out.child(self.add_button("add-start".into(), "Add a start", ButtonStyle::Tonal, entries, cx))
    }

    fn step(&mut self, s: &Step, to: &Steps, i: usize, last: bool, cx: &mut Context<Self>) -> gpui::Div {
        let (id, at) = (format!("{to:?}{i}"), At::Step(to.clone(), i));
        let shift = |up: bool, cx: &mut Context<Self>| {
            let to = to.clone();
            let (icon, label) = if up { ("arrow_upward", "Move up") } else { ("arrow_downward", "Move down") };
            IconButton::new(format!("{icon}-{id}"), icon, tr(label))
                .disabled(if up { i == 0 } else { last })
                .on_click(cx.listener(move |this, _, _, cx| this.change(cx, |d| d.move_step(&to, i, up))))
                .into_any_element()
        };
        let buttons = vec![shift(true, cx), shift(false, cx), Self::remove(&id, &at, cx)];
        let (name, icon) = step_name(s);
        let name = if matches!(s, Step::If { .. }) { tr("If") } else { tr(name) };
        let out = Self::part(cx).child(Self::first_line(name, icon, buttons, cx));
        let picks: Vec<_> = self.routines.step_picks(s).into_iter().enumerate().collect();
        let picks: Vec<_> = picks.into_iter().map(|(n, p)| Self::pick(&id, &at, n, p, cx)).collect();
        match s {
            Step::Notify { .. } => out.child(self.field(Field::Of(at, false), tr("Message"), cx)),
            Step::Wait { .. } => {
                let secs = self.field(Field::Of(at, false), tr("Seconds"), cx);
                out.child(div().w_full().max_w(px(200.)).child(secs))
            }
            Step::If { when, then, other } => {
                let side = |t: &str| {
                    div()
                        .type_style(typescale::TITLE_SMALL)
                        .text_color(Theme::colors(cx).on_surface_variant)
                        .child(tr(t))
                };
                let (yes, no) = (side("Then"), side("Otherwise"));
                out.child(self.conds(when, &Root::Step(to.clone(), i), &[], cx))
                    .child(yes)
                    .child(self.steps(then, &to.branch(i, true), cx))
                    .child(no)
                    .child(self.steps(other, &to.branch(i, false), cx))
            }
            _ if picks.is_empty() => out,
            _ => out.child(Self::beside(picks)),
        }
    }

    /// Steps in their order, and the button that adds one.
    fn steps(&mut self, all: &[Step], to: &Steps, cx: &mut Context<Self>) -> gpui::Div {
        let mut out = div().w_full().flex().flex_col().gap(px(8.));
        for (i, s) in all.iter().enumerate() {
            out = out.child(self.step(s, to, i, i + 1 == all.len(), cx));
        }
        let (id, to) = (format!("add-step-{to:?}"), to.clone());
        let style = if to.into.is_empty() { ButtonStyle::Tonal } else { ButtonStyle::Text };
        let entries = move |cx: &mut Context<Self>| {
            let mut all = vec![];
            for group in all_steps() {
                if !all.is_empty() {
                    all.push(MenuEntry::Separator);
                }
                all.extend(group.into_iter().map(|s| {
                    let to = to.clone();
                    Self::adds(step_name(&s), cx, move |d| d.add_step(&to, s.clone()))
                }));
            }
            all
        };
        out.child(self.add_button(id, "Add a step", style, entries, cx))
    }

    fn end(&mut self, end: &End, cx: &mut Context<Self>) -> gpui::Div {
        let kinds = ["Leave everything as it is", "Put back what it changed", "Do other steps"].map(tr);
        let help = match end {
            End::Restore => tr("What was changed by hand in the meantime is left alone."),
            _ => String::new(),
        };
        let pick = Dropdown::new("routine-end", tr("Action"), &kinds, end_kind(end))
            .supporting(help)
            .on_pick(cx.listener(|this, k: &usize, _, cx| this.change(cx, |d| d.set_end(*k))));
        let out = super::section(tr("When it is over"), cx).child(div().w_full().max_w(px(400.)).child(pick));
        match end {
            End::Steps { steps } => out.child(self.steps(steps, &Steps { end: true, into: vec![] }, cx)),
            _ => out,
        }
    }

    fn editor(&mut self, compact: bool, cx: &mut Context<Self>) -> gpui::Div {
        let c = *Theme::colors(cx);
        let Some(d) = &self.routines.draft else { return div() };
        let (r, new, changed) = (d.now.clone(), d.is_new(), d.changed());
        // (an empty one is not wrong yet)
        let wrong = if new && !changed { vec![] } else { self.routines.wrong(&r) };
        let run = json!({"cmd": "routine_run", "id": r.id});
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                IconButton::new("routine-back", "arrow_back", tr("Back"))
                    .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .type_style(typescale::HEADLINE_SMALL.emphasized())
                    .text_color(c.on_surface)
                    .child(title(&r)),
            )
            .child(
                // (what is saved: the core runs nothing else)
                Button::new("routine-run", tr("Run now"))
                    .icon("play_arrow")
                    .style(ButtonStyle::Tonal)
                    .icon_only(compact)
                    .disabled(new || changed)
                    .on_click(cx.listener(move |this, _, _, _| this.send(Some(run.clone())))),
            )
            .child(
                Button::new("routine-save", tr("Save"))
                    .icon("save")
                    .style(ButtonStyle::Filled)
                    .icon_only(compact)
                    .disabled(!changed)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        let name = self.field(Field::Name, tr("Routine name"), cx);
        let warn = (!wrong.is_empty()).then(|| {
            div()
                .id("routine-wrong")
                .role(gpui::Role::Alert)
                .aria_label(wrong.join("\n"))
                .flex()
                .items_start()
                .gap(px(12.))
                .p(px(16.))
                .rounded(shape::LARGE)
                .bg(c.error_container)
                .text_color(c.on_error_container)
                .type_style(typescale::BODY_MEDIUM)
                .child(Icon::new("warning").size(px(20.)).color(c.on_error_container))
                .child(div().flex_1().min_w_0().flex().flex_col().children(wrong))
        });
        let only = (!r.start.is_empty()).then(|| {
            super::section(tr("Only if"), cx)
                .gap(px(8.))
                .child(Self::note(tr("Checked when it is about to start. With nothing here it always starts."), cx))
                .child(self.conds(&r.only, &Root::Only, &[], cx))
        });
        let steps = super::section(tr("What it does"), cx)
            .gap(px(8.))
            .child(Self::note(tr("In this order, from the top."), cx))
            .child(self.steps(&r.steps, &Steps::default(), cx));
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(head)
            .child(name)
            .children(warn)
            .child(self.starts(&r.start, cx))
            .children(only)
            .child(steps)
            .children(r.lasts().then(|| self.end(&r.end, cx)))
    }
}

impl Render for RoutinesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let margin = SizeClass::of(f32::from(window.viewport_size().width)).margin();
        let compact = px(super::content_width(window)) < tall(480., cx);
        let editing = self.routines.draft.is_some();
        let (id, body, scroll, from) = if editing {
            ("routine-editor", self.editor(compact, cx), self.editor_scroll.clone(), From::Right(32.))
        } else {
            ("routine-list", self.list(compact, cx), self.scroll.clone(), From::Fade)
        };
        let column = div().w_full().max_w(px(super::MAX_CONTENT)).child(body);
        div()
            .relative()
            .size_full()
            .track_focus(&self.within)
            .child(div().id(id).size_full().overflow_y_scroll().track_scroll(&scroll).child(
                div().w_full().flex().justify_center().p(px(margin)).pb(px(margin + 24.)).child(motion::appear(
                    column,
                    SharedString::from(format!("{id}-in")),
                    true,
                    from,
                )),
            ))
            .child(scrollbar::over(id, &scroll))
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                        .priority(2),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};
    use serde_json::json;

    use super::*;

    #[gpui::test]
    fn a_routine_is_edited_and_left_only_when_asked(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| RoutinesPage::new(None, cx));
        let mut settings = json!({"values": {"routines": [{"id": "a", "name": "Office", "on": true,
            "start": [{"at": "while", "cond": {"if": "wired"}}, {"at": "time", "time": "9:00", "days": 3},
                {"at": "card_failed", "id": ""}, {"at": "app_start"},
                {"at": "while", "cond": {"if": "group", "group": {"all": false, "items": [{"if": "offline"},
                    {"if": "reach", "target": "nas", "via": ""}, {"if": "gateway_up", "via": ""}]}}}],
            "only": {"all": true, "items": [{"if": "time", "from": "9:00", "to": "18:00"}, {"if": "days", "days": 3},
                {"if": "routine", "id": "a"}, {"if": "adapter", "name": "x"}]},
            "steps": [{"do": "notify", "text": "hi"}, {"do": "member", "group": "g", "member": "m"},
                {"do": "if", "when": {"all": true, "items": [{"if": "no_other"}]},
                    "then": [{"do": "wait", "secs": 5}], "other": [{"do": "stop"}]}],
            "end": {"do": "steps", "steps": [{"do": "power", "on": true}]}}], "routines_active": []}});
        page.update(cx, |p, cx| p.core_settings(&settings, cx));
        cx.run_until_parked();
        // the button in the row opens its menu, the row the editor
        let more = cx.debug_bounds("routine-more-0").unwrap().center();
        cx.simulate_click(more, Modifiers::default());
        page.read_with(cx, |p, _| assert!(p.menu.is_some() && p.routines.draft.is_none()));
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(motion::EXIT * 2);
        cx.run_until_parked();
        cx.simulate_click(gpui::point(more.x - px(200.), more.y), Modifiers::default());
        cx.run_until_parked();
        page.update_in(cx, |p, window, cx| {
            assert_eq!(p.fields.len(), 7, "the name, a time, an address, two times, a message and seconds");
            p.fields[&Field::Name].0.clone().update(cx, |f, cx| f.set_text("Desk", cx));
            assert!(p.ask.is_none());
            p.change(cx, |d| d.remove(&At::Cond(Root::Only, vec![1])));
            p.leave(window, cx);
            assert_eq!(p.ask, Some(Ask::Discard));
            p.answer(false, window, cx);
            assert!(p.routines.draft.is_some());
        });
        cx.run_until_parked();
        // (saved: the editor closes when the core has it)
        let sent = page.update(cx, |p, _| p.routines.save().unwrap());
        settings["values"]["routines"] = sent["routines"].clone();
        page.update(cx, |p, cx| p.core_settings(&settings, cx));
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.routines.draft.is_none() && p.fields.is_empty()));
        // a new one: a step from the menu (the first row), and it can be saved
        page.update_in(cx, |p, window, cx| p.open(None, window, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(motion::EXIT * 4);
        cx.run_until_parked();
        let add = cx.debug_bounds("add-start").unwrap().center();
        cx.simulate_click(add, Modifiers::default());
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        page.read_with(cx, |p, _| {
            let d = p.routines.draft.as_ref().unwrap();
            assert!(d.changed() && d.now.start.len() == 1, "{:?}", d.now.start);
        });
    }
}
