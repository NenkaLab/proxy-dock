//! Any colour, chosen in an M3 dialog over the whole window: a hue ring around a square for the other two values of
//! the space (RGB, HSL, OKLCH), its three sliders, and the colour as text. The colour itself is `colorpick::Picker`,
//! the one the Slint window has; this draws it. Its owner keeps the entity until `ColorEvent::Gone`.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AppContext, Bounds, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, RenderImage, SharedString, Styled,
    Subscription, Window, anchored, canvas, deferred, div, img, point, prelude::*, px,
};
use proxydock_core::{
    colors::{self, Gamut},
    i18n::tr,
};

use super::{ButtonGroup, StyledExt, dialog::Dialog, slider::Slider};
use crate::{
    colorpick::{C_MAX, Picker, Rgba, SPACES, hsl_to_rgb},
    theme::{Theme, hex, shape, typescale},
    ui::text_field::{TextChanged, TextField},
};

/// the wheel: the ring's width, the square inside it (with 4 between)
const WHEEL: f32 = 240.0;
const RING: f32 = 20.0;
const SQUARE: f32 = 136.0;
/// what is beside the wheel, or under it in a narrow window
const BESIDE: f32 = 248.0;
const GAP: f32 = 24.0;
/// the dialog's padding and the window's edge, both sides
const AROUND: f32 = 48.0 + 112.0;
/// the texts: HEX, RGB, HSL, OKLCH, Display P3 (as `Picker::text` numbers them)
const TEXTS: [&str; 5] = ["HEX", "RGB", "HSL", "OKLCH", "Display P3"];

pub enum ColorEvent {
    /// Done: the colour as it is stored ("#rrggbb", or "oklch(…)" beyond sRGB)
    Picked(String),
    /// closed, its going away shown: to be dropped
    Gone,
}

impl EventEmitter<ColorEvent> for ColorPicker {}

/// a part of the wheel, held by the pointer
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Ring,
    Square,
}

/// The part of the wheel at `(x, y)` from its middle.
fn part_at(x: f32, y: f32) -> Option<Part> {
    let r = x.hypot(y);
    if (WHEEL / 2.0 - RING - 2.0..=WHEEL / 2.0 + 2.0).contains(&r) {
        Some(Part::Ring)
    } else if x.abs().max(y.abs()) <= SQUARE / 2.0 + 2.0 {
        Some(Part::Square)
    } else {
        None
    }
}

/// The ring's colour at `hue` (as `Picker::ring_image` draws it).
fn hue_color(space: usize, hue: f64) -> String {
    let rgb = if space == 2 {
        let lab = colors::fit_gamut(colors::from_lch(0.72, 0.16, hue), Gamut::Srgb);
        colors::oklab_to_linear_srgb(lab).map(colors::srgb_encode)
    } else {
        hsl_to_rgb(hue, 1.0, 0.5)
    };
    colors::hex_of(rgb)
}

/// a picture and what it was drawn for
#[derive(Default)]
struct Picture(Option<(Vec<u64>, Arc<RenderImage>)>);

impl Picture {
    /// The picture for `of`, drawn again when that changed (the old one leaves the graphics card's memory).
    fn get(&mut self, of: Vec<u64>, draw: impl FnOnce() -> Rgba, window: &mut Window) -> Option<Arc<RenderImage>> {
        if self.0.as_ref().is_none_or(|(k, _)| *k != of) {
            let Rgba { w, h, px } = draw();
            let new = super::pixels(w, h, px)?;
            if let Some((_, old)) = self.0.replace((of, new)) {
                let _ = window.drop_image(old);
            }
        }
        self.0.as_ref().map(|(_, i)| i.clone())
    }
}

/// A track's picture is one row: made as high as the track, or its edge would fade out over half of it.
fn tall(one: Rgba) -> Rgba {
    const ROWS: usize = 32;
    Rgba { w: one.w, h: ROWS as u32, px: one.px.repeat(ROWS) }
}

pub struct ColorPicker {
    title: SharedString,
    picker: Picker,
    texts: Vec<Entity<TextField>>,
    _texts: Vec<Subscription>,
    /// a text that is not a colour
    wrong: Option<usize>,
    held: Option<Part>,
    ring: Picture,
    square: Picture,
    sliders: [Picture; 3],
    shown: bool,
    /// who gets the keyboard back
    back: FocusHandle,
}

