//! M3 Expressive's vertical menu, for right clicks and drop-downs (measures: m3.material.io, menus/specs): rows
//! 44 high every 48, with a 20 icon and label-large text on surface-container-low, separators as gaps that split
//! it into groups (each its own rounded segment, the corners where they meet tighter), captions over some rows,
//! the checked row in tertiary-container, a state layer on the row under the pointer or the keyboard (and the
//! focus indicator inside it for the keyboard). A drop-down, or one that scrolls, has lines in place of gaps; one
//! that scrolls shows how far. It unfolds downwards from where it opens and folds away as it closes
//! (`motion::unfold`). Items can carry an icon, a shortcut, a check, a danger tone, or a submenu (one level, which
//! opens beside its row and flips to the other side when it would not fit; the menu's corners tighten while the
//! keys are in it).
//!
//! Keyboard: Up / Down move (over disabled items too, which do nothing), a letter goes to the next row starting
//! with it, Right or Enter opens a submenu, Left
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
    ParentElement, Pixels, Point, Render, Role, SharedString, Styled, Toggled, Window, actions, anchored, canvas,
    deferred, div, prelude::*, px,
};

use super::{Icon, StyledExt, cut, elevation, scrollbar};
use crate::theme::{Theme, look::tall, shape, state, typescale};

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

const ROW: f32 = 44.0;
const ICON: f32 = 20.0;
/// between the icon, the label and what trails it
const BETWEEN: f32 = 8.0;
/// above and below each row (so they are 48 apart), and once more at a group's ends
const ROW_GAP: f32 = 2.0;
/// a caption over some rows
const CAPTION: f32 = 32.0;
/// a menu's corners, and the tighter ones where two groups meet; the gap between groups
const CORNER: Pixels = shape::LARGE;
const JOIN: Pixels = shape::SMALL;
const GAP: f32 = 2.0;
/// beside a group's rows, and inside a row (together the 16 its content is from the edge)
const PAD: f32 = 4.0;
const ROW_PAD: f32 = 12.0;
/// a row's corners: tight, but following the menu's at a group's ends, and round all over when chosen
const ROW_CORNER: Pixels = shape::EXTRA_SMALL;
const ROW_END_CORNER: Pixels = shape::MEDIUM;
const MIN_W: f32 = 112.0;
/// a longer label is cut (unless the menu is asked to be wider, as a drop-down is by its field)
const MAX_W: f32 = 280.0;
/// above and below what scrolls in a menu: its square clip stays within the menu's own round corners
const SCROLL_PAD: f32 = 6.0;
/// kept free above and below a menu as tall as the window
const MARGIN: f32 = 8.0;
/// how long the pointer may rest on a row on its way to the submenu
const CROSSING: std::time::Duration = std::time::Duration::from_millis(250);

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
    /// a title over the rows after it (not chosen, not reached by the keys)
    Caption(SharedString),
    Separator,
}

impl MenuEntry {
    pub fn caption(label: impl Into<SharedString>) -> Self {
        Self::Caption(label.into())
    }

    /// A row the pointer and the keys can be on.
    fn is_row(&self) -> bool {
        matches!(self, Self::Item { .. } | Self::Submenu { .. })
    }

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
            Self::Caption(_) | Self::Separator => {}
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

