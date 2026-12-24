//! Text that can be selected: with the mouse (dragged over paragraphs and cells, two clicks for a word, three for
//! all of a part, Shift to go on), Ctrl+A, and copied with Ctrl+C or the right button's menu.
//!
//! A page keeps a `TextSelection` of all the text (rows of parts, also those not drawn: a `list` draws only what is
//! in view), draws each part with `rich_text` and puts what scrolls in `area`. Bold, fixed-width and linked parts
//! are wrapped as one text; a link opens in the browser.

use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, HighlightStyle,
    InteractiveElement, InteractiveText, IntoElement, KeyDownEvent, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, Styled, StyledText, Subscription, Task,
    TextLayout, UnderlineStyle, Window, anchored, canvas, combine_highlights, deferred, div, prelude::*, px,
};
use proxydock_core::i18n::tr;

use super::menu::{ContextMenu, MenuEntry};
use crate::{
    theme::{Theme, look::Look},
    work::{
        about::Span,
        text_select::{Place, Selected},
    },
};

/// while a drag is held over or under the text, it scrolls this often
const STEP: Duration = Duration::from_millis(16);

pub struct TextSelection {
    pub selected: Selected,
    /// the parts drawn, and where their letters are
    drawn: Rc<RefCell<BTreeMap<(usize, usize), TextLayout>>>,
    scroll: ListState,
    focus: FocusHandle,
    /// the button is held; the pointer is here
    held: Option<Point<Pixels>>,
    pulled: Option<Task<()>>,
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
}

impl TextSelection {
    /// `texts`: the text of each part of each row, as `rich_text` is given it.
    pub fn new(texts: Vec<Vec<String>>, scroll: ListState, focus: FocusHandle) -> Self {
        let selected = Selected::new(texts);
        Self { selected, drawn: Rc::default(), scroll, focus, held: None, pulled: None, menu: None }
    }

    /// The place in the text nearest to `at`.
    fn place(&self, at: Point<Pixels>) -> Option<Place> {
        let off = |low: Pixels, high: Pixels, v: Pixels| f32::from((low - v).max(v - high).max(px(0.)));
        let drawn = self.drawn.borrow();
        let (key, layout) = drawn.iter().min_by(|a, b| {
            let far = |l: &TextLayout| {
                let b = l.bounds();
                (off(b.top(), b.bottom(), at.y), off(b.left(), b.right(), at.x))
            };
            let (a, b) = (far(a.1), far(b.1));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        })?;
        let i = layout.index_for_position(at).unwrap_or_else(|near| near);
        Some((key.0, key.1, i))
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(p) = self.place(e.position) else { return };
        self.selected.press(p, e.click_count, e.modifiers.shift);
        self.held = Some(e.position);
        cx.notify();
    }

    fn moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.held = Some(at);
        self.reach(cx);
        if self.pulled.is_none() && self.beyond() != 0. {
            self.pulled = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(STEP).await;
                    let go_on = this.update(cx, |this, cx| {
                        let by = this.beyond();
                        if by == 0. {
                            this.pulled = None;
                            return false;
                        }
                        this.scroll.scroll_by(px(by));
                        this.reach(cx);
                        true
                    });
                    if !matches!(go_on, Ok(true)) {
                        break;
                    }
                }
            }));
        }
    }

    fn reach(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.held.and_then(|at| self.place(at)) {
            self.selected.drag(p);
            cx.notify();
        }
    }

    /// How far to scroll now for a pointer held over (less than 0) or under the text: faster further out.
    fn beyond(&self) -> f32 {
        let (Some(at), view) = (self.held, self.scroll.viewport_bounds()) else { return 0. };
        let (up, down) = (f32::from(view.top() - at.y), f32::from(at.y - view.bottom()));
        if up > 0. { -(up / 4.).clamp(2., 32.) } else { if down > 0. { (down / 4.).clamp(2., 32.) } else { 0. } }
    }

    fn copy(&self, cx: &mut App) {
        if let Some(text) = self.selected.copy() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Ctrl+A, Ctrl+C and the menu's keys; whether it was one of them.
    pub fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = e.keystroke.modifiers;
        if !self.focus.is_focused(window) || m.alt {
            return false;
        }
        match e.keystroke.key.as_str() {
            "a" if m.secondary(cx) => {
                self.selected.all();
                cx.notify();
            }
            "c" if m.secondary(cx) => self.copy(cx),
            "menu" => self.open_menu(self.scroll.viewport_bounds().origin, window, cx),
            "f10" if m.shift => self.open_menu(self.scroll.viewport_bounds().origin, window, cx),
            _ => return false,
        }
        true
    }

    fn open_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (copy, all) = (cx.entity().downgrade(), cx.entity().downgrade());
        let entries = vec![
            MenuEntry::item(tr("Copy"), move |_, cx| {
                let _ = copy.update(cx, |this, cx| this.copy(cx));
            })
            .icon("content_copy")
            .shortcut("Ctrl+C")
            .disabled(self.selected.is_empty()),
            MenuEntry::item(tr("Select all"), move |_, cx| {
                let _ = all.update(cx, |this, cx| {
                    this.selected.all();
                    cx.notify();
                });
            })
            .shortcut("Ctrl+A"),
        ];
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx));
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, window, cx| {
            this.menu = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }
}