impl ColorPicker {
    /// Starts at `initial` (as stored; not a colour: a blue). `back` gets the keyboard when it closes.
    pub fn new(
        title: impl Into<SharedString>,
        initial: &str,
        back: FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker = Picker::new(initial, crate::gamut::monitor_of(crate::lock::device::owner(window)));
        let texts: Vec<_> = TEXTS.iter().map(|t| cx.new(|cx| TextField::new(*t, cx))).collect();
        let subs = texts.iter().enumerate().map(|(i, f)| {
            cx.subscribe(f, move |this: &mut Self, _, e: &TextChanged, cx| {
                this.wrong = (!this.picker.text(i, &e.0)).then_some(i);
                this.write(Some(i), cx);
            })
        });
        let subs = subs.collect();
        cx.on_release(|this, cx| {
            let all = [&mut this.ring, &mut this.square].into_iter().chain(&mut this.sliders);
            for (_, image) in all.filter_map(|p| p.0.take()) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let mut this = Self {
            title: title.into(),
            picker,
            texts,
            _texts: subs,
            wrong: None,
            held: None,
            ring: Default::default(),
            square: Default::default(),
            sliders: Default::default(),
            shown: true,
            back,
        };
        this.write(None, cx);
        this
    }

    /// The colour in its texts (not in `typing`, which has the caret).
    fn write(&mut self, typing: Option<usize>, cx: &mut Context<Self>) {
        let fields = self.picker.view().fields;
        for (i, (f, text)) in self.texts.iter().zip(fields).enumerate() {
            let wrong = self.wrong == Some(i);
            f.update(cx, |f, cx| {
                if typing != Some(i) {
                    f.set_text(&text, cx);
                }
                f.set_supporting(wrong.then(|| tr("Not a colour").into()), wrong);
            });
        }
        cx.notify();
    }

    /// The colour changed other than by its texts.
    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Picker)) {
        f(&mut self.picker);
        self.wrong = None;
        self.write(None, cx);
    }

    /// The pointer at `(x, y)` from the wheel's middle, holding `part`.
    fn drag(&mut self, part: Part, x: f32, y: f32, cx: &mut Context<Self>) {
        self.change(cx, |p| match part {
            Part::Ring => p.ring(f64::from(y.atan2(x).to_degrees())),
            Part::Square => p.square(f64::from(x / SQUARE + 0.5), f64::from(y / SQUARE + 0.5)),
        });
    }

    fn close(&mut self, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shown || (ok && self.wrong.is_some()) {
            return;
        }
        self.shown = false;
        if ok {
            cx.emit(ColorEvent::Picked(self.picker.stored()));
        }
        window.focus(&self.back, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(super::motion::EXIT).await;
            let _ = this.update(cx, |_, cx| cx.emit(ColorEvent::Gone));
        })
        .detach();
        cx.notify();
    }

    fn wheel(
        &mut self,
        hue: f64,
        at: (f64, f64),
        now: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let scale = f64::from(window.scale_factor());
        let size = |v: f32| (f64::from(v) * scale).round() as u32;
        let space = self.picker.space as u64;
        let picker = &self.picker;
        let ring = self.ring.get(
            vec![space, scale.to_bits()],
            || picker.ring_image(size(WHEEL), f64::from(RING) * scale),
            window,
        );
        let square = self.square.get(
            vec![space, scale.to_bits(), picker.hue.to_bits()],
            || picker.square_image(size(SQUARE)),
            window,
        );
        let thumb = |x: f32, y: f32, d: f32| {
            div()
                .absolute()
                .left(px(x - d / 2.0))
                .top(px(y - d / 2.0))
                .size(px(d))
                .rounded_full()
                .border(px(3.))
                .border_color(gpui::white())
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::black().opacity(0.5),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(3.),
                    spread_radius: px(0.),
                    inset: false,
                }])
        };
        let r = (WHEEL - RING) / 2.0;
        let (sin, cos) = (hue as f32).to_radians().sin_cos();
        let corner = (WHEEL - SQUARE) / 2.0;
        let on_ring = gpui::rgb(hex(&hue_color(self.picker.space, hue)).unwrap_or(0));
        // its place, and the pointer followed over the whole window while it is held
        let place: Rc<Cell<Bounds<Pixels>>> = Default::default();
        let page = cx.entity().downgrade();
        let watch = {
            let place = place.clone();
            canvas(
                move |b, _, _| place.set(b),
                move |b, _, window, _| {
                    let middle = b.center();
                    let p = page.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase.bubble() {
                            let _ = p.update(cx, |this, cx| {
                                if let Some(part) = this.held {
                                    let d = e.position - middle;
                                    this.drag(part, f32::from(d.x), f32::from(d.y), cx);
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble() && e.button == MouseButton::Left {
                            let _ = page.update(cx, |this, _| this.held = None);
                        }
                    });
                },
            )
        };
        // (for the pointer; the sliders are the same colour by keys and by a screen reader)
        div()
            .relative()
            .flex_none()
            .size(px(WHEEL))
            .cursor(CursorStyle::Crosshair)
            .children(ring.map(|i| img(i).absolute().size_full()))
            .children(
                square
                    .map(|i| img(i).absolute().left(px(corner)).top(px(corner)).size(px(SQUARE)).rounded(shape::SMALL)),
            )
            .child(thumb(WHEEL / 2.0 + r * cos, WHEEL / 2.0 + r * sin, RING + 2.0).bg(on_ring))
            .child(thumb(corner + at.0 as f32 * SQUARE, corner + at.1 as f32 * SQUARE, 18.0).bg(now))
            .child(watch.absolute().size_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    let d = e.position - place.get().center();
                    let (x, y) = (f32::from(d.x), f32::from(d.y));
                    this.held = part_at(x, y);
                    if let Some(part) = this.held {
                        this.drag(part, x, y, cx);
                    }
                }),
            )
    }
}

