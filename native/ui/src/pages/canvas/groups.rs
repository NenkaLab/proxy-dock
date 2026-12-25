//! The canvas page's groups: their boxes (painted under the links), their headers (a name to move them by), their
//! menu, and the rename dialog. The board (`canvas::groups`) keeps them; the core does what is done to them.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, Hsla, IntoElement, ParentElement, Role, SharedString, Styled,
    WeakEntity, Window, anchored, deferred, div, point, prelude::*, px,
};
use routedock_core::i18n::tr;

use super::{CanvasPage, FAR, act, lines};
pub(super) use crate::canvas::relay::Renaming;

/// What the rename dialog renames: a group (by its index), or a port or a lane (by its key for the core).
pub(super) enum RenameTarget {
    Group(usize),
    Key(Renaming),
}
use crate::{
    canvas::{
        board::{Gesture, Side},
        geom::Rect,
        groups::{GroupOp, HEAD, PrefabTag, STANDIN},
        lines::Colored,
        stack::Layer,
    },
    theme::{ColorRoles, color::Custom, shape, typescale},
    ui::{
        StyledExt,
        dialog::Dialog,
        focus_shown_inside,
        icon::Icon,
        menu::MenuEntry,
        ripple::{self, Ripple, RippleExt},
        text_field::TextField,
    },
};

/// how much of a header's right end its buttons take (world)
const BUTTONS: f32 = 260.0;

/// a group's colours: its tint (faint, none of its own: none), its outline and its title; the theme's when it has none
pub(super) fn colors(
    color: Option<u32>,
    selected: bool,
    c: &ColorRoles,
    tints: &HashMap<u32, Custom>,
) -> (Hsla, Hsla, Hsla) {
    let tint = color.and_then(|k| tints.get(&k));
    let fill = tint.map_or(gpui::transparent_black(), |t| t.container.opacity(0.28));
    let outline = if selected { c.primary } else { tint.map_or(c.outline_variant, |t| t.accent) };
    let title = tint.map_or(c.on_surface_variant, |t| t.accent);
    (fill, outline, title)
}

/// The menu of group `i` (on its header, or on its block while collapsed).
pub(super) fn menu(
    i: usize,
    key: &str,
    collapsed: bool,
    color: Option<u32>,
    prefab: Option<&PrefabTag>,
    on_core: bool,
    page: WeakEntity<CanvasPage>,
) -> Vec<MenuEntry> {
    let op = |op: GroupOp| act(page.clone(), move |p| p.board.group_op(i, op.clone()));
    // (any other colour is the core's to keep)
    let of = Colored::Group(key.to_string());
    let custom = on_core.then(|| lines::custom("Colour", move |_| Some(of.clone()), &page));
    let colours = lines::choices("Default", color, |c| op(GroupOp::Color(c)), custom);
    let rename = {
        let page = page.clone();
        move |window: &mut Window, cx: &mut gpui::App| {
            let _ = page.update(cx, |p, cx| p.open_rename(i, window, cx));
        }
    };
    // (its settings: the core's editor for "group:<id>": its name and the order of its ports)
    let settings = {
        let key = format!("group:{key}");
        act(page.clone(), move |p| p.open_editor(&key))
    };
    let looks = if on_core { super::inspect::entries(&format!("{STANDIN}{key}"), false, &page) } else { vec![] };
    let mut out = vec![
        MenuEntry::item(tr("Rename"), rename).icon("edit"),
        MenuEntry::submenu(tr("Colour"), colours).icon("palette"),
        if collapsed {
            MenuEntry::item(tr("Expand"), op(GroupOp::Collapse(false))).icon("unfold_more")
        } else {
            MenuEntry::item(tr("Collapse"), op(GroupOp::Collapse(true))).icon("unfold_less")
        },
        MenuEntry::item(tr("Settings"), settings).icon("settings"),
        MenuEntry::Separator,
        MenuEntry::item(tr("Ungroup"), op(GroupOp::Ungroup)).icon("close"),
        MenuEntry::item(tr("Delete"), op(GroupOp::Delete)).icon("delete").danger(),
    ];
    if !looks.is_empty() {
        out.insert(4, MenuEntry::Separator);
        out.splice(5..5, looks);
    }
    if on_core {
        out.insert(4, super::prefabs::group_entry(key, prefab, &page));
    }
    out
}

/// The menu row that takes the selected blocks out of their group.
pub(super) fn leave_entry(page: &WeakEntity<CanvasPage>) -> MenuEntry {
    MenuEntry::item(tr("Take out of the group"), act(page.clone(), |p| p.board.leave_group())).icon("logout")
}

