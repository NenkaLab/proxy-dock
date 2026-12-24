//! The buttons at the end of a list row, whatever their number and names. The row's texts keep a width of their own
//! (`TEXT`): the buttons have their names while there is room for them, then only their icons (the name is in a
//! tooltip and read aloud), and where even those leave too little for the texts they go on a line under them.
//! `titled` is the same for a title with buttons at its end, `with_field` for a text field (they stay on its line).

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Div, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window, canvas, div,
    prelude::*, px,
};

use super::{Button, IconButton, StyledExt, cut};
use crate::theme::{tokens::TypeStyle, typescale};

/// What the texts have at least beside the buttons, in rems (more with larger text): a name, an address.
const TEXT: f32 = 9.;
/// What a text field has at least beside its button, in rems.
const FIELD: f32 = 12.;
/// between the texts and the buttons
const GAP: f32 = 12.;
/// between buttons; icons without a container have it around them already
const BETWEEN: f32 = 8.;
/// an icon button
const ICON: f32 = 40.;

pub enum RowAction {
    Button(Button),
    Icon(IconButton),
}

impl From<Button> for RowAction {
    fn from(b: Button) -> Self {
        Self::Button(b)
    }
}

impl From<IconButton> for RowAction {
    fn from(b: IconButton) -> Self {
        Self::Icon(b)
    }
}

/// What a button needs: its name and what is around that, whether it can go without the name, and whether it has no
/// container then.
struct Need {
    label: Option<(SharedString, Pixels)>,
    icon: bool,
    bare: bool,
}

impl RowAction {
    fn need(&self) -> Need {
        match self {
            Self::Button(b) => Need { label: Some(b.label_room()), icon: b.has_icon(), bare: b.is_text() },
            Self::Icon(_) => Need { label: None, icon: true, bare: true },
        }
    }

    fn draw(self, labelled: bool) -> AnyElement {
        match self {
            Self::Button(b) if labelled || !b.has_icon() => b.into_any_element(),
            Self::Button(b) => b.into_icon_button().into_any_element(),
            Self::Icon(b) => b.into_any_element(),
        }
    }
}

/// How far apart the buttons are, `labelled` or not.
fn between(needs: &[Need], labelled: bool) -> f32 {
    let icon = |n: &Need| n.bare && n.icon && (!labelled || n.label.is_none());
    if needs.iter().all(icon) { 0. } else { BETWEEN }
}

/// How wide the buttons are side by side, `labelled` or not. (In the text style there is now.)
fn width(needs: &[Need], labelled: bool, window: &mut Window) -> f32 {
    let gaps = between(needs, labelled) * needs.len().saturating_sub(1) as f32;
    needs.iter().fold(gaps, |sum, n| {
        sum + match &n.label {
            Some((label, around)) if labelled || !n.icon => f32::from(cut::width(label, window) + *around).ceil(),
            _ => ICON,
        }
    })
}

/// Whether the buttons have their names in a row `room` wide whose texts want `text`: beside the texts, or under them
/// (where they may go there) when the icons alone would not go beside them either.
fn labelled(room: f32, text: f32, labels: f32, icons: f32, under: bool) -> bool {
    let beside = |buttons: f32| text + GAP + buttons <= room;
    beside(labels) || (under && !beside(icons) && labels <= room)
}

/// Whether the buttons are drawn with their names, and what finds that out: an empty element over all of the row, whose
/// texts want `text` there. (Known once it is laid out, as in a `ButtonGroup`.)
fn names(
    id: &SharedString,
    actions: &[RowAction],
    text: impl Fn(&mut Window) -> f32 + 'static,
    under: bool,
    window: &mut Window,
    cx: &mut App,
) -> (bool, f32, Div) {
    let named: Rc<Cell<bool>> = window
        .use_keyed_state(SharedString::from(format!("{id}-named")), cx, |_, _| Rc::new(Cell::new(false)))
        .read(cx)
        .clone();
    let is_named = named.get();
    let needs: Vec<_> = actions.iter().map(RowAction::need).collect();
    let gap = between(&needs, is_named);
    let measure = canvas(
        move |b, window, _| {
            let (labels, icons) = (width(&needs, true, window), width(&needs, false, window));
            let now = labelled(f32::from(b.size.width), text(window), labels, icons, under);
            if named.replace(now) != now {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    );
    let over = div().absolute().inset_0().type_style(typescale::LABEL_LARGE).figures().child(measure.size_full());
    (is_named, gap, over)
}

/// `texts` with what is `waiting` (as wide as `extra`) and the buttons at their end, or under them.
pub(super) fn beside(
    id: &SharedString,
    texts: Div,
    waiting: Option<AnyElement>,
    extra: f32,
    actions: Vec<RowAction>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let text = move |window: &mut Window| f32::from(gpui::rems(TEXT).to_pixels(window.rem_size())) + extra;
    let (named, gap, measure) = names(id, &actions, text, true, window, cx);
    div()
        .relative()
        .flex()
        .flex_wrap()
        .items_center()
        .flex_1()
        .min_w_0()
        .gap_x(px(GAP))
        .gap_y(px(4.))
        // (they take what is left; with less than their own width beside them, the buttons wrap)
        .child(texts.flex_1().flex_basis(gpui::rems(TEXT)).debug_selector({
            let id = id.clone();
            move || format!("texts-{id}")
        }))
        .children(waiting)
        .child(
            div()
                .debug_selector({
                    let id = id.clone();
                    move || format!("actions-{id}")
                })
                .flex_none()
                .max_w_full()
                .ml_auto()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(gap))
                .children(actions.into_iter().map(|a| a.draw(named))),
        )
        .child(measure)
}

/// A title (`el`, drawn in `style`) with buttons at the end of its line.
pub fn titled(
    title: impl Into<SharedString>,
    style: TypeStyle,
    el: impl IntoElement,
    actions: impl IntoIterator<Item = RowAction>,
) -> Titled {
    let actions = actions.into_iter().collect();
    Titled { title: title.into(), style, el: el.into_any_element(), height: None, actions }
}

#[derive(IntoElement)]
pub struct Titled {
    title: SharedString,
    style: TypeStyle,
    el: AnyElement,
    height: Option<Pixels>,
    actions: Vec<RowAction>,
}

impl Titled {
    /// As high as this, with buttons or without.
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Some(height);
        self
    }
}

