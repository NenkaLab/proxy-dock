//! A bare multi-line text input (no outline or label: the surface around it, such as a canvas note, styles it).
//! The text wraps to the width it gets and grows downwards; Enter starts a new line. IME input works as in
//! `TextField` (the composing text underlined), on the same editing model (`text_edit`). It reads its font from
//! the text style around it, so a caller sets the size (a note scales it with the canvas's zoom).

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, PaintQuad, Pixels, Point, Role, SharedString, Size, Style, TextRun, UTF16Selection, UnderlineStyle,
    Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, size,
};

use super::edit_menu::{self, EditMenu, Edits};
use super::text_field::{
    Backspace, Copy, Cut, Delete, Left, Paste, Right, SelectAll, SelectLeft, SelectRight, TextChanged, WordLeft,
    WordRight,
};
use crate::{text_edit::EditState, theme::Theme};

actions!(text_area, [Newline, Up, Down, SelectUp, SelectDown, LineStart, LineEnd]);

const CONTEXT: &str = "TextArea";

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new(super::WORD_LEFT, WordLeft, ctx),
        KeyBinding::new(super::WORD_RIGHT, WordRight, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new(secondary!("a"), SelectAll, ctx),
        KeyBinding::new(secondary!("v"), Paste, ctx),
        KeyBinding::new(secondary!("c"), Copy, ctx),
        KeyBinding::new(secondary!("x"), Cut, ctx),
        KeyBinding::new("enter", Newline, ctx),
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("home", LineStart, ctx),
        KeyBinding::new("end", LineEnd, ctx),
    ]);
}

impl gpui::EventEmitter<TextChanged> for TextArea {}

/// A shaped line (paragraph) of the text: where it starts in the text, how far down it is, its layout.
struct Para {
    start: usize,
    y: Pixels,
    line: WrappedLine,
}

pub struct TextArea {
    focus: FocusHandle,
    placeholder: SharedString,
    label: SharedString,
    edit: EditState,
    paras: Vec<Para>,
    origin: Option<Point<Pixels>>,
    line_height: Pixels,
    selecting: bool,
    menu: EditMenu,
    /// the column kept while moving up and down
    goal_x: Option<Pixels>,
}