impl CanvasPage {
    /// Beside the pointer while blocks are moved to where their group can change: what Alt does to them there.
    pub(super) fn regroup_hint(&self, c: &ColorRoles) -> Option<impl IntoElement + use<>> {
        let Gesture::Move { last, .. } = self.board.gesture else { return None };
        let (alt, into) = self.board.regrouping()?;
        let name = into.and_then(|i| self.board.groups.get(i)).map(|g| g.name.clone());
        let text = match (alt, name) {
            (false, Some(name)) => tr("Hold Alt and drop to put it in “{name}”").replace("{name}", &name),
            (false, None) => tr("Hold Alt and drop to take it out of the group"),
            (true, Some(name)) => tr("Drop to put it in “{name}”").replace("{name}", &name),
            (true, None) => tr("Drop to take it out of the group"),
        };
        let (at, origin) = (self.view.to_screen(last), self.bounds?.origin);
        let tip = div()
            .debug_selector(|| "regroup-hint".into())
            .max_w(px(320.))
            .px(px(8.))
            .py(px(4.))
            .rounded(shape::EXTRA_SMALL)
            .bg(c.inverse_surface)
            .text_color(c.inverse_on_surface)
            .type_style(typescale::BODY_SMALL)
            .line_clamp(3)
            .child(text);
        Some(
            deferred(
                anchored()
                    // (clear of the pointer's own shape)
                    .position(origin + point(px(at.0 + 16.), px(at.1 + 20.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(tip),
            )
            .priority(1),
        )
    }

    /// Whether nothing lies over the right end of the header of the group at level `k`, where its buttons are.
    pub(super) fn head_clear(&self, stack: &[Layer], k: usize) -> bool {
        let Some(r) = stack[k].group.and_then(|g| self.board.group_rect(g)) else { return false };
        let w = r.w.min(BUTTONS);
        let end = Rect::new(r.x + r.w - w, r.y, w, HEAD);
        let over = |l: &Layer| {
            l.group.and_then(|g| self.board.group_rect(g)).is_some_and(|r| r.intersects(&end))
                || l.nodes.iter().filter_map(|&id| self.board.node(id)).any(|n| n.rect().intersects(&end))
        };
        !stack[k + 1..].iter().any(over)
    }

    /// Open group `i`'s header: a handle, the name (pressed: the board moves the group; the menu on it), and its
    /// buttons while nothing lies over them (`clear`).
    pub(super) fn group_head(
        &self,
        i: usize,
        clear: bool,
        c: &ColorRoles,
        tints: &HashMap<u32, Custom>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let z = self.view.zoom;
        let (w, h) = self.size();
        let r = self.view.rect_to_screen(&self.board.group_rect(i)?);
        if z < FAR || !r.intersects(&Rect::new(0.0, 0.0, w, h)) {
            return None;
        }
        let near = z >= super::NEAR;
        let g = &self.board.groups[i];
        let roles = *c;
        let (_, _, title) = colors(g.color, self.board.selected_group == Some(i), c, tints);
        // "+ input" / "+ output": a port on that side (close enough to read them)
        let add = |side: Side, label: String, name: String, window: &mut Window, cx: &mut Context<Self>| {
            let id = SharedString::from(format!("group-{}-port-{side:?}", g.key));
            let press = ripple::state(&id, window, cx);
            let r = Ripple::new(&id, &press, title, cx).radius(px(14.0 * z));
            ripple::track(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(SharedString::from(name))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0 * z))
                    .h(px(28.0 * z))
                    .pl(px(8.0 * z))
                    .pr(px(12.0 * z))
                    .rounded_full()
                    .border_1()
                    .border_color(title.opacity(0.5))
                    .zoomed_type(typescale::LABEL_MEDIUM, z)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| focus_shown_inside(s, &roles, title.opacity(0.0), title))
                    .child(Icon::new("add").size(px(16.0 * z)).color(title))
                    .child(label)
                    // (a press here is the button's, not the header's drag)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.board.add_port(i, side) {
                            this.flush();
                            cx.notify();
                        }
                    })),
                press,
            )
            .ripple(r)
        };
        let fold = |window: &mut Window, cx: &mut Context<Self>| {
            let id = SharedString::from(format!("group-{}-fold", g.key));
            let press = ripple::state(&id, window, cx);
            let r = Ripple::new(&id, &press, title, cx).radius(px(14.0 * z));
            ripple::track(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(tr("Collapse"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(28.0 * z))
                    .rounded_full()
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| focus_shown_inside(s, &roles, title.opacity(0.0), title))
                    .child(Icon::new("unfold_less").size(px(20.0 * z)).color(title))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.board.group_op(i, GroupOp::Collapse(true)) {
                            this.flush();
                            cx.notify();
                        }
                    })),
                press,
            )
            .ripple(r)
        };
        let name = match &g.prefab {
            Some(p) => format!("{}  ·  {}", g.name, super::prefabs::mark(p)),
            None => g.name.clone(),
        };
        let fold = clear.then(|| fold(window, cx));
        let buttons = (near && clear).then(|| {
            [
                add(Side::In, tr("Input"), tr("Add input port"), window, cx),
                add(Side::Out, tr("Output"), tr("Add output port"), window, cx),
            ]
        });
        Some(
            div()
                .id(SharedString::from(format!("group-{}", g.key)))
                .role(Role::Group)
                .aria_label(SharedString::from(name.clone()))
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(HEAD * z))
                .flex()
                .items_center()
                .gap(px(8.0 * z))
                .px(px(12.0 * z))
                .zoomed_type(typescale::TITLE_SMALL, z)
                .text_color(title)
                .child(Icon::new("drag_indicator").size(px(20.0 * z)).color(title))
                .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(name))
                .children(buttons.into_iter().flatten())
                .children(fold)
                .into_any_element(),
        )
    }

    /// Asks for group `i`'s new name.
    pub(super) fn open_rename(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.board.groups.get(i).map(|g| g.name.clone()) else { return };
        self.show_rename(RenameTarget::Group(i), &name, window, cx);
    }

    /// F2: a new name for the one selected block (a collapsed group's: the group's; a wireless pair's: its number).
    pub(super) fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let [id] = self.board.selected.iter().copied().collect::<Vec<_>>()[..] else { return };
        if let Some(i) = self.board.groups.iter().position(|g| g.standin == Some(id)) {
            return self.open_rename(i, window, cx);
        }
        if let Some(it) = self.board.renaming(id).filter(|_| self.on_core()) {
            self.open_rename_key(it, window, cx);
        }
    }

    /// Asks for a port's or a lane's new name (`Board::renaming_at`).
    pub(super) fn open_rename_key(&mut self, it: Renaming, window: &mut Window, cx: &mut Context<Self>) {
        let name = it.name.clone();
        self.show_rename(RenameTarget::Key(it), &name, window, cx);
    }

    fn show_rename(&mut self, target: RenameTarget, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| {
            let mut f = TextField::new(tr("Name"), cx);
            f.set_text(name, cx);
            f
        });
        let focus = field.read(cx).focus_handle(cx);
        self.take_keys(focus, window, cx);
        self.rename = Some((target, field));
        self.rename_closing = false;
        cx.notify();
    }

    fn close_rename(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_closing {
            return;
        }
        if let Some((target, field)) = &self.rename {
            let name = field.read(cx).text().trim().to_string();
            let changed = match target {
                RenameTarget::Group(i) => {
                    save && !name.is_empty()
                        && self.board.groups.get(*i).is_some_and(|g| g.name != name)
                        && self.board.group_op(*i, GroupOp::Rename(name))
                }
                RenameTarget::Key(it) => save && it.name != name && self.board.rename(&it.key, &name),
            };
            if changed {
                self.flush();
            }
        }
        // (it fades away, then goes)
        self.rename_closing = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::ui::motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.rename_closing {
                    this.rename = None;
                    this.rename_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The rename dialog while it is open (Enter saves, Escape closes).
    pub(super) fn rename_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (target, field): &(RenameTarget, Entity<TextField>) = self.rename.as_ref()?;
        let title = match target {
            RenameTarget::Group(_) => tr("Rename"),
            RenameTarget::Key(it) => tr(it.title),
        };
        let page = cx.entity().downgrade();
        let done = move |save: bool| {
            let page = page.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| p.close_rename(save, window, cx));
            }
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                    match e.keystroke.key.as_str() {
                        // (Enter in the field; a focused button takes its own)
                        "enter"
                            if this
                                .rename
                                .as_ref()
                                .is_some_and(|(_, f)| f.read(cx).focus_handle(cx).is_focused(window)) =>
                        {
                            this.close_rename(true, window, cx)
                        }
                        "escape" => this.close_rename(false, window, cx),
                        _ => {}
                    }
                }))
                .child(
                    Dialog::new("canvas-rename", title)
                        .child(div().w(px(320.)).child(field.clone()))
                        .action(tr("Cancel"), done(false))
                        .action(tr("Save"), done(true))
                        .on_dismiss(done(false))
                        .shown(!self.rename_closing),
                ),
        )
    }
}