    /// It has something in the icons' column (a check has its place there even while it is off).
    fn leads(&self) -> bool {
        match self {
            Self::Item { icon, checked, swatch, .. } => icon.is_some() || checked.is_some() || swatch.is_some(),
            Self::Submenu { icon, .. } => icon.is_some(),
            Self::Caption(_) | Self::Separator => false,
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

/// The next row whose label starts with `letter` after `from`, wrapping (None: none does).
pub fn by_letter(labels: &[Option<SharedString>], from: Option<usize>, letter: &str) -> Option<usize> {
    let (n, start) = (labels.len(), from.map_or(0, |i| i + 1));
    let letter = letter.to_lowercase();
    (0..n)
        .map(|k| (start + k) % n)
        .find(|i| labels[*i].as_ref().is_some_and(|l| l.to_lowercase().starts_with(letter.as_str())))
}

/// The pointer going from `from` to `to` is on its way to the submenu at `sub` (inside the triangle between where
/// it was and the submenu's near edge), so the rows it crosses should not close it.
pub fn heads_for(from: Point<Pixels>, to: Point<Pixels>, sub: &Bounds<Pixels>) -> bool {
    let near = if from.x < sub.center().x { sub.left() } else { sub.right() };
    let (whole, gone) = (f32::from(near - from.x), f32::from(to.x - from.x));
    if whole == 0.0 || gone / whole <= 0.0 {
        return false;
    }
    let t = (gone / whole).min(1.0);
    let edge = |corner: Pixels| from.y + (corner - from.y) * t;
    to.y >= edge(sub.top()) && to.y <= edge(sub.bottom())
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
    sub_scroll: gpui::ScrollHandle,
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
    /// it hangs from a field: lines between its groups, not gaps
    drop_down: bool,
    /// where the pointer last was over the row whose submenu is open, and the row it is crossing on its way there
    /// (taken after a moment if the pointer stays)
    aim: Option<Point<Pixels>>,
    crossing: Option<(usize, gpui::Task<()>)>,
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
            step(&entries.iter().map(MenuEntry::is_row).collect::<Vec<_>>(), None, 1)
        } else {
            None
        };
        Self {
            entries,
            focus,
            sub_focus: cx.focus_handle(),
            max_height: None,
            scroll: gpui::ScrollHandle::new(),
            sub_scroll: gpui::ScrollHandle::new(),
            hi,
            sub: None,
            sub_hi: None,
            row_bounds: Rc::default(),
            sub_bounds: Rc::new(Cell::new(None)),
            min_w: px(MIN_W),
            drop_down: false,
            aim: None,
            crossing: None,
            closing: false,
        }
    }

    /// At least `width` wide (a drop-down under its field: the field's width).
    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_w = width.max(px(MIN_W));
        self.drop_down = true;
        self
    }

    /// Scrolls past `height` (a long list of options).
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Starts with row `i` highlighted (a choice's current option), scrolled into view.
    pub fn highlight(mut self, i: usize) -> Self {
        if self.entries.get(i).is_some_and(MenuEntry::is_row) {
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
                self.sub_scroll = gpui::ScrollHandle::new();
            }
            self.sub = Some(i);
            self.hi = Some(i);
            self.sub_hi = if keyboard {
                step(&self.sub_entries().iter().map(MenuEntry::is_row).collect::<Vec<_>>(), None, 1)
            } else {
                None
            };
            cx.notify();
        }
    }

