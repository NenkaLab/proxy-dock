//! A context menu at desktop size (rows 28 px, 12 px text: the size the user chose from a browser's menu), in M3
//! Expressive's shape: rounded rows on a surface-container, separators as gaps that split it into groups (each
//! its own rounded segment, the corners where they meet tighter), the checked row in tertiary-container, a state
//! layer on the row under the pointer or the keyboard. It unfolds downwards from where it opens and folds away as
//! it closes (`motion::unfold`). Items can carry an icon, a shortcut, a check, a danger tone, or a submenu (one
//! level, which opens beside its row and flips to the other side when it would not fit).
//!
//! Keyboard: Up / Down move (skipping separators and disabled items), Right or Enter opens a submenu, Left
//! closes it, Enter runs, Esc closes. The owner shows it with `deferred(anchored().position(p).child(menu))`
//! and drops it on `MenuDismissed`.
//!
//! Screen readers: the highlighted row is reported as the focused one, so each is read as the keys reach it; a
//! menu opened by the keyboard starts on its first row. GPUI only honours that for a row inside the element that
//! holds the focus, and a submenu is drawn apart from its menu: the focus moves into it with the keys.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use gpui::{
    Anchor, App, Bounds, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, KeyBinding,
    ParentElement, Pixels, Render, Role, SharedString, Styled, Toggled, Window, actions, anchored, canvas, deferred,
    div, prelude::*, px,
};

use super::{Icon, elevation};
use crate::theme::{Theme, state};

actions!(menu, [MenuUp, MenuDown, MenuConfirm, MenuCancel, MenuOpenSub, MenuCloseSub]);

pub fn bind_keys(cx: &mut App) {
    let c = Some("Menu");
    cx.bind_keys([
        KeyBinding::new("up", MenuUp, c),
        KeyBinding::new("down", MenuDown, c),
        KeyBinding::new("enter", MenuConfirm, c),
        KeyBinding::new("space", MenuConfirm, c),
        KeyBinding::new("escape", MenuCancel, c),
        KeyBinding::new("right", MenuOpenSub, c),
        KeyBinding::new("left", MenuCloseSub, c),
    ]);
}

const ROW: f32 = 28.0;
const TEXT: f32 = 12.0;
/// a menu's (or its outer groups') corners, and the tighter ones where two groups meet
const CORNER: f32 = 12.0;
const JOIN: f32 = 4.0;
/// a row's corners, and the gap that splits groups
const ROW_CORNER: f32 = 8.0;
const GAP: f32 = 2.0;
const PAD: f32 = 4.0;
const MIN_W: f32 = 200.0;

pub type MenuAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub enum MenuEntry {
    Item {
        label: SharedString,
        icon: Option<&'static str>,
        shortcut: Option<SharedString>,
        checked: Option<bool>,
        /// a colour dot in the leading column (a colour to pick)
        swatch: Option<Hsla>,
        disabled: bool,
        danger: bool,
        action: MenuAction,
    },
    Submenu {
        label: SharedString,
        icon: Option<&'static str>,
        items: Vec<MenuEntry>,
    },
    Separator,
}

impl MenuEntry {
    pub fn item(label: impl Into<SharedString>, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::Item {
            label: label.into(),
            icon: None,
            shortcut: None,
            checked: None,
            swatch: None,
            disabled: false,
            danger: false,
            action: Rc::new(action),
        }
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<MenuEntry>) -> Self {
        Self::Submenu { label: label.into(), icon: None, items }
    }

    pub fn icon(mut self, name: &'static str) -> Self {
        match &mut self {
            Self::Item { icon, .. } | Self::Submenu { icon, .. } => *icon = Some(name),
            Self::Separator => {}
        }
        self
    }

    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        if let Self::Item { shortcut, .. } = &mut self {
            *shortcut = Some(keys.into());
        }
        self
    }

    pub fn disabled(mut self, yes: bool) -> Self {
        if let Self::Item { disabled, .. } = &mut self {
            *disabled = yes;
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let Self::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    pub fn checked(mut self, on: bool) -> Self {
        if let Self::Item { checked, .. } = &mut self {
            *checked = Some(on);
        }
        self
    }

    /// A colour dot before the label (with the check over it when the item is also checked).
    pub fn swatch(mut self, color: Hsla) -> Self {
        if let Self::Item { swatch, .. } = &mut self {
            *swatch = Some(color);
        }
        self
    }

    fn selectable(&self) -> bool {
        match self {
            Self::Item { disabled, .. } => !disabled,
            Self::Submenu { items, .. } => !items.is_empty(),
            Self::Separator => false,
        }
    }
}

/// The groups a menu splits into at its separators: each a range of entries (separators left out; empty groups
/// dropped, so a separator at an end or two in a row make no empty segment). `separators[i]`: entry `i` is one.
pub fn groups(separators: &[bool]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, sep) in separators.iter().chain([&true]).enumerate() {
        if *sep {
            if i > start {
                out.push(start..i);
            }
            start = i + 1;
        }
    }
    out
}