impl TextArea {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            placeholder: SharedString::default(),
            label: SharedString::default(),
            edit: EditState::default(),
            paras: Vec::new(),
            origin: None,
            line_height: px(20.),
            selecting: false,
            menu: EditMenu::default(),
            goal_x: None,
        }
    }

    /// The faint text shown while it is empty.
    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// What a screen reader calls it.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = text.into();
        self
    }

    pub fn text(&self) -> &str {
        &self.edit.text
    }

    /// Puts `text` in (the caret at its end); no `TextChanged`.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.edit.text != text {
            self.edit = EditState { text: text.into(), selected: text.len()..text.len(), ..Default::default() };
            cx.notify();
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        window.notify_text_input_changed(&self.focus);
        cx.emit(TextChanged(self.edit.text.clone()));
        cx.notify();
    }

    fn moved(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    // ---- where things are (local to the text's top-left corner) ----

    /// the top-left corner of the character at `offset`
    fn pos(&self, offset: usize) -> Point<Pixels> {
        Probe { paras: &self.paras, lh: self.line_height }.pos(offset)
    }

    /// the offset nearest to a local point
    fn index_at_local(&self, at: Point<Pixels>) -> usize {
        let lh = self.line_height;
        let p = self.paras.iter().find(|p| at.y < p.y + p.line.size(lh).height).or(self.paras.last());
        let Some(p) = p else { return 0 };
        let local = point(at.x.max(px(0.)), (at.y - p.y).clamp(px(0.), p.line.size(lh).height - px(1.)));
        let i = match p.line.closest_index_for_position(local, lh) {
            Ok(i) | Err(i) => i,
        };
        (p.start + i).min(self.edit.text.len())
    }

    fn index_at(&self, window_point: Point<Pixels>) -> usize {
        match self.origin {
            Some(o) => self.index_at_local(window_point - o),
            None => 0,
        }
    }

    /// the offset a row up (`rows` -1) or down (1) from the caret, keeping the column
    fn vertical(&mut self, rows: f32) -> usize {
        let caret = self.edit.caret();
        let at = self.pos(caret);
        let x = *self.goal_x.get_or_insert(at.x);
        let y = at.y + self.line_height * (rows + 0.5);
        if y < px(0.) {
            return 0;
        }
        let bottom = self.paras.last().map_or(px(0.), |p| p.y + p.line.size(self.line_height).height);
        if y >= bottom {
            return self.edit.text.len();
        }
        self.index_at_local(point(x, y))
    }

    // ---- keys ----

    fn left(&mut self, _: &Left, w: &mut Window, cx: &mut Context<Self>) {
        let to = if self.edit.selected.is_empty() {
            self.edit.prev_boundary(self.edit.caret())
        } else {
            self.edit.selected.start
        };
        self.edit.move_to(to);
        self.moved(w, cx);
    }
    fn right(&mut self, _: &Right, w: &mut Window, cx: &mut Context<Self>) {
        let to = if self.edit.selected.is_empty() {
            self.edit.next_boundary(self.edit.caret())
        } else {
            self.edit.selected.end
        };
        self.edit.move_to(to);
        self.moved(w, cx);
    }
    fn word_left(&mut self, _: &WordLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.prev_word(self.edit.caret()));
        self.moved(w, cx);
    }
    fn word_right(&mut self, _: &WordRight, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.next_word(self.edit.caret()));
        self.moved(w, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.select_to(self.edit.prev_boundary(self.edit.caret()));
        self.moved(w, cx);
    }
    fn select_right(&mut self, _: &SelectRight, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.select_to(self.edit.next_boundary(self.edit.caret()));
        self.moved(w, cx);
    }
    fn select_all(&mut self, _: &SelectAll, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.select_all();
        self.moved(w, cx);
    }
    fn line_start(&mut self, _: &LineStart, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.line_start(self.edit.caret()));
        self.moved(w, cx);
    }
    fn line_end(&mut self, _: &LineEnd, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.line_end(self.edit.caret()));
        self.moved(w, cx);
    }
    fn up(&mut self, _: &Up, w: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(-1.0);
        self.edit.move_to(to);
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn down(&mut self, _: &Down, w: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(1.0);
        self.edit.move_to(to);
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn select_up(&mut self, _: &SelectUp, w: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(-1.0);
        self.edit.select_to(to);
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn select_down(&mut self, _: &SelectDown, w: &mut Window, cx: &mut Context<Self>) {
        let to = self.vertical(1.0);
        self.edit.select_to(to);
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn newline(&mut self, _: &Newline, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.replace(None, "\n");
        self.changed(w, cx);
    }
    fn backspace(&mut self, _: &Backspace, w: &mut Window, cx: &mut Context<Self>) {
        if self.edit.selected.is_empty() {
            let prev = self.edit.prev_boundary(self.edit.caret());
            self.edit.select_to(prev);
        }
        self.edit.replace(None, "");
        self.changed(w, cx);
    }
    fn delete(&mut self, _: &Delete, w: &mut Window, cx: &mut Context<Self>) {
        if self.edit.selected.is_empty() {
            let next = self.edit.next_boundary(self.edit.caret());
            self.edit.select_to(next);
        }
        self.edit.replace(None, "");
        self.changed(w, cx);
    }
    fn paste(&mut self, _: &Paste, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.edit.replace(None, &text.replace("\r\n", "\n").replace('\r', "\n"));
            self.changed(w, cx);
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.edit.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.edit.selected_text().to_string()));
        }
    }
    fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if !self.edit.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.edit.selected_text().to_string()));
            self.edit.replace(None, "");
            self.changed(w, cx);
        }
    }

    // ---- the pointer ----

    fn mouse_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let i = self.index_at(e.position);
        self.selecting = edit_menu::press(&mut self.edit, i, e.click_count, e.modifiers.shift);
        self.moved(w, cx);
    }
    fn right_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        w.focus(&self.focus, cx);
        let i = self.index_at(e.position);
        edit_menu::right_press(&mut self.edit, i);
        self.moved(w, cx);
        self.open_menu(e.position, w, cx);
    }
    fn open_menu(&mut self, at: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let copies = !self.edit.selected.is_empty();
        edit_menu::open(self, (copies, self.edit.text.is_empty()), at, w, cx);
    }
    fn mouse_move(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.edit.select_to(self.index_at(e.position));
            self.moved(w, cx);
        }
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Edits for TextArea {
    fn menu(&mut self) -> &mut EditMenu {
        &mut self.menu
    }
}

