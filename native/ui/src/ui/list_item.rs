//! M3 Expressive list item: 56 high for one line, 72 for two; leading icon, headline, supporting text, trailing
//! element. In a `list` the items are segments 2 apart on containers of their own: tight corners inside, 16 at the
//! list's ends, rounder under the pointer and all round when pressed or selected.

use gpui::{
    AnyElement, App, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, prelude::*, px,
};

use routedock_core::i18n::tr;

use super::{
    ClickHandler, Icon, LoadingIndicator, StyledExt, Switch, cut,
    focus::{self, Axis, Place, Roving},
    focus_shown_inside,
    mark::Mark,
    motion,
    ripple::{self, Corners, Ripple, RippleExt},
    row_actions::{self, RowAction},
    select::{OnPick, RowChoice},
};
use crate::theme::{Theme, shape, state, typescale};

/// the loading indicator of a row that waits
const WAIT: f32 = 32.;

/// `items` as one list, each on a container of `color` (a step away from what the list is on). The items that can
/// be pressed are one Tab stop, and the arrow keys go through them.
pub fn list(color: Hsla, items: impl IntoIterator<Item = ListItem>) -> List {
    List { color, items: items.into_iter().collect(), scroll: None }
}

#[derive(IntoElement)]
pub struct List {
    color: Hsla,
    items: Vec<ListItem>,
    scroll: Option<ScrollHandle>,
}

impl List {
    /// What the list scrolls in: an item the keys come to is brought into view.
    pub fn scroll(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }
}

impl RenderOnce for List {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let n = self.items.len();
        for (i, item) in self.items.iter_mut().enumerate() {
            item.segment = Some((self.color, i == 0, i + 1 == n));
        }
        let mut stops: Vec<_> =
            self.items.iter_mut().filter(|i| i.on_click.is_some() || (i.choice.is_some() && !i.disabled)).collect();
        let ids: Vec<_> = stops.iter().map(|i| i.id.clone()).collect();
        let chosen = stops.iter().position(|i| i.selected == Some(true) || i.start);
        let roving = Roving::new(&ids, chosen, Axis::Column, window, cx).scroll(self.scroll);
        for (i, item) in stops.iter_mut().enumerate() {
            item.stop = Some((roving.handle(i), roving.place(i)));
        }
        roving.keys(div().flex().flex_col().gap(px(2.)).children(self.items))
    }
}

#[derive(IntoElement)]
pub struct ListItem {
    id: SharedString,
    headline: SharedString,
    supporting: Option<SharedString>,
    leading: Option<&'static str>,
    /// a leading element of its own (a program's icon, a letter avatar) in place of an icon
    leading_element: Option<AnyElement>,
    trailing: Option<AnyElement>,
    /// the buttons at its end
    actions: Vec<RowAction>,
    /// under the texts (what has no room at the end of a narrow row)
    below: Option<AnyElement>,
    /// something short is waited for: a loading indicator before the trailing element (None: never)
    waiting: Option<bool>,
    selected: Option<bool>,
    /// the row is a switch: on or not
    toggled: Option<bool>,
    /// the row chooses one of several, from a menu at its end
    choice: Option<RowChoice>,
    /// of a `list`: the one Tab comes to while none has the keys and none is selected
    start: bool,
    disabled: bool,
    /// the supporting text says what is wrong
    wrong: bool,
    /// the supporting text is shown whole, over as many lines as it takes
    wrap: bool,
    on_click: Option<ClickHandler>,
    /// in a `list`: its container, and whether it is the first / the last
    segment: Option<(Hsla, bool, bool)>,
    /// in a `list`, one that can be pressed: its focus, and where it says it was drawn
    stop: Option<(FocusHandle, Place)>,
    /// a search led here
    mark: Option<Mark>,
}

