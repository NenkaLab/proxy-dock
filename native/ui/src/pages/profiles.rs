//! The profiles: a list to choose the board's from (on the home page), the same as entries of the canvas's menu, and
//! the questions before one is named, replaced or deleted (drawn by the window over everything). The rules are
//! `work::profiles`.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Pixels,
    Point, Render, SharedString, Styled, Subscription, Window, anchored, canvas, deferred, div, prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::Value;

use crate::{
    panel::link::Sender,
    theme::{Theme, typescale},
    ui::{
        self, Button, ButtonStyle, IconButton, ListItem, StyledExt, TextField,
        dialog::Dialog,
        list,
        menu::{ContextMenu, MenuEntry},
        motion,
        text_field::TextChanged,
    },
    work::profiles::{Ask, Profiles, Step},
};

pub struct ProfilesView {
    profiles: Profiles,
    core: Option<Sender>,
    /// the open question, the name's field in it, whether it is going away
    ask: Option<Ask>,
    name: Option<(Entity<TextField>, Subscription)>,
    closing: bool,
    /// a profile's menu and where it is
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
    /// where the keyboard was before the menu or the question
    back: Option<FocusHandle>,
    /// where the rows' menu buttons are
    more: HashMap<String, Rc<Cell<Option<Bounds<Pixels>>>>>,
}

impl ProfilesView {
    pub fn new(core: Option<Sender>) -> Self {
        Self {
            profiles: Profiles::default(),
            core,
            ask: None,
            name: None,
            closing: false,
            menu: None,
            back: None,
            more: HashMap::new(),
        }
    }

    /// The core's {list, current}.
    pub fn apply(&mut self, v: &Value, cx: &mut Context<Self>) {
        if self.profiles.apply(v) {
            self.more.retain(|n, _| self.profiles.list.contains(n));
            cx.notify();
        }
    }

    /// A question is open (the keyboard is in it).
    pub fn asking(&self) -> bool {
        self.ask.is_some() && !self.closing
    }

    fn step(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        match step {
            Step::Nothing => {}
            Step::Send(v) => {
                if let Some(c) = &self.core {
                    c.send(&v);
                }
            }
            Step::Ask(ask) => self.open(ask, window, cx),
        }
    }

    fn open(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_none() {
            self.back = window.focused(cx);
        }
        self.name = (ask == Ask::Name).then(|| {
            let current = self.profiles.current.clone();
            let field = cx.new(|cx| {
                let mut f = TextField::new(tr("Profile name"), cx);
                f.set_text(&current, cx);
                f
            });
            let sub = cx.subscribe(&field, |this, field, _: &TextChanged, cx| {
                let taken = this.profiles.replaces(field.read(cx).text());
                let says = taken.then(|| tr("There is a profile with this name: saving replaces it").into());
                field.update(cx, |f, _| f.set_supporting(says, false));
                cx.notify();
            });
            let focus = field.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
            (field, sub)
        });
        self.ask = Some(ask);
        self.closing = false;
        cx.notify();
    }

    fn entered(&self, cx: &App) -> String {
        self.name.as_ref().map_or(String::new(), |(f, _)| f.read(cx).text().to_string())
    }

