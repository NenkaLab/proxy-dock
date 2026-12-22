//! M3 Expressive select (a drop-down menu's field; its frame is in `field`): the label at the top, the chosen
//! value and the arrow. It only shows the choice; a click (or Enter / Space) hands the owner the field's bounds,
//! and the owner opens the menu just under it, as wide as it (`ui::menu::ContextMenu` needs the owner's entity
//! and window). While the owner says it is `open`, it shows the focus indicator and the arrow
//! turns over (on a spring).

use std::f32::consts::PI;

use gpui::{
    AnimationExt as _, AnimationPhase, App, Bounds, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Transformation, Window,
    canvas, div, point, prelude::*, px, radians, size, svg,
};

use super::{
    field::{self, FieldExt, Look},
    focus_ring_inside,
};
use crate::theme::{Theme, motion};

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
    open: bool,
    on_open: Option<OnOpen>,
}

impl Select {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), value: value.into(), disabled: false, open: false, on_open: None }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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
        let look = Look { active: open, error: false, disabled: self.disabled };
        let labelled = !self.label.is_empty();
        let up = open || !self.value.is_empty();
        let label_id = ElementId::Name(SharedString::from(format!("{}-label", self.id)));
        // (where it is, for placing its menu)
        let bounds = window.use_keyed_state(SharedString::from(format!("{}-bounds", self.id)), cx, |_, _| {
            Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.)))
        });
        let (b1, b2) = (bounds.clone(), bounds);
        let arrow = if self.disabled { look.value(&c) } else { c.on_surface_variant };
        let turn = SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if open { 1.0 } else { 0.0 }));
        div()
            .id(self.id.clone())
            .role(Role::ComboBox)
            .aria_label(self.label.clone())
            .aria_value(self.value.clone())
            .tab_stop(!self.disabled)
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
                    .when(labelled, |d| d.pt(px(2. * field::VALUE_TOP + 24. - field::HEIGHT)))
                    .truncate()
                    .child(self.value),
            )
            // the arrow, turning over while the menu is open
            .child(div().flex_none().size(px(24.)).with_spring(
                ElementId::Name(SharedString::from(format!("{}-arrow", self.id))),
                turn,
                move |d, p| {
                    d.child(
                        svg()
                            .path("icons/arrow_drop_down.svg")
                            .size(px(24.))
                            .text_color(arrow)
                            .with_transformation(Transformation::rotate(radians(PI * p.0))),
                    )
                },
            ))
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
