//! M3 outlined text field (56 high, 4px corners, floating label) with IME input (Hangul composition is shown
//! underlined while composing). The editing rules are in `text_edit`; this file is the GPUI side: actions, the
//! platform input handler and painting the line. Based on GPUI's `examples/input.rs` (Apache-2.0, Zed Industries).

use std::ops::Range;

use gpui::{
    AnimationExt as _, AnimationPhase, App, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, Pixels, Point, Role, ShapedLine, SharedString,
    SpringAnimation, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px,
    relative, size,
};

use super::{StyledExt, lerp_px};
use crate::{
    text_edit::EditState,
    theme::{Theme, motion, shape, typescale},
};

actions!(
    text_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy
    ]
);

const CONTEXT: &str = "TextField";

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("ctrl-left", WordLeft, ctx),
        KeyBinding::new("ctrl-right", WordRight, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("ctrl-c", Copy, ctx),
        KeyBinding::new("ctrl-x", Cut, ctx),
    ]);
}

/// The field's text changed (typed, pasted, cut, composed); not sent for `set_text`.
pub struct TextChanged(pub String);

impl gpui::EventEmitter<TextChanged> for TextField {}

pub struct TextField {
    focus: FocusHandle,
    label: SharedString,
    supporting: Option<SharedString>,
    /// shown as dots, never copied out (a password)
    secret: bool,
    /// the supporting text says what is wrong (error colours)
    error: bool,
    edit: EditState,
    layout: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    selecting: bool,
    /// the colour behind the field (the floating label cuts the outline with it); None: the surface
    behind: Option<gpui::Hsla>,
}

impl TextField {
    pub fn new(label: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            label: label.into(),
            supporting: None,
            secret: false,
            error: false,
            edit: EditState::default(),
            layout: None,
            bounds: None,
            selecting: false,
            behind: None,
        }
    }

    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = Some(text.into());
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

    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = label.into();
    }

    /// The text under the field (None: none); `error` shows it as what is wrong.
    pub fn set_supporting(&mut self, text: Option<SharedString>, error: bool) {
        self.supporting = text;
        self.error = error;
    }

    /// The field sits on `color` (a sheet's container), not the window's surface.
    pub fn set_behind(&mut self, color: gpui::Hsla) {
        self.behind = Some(color);
    }

    pub fn set_secret(&mut self, secret: bool) {
        self.secret = secret;
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// an offset in the text -> where it is in what the field shows (dots for a secret)
    fn shown(&self, offset: usize) -> usize {
        if self.secret { self.edit.masked_at(offset) } else { offset }
    }

    /// a place in what the field shows -> the offset in the text
    fn real(&self, offset: usize) -> usize {
        if self.secret { self.edit.unmasked(offset) } else { offset }
    }

    fn changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus);
        cx.emit(TextChanged(self.edit.text.clone()));
        cx.notify();
    }

    fn selection_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn left(&mut self, _: &Left, w: &mut Window, cx: &mut Context<Self>) {
        let to = if self.edit.selected.is_empty() {
            self.edit.prev_boundary(self.edit.caret())
        } else {
            self.edit.selected.start
        };
        self.edit.move_to(to);
        self.selection_changed(w, cx);
    }
    fn right(&mut self, _: &Right, w: &mut Window, cx: &mut Context<Self>) {
        let to = if self.edit.selected.is_empty() {
            self.edit.next_boundary(self.edit.caret())
        } else {
            self.edit.selected.end
        };
        self.edit.move_to(to);
        self.selection_changed(w, cx);
    }
    fn word_left(&mut self, _: &WordLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.prev_word(self.edit.caret()));
        self.selection_changed(w, cx);
    }
    fn word_right(&mut self, _: &WordRight, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.next_word(self.edit.caret()));
        self.selection_changed(w, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.select_to(self.edit.prev_boundary(self.edit.caret()));
        self.selection_changed(w, cx);
    }
    fn select_right(&mut self, _: &SelectRight, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.select_to(self.edit.next_boundary(self.edit.caret()));
        self.selection_changed(w, cx);
    }
    fn select_all(&mut self, _: &SelectAll, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.select_all();
        self.selection_changed(w, cx);
    }
    fn home(&mut self, _: &Home, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(0);
        self.selection_changed(w, cx);
    }
    fn end(&mut self, _: &End, w: &mut Window, cx: &mut Context<Self>) {
        self.edit.move_to(self.edit.text.len());
        self.selection_changed(w, cx);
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
            self.edit.replace(None, &text.replace(['\r', '\n'], " "));
            self.changed(w, cx);
        }
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.edit.selected.is_empty() && !self.secret {
            cx.write_to_clipboard(ClipboardItem::new_string(self.edit.selected_text().to_string()));
        }
    }
    fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if !self.edit.selected.is_empty() && !self.secret {
            cx.write_to_clipboard(ClipboardItem::new_string(self.edit.selected_text().to_string()));
            self.edit.replace(None, "");
            self.changed(w, cx);
        }
    }

    fn index_at(&self, p: Point<Pixels>) -> usize {
        match (&self.bounds, &self.layout) {
            (Some(b), Some(line)) if !self.edit.text.is_empty() => {
                if p.x < b.left() {
                    0
                } else {
                    self.real(line.closest_index_for_x(p.x - b.left()))
                }
            }
            _ => 0,
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.selecting = true;
        let i = self.index_at(e.position);
        if e.modifiers.shift {
            self.edit.select_to(i)
        } else {
            self.edit.move_to(i)
        }
        self.selection_changed(w, cx);
    }
    fn mouse_move(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.edit.select_to(self.index_at(e.position));
            self.selection_changed(w, cx);
        }
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TextField {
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
        self.selection_changed(w, cx);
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
        let line = self.layout.as_ref()?;
        let r = self.edit.range_from_utf16(&r16);
        Some(Bounds::from_corners(
            point(b.left() + line.x_for_index(self.shown(r.start)), b.top()),
            point(b.left() + line.x_for_index(self.shown(r.end)), b.bottom()),
        ))
    }
    fn selection_bounds_for_range(
        &mut self,
        r16: Range<usize>,
        b: Bounds<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(r16, b, w, cx).into_iter().collect()
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let local = self.bounds?.localize(&p)?;
        let i = self.real(self.layout.as_ref()?.closest_index_for_x(local.x));
        Some(self.edit.offset_to_utf16(i))
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let focused = self.focus.is_focused(window);
        let floating = focused || !self.edit.text.is_empty();
        let (border, border_w) = match (self.error, focused) {
            (true, _) => (c.error, px(if focused { 2. } else { 1. })),
            (false, true) => (c.primary, px(2.)),
            (false, false) => (c.outline, px(1.)),
        };
        let label_color = match (self.error, focused) {
            (true, _) => c.error,
            (false, true) => c.primary,
            (false, false) => c.on_surface_variant,
        };
        let bg = self.behind.unwrap_or(c.surface);
        let id = cx.entity_id();

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .w_full()
            .child(
                div()
                    .id(ElementId::Name(format!("tf-{id}").into()))
                    .role(Role::TextInput)
                    .aria_label(self.label.clone())
                    // (a secret is not read out)
                    .aria_value(SharedString::from(if self.secret {
                        self.edit.masked()
                    } else {
                        self.edit.text.clone()
                    }))
                    .key_context(CONTEXT)
                    .track_focus(&self.focus)
                    .tab_stop(true)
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
                    .on_action(cx.listener(Self::home))
                    .on_action(cx.listener(Self::end))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::cut))
                    .on_action(cx.listener(Self::copy))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, _| t.selecting = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|t, _, _, _| t.selecting = false))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .relative()
                    .h(px(56.))
                    .w_full()
                    .flex()
                    .items_center()
                    .px(px(16.))
                    .type_style(typescale::BODY_LARGE)
                    .text_color(c.on_surface)
                    // the outline is its own layer under the label (GPUI paints an element's own border over its
                    // children, so the floating label could not cut it)
                    .child(div().absolute().inset_0().rounded(shape::EXTRA_SMALL).border(border_w).border_color(border))
                    .child(LineElement { field: cx.entity() })
                    // the label rests in the field and floats onto the border, cutting it (surface behind)
                    .child(
                        div()
                            .absolute()
                            .px(px(4.))
                            .bg(if floating { bg } else { bg.opacity(0.0) })
                            .text_color(label_color)
                            .child(self.label.clone())
                            .with_spring(
                                ElementId::Name(format!("tf-label-{id}").into()),
                                SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if floating {
                                    1.0
                                } else {
                                    0.0
                                })),
                                move |d, p| {
                                    let t = p.0;
                                    d.left(lerp_px(px(12.), px(8.), t))
                                        .top(lerp_px(px(16.), px(-8.), t))
                                        .text_size(lerp_px(px(16.), px(12.), t))
                                        .line_height(lerp_px(px(24.), px(16.), t))
                                },
                            ),
                    ),
            )
            .when_some(self.supporting.clone(), |d, s| {
                d.child(
                    div()
                        .px(px(16.))
                        .type_style(typescale::BODY_SMALL)
                        .text_color(if self.error { c.error } else { c.on_surface_variant })
                        .child(s),
                )
            })
    }
}

