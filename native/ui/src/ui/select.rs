//! M3 Expressive select (a drop-down menu's field; its frame is in `field`): the label at the top, the chosen
//! value and the arrow. It only shows the choice; a click (or Enter / Space) hands the owner the field's bounds,
//! and the owner opens the menu just under it, as wide as it (`ui::menu::ContextMenu` needs the owner's entity
//! and window). While the owner says it is `open`, it shows the focus indicator and the arrow
//! turns over (on a spring).

use std::f32::consts::PI;

use gpui::{
    Anchor, AnimationExt as _, AnimationPhase, AnyElement, App, AppContext as _, Bounds, DismissEvent, ElementId,
    Entity, Focusable, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role, SharedString,
    SpringAnimation, StatefulInteractiveElement, Styled, Subscription, Transformation, Window, anchored, canvas,
    deferred, div, point, prelude::*, px, radians, relative, size, svg,
};

use super::{
    StyledExt, cut,
    field::{self, FieldExt, Look},
    focus, focus_ring_inside,
    menu::{ContextMenu, MenuEntry},
};
use crate::theme::{Theme, motion, typescale};

type OnOpen = Box<dyn Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static>;

/// Where a drop-down's menu goes for a field at `field`: its bottom-left corner (a hair below).
pub fn menu_at(field: &Bounds<Pixels>) -> gpui::Point<Pixels> {
    point(field.left(), field.bottom() + px(2.))
}

#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    label: SharedString,
    value: SharedString,
    disabled: bool,
    /// at the end of a list row, which shows its name
    in_row: bool,
    open: bool,
    on_open: Option<OnOpen>,
}

impl Select {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value: value.into(),
            disabled: false,
            in_row: false,
            open: false,
            on_open: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// At the end of a list row: without its name, on a container that stands out from the row's.
    pub fn in_row(mut self, in_row: bool) -> Self {
        self.in_row = in_row;
        self
    }

    /// Its menu is open (the owner knows).
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Asked to open (a click or the keyboard), with the field's bounds (`menu_at` places the menu).
    pub fn on_open(mut self, f: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let open = self.open && !self.disabled;
        let look = Look { active: open, error: false, disabled: self.disabled, in_row: self.in_row };
        let labelled = !self.label.is_empty() && !self.in_row;
        let up = open || !self.value.is_empty();
        let label_id = ElementId::Name(SharedString::from(format!("{}-label", self.id)));
        // (where it is, for placing its menu)
        let bounds = window.use_keyed_state(SharedString::from(format!("{}-bounds", self.id)), cx, |_, _| {
            Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.)))
        });
        let (b1, b2) = (bounds.clone(), bounds);
        let arrow = if self.disabled { look.value(&c) } else { c.on_surface_variant };
        let focus = focus::handle(&self.id, window, cx).tab_stop(!self.disabled);
        let focused = focus::shown(&focus, window);
        div()
            .id(self.id.clone())
            .role(Role::ComboBox)
            .aria_label(self.label.clone())
            .aria_value(self.value.clone())
            .track_focus(&focus)
            .when(!self.disabled, |d| d.cursor_pointer())
            .flex()
            .items_center()
            .gap(px(field::PAD))
            .field(look, &c)
            .focus_visible(move |s| s.shadow(focus_ring_inside(&c)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    // (under its label)
                    .when(labelled, |d| d.pt(field::under_label()))
                    .child(cut(format!("{}-value", self.id), self.value).focused(focused)),
            )
            .child(turning_arrow(&self.id, open, arrow))
            .when(labelled, |d| d.child(field::label(label_id, self.label, look.label(&c), up)))
            .child(
                canvas(move |b, _, cx| b1.update(cx, |x, _| *x = b), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .when_some(self.on_open.filter(|_| !self.disabled), |d, f| {
                d.on_click(move |_, window, cx| {
                    let b = *b2.read(cx);
                    f(&b, window, cx)
                })
            })
    }
}

/// The arrow of the select `id`, turning over while its menu is `open`.
fn turning_arrow(id: &SharedString, open: bool, color: Hsla) -> impl IntoElement + use<> {
    div().flex_none().size(px(24.)).with_spring(
        ElementId::Name(SharedString::from(format!("{id}-arrow"))),
        SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if open { 1.0 } else { 0.0 })),
        move |d, p| {
            d.child(
                svg()
                    .path("icons/arrow_drop_down.svg")
                    .size(px(24.))
                    .text_color(color)
                    .with_transformation(Transformation::rotate(radians(PI * p.0))),
            )
        },
    )
}

pub type OnPick = std::rc::Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

/// The least width of a list row's menu (it is at the row's end, not as wide as the row).
const ROW_MENU: Pixels = px(200.);

/// What a list row that chooses one of `items` has (`ListItem::choice`).
pub(super) struct RowChoice {
    pub items: Vec<SharedString>,
    pub now: usize,
    pub on_pick: OnPick,
}

/// `RowChoice` as the row draws it.
pub(super) struct RowParts {
    /// the chosen one and the arrow, for the row's end
    pub trailing: AnyElement,
    pub value: SharedString,
    pub menu: Option<AnyElement>,
    /// opens the menu under the end of the row, which is there
    pub open: OnOpen,
}