impl RenderOnce for Titled {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (title, style) = (self.title.clone(), self.style);
        // (a long title goes on in the next line)
        let text = move |window: &mut Window| {
            let mut own = window.text_style();
            own.font_size = gpui::rems(f32::from(style.size) / 16.).into();
            own.font_weight = style.weight;
            let most = f32::from(gpui::rems(TEXT).to_pixels(window.rem_size()));
            f32::from(cut::width_in(&title, &own, window)).ceil().min(most)
        };
        let id = SharedString::from(format!("{}-title-row", self.title));
        let (named, gap, measure) = names(&id, &self.actions, text, false, window, cx);
        div()
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap(px(GAP))
            .when_some(self.height, |d, h| d.h(h))
            .child(div().flex_1().min_w_0().child(self.el))
            .when(!self.actions.is_empty(), |d| {
                let actions = self.actions.into_iter().map(|a| a.draw(named));
                let buttons = div().debug_selector(|| "title-actions".into()).flex_none().flex().items_center();
                d.child(buttons.gap(px(gap)).children(actions)).child(measure)
            })
    }
}

/// A text field with a button at its end.
pub fn with_field(id: impl Into<SharedString>, field: impl IntoElement, action: impl Into<RowAction>) -> WithField {
    WithField { id: id.into(), field: field.into_any_element(), action: action.into() }
}

#[derive(IntoElement)]
pub struct WithField {
    id: SharedString,
    field: AnyElement,
    action: RowAction,
}

impl RenderOnce for WithField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = |window: &mut Window| f32::from(gpui::rems(FIELD).to_pixels(window.rem_size()));
        let action = [self.action];
        let (named, _, measure) = names(&self.id, &action, text, false, window, cx);
        // (in the middle of the box, not of its help too)
        let button = div().flex_none().h(super::field::height()).flex().items_center();
        div()
            .relative()
            .w_full()
            .flex()
            .items_start()
            .gap(px(BETWEEN))
            .child(div().flex_1().min_w_0().child(self.field))
            .child(button.children(action.map(|a| a.draw(named))))
            .child(measure)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, VisualTestContext, size};

    use super::*;
    use crate::{
        theme::Theme,
        ui::{ButtonStyle, ListItem},
    };

    #[test]
    fn names_then_icons_then_under_the_texts() {
        // (texts 144, four names 300, four icons 160)
        let named = |room| labelled(room, 144., 300., 160., true);
        assert!(named(456.) && !named(455.));
        // beside with icons; under them with names, while those fit; with icons again
        assert!(!named(316.) && named(315.) && !named(299.));
        // (a title's stay beside it)
        assert!(!labelled(315., 144., 300., 160., false));
    }

    /// (a row's width, how many buttons, whether one of them has no icon)
    struct Row(f32, usize, bool);

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let names = ["Konfiguration kopieren", "QR-Code", "Als .conf speichern", "Entfernen", "Nach unten"];
            let buttons = (0..self.1).map(|i| {
                let b = Button::new(format!("b{i}"), names[i]).style(ButtonStyle::Text);
                if self.2 && i == 1 { b } else { b.icon("save") }
            });
            let row = ListItem::new("row", "Notebook of the living room").supporting("10.66.0.254");
            div().w(px(self.0)).child(row.actions(buttons))
        }
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn the_texts_keep_their_room(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (row, cx) = cx.add_window_view(|_, _| Row(0., 0, false));
        cx.simulate_resize(size(px(2000.), px(900.)));
        for rem in [16., 32.] {
            cx.update(|window, _| window.set_rem_size(px(rem)));
            for width in [280., 312., 352., 551., 1000.] {
                for n in 0..=5 {
                    for odd in [false, true] {
                        row.update(cx, |r, cx| {
                            *r = Row(width, n, odd);
                            cx.notify();
                        });
                        settle(cx);
                        let case = format!("{width} wide, {n} buttons, one without an icon: {odd}, rem {rem}");
                        let Some(texts) = cx.debug_bounds("texts-row") else {
                            assert_eq!(n, 0, "{case}");
                            continue;
                        };
                        let buttons = cx.debug_bounds("actions-row").unwrap();
                        let least = (TEXT * rem).min(width - 32.);
                        assert!(texts.size.width >= px(least - 1.), "{case}: {texts:?}");
                        // (a line each: a cut name is not broken)
                        assert!(texts.size.height <= px(3. * rem + 2.), "{case}: {texts:?}");
                        assert!(buttons.right() <= px(width - 16. + 1.), "{case}: {buttons:?}");
                        assert!(buttons.left() >= px(16. - 1.), "{case}: {buttons:?}");
                        let apart = buttons.left() >= texts.right() || buttons.top() >= texts.bottom();
                        assert!(apart, "{case}: {texts:?} {buttons:?}");
                    }
                }
            }
        }
    }
}