/// Paints the text line, selection, IME underline and caret, and registers the platform input handler.
struct LineElement {
    field: Entity<TextField>,
}

struct Prepaint {
    line: Option<ShapedLine>,
    caret: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for LineElement {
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
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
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
        let f = self.field.read(cx);
        let edit = &f.edit;
        let style = window.text_style();
        let text: SharedString = if f.secret { edit.masked().into() } else { edit.text.clone().into() };
        let marked = edit.marked.clone().map(|m| f.shown(m.start)..f.shown(m.end));
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color: style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match &marked {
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
        let line = window.text_system().shape_line(text, font_size, &runs, None);
        let x = |i| bounds.left() + line.x_for_index(f.shown(i));
        let (selection, caret) = if edit.selected.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(point(x(edit.caret()), bounds.top()), size(px(2.), bounds.size.height)),
                    c.primary,
                )),
            )
        } else {
            let sel = Bounds::from_corners(
                point(x(edit.selected.start), bounds.top()),
                point(x(edit.selected.end), bounds.bottom()),
            );
            (Some(fill(sel, c.primary.opacity(0.3))), None)
        };
        Prepaint { line: Some(line), caret, selection }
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
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.field.clone()), cx);
        if let Some(s) = pre.selection.take() {
            window.paint_quad(s);
        }
        let Some(line) = pre.line.take() else { return };
        let _ = line.paint(bounds.origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
        if focus.is_focused(window)
            && let Some(caret) = pre.caret.take()
        {
            window.paint_quad(caret);
        }
        self.field.update(cx, |f, _| {
            f.layout = Some(line);
            f.bounds = Some(bounds);
        });
    }
}