/// The next row the keyboard lands on from `from` going `step` (±1), wrapping, skipping what cannot be chosen.
pub fn step(selectable: &[bool], from: Option<usize>, step: isize) -> Option<usize> {
    let n = selectable.len() as isize;
    if n == 0 || !selectable.iter().any(|s| *s) {
        return None;
    }
    let mut i = match from {
        Some(i) => i as isize,
        None if step > 0 => -1,
        None => n,
    };
    loop {
        i = (i + step).rem_euclid(n);
        if selectable[i as usize] {
            return Some(i as usize);
        }
    }
}

pub struct ContextMenu {
    entries: Vec<MenuEntry>,
    focus: FocusHandle,
    /// the open submenu's, while the keys are in it
    sub_focus: FocusHandle,
    /// a long menu (a choice's options) scrolls past this height, keeping the highlighted row in view
    max_height: Option<Pixels>,
    scroll: gpui::ScrollHandle,
    /// the highlighted row of the menu and, when a submenu is open, of it
    hi: Option<usize>,
    sub: Option<usize>,
    sub_hi: Option<usize>,
    /// where the rows with a submenu are, by index (so one opens beside its row at once)
    row_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// where the open submenu is (a press in it is not "outside")
    sub_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// at least this wide (a drop-down: its field's width)
    min_w: Pixels,
    /// it is folding away (it tells its owner once it has gone)
    closing: bool,
}

impl EventEmitter<DismissEvent> for ContextMenu {}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ContextMenu {
    pub fn new(entries: Vec<MenuEntry>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        // (after the press that opened it is done: the clicked view takes the focus on that press)
        let f = focus.clone();
        window.defer(cx, move |window, cx| window.focus(&f, cx));
        let hi = if window.last_input_was_keyboard() {
            step(&entries.iter().map(MenuEntry::selectable).collect::<Vec<_>>(), None, 1)
        } else {
            None
        };
        Self {
            entries,
            focus,
            sub_focus: cx.focus_handle(),
            max_height: None,
            scroll: gpui::ScrollHandle::new(),
            hi,
            sub: None,
            sub_hi: None,
            row_bounds: Rc::default(),
            sub_bounds: Rc::new(Cell::new(None)),
            min_w: px(MIN_W),
            closing: false,
        }
    }

