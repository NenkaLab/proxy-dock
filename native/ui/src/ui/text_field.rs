//! M3 Expressive text field (its frame is in `field`; the label moves up inside it) with IME input (Hangul composition is shown
//! underlined while composing). The editing rules are in `text_edit`; this file is the GPUI side: actions, the
//! platform input handler and painting the line. A secret is shown as dots, with an eye button that shows it. Based on GPUI's `examples/input.rs` (Apache-2.0, Zed Industries).

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, PaintQuad, Pixels, Point, Role, ShapedLine, SharedString, Style, TextRun, UTF16Selection,
    UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative, size,
};

use routedock_core::i18n::tr;

use super::{
    Icon, IconButton, StyledExt,
    edit_menu::{self, EditMenu, Edits},
    field::{self, FieldExt, Look},
};
use crate::{
    text_edit::EditState,
    theme::{Theme, typescale},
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
        KeyBinding::new(super::WORD_LEFT, WordLeft, ctx),
        KeyBinding::new(super::WORD_RIGHT, WordRight, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new(secondary!("a"), SelectAll, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new(secondary!("v"), Paste, ctx),
        KeyBinding::new(secondary!("c"), Copy, ctx),
        KeyBinding::new(secondary!("x"), Cut, ctx),
    ]);
}

/// The field's text changed (typed, pasted, cut, composed); not sent for `set_text`.
pub struct TextChanged(pub String);

impl gpui::EventEmitter<TextChanged> for TextField {}

pub struct TextField {
    focus: FocusHandle,
    label: SharedString,
    supporting: Option<SharedString>,
    /// in a search bar: no container or label of its own, its name shown while it is empty
    search: bool,
    /// at the end of a list row, which shows its name and its supporting text
    in_row: bool,
    /// read out with it, not shown (what a search found)
    says: Option<SharedString>,
    /// shown as dots, never copied out (a password); an eye button shows what it is
    secret: bool,
    /// the eye button was pressed: the secret is shown as it is, until it is pressed again or the field is gone from
    /// the window (its dialog closed, another page, the lock screen)
    revealed: bool,
    /// the supporting text says what is wrong (error colours)
    error: bool,
    edit: EditState,
    layout: Option<ShapedLine>,
    /// where the whole line is, what is out of the field too
    bounds: Option<Bounds<Pixels>>,
    /// how far the line is moved to the left, for the caret to be in the field
    scroll: Pixels,
    selecting: bool,
    menu: EditMenu,
}