impl RowChoice {
    pub fn parts(self, id: &SharedString, color: Hsla, window: &mut Window, cx: &mut App) -> RowParts {
        let open = window.use_keyed_state(SharedString::from(format!("{id}-menu")), cx, |_, _| -> OpenMenu { None });
        let menu = open.read(cx).as_ref().map(|(m, at, _)| (m.clone(), *at));
        let value = self.items.get(self.now).cloned().unwrap_or_default();
        let trailing = div()
            // (a long one leaves the row's name its half)
            .max_w(relative(0.5))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_color(color)
            .child(
                div().min_w(px(0.)).type_style(typescale::BODY_MEDIUM).child(cut(format!("{id}-value"), value.clone())),
            )
            .child(turning_arrow(id, menu.is_some(), color))
            .into_any_element();
        let menu = menu.map(|(menu, at)| {
            deferred(anchored().anchor(Anchor::TopRight).position(at).snap_to_window_with_margin(px(8.)).child(menu))
                .priority(2)
                .into_any_element()
        });
        let Self { items, now, on_pick } = self;
        let open = move |row: &Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let at = point(row.right(), row.bottom() + px(2.));
            open_menu(&open, &items, now, &on_pick, at, ROW_MENU.min(row.size.width), window, cx);
        };
        RowParts { trailing, value, menu, open: Box::new(open) }
    }
}

/// Opens the menu of `items` at `at` and keeps it in `open` until it is dismissed.
#[allow(clippy::too_many_arguments)]
fn open_menu(
    open: &Entity<OpenMenu>,
    items: &[SharedString],
    now: usize,
    pick: &OnPick,
    at: gpui::Point<Pixels>,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let entries = items.iter().enumerate().map(|(i, name)| {
        let pick = pick.clone();
        MenuEntry::item(name.clone(), move |window, cx| pick(&i, window, cx)).checked(i == now)
    });
    let entries = entries.collect();
    let menu = cx.new(|cx| ContextMenu::new(entries, window, cx).min_width(width).highlight(now));
    let kept = open.downgrade();
    let before = window.focused(cx);
    let sub = window.subscribe(&menu, cx, move |menu, _: &DismissEvent, window, cx| {
        // (the keys go back to what opened it, unless they went elsewhere)
        let keys = menu.focus_handle(cx).contains_focused(window, cx);
        if let Some(before) = before.as_ref().filter(|_| keys) {
            window.focus(before, cx);
        }
        let _ = kept.update(cx, |m, cx| {
            *m = None;
            cx.notify();
        });
    });
    open.update(cx, |m, cx| {
        *m = Some((menu, at, sub));
        cx.notify();
    });
}

/// A select with its menu: one of `items`, `now` chosen. It keeps the menu itself, so its owner only hears the pick.
#[derive(IntoElement)]
pub struct Dropdown {
    id: SharedString,
    label: SharedString,
    supporting: SharedString,
    items: Vec<SharedString>,
    now: usize,
    disabled: bool,
    in_row: bool,
    on_pick: Option<OnPick>,
}

impl Dropdown {
    pub fn new<T: Clone + Into<SharedString>>(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        items: &[T],
        now: usize,
    ) -> Self {
        let items = items.iter().cloned().map(Into::into).collect();
        Self {
            id: id.into(),
            label: label.into(),
            supporting: SharedString::default(),
            items,
            now,
            disabled: false,
            in_row: false,
            on_pick: None,
        }
    }

    /// The text under it (empty: none).
    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = text.into();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// At the end of a list row (`Select::in_row`).
    pub fn in_row(mut self) -> Self {
        self.in_row = true;
        self
    }

    pub fn on_pick(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(std::rc::Rc::new(f));
        self
    }
}

type OpenMenu = Option<(Entity<ContextMenu>, gpui::Point<Pixels>, Subscription)>;

impl RenderOnce for Dropdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let open =
            window.use_keyed_state(SharedString::from(format!("{}-menu", self.id)), cx, |_, _| -> OpenMenu { None });
        let menu = open.read(cx).as_ref().map(|(m, at, _)| (m.clone(), *at));
        let value = self.items.get(self.now).cloned().unwrap_or_default();
        let (items, now) = (self.items, self.now);
        let mut select =
            Select::new(self.id, self.label, value).disabled(self.disabled).in_row(self.in_row).open(menu.is_some());
        if let Some(pick) = self.on_pick {
            select = select.on_open(move |at, window, cx| {
                open_menu(&open, &items, now, &pick, menu_at(at), at.size.width, window, cx);
            });
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(select)
            .when(!self.supporting.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(field::PAD))
                        .type_style(typescale::BODY_SMALL)
                        .text_color(c.on_surface_variant)
                        .child(self.supporting),
                )
            })
            .when_some(menu, |d, (menu, at)| {
                d.child(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu)).priority(2))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{Context, Render, TestAppContext};

    use super::*;

    struct Host(Rc<Cell<usize>>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.0.clone();
            div()
                .size_full()
                .child(Dropdown::new("d", "Kind", &["one", "two"], picked.get()).on_pick(move |i, _, _| picked.set(*i)))
        }
    }

    #[gpui::test]
    fn the_keyboard_opens_it_and_picks(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::menu::bind_keys(cx);
        });
        let picked = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Host(picked.clone()));
        cx.update(|window, cx| window.focus_next(cx));
        assert!(cx.update(|window, cx| window.focused(cx).is_some()), "Tab does not come to it");
        let field = cx.update(|window, cx| window.focused(cx));
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        assert_eq!(picked.get(), 1);
        // (the keys are on the field again once the menu is gone)
        cx.executor().advance_clock(crate::ui::motion::EXIT * 2);
        cx.run_until_parked();
        assert_eq!(cx.update(|window, cx| window.focused(cx)), field);
    }
}
