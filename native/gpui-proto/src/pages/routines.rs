//! Routines: when the network, the time or another routine says so, something is done. A list with a switch each,
//! and one opened to edit: its conditions (in groups), what it does and what it does when that ends. Nothing runs
//! from a draft: it is saved, or left behind. The rules are `work::routines`.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, IntoElement, ParentElement, Pixels, Point,
    Render, ScrollHandle, SharedString, Styled, Subscription, Window, anchored, canvas, deferred, div, prelude::*, px,
};
use proxydock_core::{
    i18n::tr,
    routines::{Action, Cond, CondKind, Group, title},
};
use serde_json::Value;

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
        scrollbar::scrollbar,
        text_field::TextChanged,
    },
    work::routines::{ACTIONS, CONDS, DAYS, Draft, Field, Routines, action_kind, cond_kind},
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
    more: HashMap<String, Rc<Cell<Option<Bounds<Pixels>>>>>,
    /// around the list or the editor: the keyboard goes to its first control when it is opened
    within: FocusHandle,
    scroll: ScrollHandle,
    editor_scroll: ScrollHandle,
    /// the page is too narrow for a condition on one line
    narrow: bool,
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
            narrow: false,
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
        if self.routines.draft.as_ref().is_some_and(|d| d.changed() || d.is_new()) {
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
        let entries = vec![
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
        let text = match (wrong.first(), active) {
            (Some(w), _) => w.clone(),
            (_, true) => format!("{} · {}", tr("Active"), self.routines.summary(&r)),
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
        let intro = "When the network, the time or another routine says so, do something; and something else when that stops. The networks are checked every 20 seconds.";
        let none = "No routines yet. Add one: for example, when a wired network with the office gateway is connected, load the Work profile; on any other network, turn the kill switch on.";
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

    /// A box around one condition or action (outlined: the fields in it have the color a filled one would).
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

    /// A row's first line: its kind, what else is `beside` (under it when narrow), and the button that removes it.
    fn first_line(&self, kind: Dropdown, beside: Option<AnyElement>, remove: IconButton) -> gpui::Div {
        let (beside, under) = if self.narrow { (None, beside) } else { (beside, None) };
        let kind = div().flex_1().min_w_0().when(!self.narrow, |d| d.max_w(px(320.))).child(kind);
        let line = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().flex().items_center().gap(px(8.)).child(kind).children(beside))
            .child(remove);
        div().flex().flex_col().gap(px(12.)).child(line).children(under.map(|u| div().flex().child(u)))
    }

    fn not(id: &str, path: &[usize], on: bool, cx: &mut Context<Self>) -> AnyElement {
        let path = path.to_vec();
        FilterChip::new(format!("not-{id}"), tr("Not"), on)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(c) = this.routines.draft.as_mut().and_then(|d| d.cond(&path)) {
                    c.not = !c.not;
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn remove(id: &str, path: &[usize], cx: &mut Context<Self>) -> IconButton {
        let path = path.to_vec();
        IconButton::new(format!("remove-{id}"), "delete", tr("Delete"))
            .on_click(cx.listener(move |this, _, _, cx| this.change(cx, |d| d.remove_cond(&path))))
    }

    /// The conditions of the group at `path`, and the buttons that add to it.
    fn conds(&mut self, g: &Group, path: &[usize], cx: &mut Context<Self>) -> gpui::Div {
        let mut out = div().w_full().flex().flex_col().gap(px(8.));
        for (k, c) in g.items.iter().enumerate() {
            let mut at = path.to_vec();
            at.push(k);
            out = out.child(self.cond(c, at, cx));
        }
        let id = format!("{path:?}");
        let add = |group: bool, label: &str, cx: &mut Context<Self>| {
            let path = path.to_vec();
            Button::new(format!("add-{group}-{id}"), tr(label))
                .icon("add")
                .style(ButtonStyle::Text)
                .on_click(cx.listener(move |this, _, _, cx| this.change(cx, |d| d.add_cond(&path, group))))
        };
        let (one, group) = (add(false, "Add a condition", cx), add(true, "Add a group", cx));
        out.child(div().flex().flex_wrap().gap(px(8.)).child(one).child(group))
    }

    fn cond(&mut self, cond: &Cond, path: Vec<usize>, cx: &mut Context<Self>) -> gpui::Div {
        let c = *Theme::colors(cx);
        let id = format!("{path:?}");
        let (not, remove) = (Self::not(&id, &path, cond.not, cx), Self::remove(&id, &path, cx));
        if let CondKind::Group { group } = &cond.kind {
            let at = path.clone();
            let kinds = [tr("All of these"), tr("Any of these")];
            let kind = Dropdown::new(format!("group-{id}"), tr("Group"), &kinds, !group.all as usize).on_pick(
                cx.listener(move |this, k: &usize, _, cx| {
                    if let Some(g) = this.routines.draft.as_mut().and_then(|d| d.group(&at)) {
                        g.all = *k == 0;
                    }
                    cx.notify();
                }),
            );
            return div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(12.))
                .rounded(shape::LARGE)
                .bg(c.surface_container_low)
                .child(self.first_line(kind, Some(not), remove))
                .child(self.conds(group, &path, cx));
        }
        let at = path.clone();
        let kind = Dropdown::new(format!("cond-{id}"), tr("Condition"), &CONDS.map(tr), cond_kind(&cond.kind))
            .on_pick(cx.listener(move |this, k: &usize, _, cx| this.change(cx, |d| d.set_cond_kind(&at, *k))));
        let more = match &cond.kind {
            CondKind::Wired | CondKind::Offline | CondKind::Group { .. } => None,
            CondKind::Wifi { .. } | CondKind::Network { .. } | CondKind::Range { .. } | CondKind::Gateway { .. } => {
                let (label, more) = match &cond.kind {
                    CondKind::Range { .. } => ("Address is in", Some(("e.g. {value}", "192.168.0.0/24"))),
                    CondKind::Gateway { .. } => ("Gateway is", Some(("e.g. {value}", "192.168.0.1"))),
                    CondKind::Wifi { .. } => ("Wi-Fi or network name", Some(("Empty: any Wi-Fi", ""))),
                    _ => ("Wi-Fi or network name", None),
                };
                let field = self.field(Field::Cond(path.clone(), false), tr(label), cx);
                let more = more.map(|(text, value)| tr(text).replace("{value}", value).into());
                field.update(cx, |f, _| f.set_supporting(more, false));
                let known = self.routines.has_now(&cond.kind);
                let now = Button::new(format!("now-{id}"), tr("This network"))
                    .style(ButtonStyle::Text)
                    .disabled(!known)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.routines.use_now(&path);
                        this.change(cx, |_| {});
                    }));
                Some(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .gap(px(8.))
                        .child(div().flex_1().min_w(px(200.)).child(field))
                        // (beside the field's box, not its supporting text)
                        .child(div().h(px(56.)).flex().items_center().child(now))
                        .into_any_element(),
                )
            }
            CondKind::Time { .. } => {
                let from = self.field(Field::Cond(path.clone(), false), tr("From (HH:MM)"), cx);
                let to = self.field(Field::Cond(path, true), tr("Until (HH:MM)"), cx);
                let half = |f| div().flex_1().min_w(px(120.)).child(f);
                Some(div().flex().flex_wrap().gap(px(8.)).child(half(from)).child(half(to)).into_any_element())
            }
            CondKind::Days { days } => {
                let days = *days;
                Some(
                    chips((0..7).map(|d| {
                        let path = path.clone();
                        FilterChip::new(format!("day-{d}-{id}"), tr(DAYS[d]), days & (1 << d) != 0).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Some(x) = &mut this.routines.draft {
                                    x.turn_day(&path, d);
                                }
                                cx.notify();
                            }),
                        )
                    }))
                    .into_any_element(),
                )
            }
            CondKind::Routine { id: of } => {
                let (names, now) = self.routines.cond_choices(of);
                Some(
                    Dropdown::new(format!("routine-of-{id}"), tr("Routines"), &names, now)
                        .disabled(names.is_empty())
                        .on_pick(cx.listener(move |this, k: &usize, _, cx| {
                            this.routines.pick_routine(&path, *k);
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            }
        };
        Self::part(cx).child(self.first_line(kind, Some(not), remove)).children(more)
    }

    fn action(&mut self, a: &Action, then: bool, j: usize, cx: &mut Context<Self>) -> gpui::Div {
        let id = format!("{then}-{j}");
        let kind = Dropdown::new(format!("do-{id}"), tr("Action"), &ACTIONS.map(tr), action_kind(a))
            .on_pick(cx.listener(move |this, k: &usize, _, cx| this.change(cx, |d| d.set_action_kind(then, j, *k))));
        let remove = IconButton::new(format!("undo-{id}"), "delete", tr("Delete")).on_click(cx.listener(
            move |this, _, _, cx| {
                this.change(cx, |d| {
                    d.actions(then).remove(j);
                })
            },
        ));
        let labels = match a {
            Action::Profile { .. } => ["Profiles", ""],
            Action::Switch { .. } => ["Switches", ""],
            Action::Card { .. } => ["Card", ""],
            Action::Run { .. } => ["Routines", ""],
            _ => ["Group", "Members"],
        };
        let picks: Vec<_> = (self.routines.action_choices(a).into_iter().enumerate())
            .map(|(n, (names, now))| {
                Dropdown::new(format!("of-{n}-{id}"), tr(labels[n]), &names, now).disabled(names.is_empty()).on_pick(
                    cx.listener(move |this, k: &usize, _, cx| {
                        this.routines.pick_action(then, j, n == 1, *k);
                        cx.notify();
                    }),
                )
            })
            .collect();
        let message = matches!(a, Action::Notify { .. }).then(|| self.field(Field::Action(then, j), tr("Message"), cx));
        Self::part(cx)
            .child(self.first_line(kind, None, remove))
            .when(!picks.is_empty(), |d| {
                let each = picks.into_iter().map(|p| div().flex_1().min_w(px(200.)).child(p));
                d.child(div().flex().flex_wrap().gap(px(8.)).children(each))
            })
            .children(message)
    }

    fn actions(&mut self, all: &[Action], then: bool, cx: &mut Context<Self>) -> gpui::Div {
        let mut out = super::section(tr(if then { "Then" } else { "Otherwise" }), cx).gap(px(8.));
        for (j, a) in all.iter().enumerate() {
            out = out.child(self.action(a, then, j, cx));
        }
        let label = if then || !all.is_empty() { "Add an action" } else { "When it stops, do…" };
        out.child(div().flex().child(
            Button::new(format!("add-action-{then}"), tr(label)).icon("add").style(ButtonStyle::Text).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.change(cx, |d| d.actions(then).push(Action::Profile { name: String::new() }))
                }),
            ),
        ))
    }

    fn editor(&mut self, compact: bool, cx: &mut Context<Self>) -> gpui::Div {
        let c = *Theme::colors(cx);
        let Some(d) = &self.routines.draft else { return div() };
        let (r, new) = (d.now.clone(), d.is_new());
        let can = d.changed() || new;
        let wrong = self.routines.wrong(&r);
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
                Button::new("routine-save", tr("Save"))
                    .icon("save")
                    .style(ButtonStyle::Filled)
                    .icon_only(compact)
                    .disabled(!can)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        let name = self.field(Field::Name, tr("Routine name"), cx);
        let top = if r.fallback { 2 } else { !r.when.all as usize };
        let kinds = [tr("All of these"), tr("Any of these"), tr("Any other network")];
        let when = Dropdown::new("routine-when", tr("Choose"), &kinds, top)
            .supporting(if r.fallback { tr("Active while no other routine is.") } else { String::new() })
            .on_pick(cx.listener(|this, k: &usize, _, cx| this.change(cx, |d| d.set_top(*k))));
        let mut conds = super::section(tr("When"), cx).child(div().w_full().max_w(px(336.)).child(when));
        if !r.fallback {
            conds = conds.child(self.conds(&r.when, &[], cx));
        }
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
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(head)
            .child(name)
            .children(warn)
            .child(conds)
            .child(self.actions(&r.then, true, cx))
            .child(self.actions(&r.otherwise, false, cx))
    }
}

impl Render for RoutinesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let margin = SizeClass::of(f32::from(window.viewport_size().width)).margin();
        let compact = px(super::content_width(window)) < tall(480., cx);
        self.narrow = compact;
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
            .child(scrollbar(&c, &scroll, 0.))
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
            "when": {"all": true, "items": [
                {"if": "wired"}, {"if": "time", "from": "9:00", "to": "18:00"}, {"if": "days", "days": 3},
                {"if": "routine", "id": "a"}, {"if": "group", "group": {"all": false, "items": [{"if": "offline"}]}}]},
            "then": [{"do": "notify", "text": "hi"}, {"do": "member", "group": "g", "member": "m"}],
            "otherwise": [{"do": "power", "on": true}]}], "routines_active": []}});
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
            assert_eq!(p.fields.len(), 4, "the name, two times and a message");
            p.fields[&Field::Name].0.clone().update(cx, |f, cx| f.set_text("Desk", cx));
            assert!(p.ask.is_none());
            p.change(cx, |d| d.remove_cond(&[1]));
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
    }
}
