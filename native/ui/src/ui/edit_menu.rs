//! What a text input does for the pointer besides placing the caret, the same in the one-line field and the area: a
//! double click takes the word and a triple one the line, and a right click (or the menu key) opens cut, copy,
//! paste and select all.

use gpui::{
    Action, AnyElement, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent, ParentElement, Pixels,
    Point, Render, Subscription, Window, anchored, deferred, px,
};
use routedock_core::i18n::tr;

use super::{
    menu::{ContextMenu, MenuEntry},
    text_field::{Copy, Cut, Paste, SelectAll},
};
use crate::text_edit::EditState;

/// The menu while it is open, and where.
#[derive(Default)]
pub struct EditMenu(Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>);

pub trait Edits: Focusable + Render + Sized {
    fn menu(&mut self) -> &mut EditMenu;
}

impl EditMenu {
    /// To put in the input: the open menu, over everything.
    pub fn layer(&self) -> Option<AnyElement> {
        let (menu, at, _) = self.0.as_ref()?;
        let place = anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone());
        Some(deferred(place).priority(3).into_any_element())
    }
}

/// A press at `offset`, the `clicks`th there. Whether a drag from it selects on.
pub fn press(edit: &mut EditState, offset: usize, clicks: usize, shift: bool) -> bool {
    match clicks {
        0 | 1 if shift => edit.select_to(offset),
        0 | 1 => edit.move_to(offset),
        2 => edit.select_range(edit.word_at(offset)),
        _ => edit.select_range(edit.line_start(offset)..edit.line_end(offset)),
    }
    clicks <= 1
}

/// A right press at `offset`: the caret goes there, unless it is on what is selected.
pub fn right_press(edit: &mut EditState, offset: usize) {
    if !edit.selected.contains(&offset) {
        edit.move_to(offset);
    }
}

/// Whether `e` asks for the menu.
pub fn asks(e: &KeyDownEvent) -> bool {
    e.keystroke.key == "menu" || (e.keystroke.key == "f10" && e.keystroke.modifiers.shift)
}

/// Opens the menu of `this` at `at`; `copies`: there is a selection that may leave it.
pub fn open<T: Edits + 'static>(
    this: &mut T,
    (copies, empty): (bool, bool),
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let focus = this.focus_handle(cx);
    let keys = |k: &str| if cfg!(target_os = "macos") { format!("⌘{k}") } else { format!("Ctrl+{k}") };
    let item = |label: &str, key: &str, action: Box<dyn Action>, focus: &FocusHandle| {
        let focus = focus.clone();
        // (the input's own action, as if its keys were pressed)
        MenuEntry::item(tr(label), move |window, cx| {
            window.focus(&focus, cx);
            window.dispatch_action(action.boxed_clone(), cx);
        })
        .shortcut(keys(key))
    };
    let pastes = cx.read_from_clipboard().and_then(|i| i.text()).is_some_and(|t| !t.is_empty());
    let entries = vec![
        item("Cut", "X", Box::new(Cut), &focus).disabled(!copies),
        item("Copy", "C", Box::new(Copy), &focus).disabled(!copies),
        item("Paste", "V", Box::new(Paste), &focus).disabled(!pastes),
        MenuEntry::Separator,
        item("Select all", "A", Box::new(SelectAll), &focus).disabled(empty),
    ];
    let menu = gpui::AppContext::new(cx, |cx| ContextMenu::new(entries, window, cx));
    let sub = cx.subscribe_in(&menu, window, move |this: &mut T, menu, _: &gpui::DismissEvent, window, cx| {
        // (closed without a choice: back to the input; else the focus is there or where a press put it)
        if menu.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&focus, cx);
        }
        this.menu().0 = None;
        cx.notify();
    });
    this.menu().0 = Some((menu, at, sub));
    cx.notify();
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, ClipboardItem, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext};
    use gpui::{Entity, Styled, VisualTestContext, point, px};

    use super::*;
    use crate::{theme::Theme, ui::TextField};

    struct Host(Entity<TextField>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::div().w(px(400.)).child(self.0.clone())
        }
    }

    fn field(text: &str, cx: &mut TestAppContext) -> (Entity<TextField>, VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::build(Default::default(), gpui::WindowAppearance::Dark));
            cx.set_reduce_motion(true);
            crate::ui::text_field::bind_keys(cx);
            crate::ui::menu::bind_keys(cx);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            Host(cx.new(|cx| {
                let mut f = TextField::new("Name", cx);
                f.set_text(text, cx);
                f
            }))
        });
        cx.run_until_parked();
        (host.read_with(cx, |h, _| h.0.clone()), cx.clone())
    }

    fn click(button: MouseButton, clicks: usize, cx: &mut VisualTestContext) {
        let (position, modifiers) = (point(px(20.), px(36.)), Modifiers::default());
        cx.simulate_event(MouseDownEvent { button, position, modifiers, click_count: clicks, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button, position, modifiers, click_count: clicks });
    }

    #[gpui::test]
    fn clicks_take_the_word_and_the_line(cx: &mut TestAppContext) {
        let (f, mut cx) = field("hello there", cx);
        click(MouseButton::Left, 2, &mut cx);
        assert_eq!(f.read_with(&cx, |f, _| f.selection().to_string()), "hello");
        click(MouseButton::Left, 3, &mut cx);
        assert_eq!(f.read_with(&cx, |f, _| f.selection().to_string()), "hello there");
    }

    #[gpui::test]
    fn the_menu_copies_and_pastes(cx: &mut TestAppContext) {
        let (f, mut cx) = field("hello there", cx);
        click(MouseButton::Left, 2, &mut cx);
        // (on the selection: it is kept)
        click(MouseButton::Right, 1, &mut cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("hello"));
        assert_eq!(f.read_with(&cx, |f, _| f.text().to_string()), "hello there");
        cx.write_to_clipboard(ClipboardItem::new_string("bye".into()));
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        click(MouseButton::Right, 1, &mut cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("down down down enter");
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(f.read_with(&cx, |f, _| f.text().to_string()), "bye there");
        // (and the keys are the field's again)
        cx.update(|window, cx| assert!(f.read(cx).is_focused(window)));
    }
}