impl ListItem {
    pub fn new(id: impl Into<SharedString>, headline: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            headline: headline.into(),
            supporting: None,
            leading: None,
            leading_element: None,
            trailing: None,
            actions: Vec::new(),
            below: None,
            waiting: None,
            selected: None,
            toggled: None,
            choice: None,
            start: false,
            disabled: false,
            wrong: false,
            wrap: false,
            on_click: None,
            segment: None,
            stop: None,
            mark: None,
        }
    }
    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = Some(text.into());
        self
    }
    pub fn leading(mut self, icon: &'static str) -> Self {
        self.leading = Some(icon);
        self
    }
    pub fn leading_element(mut self, el: impl IntoElement) -> Self {
        self.leading_element = Some(el.into_any_element());
        self
    }
    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }
    /// The buttons at its end: with their names where there is room, else their icons, else under the texts (so the
    /// texts can always be read, `row_actions`).
    pub fn actions<A: Into<RowAction>>(mut self, actions: impl IntoIterator<Item = A>) -> Self {
        self.actions = actions.into_iter().map(Into::into).collect();
        self
    }
    /// Under its texts.
    pub fn below(mut self, el: impl IntoElement) -> Self {
        self.below = Some(el.into_any_element());
        self
    }
    /// Whether what the row stands for is being looked up or changed now: a loading indicator grows in before its
    /// trailing element, and shrinks away after.
    pub fn waiting(mut self, waiting: bool) -> Self {
        self.waiting = Some(waiting);
        self
    }
    /// One of a list that draws only the rows in view: on `color`, and whether it is the first / the last.
    pub fn segment(mut self, color: Hsla, first: bool, last: bool) -> Self {
        self.segment = Some((color, first, last));
        self
    }
    /// What a search led to is marked (None: nothing).
    pub fn mark(mut self, mark: Option<Mark>) -> Self {
        self.mark = mark;
        self
    }
    /// Its supporting text says what is wrong (in the error colour).
    pub fn wrong(mut self, wrong: bool) -> Self {
        self.wrong = wrong;
        self
    }
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }
    /// The whole row turns `on` on and off, with a switch at its end showing it.
    pub fn switch(mut self, on: bool, enabled: bool, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        let f = std::rc::Rc::new(f);
        let g = f.clone();
        let switch = Switch::new(format!("{}-switch", self.id), self.headline.clone(), on).part().disabled(!enabled);
        self = self.trailing(switch.on_toggle(move |on, window, cx| g(on, window, cx)));
        self.toggled = Some(on);
        self.disabled = !enabled;
        if enabled {
            self.on_click = Some(Box::new(move |_, window, cx| f(&!on, window, cx)));
        }
        self
    }
    /// The whole row opens a menu of `items` at its end, where the one chosen now (`now`) is shown.
    pub fn choice<T: Clone + Into<SharedString>>(
        mut self,
        items: &[T],
        now: usize,
        f: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let on_pick: OnPick = std::rc::Rc::new(f);
        self.choice = Some(RowChoice { items: items.iter().cloned().map(Into::into).collect(), now, on_pick });
        self
    }
    /// Whether a `choice` can be changed now (if not, it still shows what is chosen).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.disabled = !enabled;
        self
    }
    /// Tab comes to this one first (where the keys were before the list was left).
    pub fn start(mut self, start: bool) -> Self {
        self.start = start;
        self
    }
    /// One choice of several (a radio item): read as selected or not.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for ListItem {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let two = self.supporting.is_some();
        let id = self.id.clone();
        let label = match &self.supporting {
            Some(s) => format!("{}, {}", self.headline, s),
            None => self.headline.to_string(),
        };
        let chosen = self.selected == Some(true);
        let (fg, quiet) = if self.disabled {
            let c = c.on_surface.opacity(state::DISABLED_CONTENT);
            (c, c)
        } else if chosen {
            (c.on_secondary_container, c.on_secondary_container)
        } else {
            (c.on_surface, c.on_surface_variant)
        };
        let base = match self.segment {
            _ if chosen => c.secondary_container,
            Some((color, ..)) => color,
            None => fg.opacity(0.0),
        };
        let (mut value, mut menu) = (None, None);
        if let Some(choice) = self.choice.take() {
            let parts = choice.parts(&id, quiet, window, cx);
            (value, menu) = (Some(parts.value), parts.menu);
            self.trailing = Some(parts.trailing);
            // (where the row is, for its menu)
            if !self.disabled {
                let place =
                    self.stop.get_or_insert_with(|| (focus::handle(&id, window, cx).tab_stop(true), Place::default()));
                let place = place.1.clone();
                self.on_click = Some(Box::new(move |_, window, cx| (parts.open)(&place.get(), window, cx)));
            }
        }
        let base = motion::color(&format!("{id}-bg"), base, window, cx);
        let pressed = ripple::state(&id, window, cx);
        // (its corners: a pressable one answers the pointer)
        let (held, over) = {
            let p = pressed.read(cx);
            (p.held && self.on_click.is_some(), p.hovered && self.on_click.is_some())
        };
        let mut corner = |end: bool, which: &str| {
            let r = match self.segment {
                _ if held || chosen => shape::LARGE,
                Some(_) if end => shape::LARGE,
                _ if over => shape::MEDIUM,
                Some(_) => shape::EXTRA_SMALL,
                None => px(0.),
            };
            motion::length(&format!("{id}-{which}"), r, window, cx)
        };
        let (first, last) = self.segment.map_or((false, false), |(_, first, last)| (first, last));
        let (top, bottom) = (corner(first, "top"), corner(last, "bottom"));
        let stop = self
            .on_click
            .is_some()
            .then(|| self.stop.unwrap_or_else(|| (focus::handle(&id, window, cx).tab_stop(true), Place::default())));
        let focused = stop.as_ref().is_some_and(|(f, _)| focus::shown(f, window));
        let texts = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .child(div().type_style(typescale::BODY_LARGE).text_color(fg).map(|d| match self.wrap {
                true => d.child(self.headline),
                false => d.child(cut(format!("{id}-name"), self.headline).focused(focused).above()),
            }))
            .when_some(self.supporting, |d, s| {
                d.child(
                    div().type_style(typescale::BODY_MEDIUM).text_color(if self.wrong { c.error } else { quiet }).map(
                        |d| match self.wrap {
                            true => d.child(s),
                            false => d.child(cut(format!("{id}-more"), s).focused(focused)),
                        },
                    ),
                )
            })
            .when_some(self.below, |d, b| d.child(div().flex().pt(px(8.)).child(b)));
        let waiting = self.waiting.map(|on| {
            let wait = on.then(|| LoadingIndicator::new(format!("{id}-wait"), tr("Checking…")).size(px(WAIT)));
            let slot = div().children(wait);
            let id = SharedString::from(format!("{id}-waiting"));
            motion::reveal(slot, id, on, px(WAIT), Some(px(12.))).into_any_element()
        });
        let (body, waiting) = if self.actions.is_empty() {
            (texts, waiting)
        } else {
            let extra = if self.waiting == Some(true) { WAIT + 12. } else { 0. };
            (row_actions::beside(&id, texts, waiting, extra, self.actions, window, cx), None)
        };
        let mut el = div()
            .id(id.clone())
            .bg(base)
            .rounded_t(top)
            .rounded_b(bottom)
            .relative()
            .role(match (self.selected, self.on_click.is_some()) {
                _ if self.toggled.is_some() => Role::Switch,
                _ if value.is_some() => Role::ComboBox,
                (Some(_), _) => Role::RadioButton,
                (None, true) => Role::Button,
                (None, false) => Role::ListItem,
            })
            .when_some(self.selected, |d, s| d.aria_selected(s))
            .when_some(self.toggled, |d, t| d.aria_toggled(if t { Toggled::True } else { Toggled::False }))
            .when(self.disabled, |d| d.aria_description(routedock_core::i18n::tr("unavailable")))
            .aria_label(label)
            .when_some(value, |d, v| d.aria_value(v))
            .flex()
            .items_center()
            .gap(px(12.))
            .min_h(px(if two { 72. } else { 56. }))
            .px(px(16.))
            .py(px(10.))
            .when_some(self.leading, |d, i| d.child(Icon::new(i).size(px(20.)).color(quiet)))
            .when_some(self.leading_element, |d, e| d.child(e))
            .child(body)
            .children(waiting)
            .when_some(self.trailing, |d, t| d.child(t))
            .children(menu);
        if let Some(m) = &self.mark {
            el = el.child(m.tint(move |d| d.rounded_t(top).rounded_b(bottom), cx));
            if self.on_click.is_none() {
                m.take_keys(None, window);
                el = m.track(el);
            }
        }
        if let (Some(f), Some((stop, place))) = (self.on_click, stop) {
            let (t, b) = (f32::from(top), f32::from(bottom));
            if let Some(m) = &self.mark {
                m.take_keys(Some(&stop), window);
            }
            el = el
                .track_focus(&stop)
                .child(canvas(move |b, _, _| place.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .cursor_pointer()
                .focus_visible(move |s| focus_shown_inside(s, &c, base, fg))
                .on_click(f)
                .ripple(Ripple::new(&id, &pressed, fg, cx).corners(Corners(t, t, b, b)));
            el = ripple::track(el, pressed);
        }
        el
    }
}