/// `el`, which holds the text and what scrolls it: a press in it selects.
pub fn area(selection: &Entity<TextSelection>, el: Div, cx: &mut App) -> Div {
    // (each part says anew where it is)
    let menu = {
        let s = selection.read(cx);
        s.drawn.borrow_mut().clear();
        s.menu.as_ref().map(|(menu, at, _)| (menu.clone(), *at))
    };
    let (left, right, held) = (selection.clone(), selection.clone(), selection.clone());
    // (a drag goes on outside of it)
    let follow = canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            if held.read(cx).held.is_none() {
                return;
            }
            let this = held.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase.bubble() {
                    this.update(cx, |s, cx| match e.pressed_button {
                        Some(MouseButton::Left) => s.moved(e.position, cx),
                        _ => (s.held, s.pulled) = (None, None),
                    });
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase.capture() {
                    held.update(cx, |s, _| (s.held, s.pulled) = (None, None));
                }
            });
        },
    );
    el.on_mouse_down(MouseButton::Left, move |e, window, cx| left.update(cx, |s, cx| s.press(e, window, cx)))
        .on_mouse_down(MouseButton::Right, move |e, window, cx| {
            right.update(cx, |s, cx| {
                window.focus(&s.focus.clone(), cx);
                s.open_menu(e.position, window, cx)
            })
        })
        .child(follow.absolute().size_0())
        .when_some(menu, |d, (menu, at)| {
            d.child(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu)).priority(1))
        })
}

/// What of `r` is not in `cut`.
fn without(r: &Range<usize>, cut: &Range<usize>) -> [Range<usize>; 2] {
    [r.start..r.end.min(cut.start).max(r.start), r.start.max(cut.end).min(r.end)..r.end]
}

/// Part `part` of row `row`: `spans` as one text (an empty one is as high as a line).
pub fn rich_text(selection: &Entity<TextSelection>, row: usize, part: usize, spans: &[Span], cx: &App) -> AnyElement {
    let c = *Theme::colors(cx);
    let (selected, drawn) = {
        let s = selection.read(cx);
        (s.selected.range(row, part).unwrap_or(0..0), s.drawn.clone())
    };
    let (mut text, mut marks, mut grounds, mut fixed) = (String::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut linked, mut to) = (Vec::new(), Vec::new());
    for s in spans {
        let at = text.len();
        text.push_str(&s.text);
        let range = at..text.len();
        if s.bold || s.link.is_some() {
            let line = UnderlineStyle { thickness: px(1.), color: Some(c.primary), wavy: false };
            marks.push((
                range.clone(),
                HighlightStyle {
                    font_weight: s.bold.then_some(FontWeight::BOLD),
                    color: s.link.is_some().then_some(c.primary),
                    underline: s.link.is_some().then_some(line),
                    ..Default::default()
                },
            ));
        }
        if s.code {
            let ground = HighlightStyle { background_color: Some(c.surface_container_highest), ..Default::default() };
            grounds.extend(without(&range, &selected).map(|r| (r, ground)));
            fixed.push((range.clone(), Look::get(cx).mono()));
        }
        if let Some(link) = &s.link {
            linked.push(range);
            to.push(link.clone());
        }
    }
    // (as the text fields')
    let ground = HighlightStyle { background_color: Some(c.primary.opacity(0.3)), ..Default::default() };
    grounds.push((selected, ground));
    let empty = text.is_empty();
    let text = StyledText::new(if empty { " ".into() } else { text })
        .with_highlights(combine_highlights(marks, grounds).collect::<Vec<_>>())
        .with_font_family_overrides(fixed);
    let layout = text.layout().clone();
    let el = if linked.is_empty() {
        text.into_any_element()
    } else {
        let selection = selection.clone();
        let open = move |i: usize, _: &mut Window, cx: &mut App| {
            // (the end of a drag is no click)
            if selection.read(cx).selected.is_empty() {
                cx.open_url(&to[i])
            }
        };
        InteractiveText::new(SharedString::from(format!("text-{row}-{part}")), text)
            .on_click(linked, open)
            .into_any_element()
    };
    let here = canvas(move |_, _, _| drawn.borrow_mut().insert((row, part), layout), |_, _, _, _| ());
    // (its letters are laid out by the time `here` is)
    div().relative().cursor_text().child(el).child(here.absolute().size_0()).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::without;

    #[test]
    fn a_ground_makes_room_for_the_selection() {
        assert_eq!(without(&(2..8), &(4..6)), [2..4, 6..8]);
        assert_eq!(without(&(2..8), &(0..0)), [2..2, 2..8]);
        assert_eq!(without(&(2..8), &(0..5)), [2..2, 5..8]);
        assert_eq!(without(&(2..8), &(5..20)), [2..5, 8..8]);
        assert_eq!(without(&(2..8), &(0..20)), [2..2, 8..8]);
        assert_eq!(without(&(2..8), &(9..12)), [2..8, 8..8]);
    }
}