    /// At least `width` wide (a drop-down under its field: the field's width).
    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_w = width.max(px(MIN_W));
        self
    }

    /// Scrolls past `height` (a long list of options).
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Starts with row `i` highlighted (a choice's current option), scrolled into view.
    pub fn highlight(mut self, i: usize) -> Self {
        if self.entries.get(i).is_some_and(MenuEntry::selectable) {
            self.hi = Some(i);
            self.scroll.scroll_to_item(i);
        }
        self
    }

    fn sub_entries(&self) -> &[MenuEntry] {
        match self.sub.and_then(|i| self.entries.get(i)) {
            Some(MenuEntry::Submenu { items, .. }) => items,
            _ => &[],
        }
    }

    /// Folds away, then tells the owner (who drops it).
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(super::motion::EXIT).await;
            let _ = this.update(cx, |_, cx| cx.emit(DismissEvent));
        })
        .detach();
    }

    fn run(&mut self, entry: &MenuEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if let MenuEntry::Item { action, disabled: false, .. } = entry {
            let action = action.clone();
            self.dismiss(cx);
            action(window, cx);
        }
    }

    fn open_sub(&mut self, i: usize, keyboard: bool, cx: &mut Context<Self>) {
        if matches!(self.entries.get(i), Some(MenuEntry::Submenu { .. })) {
            if self.sub != Some(i) {
                self.sub_bounds.set(None);
            }
            self.sub = Some(i);
            self.hi = Some(i);
            self.sub_hi = if keyboard {
                step(&self.sub_entries().iter().map(MenuEntry::selectable).collect::<Vec<_>>(), None, 1)
            } else {
                None
            };
            cx.notify();
        }
    }

    fn close_sub(&mut self, cx: &mut Context<Self>) {
        self.sub = None;
        self.sub_hi = None;
        self.sub_bounds.set(None);
        cx.notify();
    }

    /// The focus goes where the keys are: the submenu while a row of it is highlighted, else the menu.
    fn follow(&self, window: &mut Window, cx: &mut Context<Self>) {
        let to = if self.sub.is_some() && self.sub_hi.is_some() { &self.sub_focus } else { &self.focus };
        if !self.closing && !to.is_focused(window) {
            window.focus(to, cx);
        }
    }

    fn mv(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.sub.is_some() && self.sub_hi.is_some() {
            let s: Vec<bool> = self.sub_entries().iter().map(MenuEntry::selectable).collect();
            self.sub_hi = step(&s, self.sub_hi, by);
        } else {
            let s: Vec<bool> = self.entries.iter().map(MenuEntry::selectable).collect();
            self.hi = step(&s, self.hi, by);
            if let Some(i) = self.hi {
                self.scroll.scroll_to_item(i);
            }
            if self.sub.is_some() {
                self.close_sub(cx);
            }
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(_), Some(j)) = (self.sub, self.sub_hi) {
            if let Some(e) = self.sub_entries().get(j).cloned() {
                self.run(&e, window, cx);
            }
            return;
        }
        let Some(i) = self.hi else { return };
        match self.entries.get(i).cloned() {
            Some(MenuEntry::Submenu { .. }) => self.open_sub(i, true, cx),
            Some(e) => self.run(&e, window, cx),
            None => {}
        }
    }

    /// One row. `level` 0 = the menu, 1 = its submenu.
    fn row(&self, level: usize, i: usize, e: &MenuEntry, cx: &mut Context<Self>) -> gpui::AnyElement {
        let c = *Theme::colors(cx);
        if let MenuEntry::Separator = e {
            return div().h(px(1.)).my(px(4.)).bg(c.outline_variant).into_any_element();
        }
        let (label, icon, shortcut, checked, swatch, disabled, danger, has_sub) = match e {
            MenuEntry::Item { label, icon, shortcut, checked, swatch, disabled, danger, .. } => {
                (label.clone(), *icon, shortcut.clone(), *checked, *swatch, *disabled, *danger, false)
            }
            MenuEntry::Submenu { label, icon, items } => {
                (label.clone(), *icon, None, None, None, items.is_empty(), false, true)
            }
            MenuEntry::Separator => unreachable!(),
        };
        let hot = if level == 0 { self.hi == Some(i) } else { self.sub_hi == Some(i) };
        // (the chosen one: tertiary-container, as M3 Expressive marks a selected menu item)
        let chosen = checked == Some(true) && !danger;
        let fg = match (danger, chosen) {
            (true, _) => c.error,
            (_, true) => c.on_tertiary_container,
            _ => c.on_surface,
        };
        let alpha = if disabled { state::DISABLED_CONTENT } else { 1.0 };
        // (its place among the rows, separators not counted)
        let siblings = if level == 0 { &self.entries[..] } else { self.sub_entries() };
        let place = siblings.get(..i).map(|v| v.iter().filter(|e| !matches!(e, MenuEntry::Separator)).count());
        let entry = e.clone();
        let open_here = level == 0 && self.sub == Some(i);
        div()
            .id(SharedString::from(format!("menu-{level}-{i}")))
            .role(if checked.is_some() { Role::MenuItemCheckBox } else { Role::MenuItem })
            .aria_label(label.clone())
            .when_some(shortcut.clone(), |d, s| d.aria_keyshortcuts(s))
            .when_some(place, |d, n| d.aria_position_in_set(n))
            .when(hot, |d| d.aria_active_descendant())
            .when_some(checked, |d, on| d.aria_toggled(if on { Toggled::True } else { Toggled::False }))
            .when(has_sub, |d| d.aria_expanded(open_here))
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(ROW))
            .mx(px(PAD))
            .px(px(8.))
            .rounded(px(ROW_CORNER))
            .text_size(px(TEXT))
            .line_height(px(16.))
            .text_color(fg.opacity(alpha))
            .map(|d| match (chosen, (hot || open_here) && !disabled) {
                (true, true) => d.bg(super::layered(c.tertiary_container, fg, state::HOVER)),
                (true, false) => d.bg(c.tertiary_container),
                (false, true) => d.bg(c.on_surface.opacity(state::HOVER)),
                (false, false) => d,
            })
            // a leading column: the check, else the icon (kept even when empty so labels line up)
            .child(div().flex_none().size(px(16.)).map(|d| {
                if let Some(color) = swatch {
                    // the colour, ringed so a light one shows on the menu; checked: the check on it
                    let on = if color.l > 0.6 { gpui::black() } else { gpui::white() };
                    return d.flex().items_center().justify_center().child(
                        div()
                            .size(px(16.))
                            .rounded_full()
                            .bg(color.opacity(alpha))
                            .border_1()
                            .border_color(c.outline_variant)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(checked == Some(true), |d| d.child(Icon::new("check").size(px(12.)).color(on))),
                    );
                }
                match (checked, icon) {
                    (Some(true), _) => d.child(Icon::new("check").size(px(16.)).color(fg.opacity(alpha))),
                    // (the chosen one keeps its icon's place for the check)
                    (Some(false), _) => d,
                    (None, Some(name)) => d.child(
                        Icon::new(name)
                            .size(px(16.))
                            .color((if danger { c.error } else { c.on_surface_variant }).opacity(alpha)),
                    ),
                    (None, None) => d,
                }
            }))
            .child(div().flex_1().whitespace_nowrap().child(label))
            .when_some(shortcut, |d, s| {
                d.child(div().flex_none().pl(px(24.)).text_color(c.on_surface_variant.opacity(alpha)).child(s))
            })
            .when(has_sub, |d| {
                d.child(Icon::new("chevron_right").size(px(16.)).color(c.on_surface_variant.opacity(alpha)))
            })
            .when(!disabled, |d| {
                d.on_mouse_move(cx.listener(move |this, _, window, cx| {
                    if level == 0 {
                        if this.hi != Some(i) || this.sub_hi.is_some() {
                            this.hi = Some(i);
                            this.sub_hi = None;
                            if has_sub {
                                this.open_sub(i, false, cx);
                            } else if this.sub.is_some() {
                                this.close_sub(cx);
                            }
                            cx.notify();
                        }
                    } else if this.sub_hi != Some(i) {
                        this.sub_hi = Some(i);
                        cx.notify();
                    }
                    this.follow(window, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if has_sub {
                        this.open_sub(i, false, cx);
                    } else {
                        this.run(&entry, window, cx);
                    }
                }))
            })
            .when(has_sub && level == 0, |d| {
                let rb = self.row_bounds.clone();
                d.child(
                    canvas(
                        move |b, _, _| {
                            rb.borrow_mut().insert(i, b);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            })
            .into_any_element()
    }
}

/// A menu's surface (or one group of it): `top` / `bottom` say whether it is the menu's first / last group, which
/// get the full corners on that side; where groups meet the corners are tighter.
fn surface(c: &crate::theme::ColorRoles, min_w: Pixels, top: bool, bottom: bool) -> gpui::Div {
    let corner = |outer: bool| px(if outer { CORNER } else { JOIN });
    div()
        .flex()
        .flex_col()
        .min_w(min_w)
        .py(px(PAD))
        .rounded_tl(corner(top))
        .rounded_tr(corner(top))
        .rounded_bl(corner(bottom))
        .rounded_br(corner(bottom))
        .bg(c.surface_container)
        .shadow(elevation(c, 2))
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let entries = self.entries.clone();
        let mut rows: Vec<Option<gpui::AnyElement>> =
            entries.iter().enumerate().map(|(i, e)| Some(self.row(0, i, e, cx))).collect();
        // separators as gaps between groups; a long scrolling list (a choice's options) stays one surface, so
        // its rows stay the scroll's children
        let seps: Vec<bool> = entries.iter().map(|e| matches!(e, MenuEntry::Separator)).collect();
        let segments =
            if self.max_height.is_none() { groups(&seps) } else { std::iter::once(0..entries.len()).collect() };
        let sub = self.sub.and_then(|i| self.row_bounds.borrow().get(&i).copied()).map(|row| {
            let items: Vec<_> = self.sub_entries().to_vec();
            let rows: Vec<_> = items.iter().enumerate().map(|(i, e)| self.row(1, i, e, cx)).collect();
            let sb = self.sub_bounds.clone();
            let count = items.iter().filter(|e| !matches!(e, MenuEntry::Separator)).count();
            let sub = surface(&c, px(MIN_W), true, true)
                .id("submenu")
                .role(Role::Menu)
                .aria_size_of_set(count)
                .track_focus(&self.sub_focus)
                .occlude()
                .children(rows)
                .child(canvas(move |b, _, _| sb.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
            let key = SharedString::from(format!("submenu-{}-{}", cx.entity_id(), self.sub.unwrap_or(0)));
            deferred(
                anchored()
                    .attach(row, Anchor::TopRight)
                    .offset(gpui::point(px(PAD), px(-PAD)))
                    .child(super::motion::unfold(sub, key, !self.closing, window, cx)),
            )
            .priority(2)
        });
        let sb = self.sub_bounds.clone();
        let n = segments.len();
        let body: Vec<gpui::AnyElement> = segments
            .into_iter()
            .enumerate()
            .map(|(k, range)| {
                let rows = range.filter_map(|i| rows[i].take());
                if n == 1 {
                    return div().flex().flex_col().children(rows).into_any_element();
                }
                surface(&c, self.min_w, k == 0, k + 1 == n).children(rows).into_any_element()
            })
            .collect();
        // (one group: the menu is the surface; several: the groups are, with gaps between them)
        let menu = if n == 1 { surface(&c, self.min_w, true, true) } else { div().flex().flex_col().gap(px(GAP)) };
        let menu = menu
            .id("menu")
            .role(Role::Menu)
            .aria_size_of_set(seps.iter().filter(|s| !**s).count())
            .track_focus(&self.focus)
            .occlude()
            .when_some(self.max_height, |d, h| d.max_h(h).overflow_y_scroll().track_scroll(&self.scroll))
            .on_mouse_down_out(cx.listener(move |t, e: &gpui::MouseDownEvent, _, cx| {
                if sb.get().is_some_and(|b| b.contains(&e.position)) {
                    return;
                }
                t.dismiss(cx);
            }))
            .children(body);
        // (the submenu beside the unfold, not in it: the unfold's clip would hide it)
        div()
            // (the keys here, over both: the focus is in one or the other)
            .key_context("Menu")
            .on_action(cx.listener(|t, _: &MenuUp, w, cx| {
                t.mv(-1, cx);
                t.follow(w, cx);
            }))
            .on_action(cx.listener(|t, _: &MenuDown, w, cx| {
                t.mv(1, cx);
                t.follow(w, cx);
            }))
            .on_action(cx.listener(|t, _: &MenuConfirm, w, cx| {
                t.confirm(w, cx);
                t.follow(w, cx);
            }))
            .on_action(cx.listener(|t, _: &MenuOpenSub, w, cx| {
                if let Some(i) = t.hi
                    && t.sub_hi.is_none()
                {
                    t.open_sub(i, true, cx);
                    t.follow(w, cx);
                }
            }))
            .on_action(cx.listener(|t, _: &MenuCloseSub, w, cx| {
                if t.sub.is_some() {
                    t.close_sub(cx);
                    t.follow(w, cx);
                }
            }))
            .on_action(cx.listener(|t, _: &MenuCancel, w, cx| {
                if t.sub_hi.is_some() {
                    t.close_sub(cx);
                    t.follow(w, cx);
                } else {
                    t.dismiss(cx);
                }
            }))
            .child(super::motion::unfold(
                menu,
                SharedString::from(format!("menu-{}", cx.entity_id())),
                !self.closing,
                window,
                cx,
            ))
            .children(sub)
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn separators_split_a_menu_into_groups() {
        use super::groups;
        assert_eq!(groups(&[false, false]), vec![0..2]);
        assert_eq!(groups(&[false, true, false, false]), vec![0..1, 2..4]);
        // (at the ends, and two in a row: no empty group)
        assert_eq!(groups(&[true, false, true, true, false, true]), vec![1..2, 4..5]);
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn the_keyboard_skips_what_cannot_be_chosen_and_wraps() {
        // item, separator, disabled, item
        let s = [true, false, false, true];
        assert_eq!(step(&s, None, 1), Some(0));
        assert_eq!(step(&s, None, -1), Some(3));
        assert_eq!(step(&s, Some(0), 1), Some(3));
        assert_eq!(step(&s, Some(3), 1), Some(0));
        assert_eq!(step(&s, Some(0), -1), Some(3));
        assert_eq!(step(&[false, false], None, 1), None);
        assert_eq!(step(&[], Some(0), 1), None);
    }
}