impl Focusable for ColorPicker {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.texts[0].read(cx).focus_handle(cx)
    }
}

/// how finely slider `i` of a space goes by keys: a step of each number as it is shown
fn step(space: usize, i: usize) -> f32 {
    match (space, i) {
        (0, _) => 1.0 / 255.0,
        (1, 0) | (2, 2) => 1.0 / 360.0,
        (2, 1) => 0.005 / C_MAX as f32,
        _ => 0.01,
    }
}

/// what slider `i` of a space sets
fn slider_name(space: usize, i: usize) -> &'static str {
    [["Red", "Green", "Blue"], ["Hue", "Saturation", "Lightness"], ["Lightness", "Chroma", "Hue"]][space.min(2)][i]
}

impl Render for ColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let v = self.picker.view();
        let space = self.picker.space;
        let of = |s: &str| Hsla::from(gpui::rgb(hex(s).unwrap_or(0)));
        let (old, now) = (of(&v.old_hex), of(&v.new_hex));
        let page = cx.entity().downgrade();
        let size = window.viewport_size();
        let narrow = f32::from(size.width) < WHEEL + GAP + BESIDE + AROUND;

        let half = |color: Hsla| div().flex_1().h_full().bg(color);
        let swatches = div()
            .flex()
            .flex_none()
            .h(px(40.))
            .rounded(shape::MEDIUM)
            .overflow_hidden()
            .border_1()
            .border_color(c.outline_variant)
            .child(half(old).rounded_l(shape::MEDIUM))
            .child(half(now).rounded_r(shape::MEDIUM));
        let mut spaces = ButtonGroup::new("color-space", tr("Colour space"), space).on_select({
            let page = page.clone();
            move |i: &usize, _, cx| {
                let _ = page.update(cx, |p, cx| p.change(cx, |p| p.set_space(*i)));
            }
        });
        for s in SPACES {
            spaces = spaces.item(s, None);
        }
        let key = [self.picker.lab.0, self.picker.lab.1, self.picker.lab.2, self.picker.hue].map(f64::to_bits);
        let key: Vec<u64> = key.into_iter().chain([space as u64]).collect();
        let tracks: Vec<_> = (self.sliders.iter_mut().zip(v.slider_images))
            .map(|(p, image)| p.get(key.clone(), || tall(image), window))
            .collect();
        let sliders = tracks.into_iter().enumerate().map(|(i, track)| {
            let page = page.clone();
            let label = div()
                .flex_none()
                .w(px(16.))
                .type_style(typescale::LABEL_LARGE)
                .text_color(c.on_surface_variant)
                .child(v.slider_labels[i].clone());
            let value = div()
                .flex_none()
                .w(px(48.))
                .type_style(typescale::BODY_MEDIUM)
                .figures()
                .text_color(c.on_surface)
                .flex()
                .justify_end()
                .child(v.slider_values[i].clone());
            let slider = Slider::new(
                format!("color-{space}-{i}"),
                tr(slider_name(space, i)),
                v.sliders[i] as f32,
                v.slider_values[i].clone(),
            )
            .range(0.0, 1.0, step(space, i))
            .on(c.surface_container_high)
            .on_change(move |f, _, cx| {
                let _ = page.update(cx, |p, cx| p.change(cx, |p| p.slider(i, f64::from(*f))));
            });
            let slider = match track {
                Some(t) => slider.track(t),
                None => slider,
            };
            div().flex().items_center().gap(px(12.)).child(label).child(slider).child(value)
        });
        let beside = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .w(px(BESIDE))
            .child(swatches)
            .child(spaces)
            .child(div().flex().flex_col().gap(px(4.)).children(sliders));
        let wheel = self.wheel(v.hue, (v.square_x, v.square_y), now, window, cx);
        // (HEX, and the space's own numbers; Display P3's with OKLCH's, which reaches as far)
        let mut texts = vec![0, 1 + space];
        if space == 2 {
            texts.push(4);
        }
        let texts = texts.into_iter().map(|i| div().flex_1().min_w(px(200.)).child(self.texts[i].clone()));
        let note = |text: String| div().type_style(typescale::BODY_SMALL).child(text);
        let mut notes = vec![];
        if v.wide {
            notes.push(note(tr("Beyond sRGB: saved as an OKLCH colour (Display P3)")));
        }
        if v.unseen {
            notes.push(note(tr("This monitor cannot show this colour exactly; it is drawn as the nearest one")));
        }
        if space == 2 {
            notes.push(note(match self.picker.monitor_name() {
                n if n.is_empty() => tr("Monitor colour profile unknown: sRGB assumed"),
                n => tr("Monitor colour profile: {name}").replace("{name}", &n),
            }));
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .w(px(if narrow { BESIDE } else { WHEEL + GAP + BESIDE }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(if narrow { 16. } else { GAP }))
                    .when(narrow, |d| d.flex_col())
                    .child(wheel)
                    .child(beside),
            )
            .child(div().flex().flex_wrap().gap(px(12.)).pt(px(8.)).children(texts))
            .children((!notes.is_empty()).then(|| div().flex().flex_col().gap(px(4.)).children(notes)));
        let act =
            |ok: bool| cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| this.close(ok, window, cx));
        // over the whole window, whatever holds it
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .w(size.width)
                    .h(size.height)
                    .relative()
                    .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                        let typing = this.texts.iter().any(|f| f.read(cx).is_focused(window));
                        match e.keystroke.key.as_str() {
                            "escape" => this.close(false, window, cx),
                            // (a focused button takes its own)
                            "enter" if typing => this.close(true, window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        Dialog::new("color-picker", self.title.clone())
                            .child(body)
                            .action(tr("Cancel"), act(false))
                            .action(tr("Done"), act(true))
                            .ready(self.wrong.is_none())
                            .on_dismiss(act(false))
                            .shown(self.shown),
                    ),
            ),
        )
        .priority(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext};

    #[test]
    fn the_wheel_has_a_ring_and_a_square() {
        assert_eq!(part_at(110.0, 0.0), Some(Part::Ring));
        assert_eq!(part_at(0.0, -100.0), Some(Part::Ring));
        assert_eq!(part_at(60.0, -60.0), Some(Part::Square));
        assert_eq!(part_at(80.0, 0.0), None, "between them");
        assert_eq!(part_at(100.0, 100.0), None);
        // (the square's corners do not reach the ring)
        assert!((SQUARE / 2.0).hypot(SQUARE / 2.0) < WHEEL / 2.0 - RING);
    }

    #[gpui::test]
    fn it_takes_text_and_drags_and_says_what_was_chosen(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::ui::text_field::bind_keys(cx);
        });
        let (p, cx) = cx.add_window_view(|window, cx| {
            let back = cx.focus_handle();
            ColorPicker::new("T", "#4f8ef7", back, window, cx)
        });
        let said: Rc<std::cell::RefCell<Vec<String>>> = Default::default();
        let to = said.clone();
        cx.update(|window, cx| {
            cx.subscribe(&p, move |_, e: &ColorEvent, _| {
                to.borrow_mut().push(match e {
                    ColorEvent::Picked(s) => s.clone(),
                    ColorEvent::Gone => "gone".into(),
                })
            })
            .detach();
            let f = p.read(cx).focus_handle(cx);
            window.focus(&f, cx);
        });
        cx.run_until_parked();
        let text = |cx: &mut gpui::VisualTestContext, i: usize| {
            p.read_with(cx, |p, cx| p.texts[i].read(cx).text().to_string())
        };
        assert_eq!((text(cx, 0), text(cx, 1)), ("#4f8ef7".into(), "79, 142, 247".into()));
        // typed: the others follow, what is typed stays
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input("ff");
        p.read_with(cx, |p, _| assert_eq!(p.wrong, Some(0)));
        cx.simulate_keystrokes("enter");
        assert!(said.borrow().is_empty(), "not a colour: it stays open");
        cx.simulate_input("0000");
        assert_eq!((text(cx, 0), text(cx, 1)), ("ff0000".into(), "255, 0, 0".into()));
        // the ring held and pulled off the wheel
        p.update(cx, |p, cx| {
            p.held = Some(Part::Ring);
            p.drag(Part::Ring, 0.0, 500.0, cx);
        });
        p.read_with(cx, |p, _| assert_eq!(p.picker.hue, 90.0));
        cx.simulate_mouse_up(point(px(1.), px(1.)), MouseButton::Left, Modifiers::default());
        p.read_with(cx, |p, _| assert_eq!(p.held, None));
        p.update(cx, |p, cx| {
            p.change(cx, |p| {
                p.text(0, "#123456");
            })
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(*said.borrow(), ["#123456"]);
        cx.executor().advance_clock(crate::ui::motion::EXIT * 2);
        cx.run_until_parked();
        assert_eq!(said.borrow().len(), 2);
    }
}