    /// Answers the open question; it fades away, then goes.
    fn answer(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.ask.clone().filter(|_| !self.closing) else { return };
        if yes {
            let step = ask.yes(&self.profiles, &self.entered(cx));
            // (no name: it stays open)
            if step == Step::Nothing {
                return;
            }
            self.step(step, window, cx);
        }
        self.closing = true;
        if let Some(back) = self.back.take() {
            window.focus(&back, cx);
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
        (self.ask, self.name, self.closing) = (None, None, false);
    }

    /// The profiles as entries of a menu: one to choose, the board saved.
    pub fn entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let view = cx.entity().downgrade();
        let act = |step: Step| {
            let view = view.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.step(step.clone(), window, cx));
            }
        };
        let p = &self.profiles;
        let mut out: Vec<_> =
            (p.list.iter()).map(|n| MenuEntry::item(n.clone(), act(p.choose(n))).checked(*n == p.current)).collect();
        if !out.is_empty() {
            out.push(MenuEntry::Separator);
        }
        if !p.current.is_empty() {
            out.push(MenuEntry::item(tr("Save to this profile"), act(p.save())).icon("save"));
        }
        out.push(MenuEntry::item(tr("Save the board as a profile…"), act(Step::Ask(Ask::Name))).icon("add"));
        if !p.current.is_empty() {
            out.push(MenuEntry::item(tr("Save to a file…"), act(p.to_file(&p.current))).icon("download"));
        }
        out
    }

    fn open_menu(&mut self, name: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let act = |step: Step| {
            let view = view.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.step(step.clone(), window, cx));
            }
        };
        let mut entries = vec![];
        if name == self.profiles.current {
            entries.push(MenuEntry::item(tr("Save to this profile"), act(self.profiles.save())).icon("save"));
        }
        entries.push(MenuEntry::item(tr("Save to a file…"), act(self.profiles.to_file(name))).icon("download"));
        entries.push(MenuEntry::item(tr("Delete"), act(Step::Ask(Ask::Delete(name.into())))).icon("delete").danger());
        self.back = window.focused(cx);
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx));
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, window, cx| {
            this.menu = None;
            // (a question it opened has the keyboard now, and gives it back)
            if !this.asking()
                && let Some(back) = this.back.take()
            {
                window.focus(&back, cx);
            }
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }

    /// The open question, drawn by the window over everything.
    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.ask.as_ref()?;
        let view = cx.entity().downgrade();
        let press = move |yes: bool| {
            let view = view.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |p, cx| p.answer(yes, window, cx));
            }
        };
        let (title, text, yes) = match ask {
            Ask::Name => (tr("Save as profile"), String::new(), tr("Save")),
            Ask::Replace(n) => (
                tr("Load profile"),
                tr("The board is in no profile yet, and '{name}' takes its place. Undo brings it back.")
                    .replace("{name}", n),
                tr("Load profile"),
            ),
            Ask::Delete(n) => (
                tr("Delete a profile"),
                tr("Delete the profile '{name}'? The board stays as it is.").replace("{name}", n),
                tr("Delete"),
            ),
        };
        let ready = *ask != Ask::Name || !self.entered(cx).trim().is_empty();
        let mut dialog = Dialog::new("profile-ask", title)
            .shown(!self.closing)
            .action(tr("Cancel"), press(false))
            .action(yes, press(true))
            .ready(ready)
            .on_dismiss(press(false));
        dialog = match &self.name {
            Some((field, _)) => dialog.child(div().w(px(320.)).max_w_full().child(field.clone())),
            None => dialog.child(div().max_w(px(420.)).child(text)),
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                    let typing = |(f, _): &(Entity<TextField>, _)| f.read(cx).focus_handle(cx).is_focused(window);
                    match e.keystroke.key.as_str() {
                        // (Enter in the field; a focused button takes its own)
                        "enter" if this.name.as_ref().is_some_and(typing) => this.answer(true, window, cx),
                        "escape" => {
                            cx.stop_propagation();
                            this.answer(false, window, cx);
                        }
                        _ => {}
                    }
                }))
                .child(dialog)
                .into_any_element(),
        )
    }

    fn row(&mut self, i: usize, cx: &mut Context<Self>) -> ListItem {
        let name = self.profiles.list[i].clone();
        let current = name == self.profiles.current;
        let place = self.more.entry(name.clone()).or_default().clone();
        let (slot, of, chosen) = (place.clone(), name.clone(), name.clone());
        let more = div()
            .relative()
            .flex_none()
            .debug_selector(|| format!("profile-more-{i}"))
            // (a press here is the button's, not the row's)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(canvas(move |b, _, _| slot.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
            .child(IconButton::new(format!("profile-more-{name}"), "more_vert", tr("More options")).on_click(
                cx.listener(move |this, _, window, cx| {
                    if let Some(b) = place.get() {
                        this.open_menu(&of, ui::select::menu_at(&b), window, cx);
                    }
                }),
            ));
        let row = ListItem::new(SharedString::from(format!("profile-{name}")), name)
            .leading(if current { "check" } else { "account_tree" })
            .selected(current)
            .trailing(more)
            .on_click(cx.listener(move |this, _, window, cx| {
                let step = this.profiles.choose(&chosen);
                this.step(step, window, cx);
            }));
        if current { row.supporting(tr("Changes are kept in it when you switch to another")) } else { row }
    }
}

impl Render for ProfilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let rows: Vec<_> = (0..self.profiles.list.len()).map(|i| self.row(i, cx)).collect();
        super::section(tr("Profiles"), cx)
            .map(|d| {
                if rows.is_empty() {
                    let text = tr("Keep whole boards under a name, such as one for home and one for work, and switch between them in one step");
                    d.child(div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(text))
                } else {
                    d.child(list(c.surface_container, rows))
                }
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        Button::new("profile-save-as", tr("Save the board as a profile…"))
                            .icon("add")
                            .style(ButtonStyle::Text)
                            .on_click(cx.listener(|this, _, window, cx| this.open(Ask::Name, window, cx))),
                    )
                    .child(
                        Button::new("profile-open-file", tr("Open a RouteDock file…"))
                            .icon("folder_open")
                            .style(ButtonStyle::Text)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(core) = this.core.clone() {
                                    super::setfile::pick(move |v| core.send(&v), cx);
                                }
                            })),
                    ),
            )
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

    /// the section with its questions over it, as the window draws them
    struct Page(Entity<ProfilesView>);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let dialog = self.0.update(cx, |p, cx| p.dialog(cx));
            div().size_full().child(self.0.clone()).children(dialog)
        }
    }

    #[gpui::test]
    fn a_rows_menu_is_not_a_choice_and_a_name_is_asked(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| {
            let view = cx.new(|_| ProfilesView::new(None));
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            Page(view)
        });
        let view = page.read_with(cx, |p, _| p.0.clone());
        view.update(cx, |p, cx| p.apply(&json!({"list": ["Home", "Work"], "current": ""}), cx));
        cx.run_until_parked();
        let at = cx.debug_bounds("profile-more-1").unwrap();
        cx.simulate_click(at.center(), Modifiers::default());
        view.read_with(cx, |p, _| assert!(p.menu.is_some() && p.ask.is_none()));
        cx.simulate_keystrokes("down down enter");
        view.read_with(cx, |p, _| assert_eq!(p.ask, Some(Ask::Delete("Work".into()))));
        // (the question takes the keyboard, and keeps it as the menu goes)
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.executor().advance_clock(motion::EXIT * 2);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(motion::EXIT * 2);
        cx.run_until_parked();
        view.read_with(cx, |p, _| assert!(p.menu.is_none() && p.ask.is_none()));
        // (the row beside the button: a choice, asked about as the board is in no profile)
        cx.simulate_click(gpui::point(at.left() - px(60.), at.center().y), Modifiers::default());
        view.read_with(cx, |p, _| assert_eq!(p.ask, Some(Ask::Replace("Work".into()))));
        cx.run_until_parked();
        // the name's question: no yes without one, Enter in the field is one
        view.update_in(cx, |p, window, cx| p.open(Ask::Name, window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |p, _| assert!(p.asking()));
        view.update(cx, |p, cx| p.name.as_ref().unwrap().0.clone().update(cx, |f, cx| f.set_text("Trip", cx)));
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |p, _| assert!(!p.asking()));
    }
}