impl EntityInputHandler for TextArea {
    fn text_for_range(
        &mut self,
        r16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.edit.range_from_utf16(&r16);
        actual.replace(self.edit.range_to_utf16(&r));
        Some(self.edit.text[r].to_string())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.edit.range_to_utf16(&self.edit.selected), reversed: self.edit.reversed })
    }
    fn set_selected_text_range(&mut self, r16: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.selected = self.edit.range_from_utf16(&r16);
        self.edit.reversed = false;
        self.moved(w, cx);
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.edit.offset_to_utf16(self.edit.text.len()))
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.edit.marked.as_ref().map(|r| self.edit.range_to_utf16(r))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.marked = None;
        self.changed(w, cx);
    }
    fn replace_text_in_range(&mut self, r16: Option<Range<usize>>, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        let r = r16.map(|r| self.edit.range_from_utf16(&r));
        self.edit.replace(r, text);
        self.changed(w, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r16: Option<Range<usize>>,
        text: &str,
        sel16: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = r16.map(|r| self.edit.range_from_utf16(&r));
        self.edit.replace_and_mark(r, text, sel16);
        self.changed(w, cx);
    }
    fn bounds_for_range(
        &mut self,
        r16: Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.edit.range_from_utf16(&r16);
        let (a, z) = (self.pos(r.start), self.pos(r.end));
        let z = if z.y > a.y { point(a.x + px(1.), a.y) } else { z };
        Some(Bounds::from_corners(b.origin + a, b.origin + point(z.x, z.y + self.line_height)))
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let i = self.index_at(p);
        Some(self.edit.offset_to_utf16(i))
    }
}

impl Render for TextArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.edit.text.is_empty() && self.edit.marked.is_none();
        let id = cx.entity_id();
        div()
            .id(ElementId::Name(format!("ta-{id}").into()))
            .role(Role::MultilineTextInput)
            .aria_label(if self.label.is_empty() { self.placeholder.clone() } else { self.label.clone() })
            .aria_value(SharedString::from(self.edit.text.clone()))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, w, cx| {
                if edit_menu::asks(e) {
                    cx.stop_propagation();
                    let under = t.pos(t.edit.caret()) + point(px(0.), t.line_height);
                    t.open_menu(t.origin.unwrap_or_default() + under, w, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, _| t.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|t, _, _, _| t.selecting = false))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .relative()
            .w_full()
            .child(AreaElement { area: cx.entity() })
            .children(self.menu.layer())
            // (the hint while empty and not typed into)
            .when(empty && !self.focus.is_focused(window) && !self.placeholder.is_empty(), |d| {
                d.child(div().absolute().top_0().left_0().opacity(0.6).child(self.placeholder.clone()))
            })
    }
}

