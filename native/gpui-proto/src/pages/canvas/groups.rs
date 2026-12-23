//! The canvas page's groups: their boxes (painted under the links), their headers (a name to move them by), their
//! menu, and the rename dialog. The board (`canvas::groups`) keeps them; the core does what is done to them.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, Hsla, IntoElement, ParentElement, Role, SharedString, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use proxydock_core::i18n::tr;

use super::{CanvasPage, FAR, PALETTE, act};
pub(super) use crate::canvas::relay::Renaming;

/// What the rename dialog renames: a group (by its index), or a port or a lane (by its key for the core).
pub(super) enum RenameTarget {
    Group(usize),
    Key(Renaming),
}
use crate::{
    canvas::{
        board::Side,
        geom::Rect,
        groups::{GroupOp, HEAD},
    },
    theme::{ColorRoles, color::Custom, typescale},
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

/// a group's box on screen: where, its fill, its outline and how thick
pub(super) type GroupBox = (Rect, Hsla, Hsla, f32);

/// a group's colours: its fill (faint) and outline; the theme's when it has none
fn colors(color: Option<u32>, selected: bool, c: &ColorRoles, tints: &HashMap<u32, Custom>) -> (Hsla, Hsla, Hsla) {
    let tint = color.and_then(|k| tints.get(&k));
    let fill = tint.map_or(c.surface_container_low.opacity(0.6), |t| t.container.opacity(0.28));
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
    page: WeakEntity<CanvasPage>,
) -> Vec<MenuEntry> {
    let op = |op: GroupOp| act(page.clone(), move |p| p.board.group_op(i, op.clone()));
    let colours = std::iter::once(MenuEntry::item(tr("Default"), op(GroupOp::Color(None))).checked(color.is_none()))
        .chain(PALETTE.iter().map(|&(rgb, name)| {
            MenuEntry::item(tr(name), op(GroupOp::Color(Some(rgb))))
                .swatch(gpui::rgb(rgb).into())
                .checked(color == Some(rgb))
        }))
        .collect();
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
    vec![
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
    ]
}

impl CanvasPage {
    /// The open groups' boxes on screen (painted under the links).
    pub(super) fn group_boxes(&self, c: &ColorRoles, tints: &HashMap<u32, Custom>, screen: &Rect) -> Vec<GroupBox> {
        let z = self.view.zoom;
        (0..self.board.groups.len())
            .filter_map(|i| {
                let r = self.view.rect_to_screen(&self.board.group_rect(i)?);
                r.intersects(screen).then(|| {
                    let g = &self.board.groups[i];
                    let sel = self.board.selected_group == Some(i);
                    let (fill, outline, _) = colors(g.color, sel, c, tints);
                    (r, fill, outline, if sel { 2.0 } else { (1.5 * z).max(1.0) })
                })
            })
            .collect()
    }

    /// The open groups' headers: a handle, the name (pressed: the board moves the group; the menu on it).
    pub(super) fn group_heads(
        &self,
        c: &ColorRoles,
        tints: &HashMap<u32, Custom>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let z = self.view.zoom;
        if z < FAR {
            return Vec::new();
        }
        let (w, h) = self.size();
        let screen = Rect::new(0.0, 0.0, w, h);
        let near = z >= super::NEAR;
        (0..self.board.groups.len())
            .filter_map(|i| {
                let r = self.view.rect_to_screen(&self.board.group_rect(i)?);
                if !r.intersects(&screen) {
                    return None;
                }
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
                let buttons = near.then(|| {
                    [
                        add(Side::In, tr("Input"), tr("Add input port"), window, cx),
                        add(Side::Out, tr("Output"), tr("Add output port"), window, cx),
                    ]
                });
                Some(
                    div()
                        .id(SharedString::from(format!("group-{}", g.key)))
                        .role(Role::Group)
                        .aria_label(SharedString::from(g.name.clone()))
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
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(g.name.clone()),
                        )
                        .children(buttons.into_iter().flatten())
                        .into_any_element(),
                )
            })
            .collect()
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
