//! The canvas's floating toolbar with its FAB beside it. Where it would not fit, what is needed less often goes
//! into a menu behind "More options".

use gpui::{
    Anchor, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Role, Styled, Window, div, point,
    prelude::*, px,
};
use proxydock_core::i18n::tr;

use super::{CanvasPage, Source, act};
use crate::{
    theme::{Theme, typescale},
    ui::{IconButton, StyledExt, elevation, icon_button::IconButtonStyle, menu::MenuEntry},
};

/// room under the toolbar, and its height
const BELOW: f32 = 16.0;
const HEIGHT: f32 = 64.0;

/// How much of the toolbar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fold {
    /// everything
    Whole,
    /// zoom, undo and redo, the rest in the menu
    Menu,
    /// without the zoom's number either
    Narrow,
}

impl Fold {
    /// For a canvas `width` wide (the whole toolbar and its FAB are 679, and 358 with the menu).
    fn of(width: f32) -> Self {
        match width {
            w if w < 390.0 => Self::Narrow,
            w if w < 712.0 => Self::Menu,
            _ => Self::Whole,
        }
    }
}

impl CanvasPage {
    pub(super) fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let width = self.bounds.map_or(window.viewport_size().width, |b| b.size.width);
        let fold = Fold::of(width.into());
        let whole = fold == Fold::Whole;
        let b = |id: &'static str, icon: &'static str, label: &'static str| IconButton::new(id, icon, tr(label));
        let line = || div().w(px(1.)).h(px(24.)).bg(c.outline_variant);
        let does = |f: fn(&mut Self, &mut Context<Self>)| {
            cx.listener(move |t: &mut Self, _: &ClickEvent, _, cx| {
                f(t, cx);
                cx.notify();
            })
        };
        let tools = div()
            .id("canvas-tools")
            .debug_selector(|| "canvas-tools".into())
            .role(Role::Toolbar)
            .aria_label(tr("Canvas tools"))
            .flex()
            .items_center()
            .gap(px(4.))
            .p(px(8.))
            .h(px(HEIGHT))
            .rounded_full()
            .bg(c.surface_container)
            .shadow(elevation(&c, 3))
            .when(whole, |d| d.child(b("c-fit", "unfold_more", "Fit").on_click(does(|t, _| t.fit()))))
            .child(b("c-out", "remove", "Zoom out").on_click(does(|t, _| t.zoom_by(1.0 / 1.25))))
            .when(fold != Fold::Narrow, |d| {
                d.child(
                    div()
                        .min_w(px(48.))
                        .flex()
                        .justify_center()
                        .type_style(typescale::LABEL_LARGE)
                        .figures()
                        .text_color(c.on_surface)
                        .child(format!("{:.0}%", self.view.zoom * 100.0)),
                )
            })
            .child(b("c-in", "add", "Zoom in").on_click(does(|t, _| t.zoom_by(1.25))))
            .child(line())
            .child(b("c-undo", "undo", "Undo").disabled(!self.can_undo()).on_click(does(|t, _| {
                t.undo();
            })))
            .child(b("c-redo", "redo", "Redo").disabled(!self.can_redo()).on_click(does(|t, _| {
                t.redo();
            })));
        let tools = if whole {
            tools
                .child(b("c-del", "delete", "Delete").disabled(self.nothing_selected()).on_click(does(|t, _| {
                    t.board.delete_selected();
                })))
                .child(line())
                .child(
                    b("c-traffic", "monitoring", "Traffic flow")
                        .selected(self.traffic)
                        .on_click(does(|t, _| t.traffic = !t.traffic)),
                )
                .child(
                    b("c-map", "minimap", "Minimap")
                        .selected(self.notes.minimap)
                        .on_click(does(|t, _| t.toggle_minimap())),
                )
                .child(
                    b("c-rules", "alt_route", "Test rules")
                        .selected(self.testing_rules())
                        .disabled(!self.on_core())
                        .on_click(cx.listener(|t, _: &ClickEvent, window, cx| t.toggle_rules(window, cx))),
                )
                .child(line())
                .child(
                    b("c-mine", "description", "My settings")
                        .selected(self.source == Source::Mine)
                        .on_click(does(Self::show_mine)),
                )
                .child(
                    b("c-demo", "account_tree", "Example")
                        .selected(self.source == Source::Demo)
                        .on_click(does(|t, _| t.show(Source::Demo))),
                )
                .child(
                    b("c-big", "speed", "Test")
                        .selected(self.source == Source::Big)
                        .on_click(does(|t, _| t.show(Source::Big))),
                )
        } else {
            tools.child(line()).child(b("c-more", "more_vert", "More options").on_click(cx.listener(
                |t, e: &ClickEvent, window, cx| {
                    let entries = t.more(cx);
                    t.show_above(entries, e, window, cx);
                },
            )))
        };
        div().absolute().bottom(px(BELOW)).left_0().right_0().flex().justify_center().child(
            div().id("canvas-toolbar").occlude().flex().items_center().gap(px(8.)).child(tools).child(
                div().debug_selector(|| "canvas-add".into()).child(
                    IconButton::new("c-add", "add", tr("Add a block"))
                        .style(IconButtonStyle::Filled)
                        .size(crate::ui::ButtonSize::Medium)
                        .on_click(cx.listener(|t, e: &ClickEvent, window, cx| {
                            let entries = t.add_entries(t.add_place(), cx);
                            t.show_above(entries, e, window, cx);
                        })),
                ),
            ),
        )
    }

    /// A menu of a button of the toolbar's: above it, its right side by the button's.
    fn show_above(&mut self, entries: Vec<MenuEntry>, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let bottom = self.bounds.map_or(window.viewport_size().height, |b| b.bottom());
        let at = point(e.position().x + px(28.), bottom - px(BELOW + HEIGHT + 8.));
        self.show_menu(entries, at, Anchor::BottomRight, window, cx);
    }

    fn nothing_selected(&self) -> bool {
        self.board.selected.is_empty() && self.board.selected_links.is_empty()
    }

    /// (each time reads the file again: the settings may have changed)
    fn show_mine(&mut self, cx: &mut Context<Self>) {
        self.show(Source::Mine);
        self.read_mine(cx);
    }

    /// What the folded toolbar has no room for.
    fn more(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let page = cx.entity().downgrade();
        let item = |label: &str, icon: &'static str, f: fn(&mut CanvasPage)| {
            let run = act(page.clone(), move |p| {
                f(p);
                true
            });
            MenuEntry::item(tr(label), run).icon(icon)
        };
        let (mine, rules) = (page.clone(), page.clone());
        let read_mine = move |_: &mut Window, cx: &mut gpui::App| {
            let _ = mine.update(cx, |p, cx| {
                p.show_mine(cx);
                cx.notify();
            });
        };
        let mut out = vec![
            item("Fit", "unfold_more", |p| p.fit()).shortcut("Ctrl+0"),
            item("Delete", "delete", |p| {
                p.board.delete_selected();
            })
            .shortcut("Delete")
            .disabled(self.nothing_selected()),
            MenuEntry::Separator,
            item("Traffic flow", "monitoring", |p| p.traffic = !p.traffic).checked(self.traffic),
            item("Minimap", "minimap", |p| p.toggle_minimap()).checked(self.notes.minimap),
            MenuEntry::item(tr("Test rules"), move |window: &mut Window, cx: &mut gpui::App| {
                let _ = rules.update(cx, |p, cx| p.toggle_rules(window, cx));
            })
            .icon("alt_route")
            .checked(self.testing_rules())
            .disabled(!self.on_core()),
            MenuEntry::Separator,
            MenuEntry::item(tr("My settings"), read_mine).icon("description").checked(self.source == Source::Mine),
            item("Example", "account_tree", |p| p.show(Source::Demo)).checked(self.source == Source::Demo),
            item("Test", "speed", |p| p.show(Source::Big)).checked(self.source == Source::Big),
        ];
        // (with "Test rules")
        out.splice(6..6, self.look_entries(cx));
        out
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, WindowAppearance, size};

    use super::*;
    use crate::theme::ThemeSettings;

    #[gpui::test]
    fn the_toolbar_fits_every_width(cx: &mut TestAppContext) {
        proxydock_core::i18n::apply(&serde_json::json!({"language": "ko"}));
        cx.update(|cx| {
            cx.set_global(Theme::build(ThemeSettings::default(), WindowAppearance::Dark));
            super::super::bind_keys(cx);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
        for width in [360., 389., 390., 420., 599., 711., 712., 900.] {
            cx.simulate_resize(size(px(width), px(700.)));
            page.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            // (the width drawn for is the last frame's)
            page.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            let tools = cx.debug_bounds("canvas-tools").unwrap();
            let add = cx.debug_bounds("canvas-add").unwrap();
            assert!(tools.left() >= px(8.) || width < 390., "{width}: {tools:?}");
            assert!(tools.left() >= px(0.) && add.right() <= px(width), "{width}: {tools:?} {add:?}");
        }
    }

    #[gpui::test]
    fn what_does_not_fit_is_in_the_menu(cx: &mut TestAppContext) {
        proxydock_core::i18n::apply(&serde_json::json!({"language": "ko"}));
        cx.update(|cx| {
            cx.set_global(Theme::build(ThemeSettings::default(), WindowAppearance::Dark));
            super::super::bind_keys(cx);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| CanvasPage::empty(cx));
        cx.simulate_resize(size(px(420.), px(700.)));
        for _ in 0..2 {
            page.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
        // the last button of the toolbar
        let tools = cx.debug_bounds("canvas-tools").unwrap();
        let more = point(tools.right() - px(28.), tools.center().y);
        cx.simulate_click(more, Modifiers::default());
        cx.run_until_parked();
        let (at, anchor) = page.read_with(cx, |p, _| (p.menu.as_ref().expect("a menu").1, p.menu_anchor));
        assert_eq!(anchor, Anchor::BottomRight);
        assert!(at.y <= tools.top(), "above the toolbar");
    }
}