/// The text shaped to `width`, one entry per line (paragraph); the IME's composing text underlined.
fn shape(area: &TextArea, width: Option<Pixels>, window: &Window) -> Vec<Para> {
    let style = window.text_style();
    let text: SharedString = area.edit.text.clone().into();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs: Vec<TextRun> = match &area.edit.marked {
        Some(m) => [
            TextRun { len: m.start, ..run.clone() },
            TextRun {
                len: m.end - m.start,
                underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.), wavy: false }),
                ..run.clone()
            },
            TextRun { len: text.len() - m.end, ..run },
        ]
        .into_iter()
        .filter(|r| r.len > 0)
        .collect(),
        None => vec![run],
    };
    let font_size = style.font_size.to_pixels(window.rem_size());
    let lh = window.line_height();
    let lines = window.text_system().shape_text(text, font_size, &runs, width, None).unwrap_or_default();
    let (mut start, mut y) = (0, px(0.));
    lines
        .into_iter()
        .map(|line| {
            let p = Para { start, y, line };
            start += p.line.len() + 1;
            y += p.line.size(lh).height.max(lh);
            p
        })
        .collect()
}

fn height(paras: &[Para], lh: Pixels) -> Pixels {
    paras.last().map_or(lh, |p| p.y + p.line.size(lh).height.max(lh))
}

/// Paints the lines, the selection, the caret, and registers the platform input handler.
struct AreaElement {
    area: Entity<TextArea>,
}

struct Prepaint {
    paras: Vec<Para>,
    selection: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
}

impl Element for AreaElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let area = self.area.clone();
        // (its height: the text wrapped to the width it is given)
        let id = window.request_measured_layout(style, move |known: Size<Option<Pixels>>, avail, window, cx| {
            let width = known.width.or(match avail.width {
                AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let a = area.read(cx);
            let paras = shape(a, width, window);
            size(width.unwrap_or(px(0.)), height(&paras, window.line_height()))
        });
        let _ = cx;
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let c = *Theme::colors(cx);
        let lh = window.line_height();
        let paras = shape(self.area.read(cx), Some(bounds.size.width), window);
        let (sel, caret_at) = self.area.update(cx, |a, _| {
            a.line_height = lh;
            (a.edit.selected.clone(), a.edit.caret())
        });
        let probe = Probe { paras: &paras, lh };
        let o = bounds.origin;
        let mut selection = Vec::new();
        if !sel.is_empty() {
            let (a, z) = (probe.pos(sel.start), probe.pos(sel.end));
            let rows = ((z.y - a.y) / lh).round() as i32;
            let right = bounds.size.width;
            for r in 0..=rows {
                let y = a.y + lh * r as f32;
                let x0 = if r == 0 { a.x } else { px(0.) };
                let x1 = if r == rows { z.x } else { right };
                if x1 > x0 {
                    selection.push(fill(
                        Bounds::from_corners(o + point(x0, y), o + point(x1, y + lh)),
                        c.primary.opacity(0.3),
                    ));
                }
            }
        }
        let at = probe.pos(caret_at);
        let caret = sel.is_empty().then(|| fill(Bounds::new(o + at, size(px(2.), lh)), c.primary));
        Prepaint { paras, selection, caret }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pre: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.area.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.area.clone()), cx);
        for s in pre.selection.drain(..) {
            window.paint_quad(s);
        }
        let lh = window.line_height();
        for p in &pre.paras {
            let _ =
                p.line.paint(bounds.origin + point(px(0.), p.y), lh, gpui::TextAlign::Left, Some(bounds), window, cx);
        }
        if focus.is_focused(window)
            && let Some(caret) = pre.caret.take()
        {
            window.paint_quad(caret);
        }
        let paras = std::mem::take(&mut pre.paras);
        self.area.update(cx, |a, _| {
            a.paras = paras;
            a.origin = Some(bounds.origin);
        });
    }
}

/// Positions in shaped lines (the area's own, or ones just shaped and not yet stored).
struct Probe<'a> {
    paras: &'a [Para],
    lh: Pixels,
}

impl Probe<'_> {
    fn pos(&self, offset: usize) -> Point<Pixels> {
        let Some(p) = self.paras.iter().rev().find(|p| p.start <= offset).or(self.paras.first()) else {
            return point(px(0.), px(0.));
        };
        let i = offset.saturating_sub(p.start).min(p.line.len());
        let at = p.line.position_for_index(i, self.lh).unwrap_or_default();
        point(at.x, p.y + at.y)
    }
}
