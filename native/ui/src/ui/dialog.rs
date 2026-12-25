//! M3 basic dialog: a scrim over the window and a container in the middle (surface container high, extra-large
//! corners, level 3) with a headline, its content and text buttons at the end. A click on the scrim closes it;
//! Escape is the owner's to catch (it is around the dialog). The keyboard stays in it: its first control takes the
//! focus unless the owner gives it to another, and Tab goes round inside. Plus a QR code element, drawn as quads.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnimationExt as _, AnimationPhase, AnyElement, App, ClickEvent, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, SpringAnimation, Styled, Window, canvas, div, prelude::*, px,
};

use super::{Button, ButtonStyle, StyledExt, elevation, focus, motion};
use crate::theme::{Theme, motion as springs, shape, typescale};

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How far above its place it comes in from.
const DROP: f32 = 50.0;
/// How much of its height it comes in with.
const FOLDED: f32 = 0.35;

/// At phase `p` of coming in (0 away, 1 there): how high a dialog `height` high is, and how far from its place (it
/// is centred, so a lower one would open from its middle: its top edge is what stays).
fn unfolding(height: f32, p: f32) -> (f32, f32) {
    let h = height * (FOLDED + (1.0 - FOLDED) * p.clamp(0.0, 1.0));
    (h, -(height - h) / 2.0 - DROP * (1.0 - p))
}

/// What the buttons show of themselves: they come last.
fn buttons_shown(p: f32) -> f32 {
    ((p - 0.5) * 2.0).clamp(0.0, 1.0)
}

/// What a dialog keeps between frames.
#[derive(Default)]
struct Kept {
    entered: bool,
    page: usize,
    /// its height when nothing holds it back, and whether its content is too long for it (read while unfolded)
    height: Rc<Cell<Option<f32>>>,
    overflows: bool,
    folded: Rc<Cell<bool>>,
}

#[derive(IntoElement)]
pub struct Dialog {
    id: SharedString,
    title: SharedString,
    badge: Option<&'static str>,
    content: Vec<AnyElement>,
    /// (label, what it does), the last one the main action
    actions: Vec<(SharedString, Handler)>,
    /// the main action can be pressed
    ready: bool,
    on_dismiss: Option<Handler>,
    /// which of its pages is shown (a dialog of several steps)
    page: usize,
    /// false while it closes (drawn going away; its owner drops it after `motion::EXIT`)
    shown: bool,
}