    fn close_sub(&mut self, cx: &mut Context<Self>) {
        self.sub = None;
        self.sub_hi = None;
        self.aim = None;
        self.crossing = None;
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
            let s: Vec<bool> = self.sub_entries().iter().map(MenuEntry::is_row).collect();
            self.sub_hi = step(&s, self.sub_hi, by);
            if let Some(i) = self.sub_hi {
                self.sub_scroll.scroll_to_item(i);
            }
        } else {
            let s: Vec<bool> = self.entries.iter().map(MenuEntry::is_row).collect();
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

    /// The pointer is on row `i` of the menu.
    fn over(&mut self, i: usize, cx: &mut Context<Self>) {
        self.crossing = None;
        if self.hi == Some(i) && self.sub_hi.is_none() {
            return;
        }
        self.hi = Some(i);
        self.sub_hi = None;
        if matches!(self.entries.get(i), Some(MenuEntry::Submenu { items, .. }) if !items.is_empty()) {
            self.open_sub(i, false, cx);
        } else if self.sub.is_some() {
            self.close_sub(cx);
        }
        cx.notify();
    }

    /// The pointer moved over row `i` of the menu: at once, unless it is only crossing it towards the submenu.
    fn moved(&mut self, i: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.sub.is_none() || self.sub == Some(i) {
            self.over(i, cx);
            self.aim = Some(at);
            return;
        }
        let crossing = self.sub_bounds.get().zip(self.aim).is_some_and(|(sub, from)| heads_for(from, at, &sub));
        if !crossing {
            self.over(i, cx);
        } else if self.crossing.as_ref().is_none_or(|(row, _)| *row != i) {
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CROSSING).await;
                let _ = this.update(cx, |t, cx| t.over(i, cx));
            });
            self.crossing = Some((i, wait));
        }
    }

    /// To the next row (of the submenu while the keys are in it) that starts with `letter`.
    fn seek_letter(&mut self, letter: &str, cx: &mut Context<Self>) {
        let labels = |v: &[MenuEntry]| {
            v.iter()
                .map(|e| match e {
                    MenuEntry::Item { label, .. } | MenuEntry::Submenu { label, .. } => Some(label.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        if self.sub.is_some() && self.sub_hi.is_some() {
            let Some(i) = by_letter(&labels(self.sub_entries()), self.sub_hi, letter) else { return };
            self.sub_hi = Some(i);
            self.sub_scroll.scroll_to_item(i);
        } else {
            let Some(i) = by_letter(&labels(&self.entries), self.hi, letter) else { return };
            self.hi = Some(i);
            self.scroll.scroll_to_item(i);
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

    /// One row. `level` 0 = the menu, 1 = its submenu; `keys`: the keyboard is what moves in it.
    fn row(&self, level: usize, i: usize, e: &MenuEntry, keys: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let c = *Theme::colors(cx);
        if let MenuEntry::Separator = e {
            return div().flex_none().h(px(GAP)).into_any_element();
        }
        let siblings = if level == 0 { &self.entries[..] } else { self.sub_entries() };
        // (the icons' column only where a row has something in it, so the labels line up)
        let leads = siblings.iter().any(MenuEntry::leads);
        if let MenuEntry::Caption(label) = e {
            return div()
                .id(SharedString::from(format!("menu-{level}-{i}")))
                .role(Role::Label)
                .aria_label(label.clone())
                .flex()
                .items_center()
                .h(tall(CAPTION, cx))
                .pr(px(ROW_PAD))
                .pl(px(if leads { ROW_PAD + ICON + BETWEEN } else { ROW_PAD }))
                .type_style(typescale::LABEL_LARGE)
                .text_color(c.on_surface_variant)
                .child(cut(format!("menu-{level}-{i}-text"), label.clone()))
                .into_any_element();
        }
        let (label, icon, shortcut, checked, swatch, disabled, danger, has_sub) = match e {
            MenuEntry::Item { label, icon, shortcut, checked, swatch, disabled, danger, .. } => {
                (label.clone(), *icon, shortcut.clone(), *checked, *swatch, *disabled, *danger, false)
            }
            MenuEntry::Submenu { label, icon, items } => {
                (label.clone(), *icon, None, None, None, items.is_empty(), false, true)
            }
            MenuEntry::Caption(_) | MenuEntry::Separator => unreachable!(),
        };
        let hot = if level == 0 { self.hi == Some(i) } else { self.sub_hi == Some(i) };
        // (one focus indicator: the submenu's row has it while the keys are there)
        let keys = keys && hot && (level == 1 || self.sub_hi.is_none());
        // (the chosen one: tertiary-container, as M3 Expressive marks a selected menu item)
        let chosen = checked == Some(true) && !danger;
        let fg = match (danger, chosen) {
            (true, _) => c.error,
            (_, true) => c.on_tertiary_container,
            _ => c.on_surface,
        };
        let alpha = if disabled { state::DISABLED_CONTENT } else { 1.0 };
        // (its place among the rows)
        let place = siblings.get(..i).map(|v| v.iter().filter(|e| e.is_row()).count());
        let (first, last) = ends(siblings, i);
        let corner = |end: bool| match (chosen, end) {
            (true, _) | (_, true) => ROW_END_CORNER,
            _ => ROW_CORNER,
        };
        let entry = e.clone();
        let open_here = level == 0 && self.sub == Some(i);
        div()
            .id(SharedString::from(format!("menu-{level}-{i}")))
            .role(if checked.is_some() { Role::MenuItemCheckBox } else { Role::MenuItem })
            // (GPUI has no "disabled" for screen readers: it is said)
            .aria_label(if disabled {
                format!("{label}, {}", proxydock_core::i18n::tr("unavailable")).into()
            } else {
                label.clone()
            })
            .when_some(shortcut.clone(), |d, s| d.aria_keyshortcuts(s))
            .when_some(place, |d, n| d.aria_position_in_set(n))
            .when(hot, |d| d.aria_active_descendant())
            .when_some(checked, |d, on| d.aria_toggled(if on { Toggled::True } else { Toggled::False }))
            .when(has_sub, |d| d.aria_expanded(open_here))
            .relative()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(BETWEEN))
            .h(tall(ROW, cx))
            .px(px(ROW_PAD))
            .rounded_t(corner(first))
            .rounded_b(corner(last))
            .type_style(typescale::LABEL_LARGE)
            .text_color(fg.opacity(alpha))
            .map(|d| {
                let layer = if keys { state::FOCUS } else { state::HOVER };
                match (chosen, (hot || open_here) && !disabled) {
                    (true, true) => d.bg(super::layered(c.tertiary_container, fg, layer)),
                    (true, false) => d.bg(c.tertiary_container),
                    (false, true) => d.bg(c.on_surface.opacity(layer)),
                    (false, false) => d,
                }
            })
            .when(keys, |d| d.shadow(super::focus_ring_inside(&c)))
            // a leading column: the check, else the icon (kept even when empty so labels line up)
            .when(leads, |d| {
                d.child(div().flex_none().size(px(ICON)).map(|d| {
                    if let Some(color) = swatch {
                        // the colour, ringed so a light one shows on the menu; checked: the check on it
                        let on = if color.l > 0.6 { gpui::black() } else { gpui::white() };
                        return d.flex().items_center().justify_center().child(
                            div()
                                .size(px(ICON))
                                .rounded_full()
                                .bg(color.opacity(alpha))
                                .border_1()
                                .border_color(c.outline_variant)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(checked == Some(true), |d| d.child(Icon::new("check").size(px(14.)).color(on))),
                        );
                    }
                    match (checked, icon) {
                        (Some(true), _) => d.child(Icon::new("check").size(px(ICON)).color(fg.opacity(alpha))),
                        // (the chosen one keeps its icon's place for the check)
                        (Some(false), _) => d,
                        (None, Some(name)) => d.child(
                            Icon::new(name)
                                .size(px(ICON))
                                .color((if danger { c.error } else { c.on_surface_variant }).opacity(alpha)),
                        ),
                        (None, None) => d,
                    }
                }))
            })
            .child(div().flex_1().min_w(px(0.)).child(cut(format!("menu-{level}-{i}-text"), label).focused(keys)))
            .when_some(shortcut, |d, s| {
                d.child(
                    div()
                        .flex_none()
                        .pl(px(BETWEEN))
                        .text_color(if chosen { fg } else { c.on_surface_variant }.opacity(alpha))
                        .child(s),
                )
            })
            .when(has_sub, |d| {
                d.child(Icon::new("chevron_right").size(px(ICON)).color(c.on_surface_variant.opacity(alpha)))
            })
            .when(!disabled, |d| {
                d.on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, window, cx| {
                    if level == 0 {
                        this.moved(i, e.position, cx);
                    } else {
                        // (it got there: the row it crossed is not taken)
                        this.crossing = None;
                        if this.sub_hi != Some(i) {
                            this.sub_hi = Some(i);
                            this.hi = this.sub;
                            cx.notify();
                        }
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

/// How tall a menu is with all its rows showing, split into its groups.
fn full_height(entries: &[MenuEntry], row: Pixels, caption: Pixels) -> Pixels {
    let one = |i: usize, e: &MenuEntry| {
        let own = match e {
            MenuEntry::Separator => return px(GAP),
            MenuEntry::Caption(_) => caption,
            _ => row,
        };
        let (first, last) = ends(entries, i);
        own + (2 + first as u8 + last as u8) as f32 * px(ROW_GAP)
    };
    entries.iter().enumerate().fold(px(0.), |sum, (i, e)| sum + one(i, e))
}

/// Whether entry `i` is the first / the last of its group.
fn ends(entries: &[MenuEntry], i: usize) -> (bool, bool) {
    let edge = |e: Option<&MenuEntry>| e.is_none_or(|e| matches!(e, MenuEntry::Separator));
    (edge(i.checked_sub(1).and_then(|j| entries.get(j))), edge(entries.get(i + 1)))
}

/// A menu (or submenu) of `rows`, one per entry and each a child of the scroll (so any can be scrolled to). The
/// groups are painted by their rows; with one group (or when it scrolls) the surface is the menu's own, so its
/// corners stay while the rows scroll (in a box of its own within it, cut round by `scroll_over`).
fn surface(
    id: &'static str,
    entries: &[MenuEntry],
    rows: Vec<gpui::AnyElement>,
    (min_w, max_h): (Pixels, Pixels),
    // its corners, and whether its groups may be apart
    (outer, may_split): (Pixels, bool),
    scroll: &gpui::ScrollHandle,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let c = Theme::colors(cx);
    let seps: Vec<bool> = entries.iter().map(|e| matches!(e, MenuEntry::Separator)).collect();
    // (a drop-down, or one that scrolls, is a single surface with lines between its groups)
    let scrolls = full_height(entries, tall(ROW, cx), tall(CAPTION, cx)) > max_h;
    let split = may_split && groups(&seps).len() > 1 && !scrolls;
    let n = rows.len();
    let cells = rows.into_iter().enumerate().map(|(i, row)| {
        if seps[i] {
            let line = |d: gpui::Div| d.h(px(1.)).mx(px(PAD + ROW_PAD)).bg(c.outline_variant);
            return if split { row } else { line(div().flex_none()).into_any_element() };
        }
        let (first, last) = ends(entries, i);
        let corner = |menu_end: bool| if menu_end { outer } else { JOIN };
        div()
            .flex_none()
            .px(px(PAD))
            .pt(px(if first { 2. * ROW_GAP } else { ROW_GAP }))
            .pb(px(if last { 2. * ROW_GAP } else { ROW_GAP }))
            .when(split, |d| {
                d.bg(c.surface_container_low)
                    .when(first, |d| d.rounded_t(corner(i == 0)))
                    .when(last, |d| d.rounded_b(corner(i + 1 == n)))
            })
            .child(row)
            .into_any_element()
    });
    div()
        .id(id)
        .role(Role::Menu)
        .aria_size_of_set(entries.iter().filter(|e| e.is_row()).count())
        .flex()
        .flex_col()
        .min_w(min_w)
        .max_w(min_w.max(tall(MAX_W, cx)))
        .max_h(max_h)
        .when(scrolls, |d| d.py(px(SCROLL_PAD)))
        .rounded(outer)
        .when(!split, |d| d.bg(c.surface_container_low))
        .shadow(elevation(c, 2))
        .occlude()
        .child(
            div()
                .id(SharedString::from(format!("{id}-rows")))
                .flex()
                .flex_col()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(cells.collect::<Vec<_>>()),
        )
}

/// The scrollbar of a menu that scrolls; its rows fade at its edges and are cut to corners that follow the menu's.
fn scroll_over(id: &'static str, scroll: &gpui::ScrollHandle, c: &crate::theme::ColorRoles) -> scrollbar::Over {
    let on = c.surface_container_low;
    scrollbar::over(id, scroll).behind(on).inset(px(PAD)).rounded(CORNER - px(PAD)).cut(on)
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let entries = self.entries.clone();
        let keys = window.last_input_was_keyboard();
        let rows = entries.iter().enumerate().map(|(i, e)| self.row(0, i, e, keys, cx)).collect();
        // (never taller than the window)
        let room = window.viewport_size().height - px(2. * MARGIN);
        let sub = self.sub.and_then(|i| self.row_bounds.borrow().get(&i).copied()).map(|row| {
            let items: Vec<_> = self.sub_entries().to_vec();
            let rows = items.iter().enumerate().map(|(i, e)| self.row(1, i, e, keys, cx)).collect();
            let sb = self.sub_bounds.clone();
            let sub = surface("submenu", &items, rows, (px(MIN_W), room), (CORNER, true), &self.sub_scroll, cx)
                .track_focus(&self.sub_focus);
            // (measured around the scroll, not in it)
            let sub = div()
                .child(sub)
                .child(scroll_over("submenu", &self.sub_scroll, &c))
                .child(canvas(move |b, _, _| sb.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
            let key = SharedString::from(format!("submenu-{}-{}", cx.entity_id(), self.sub.unwrap_or(0)));
            deferred(
                anchored()
                    .attach(row, Anchor::TopRight)
                    .offset(gpui::point(px(PAD), px(-PAD)))
                    .snap_to_window_with_margin(px(MARGIN))
                    // (in a box of its own: the unfold's has the shadow's room around it, which is not to be placed)
                    .child(div().child(super::motion::unfold(sub, key, !self.closing, window, cx))),
            )
            .priority(2)
        });
        let sb = self.sub_bounds.clone();
        // (the one the keys are in is the rounder)
        let outer = if self.sub.is_some() && self.sub_hi.is_some() { JOIN } else { CORNER };
        let outer = super::motion::length(&format!("menu-{}", cx.entity_id()), outer, window, cx);
        let height = self.max_height.map_or(room, |h| h.min(room));
        let menu = surface("menu", &entries, rows, (self.min_w, height), (outer, !self.drop_down), &self.scroll, cx)
            .track_focus(&self.focus)
            .on_mouse_down_out(cx.listener(move |t, e: &gpui::MouseDownEvent, _, cx| {
                if sb.get().is_some_and(|b| b.contains(&e.position)) {
                    return;
                }
                t.dismiss(cx);
            }));
        let menu = div().child(menu).child(scroll_over("menu", &self.scroll, &c));
        // (the submenu beside the unfold, not in it: the unfold's clip would hide it)
        div()
            // (the keys here, over both: the focus is in one or the other)
            .key_context("Menu")
            .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, w, cx| {
                let m = &e.keystroke.modifiers;
                if m.control || m.alt || m.platform {
                    return;
                }
                if let Some(letter) = e.keystroke.key_char.as_ref().filter(|k| k.chars().any(char::is_alphanumeric)) {
                    t.seek_letter(letter, cx);
                    t.follow(w, cx);
                    cx.stop_propagation();
                }
            }))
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
    use gpui::{Bounds, point, px, size};

    use super::{CAPTION, MenuEntry, ROW, by_letter, ends, full_height, heads_for, step};

    fn item() -> MenuEntry {
        MenuEntry::item("x", |_, _| {})
    }

    #[test]
    fn a_menus_height_counts_rows_captions_and_gaps() {
        // (4 at each end, rows every 48)
        assert_eq!(full_height(&[item()], px(ROW), px(CAPTION)), px(52.0));
        assert_eq!(full_height(&[item(), item()], px(ROW), px(CAPTION)), px(100.0));
        assert_eq!(full_height(&[item(), MenuEntry::Separator, item()], px(ROW), px(CAPTION)), px(106.0));
        assert_eq!(full_height(&[MenuEntry::caption("x"), item()], px(ROW), px(CAPTION)), px(88.0));
    }

    #[test]
    fn a_letter_goes_to_the_next_row_starting_with_it() {
        let l = [Some("Copy".into()), None, Some("Cut".into()), Some("paste".into())];
        assert_eq!(by_letter(&l, None, "c"), Some(0));
        assert_eq!(by_letter(&l, Some(0), "c"), Some(2));
        assert_eq!(by_letter(&l, Some(2), "C"), Some(0));
        assert_eq!(by_letter(&l, Some(0), "P"), Some(3));
        assert_eq!(by_letter(&l, Some(0), "x"), None);
        assert_eq!(by_letter(&[], None, "x"), None);
    }

    #[test]
    fn a_slanting_way_to_the_submenu_is_known() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let sub = Bounds::new(at(200., 100.), size(px(150.), px(300.)));
        // (down and to the right, inside the triangle; straight down; away from it)
        assert!(heads_for(at(100., 120.), at(150., 200.), &sub));
        assert!(!heads_for(at(100., 120.), at(102., 200.), &sub));
        assert!(!heads_for(at(100., 120.), at(90., 170.), &sub));
        // (a submenu that opened to the left)
        assert!(heads_for(at(400., 120.), at(375., 160.), &sub));
    }

    #[test]
    fn a_groups_ends_are_known() {
        let menu = [item(), item(), MenuEntry::Separator, item()];
        assert_eq!([0, 1, 3].map(|i| ends(&menu, i)), [(true, false), (false, true), (true, true)]);
    }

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

    #[gpui::test]
    fn the_keys_go_through_a_menu_and_its_submenu(cx: &mut gpui::TestAppContext) {
        use super::{ContextMenu, Theme, bind_keys};
        use std::{cell::RefCell, rc::Rc};
        let ran: Rc<RefCell<Vec<&str>>> = Rc::default();
        let run = |name: &'static str| {
            let ran = ran.clone();
            MenuEntry::item(name, move |_, _| ran.borrow_mut().push(name))
        };
        let entries = vec![
            MenuEntry::caption("title"),
            run("copy"),
            run("cut").disabled(true),
            MenuEntry::Separator,
            MenuEntry::submenu("more", vec![run("first"), run("second")]),
        ];
        cx.update(|cx| {
            let look = crate::theme::ThemeSettings::default();
            cx.set_global(Theme::build(look, gpui::WindowAppearance::Dark));
            bind_keys(cx);
        });
        let (menu, cx) = cx.add_window_view(|window, cx| ContextMenu::new(entries, window, cx));
        cx.run_until_parked();
        // (the caption is passed over; a disabled row is reached, and does nothing)
        cx.simulate_keystrokes("down down enter");
        assert_eq!(menu.read_with(cx, |m, _| (m.hi, m.closing)), (Some(2), false));
        assert!(ran.borrow().is_empty());
        // (over the gap, into the submenu, by letter there, out of it and in again)
        cx.simulate_keystrokes("m right s");
        assert_eq!(menu.read_with(cx, |m, _| (m.hi, m.sub_hi)), (Some(4), Some(1)));
        cx.simulate_keystrokes("left");
        assert_eq!(menu.read_with(cx, |m, _| m.sub), None);
        cx.simulate_keystrokes("right down enter");
        assert_eq!(*ran.borrow(), ["second"]);
        assert!(menu.read_with(cx, |m, _| m.closing));
    }
    /// A menu whose right side is by the window's: its submenu has room only on its left.
    struct AtTheRight(gpui::Entity<super::ContextMenu>);

    impl gpui::Render for AtTheRight {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{ParentElement, Styled};
            gpui::div().size_full().flex().justify_end().child(self.0.clone())
        }
    }

    /// GPUI clips to rectangles: what scrolls in a menu may not reach past the menu's round corners.
    #[gpui::test]
    fn rows_that_scroll_stay_within_the_round_corners(cx: &mut gpui::TestAppContext) {
        use super::{CORNER, ContextMenu, PAD, Theme, bind_keys};
        cx.update(|cx| {
            cx.set_global(Theme::build(Default::default(), gpui::WindowAppearance::Dark));
            cx.set_reduce_motion(true);
            bind_keys(cx);
        });
        let (menu, cx) = cx.add_window_view(|window, cx| {
            let items = (0..20).map(|_| MenuEntry::item("x", |_, _| {}).checked(true)).collect();
            ContextMenu::new(items, window, cx).max_height(px(300.))
        });
        cx.run_until_parked();
        let (rows, hidden) = menu.read_with(cx, |m, _| (m.scroll.bounds(), m.scroll.max_offset().y));
        // (the menu is 300 high, and its rows' box in the middle of it)
        let above = (px(300.) - rows.size.height) / 2.;
        assert!(hidden > px(0.) && above > px(0.));
        let (x, y) = (f32::from(CORNER) - PAD, f32::from(CORNER - above));
        assert!(x.hypot(y) <= f32::from(CORNER), "{above} above the rows");
    }

    #[gpui::test]
    fn a_submenu_on_the_left_is_by_its_menu_too(cx: &mut gpui::TestAppContext) {
        use super::{ContextMenu, PAD, Theme, bind_keys};
        use gpui::AppContext;
        cx.update(|cx| {
            let look = crate::theme::ThemeSettings::default();
            cx.set_global(Theme::build(look, gpui::WindowAppearance::Dark));
            cx.set_reduce_motion(true);
            bind_keys(cx);
        });
        let (host, cx) = cx.add_window_view(|window, cx| {
            let items = vec![MenuEntry::item("first", |_, _| {})];
            AtTheRight(cx.new(|cx| ContextMenu::new(vec![MenuEntry::submenu("more", items)], window, cx)))
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down right");
        cx.run_until_parked();
        let menu = host.read_with(cx, |h, _| h.0.clone());
        let (row, sub) = menu.read_with(cx, |m, _| (m.row_bounds.borrow()[&0], m.sub_bounds.get().unwrap()));
        // (beside the menu, which is PAD wider than its row)
        assert_eq!(sub.right(), row.left() - px(PAD));
    }
}