impl TextField {
    pub fn new(label: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            label: label.into(),
            supporting: None,
            search: false,
            in_row: false,
            says: None,
            secret: false,
            revealed: false,
            error: false,
            edit: EditState::default(),
            layout: None,
            bounds: None,
            scroll: px(0.),
            selecting: false,
            menu: EditMenu::default(),
        }
    }

    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = Some(text.into());
        self
    }

    /// For a `SearchBar`, which is its container.
    pub fn search(mut self) -> Self {
        self.search = true;
        self
    }

    /// At the end of a list row: only the box, on a container that stands out from the row's.
    pub fn set_in_row(&mut self, in_row: bool) {
        self.in_row = in_row;
    }

    pub fn set_says(&mut self, says: Option<SharedString>) {
        self.says = says;
    }

    #[cfg(test)]
    pub fn selection(&self) -> &str {
        self.edit.selected_text()
    }

    pub fn text(&self) -> &str {
        &self.edit.text
    }

    /// Puts `text` in (the caret at its end); no `TextChanged`.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.edit.text != text {
            self.edit = EditState { text: text.into(), selected: text.len()..text.len(), ..Default::default() };
            // (taken away: what is typed next is another secret)
            self.revealed &= !text.is_empty();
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

    /// Shown as dots, with a button that shows it.
    pub fn set_secret(&mut self, secret: bool) {
        self.secret = secret;
        self.revealed &= secret;
    }

    /// A secret is dots again (the field is used for something else from now on).
    pub fn conceal(&mut self) {
        self.revealed = false;
    }

    #[cfg(test)]
    pub fn reveal(&mut self) {
        self.revealed = true;
    }

    /// It is shown as dots now.
    pub fn masked(&self) -> bool {
        self.secret && !self.revealed
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// an offset in the text -> where it is in what the field shows (dots for a secret)
    fn shown(&self, offset: usize) -> usize {
        if self.masked() { self.edit.masked_at(offset) } else { offset }
    }

    /// a place in what the field shows -> the offset in the text
    fn real(&self, offset: usize) -> usize {
        if self.masked() { self.edit.unmasked(offset) } else { offset }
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
        let i = self.index_at(e.position);
        // (a secret has no words to show; shown, it is taken the same way)
        let clicks = if self.secret && e.click_count == 2 { 3 } else { e.click_count };
        self.selecting = edit_menu::press(&mut self.edit, i, clicks, e.modifiers.shift);
        self.selection_changed(w, cx);
    }
    fn right_down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        w.focus(&self.focus, cx);
        let i = self.index_at(e.position);
        edit_menu::right_press(&mut self.edit, i);
        self.selection_changed(w, cx);
        self.open_menu(e.position, w, cx);
    }
    fn open_menu(&mut self, at: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let copies = !self.edit.selected.is_empty() && !self.secret;
        edit_menu::open(self, (copies, self.edit.text.is_empty()), at, w, cx);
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

impl Edits for TextField {
    fn menu(&mut self) -> &mut EditMenu {
        &mut self.menu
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
        // (one line: an Enter nobody took is not text)
        if matches!(text, "\n" | "\r" | "\r\n") {
            return;
        }
        let r = r16.map(|r| self.edit.range_from_utf16(&r));
        self.edit.replace(r, &text.replace(['\r', '\n'], " "));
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
            point(b.left() - self.scroll + line.x_for_index(self.shown(r.start)), b.top()),
            point(b.left() - self.scroll + line.x_for_index(self.shown(r.end)), b.bottom()),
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
        let look = Look { active: focused, error: self.error, disabled: false, in_row: self.in_row };
        let id = cx.entity_id();
        // (one made before the core told the language has its label in English still)
        let label = SharedString::from(tr(&self.label));
        let (search, labelled) = (self.search, !self.label.is_empty() && !self.search && !self.in_row);
        if self.secret {
            // (this is new whenever the field was not drawn the frame before)
            let here = window.use_keyed_state(SharedString::from(format!("tf-here-{id}")), cx, |_, _| false);
            if !here.read(cx) {
                here.update(cx, |here, _| *here = true);
                self.revealed = false;
            }
        }
        let eye = self.secret.then(|| {
            let (icon, does) = if self.revealed { ("visibility_off", tr("Hide")) } else { ("visibility", tr("Show")) };
            let name = if label.is_empty() { does } else { format!("{does}: {label}") };
            let button = IconButton::new(format!("tf-eye-{id}"), icon, name).on_click(cx.listener(|t, _, _, cx| {
                t.revealed = !t.revealed;
                cx.notify();
            }));
            field::end_button(button, look, &c)
        });
        let hint = (search && self.edit.text.is_empty())
            .then(|| div().absolute().inset_0().truncate().text_color(c.on_surface_variant).child(label.clone()));

        let input = div()
            .id(ElementId::Name(format!("tf-{id}").into()))
            .role(Role::TextInput)
            .aria_label(label.clone())
            // (a secret is not read out while it is dots)
            .aria_value(SharedString::from(if self.masked() { self.edit.masked() } else { self.edit.text.clone() }))
            .when_some(self.says.clone().or(self.supporting.clone()), |d, s| d.aria_description(s))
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
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, w, cx| {
                if edit_menu::asks(e) {
                    cx.stop_propagation();
                    let under = t.bounds.map_or(Point::default(), |b| b.bottom_left() + point(t.scroll, px(0.)));
                    t.open_menu(under, w, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|t, _, _, _| t.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|t, _, _, _| t.selecting = false))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .flex()
            .gap(px(field::PAD))
            .when(!search, |d| d.field(look, &c))
            .when(eye.is_some(), |d| d.pr(px(field::PAST_BUTTON)))
            .when(search, |d| d.relative().w_full().type_style(typescale::BODY_LARGE).text_color(c.on_surface))
            .children(hint)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    // (under its label)
                    .when(!search, |d| d.pt(if labelled { field::value_top() } else { field::middle() }))
                    .child(LineElement { field: cx.entity() }),
            )
            .when(self.error && !self.in_row, |d| {
                d.child(div().h_full().flex().items_center().child(Icon::new("warning").color(look.label(&c))))
            })
            // the label rests in the middle and moves to the top for what is entered
            .when(labelled, |d| {
                let id = ElementId::Name(format!("tf-label-{id}").into());
                let label = field::label(id, label, look.label(&c), floating);
                // (it has the field's `PAD` at its end as well)
                let end = if eye.is_some() { field::PAST_BUTTON - field::PAD } else { 0. };
                d.child(div().absolute().top_0().bottom_0().left_0().right(px(end)).child(label))
            });

        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .w_full()
            .child(div().relative().w_full().child(input).children(eye))
            .when_some(self.supporting.clone().filter(|_| !self.in_row), |d, s| {
                d.child(
                    div()
                        .px(px(field::PAD))
                        .type_style(typescale::BODY_SMALL)
                        .figures()
                        .text_color(look.supporting(&c))
                        .child(s),
                )
            })
            .children(self.menu.layer())
    }
}

/// How far a line `long` is moved to the left in a field `wide`, now moved by `was`, for the caret at `caret` to be
/// in it: no more than it has to, and with nothing empty after its end.
fn scrolled(was: Pixels, caret: Pixels, wide: Pixels, long: Pixels) -> Pixels {
    let wide = wide - CARET;
    was.min(caret).max(caret - wide).min(long - wide).max(px(0.))
}

const CARET: Pixels = px(2.);

/// Paints the text line, selection, IME underline and caret, and registers the platform input handler.
struct LineElement {
    field: Entity<TextField>,
}

struct Prepaint {
    scroll: Pixels,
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
        let text: SharedString = if f.masked() { edit.masked().into() } else { edit.text.clone().into() };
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
        // (at rest it is seen from its start)
        let scroll = match f.focus.is_focused(window) {
            true => scrolled(f.scroll, line.x_for_index(f.shown(edit.caret())), bounds.size.width, line.width),
            false => px(0.),
        };
        let x = |i| bounds.left() - scroll + line.x_for_index(f.shown(i));
        let (selection, caret) = if edit.selected.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(point(x(edit.caret()), bounds.top()), size(CARET, bounds.size.height)),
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
        Prepaint { scroll, line: Some(line), caret, selection }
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
        let Some(line) = pre.line.take() else { return };
        // the whole line; no more of it is painted than is in the field
        let mut all = bounds;
        all.origin.x -= pre.scroll;
        all.size.width = all.size.width.max(line.width) + pre.scroll;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(s) = pre.selection.take() {
                window.paint_quad(s);
            }
            let _ = line.paint(all.origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
            if focus.is_focused(window)
                && let Some(caret) = pre.caret.take()
            {
                window.paint_quad(caret);
            }
        });
        self.field.update(cx, |f, _| {
            f.layout = Some(line);
            f.bounds = Some(all);
            f.scroll = pre.scroll;
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext};

    use super::*;

    struct Host {
        field: Entity<TextField>,
        /// (the lock screen is over the window: nothing of it is drawn)
        locked: bool,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .on_action(|_: &crate::FocusNext, window, cx| window.focus_next(cx))
                .w(px(400.))
                .when(!self.locked, |d| d.child(self.field.clone()))
        }
    }

    fn secret(cx: &mut TestAppContext) -> (Entity<Host>, Entity<TextField>, VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::build(Default::default(), gpui::WindowAppearance::Dark));
            cx.set_reduce_motion(true);
            bind_keys(cx);
            cx.bind_keys([KeyBinding::new("tab", crate::FocusNext, None)]);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            let field = cx.new(|cx| {
                let mut f = TextField::new("Password", cx);
                f.set_secret(true);
                f.set_text("made up", cx);
                f
            });
            Host { field, locked: false }
        });
        let field = host.read_with(cx, |h, _| h.field.clone());
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.run_until_parked();
        (host, field, cx.clone())
    }

    /// presses the eye
    fn eye(cx: &mut VisualTestContext) {
        cx.simulate_click(point(px(400. - field::PAD - 12.), px(28.)), Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_eye_shows_a_secret_and_changes_nothing_else(cx: &mut TestAppContext) {
        let (_, f, mut cx) = secret(cx);
        cx.simulate_keystrokes("home right shift-right shift-right");
        let edit = |cx: &VisualTestContext| {
            f.read_with(cx, |f, _| (f.edit.text.clone(), f.edit.selected.clone(), f.edit.reversed))
        };
        let was = edit(&cx);
        assert_eq!((was.1.clone(), f.read_with(&cx, |f, _| f.masked())), (1..3, true));
        for masked in [false, true, false] {
            eye(&mut cx);
            assert_eq!((edit(&cx), f.read_with(&cx, |f, _| f.masked())), (was.clone(), masked));
            // (what is typed next still goes in the field)
            cx.update(|window, cx| assert!(f.read(cx).is_focused(window)));
        }
        // shown, it is not copied out either, and what is pasted takes the place of what is selected
        cx.write_to_clipboard(ClipboardItem::new_string("é1".into()));
        cx.simulate_keystrokes("secondary-c secondary-x secondary-v");
        assert_eq!(edit(&cx), ("mé1e up".into(), 4..4, false));
    }

    #[gpui::test]
    fn the_keyboard_comes_to_the_eye_after_the_field(cx: &mut TestAppContext) {
        let (_, f, mut cx) = secret(cx);
        for (keys, masked) in [("tab space", false), ("enter", true)] {
            cx.simulate_keystrokes(keys);
            for key in ["space", "enter"] {
                let keystroke = gpui::Keystroke::parse(key).unwrap();
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
            }
            cx.run_until_parked();
            assert_eq!(f.read_with(&cx, |f, _| (f.masked(), f.text().to_string())), (masked, "made up".into()));
        }
    }

    #[gpui::test]
    fn a_secret_is_dots_again_once_it_was_away(cx: &mut TestAppContext) {
        let (host, f, mut cx) = secret(cx);
        let masked = |cx: &VisualTestContext| f.read_with(cx, |f, _| f.masked());
        let lock = |locked: bool, cx: &mut VisualTestContext| {
            host.update(cx, |h, cx| {
                h.locked = locked;
                cx.notify();
            });
            cx.run_until_parked();
        };
        eye(&mut cx);
        // (drawn again: still shown)
        lock(false, &mut cx);
        assert!(!masked(&cx));
        lock(true, &mut cx);
        lock(false, &mut cx);
        assert!(masked(&cx));
        // what was typed was taken away: the next is dots
        eye(&mut cx);
        f.update(&mut cx, |f, cx| f.set_text("", cx));
        assert!(masked(&cx));
    }

    #[test]
    fn a_long_line_moves_with_its_caret() {
        let at = |was: f32, caret: f32, long: f32| f32::from(scrolled(px(was), px(caret), px(102.), px(long)));
        // room for all of it
        assert_eq!(at(0., 80., 80.), 0.);
        // on to its end, back inside what is seen, back to its start
        assert_eq!(at(0., 300., 300.), 200.);
        assert_eq!(at(200., 250., 300.), 200.);
        assert_eq!(at(200., 150., 300.), 150.);
        assert_eq!(at(150., 0., 300.), 0.);
        // its end was deleted: no empty room after it
        assert_eq!(at(200., 220., 220.), 120.);
        assert_eq!(at(120., 50., 50.), 0.);
    }
}