impl Dialog {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            badge: None,
            content: vec![],
            actions: vec![],
            ready: true,
            on_dismiss: None,
            page: 0,
            shown: true,
        }
    }

    /// An icon in a tile over the headline.
    pub fn badge(mut self, icon: &'static str) -> Self {
        self.badge = Some(icon);
        self
    }

    /// `false`: it is closing (fades away in place; buttons and the scrim no longer answer).
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// A dialog of several steps shows page `n`: another one starts at its top, with the keyboard in it.
    pub fn page(mut self, n: usize) -> Self {
        self.page = n;
        self
    }

    pub fn child(mut self, e: impl IntoElement) -> Self {
        self.content.push(e.into_any_element());
        self
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push((label.into(), Box::new(f)));
        self
    }

    /// Whether the main action (the last one) can be pressed: something is to be agreed to first.
    pub fn ready(mut self, ready: bool) -> Self {
        self.ready = ready;
        self
    }

    /// what a click on the scrim does
    pub fn on_dismiss(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let id = self.id.clone();
        let (ready, last) = (self.ready, self.actions.len());
        let labels: Vec<_> = self.actions.iter().map(|(label, _)| label.clone()).collect();
        let actions = self.actions.into_iter().enumerate().map(|(i, (label, f))| {
            Button::new(SharedString::from(format!("{id}-action-{i}")), label)
                .style(ButtonStyle::Text)
                .disabled(!ready && i + 1 == last)
                .on_click(f)
        });
        // (56 from the window's edges, less where that would leave it too narrow)
        let view = window.viewport_size();
        let margin = ((view.width - px(280.)) / 2.).clamp(px(16.), px(56.)).min((view.height / 8.).max(px(16.)));
        // (names too long for one line: the buttons go under each other. Said outright, not by wrapping, which
        // would leave a box that fits its content a line too low)
        let stacked = {
            let room = (view.width - margin * 2.).min(px(560.)) - px(48.);
            let mut style = window.text_style();
            let t = typescale::LABEL_LARGE;
            style.font_size = gpui::rems(f32::from(t.size) / 16.).into();
            style.font_weight = t.weight;
            let need = labels.iter().fold(px(-8.), |w, l| w + super::cut::width_in(l, &style, window) + px(32. + 8.));
            need > room
        };
        let kept = window.use_keyed_state(SharedString::from(format!("{id}-kept")), cx, |_, _| Kept::default());
        let keys = focus::handle(&id, window, cx);
        let scroll = focus::scroll(&id, window, cx);
        let (shown, limit) = (self.shown, view.height - margin * 2.);
        if !kept.read(cx).entered {
            kept.update(cx, |k, _| k.entered = true);
            focus::enter(&keys, window);
        }
        let page = self.page;
        if kept.read(cx).page != page {
            kept.update(cx, |k, _| k.page = page);
            scroll.set_offset(gpui::Point::default());
            focus::enter_page(&keys, window);
        }
        let (height, folded, overflows) = {
            let k = kept.read(cx);
            (k.height.clone(), k.folded.clone(), k.overflows)
        };
        let coming = || {
            SpringAnimation::new(if shown { springs::SPATIAL_DEFAULT } else { springs::EFFECTS_DEFAULT })
                .to(AnimationPhase(if shown { 1.0 } else { 0.0 }))
                .from(AnimationPhase(0.0))
        };
        // (lines where content goes on under the headline and the buttons; always there, so nothing moves)
        let line = || {
            let c = if overflows { c.outline_variant } else { c.outline_variant.opacity(0.0) };
            div().flex_none().mx(px(-24.)).h(px(1.)).bg(c)
        };
        let (h, f, s) = (height.clone(), folded.clone(), scroll.clone());
        let measure = canvas(
            move |b, _, cx| {
                if f.get() {
                    return;
                }
                let long = s.max_offset().y > px(0.5);
                let new = Some(f32::from(b.size.height));
                if h.get() != new || kept.read(cx).overflows != long {
                    h.set(new);
                    kept.update(cx, |k, cx| {
                        k.overflows = long;
                        cx.notify();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let body = div()
            .id(SharedString::from(format!("{}-box", self.id)))
            .role(Role::Dialog)
            .aria_label(self.title.clone())
            .occlude()
            // (a click inside stays inside)
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .min_w(px(280.))
            .max_w(px(560.))
            .p(px(24.))
            .rounded(shape::EXTRA_LARGE)
            .bg(c.surface_container_high)
            .shadow(elevation(&c, 3))
            .when_some(self.badge, |d, icon| d.child(div().flex_none().pb(px(16.)).child(super::badge(icon, 56., &c))))
            .child(
                div()
                    .flex_none()
                    .pb(px(15.))
                    .type_style(typescale::HEADLINE_SMALL)
                    .text_color(c.on_surface)
                    .child(self.title),
            )
            .child(line())
            // (what does not fit scrolls between the headline and the buttons; the room around is for focus rings
            // and a field's label, which the scroll would cut)
            .child(
                div()
                    .id(SharedString::from(format!("{id}-content")))
                    .min_h(px(0.))
                    .mx(px(-8.))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(motion::changed(
                        div()
                            .px(px(8.))
                            .py(px(if overflows { 8. } else { 0. }))
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .type_style(typescale::BODY_MEDIUM)
                            .text_color(c.on_surface_variant)
                            .children(self.content),
                        &format!("{id}-page"),
                        &page.to_string(),
                    )),
            )
            .child(super::scrollbar::over(format!("{id}-content"), &scroll).behind(c.surface_container_high))
            // (none: the content has its own buttons)
            .when(actions.len() > 0, |d| {
                d.child(line()).child(
                    div()
                        .flex()
                        .flex_none()
                        .debug_selector(|| format!("{id}-buttons"))
                        .when(stacked, |d| d.flex_col().items_end())
                        .justify_end()
                        .pt(px(23.))
                        .gap(px(8.))
                        .children(actions)
                        .with_spring(SharedString::from(format!("{id}-actions")), coming(), move |d, p| {
                            d.opacity(if shown { buttons_shown(p.0) } else { 1.0 })
                        }),
                )
            })
            .child(measure.absolute().top_0().left_0().size_full());
        // (the scrim fades; the dialog comes down from a little above and opens downwards, its buttons last, and
        // goes by fading where it is)
        let body = focus::trap(body, &keys).relative().with_spring(
            SharedString::from(format!("{id}-in")),
            coming(),
            move |d, p| {
                let shape = height.get().filter(|_| shown && p.0 < 1.0).map(|h| unfolding(h, p.0));
                // (a spring past its end is there: what it holds is free to grow)
                folded.set(shape.is_some());
                let (h, y) = shape.unwrap_or((f32::from(limit), 0.0));
                d.max_h(px(h).min(limit)).top(px(y)).opacity((p.0 * if shown { 3.0 } else { 1.0 }).clamp(0.0, 1.0))
            },
        );
        let scrim = div().absolute().inset_0().bg(c.scrim.opacity(0.32));
        div()
            .id(self.id.clone())
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(margin)
            .when(shown, |d| d.when_some(self.on_dismiss, |d, f| d.on_click(f)))
            .child(motion::scrim(scrim, SharedString::from(format!("{}-scrim", self.id)), shown))
            .child(body)
    }
}

/// A yes or no over everything: `yes` is its headline and its main button. Escape and a press beside it are a no.
pub fn question(
    id: &'static str,
    text: impl Into<SharedString>,
    yes: impl Into<SharedString>,
    shown: bool,
    answer: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (yes, no) = (yes.into(), routedock_core::i18n::tr("Cancel").into());
    choice(id, yes.clone(), text, [(no, false), (yes, true)], shown, answer)
}

/// A question over everything with an answer for each button, the last one the main. Escape and a press beside it
/// give the first.
pub fn choice<T: Copy + 'static, const N: usize>(
    id: &'static str,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    answers: [(SharedString, T); N],
    shown: bool,
    answer: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (none, answer) = (answers[0].1, Rc::new(answer));
    let press = |it: T| {
        let answer = answer.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| answer(it, window, cx)
    };
    let dialog =
        Dialog::new(id, title).shown(shown).child(div().max_w(px(420.)).child(text.into())).on_dismiss(press(none));
    let dialog = answers.into_iter().fold(dialog, |d, (label, it)| d.action(label, press(it)));
    div()
        .absolute()
        .inset_0()
        .on_key_down(move |e: &gpui::KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" {
                cx.stop_propagation();
                answer(none, window, cx);
            }
        })
        .child(dialog)
        .into_any_element()
}

/// `text` as a QR code `side` px square (dark on white, with its quiet zone), or None when it is too long for one.
pub fn qr_code(text: &str, side: f32) -> Option<impl IntoElement + use<>> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let w = code.width();
    let dark: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    const QUIET: usize = 2;
    Some(
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                window.paint_quad(gpui::fill(b, gpui::white()));
                let cell = f32::from(b.size.width) / (w + QUIET * 2) as f32;
                for (i, _) in dark.iter().enumerate().filter(|(_, d)| **d) {
                    let (x, y) = ((i % w + QUIET) as f32 * cell, (i / w + QUIET) as f32 * cell);
                    let at = gpui::point(b.origin.x + px(x), b.origin.y + px(y));
                    // (a hair wider, so neighbours meet without seams)
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(at, gpui::size(px(cell + 0.5), px(cell + 0.5))),
                        gpui::black(),
                    ));
                }
            },
        )
        .size(px(side))
        .rounded(shape::SMALL),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        theme::ThemeSettings,
        ui::{ButtonGroup, TextField},
    };
    use gpui::{Context, Entity, Focusable, Render};

    #[test]
    fn it_opens_downwards_from_its_top_edge() {
        let (h, y) = unfolding(400.0, 0.0);
        assert!((h - 140.0).abs() < 0.01 && (y + 180.0).abs() < 0.01);
        assert_eq!(unfolding(400.0, 1.0), (400.0, 0.0));
        assert_eq!((buttons_shown(0.4), buttons_shown(0.75), buttons_shown(1.02)), (0.0, 0.5, 1.0));
    }

    /// a page with a button group, and a dialog over it with a field, a group and two buttons
    struct Page {
        field: Entity<TextField>,
        open: bool,
        picked: usize,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let group = |id: &'static str, at| ButtonGroup::new(id, "g", at).item("a", None).item("b", None);
            div()
                .id("page")
                .size_full()
                .on_action(|_: &crate::FocusNext, window, cx| window.focus_next(cx))
                .on_action(|_: &crate::FocusPrev, window, cx| window.focus_prev(cx))
                .child(group("behind", 0))
                .when(self.open, |d| {
                    d.child(
                        Dialog::new("d", "Title")
                            .child(self.field.clone())
                            .child(group("inside", self.picked).on_select(cx.listener(|this, i: &usize, _, cx| {
                                this.picked = *i;
                                cx.notify();
                            })))
                            .action("Cancel", |_, _, _| {})
                            .action("Save", |_, _, _| {}),
                    )
                })
        }
    }

    #[gpui::test]
    fn the_keyboard_stays_in_the_dialog(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::build(ThemeSettings::default(), gpui::WindowAppearance::Dark));
            cx.bind_keys([
                gpui::KeyBinding::new("tab", crate::FocusNext, None),
                gpui::KeyBinding::new("shift-tab", crate::FocusPrev, None),
            ]);
        });
        let (page, cx) =
            cx.add_window_view(|_, cx| Page { field: cx.new(|cx| TextField::new("f", cx)), open: true, picked: 0 });
        cx.run_until_parked();
        let in_field = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let f = page.read(cx).field.read(cx).focus_handle(cx);
                f.is_focused(window)
            })
        };
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert!(in_field(cx), "its first control has the focus");
        // the field, the group (one stop), the two buttons, and round again
        for stop in 1..=3 {
            cx.simulate_keystrokes("tab");
            assert!(!in_field(cx), "stop {stop}");
        }
        cx.simulate_keystrokes("tab");
        assert!(in_field(cx));
        cx.simulate_keystrokes("shift-tab shift-tab shift-tab shift-tab");
        assert!(in_field(cx));
        // the arrows go through the group, and Enter picks
        cx.simulate_keystrokes("tab right enter");
        // (a control is clicked as the key is let go)
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        assert_eq!(page.read_with(cx, |p, _| p.picked), 1);
    }

    struct Long;
    impl Render for Long {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                Dialog::new("l", "Title")
                    .child(div().debug_selector(|| "content".into()).w(px(420.)).max_w_full().h(px(120.)).flex_none())
                    .action("Vorgang abbrechen", |_, _, _| {})
                    .action("Neue Phrase erstellen", |_, _, _| {}),
            )
        }
    }

    #[gpui::test]
    fn long_buttons_go_under_each_other(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::build(ThemeSettings::default(), gpui::WindowAppearance::Dark)));
        // (there at once, not on its way)
        cx.update(|cx| cx.set_reduce_motion(true));
        let (page, cx) = cx.add_window_view(|_, _| Long);
        for (width, stacked) in [(360., true), (1000., false)] {
            cx.simulate_resize(gpui::size(px(width), px(800.)));
            for _ in 0..4 {
                page.update(cx, |_, cx| cx.notify());
                cx.run_until_parked();
                cx.update(|window, cx| window.simulate_next_frame(cx));
            }
            let content = cx.debug_bounds("content").unwrap();
            let buttons = cx.debug_bounds("l-buttons").unwrap();
            assert_eq!(buttons.size.height > px(23. + 2. * 32.), stacked, "{width}: {buttons:?}");
            assert!(content.bottom() <= buttons.top() + px(1.), "{width}: {content:?} {buttons:?}");
            assert!(buttons.right() <= px(width), "{width}: {buttons:?}");
        }
    }
}
