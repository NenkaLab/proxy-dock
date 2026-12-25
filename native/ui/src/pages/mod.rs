//! The trial's pages. Each page is its own entity with its own state, so a busy page (the live log) re-renders
//! without touching the others.

pub mod canvas;
pub mod conn;
pub mod conns;
pub mod home;
mod log_lines;
pub mod logs;
pub mod network;
pub mod profiles;
pub mod routines;
pub mod setfile;
pub mod settings;
pub mod speed;
pub mod stats;
pub mod welcome;
pub mod wizard;

use gpui::{App, Div, IntoElement, ParentElement, Role, SharedString, Styled, Window, div, prelude::*, px};

use crate::{
    layout::{NavKind, SizeClass},
    theme::{Theme, typescale},
    ui::{RowAction, StyledExt, row_actions::titled},
};

/// The widest a page's content gets; wider windows centre it.
pub const MAX_CONTENT: f32 = 1040.0;

/// Width available to a page's content in this window.
pub fn content_width(window: &Window) -> f32 {
    let w = f32::from(window.viewport_size().width);
    let class = SizeClass::of(w);
    let nav = match class.nav() {
        NavKind::Modal => 0.0,
        NavKind::Rail => 96.0,
        NavKind::ExpandedRail => 240.0,
    };
    (w - nav - 2.0 * class.margin()).clamp(0.0, MAX_CONTENT)
}

pub fn page_title(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let text = text.into();
    let c = Theme::colors(cx);
    div()
        .id(SharedString::from(format!("title-{text}")))
        .role(Role::Heading)
        .aria_level(1)
        .aria_label(text.clone())
        .type_style(typescale::HEADLINE_LARGE.emphasized())
        .text_color(c.on_surface)
        .child(text)
}

/// A titled section: returns the column to put its content in.
pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    section_with(title, Vec::new(), cx)
}

/// A section with buttons (for all of it) at its title's end.
pub fn section_with(title: impl Into<SharedString>, actions: Vec<RowAction>, cx: &App) -> Div {
    let title = title.into();
    let c = Theme::colors(cx);
    let style = typescale::TITLE_MEDIUM.emphasized();
    let head = div()
        .id(SharedString::from(format!("section-{title}")))
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(title.clone())
        .type_style(style)
        .text_color(c.on_surface_variant)
        .child(title.clone());
    // (as high with the button as without: what is under it stays put)
    div().flex().flex_col().gap(px(12.)).child(titled(title, style, head, actions).height(px(24.)))
}

/// A group of settings: its title (with `end` at the row's end), what is in it goes under that.
pub fn group(title: impl Into<SharedString>, end: Option<gpui::AnyElement>, cx: &App) -> Div {
    let head = div().flex().items_center().justify_between().child(group_title(title.into(), cx)).children(end);
    div().w_full().flex().flex_col().gap(crate::theme::space::M).child(head)
}

/// A group with buttons (for all of it) at its title's end.
pub fn group_with(title: impl Into<SharedString>, actions: Vec<RowAction>, cx: &App) -> Div {
    let title = title.into();
    let head = titled(title.clone(), typescale::TITLE_SMALL, group_title(title, cx), actions);
    div().w_full().flex().flex_col().gap(crate::theme::space::M).child(head)
}

fn group_title(title: SharedString, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(SharedString::from(format!("group-{title}")))
        .debug_selector(|| "group-title".into())
        // (a long title goes on in the next line instead of over what is beside the group)
        .min_w_0()
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(title.clone())
        .type_style(typescale::TITLE_SMALL)
        .text_color(Theme::colors(cx).primary)
        .child(title)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext, Window};

    use super::*;

    struct Narrow;
    impl Render for Narrow {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let title = "Proxy-Standardwerte (gelten für Einträge, die in einem Proxy auf 'Global verwenden' stehen)";
            div().w(px(200.)).child(group(title, None, cx))
        }
    }

    #[gpui::test]
    fn a_long_group_title_stays_in_its_column(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (_, cx) = cx.add_window_view(|_, _| Narrow);
        cx.run_until_parked();
        let title = cx.debug_bounds("group-title").unwrap();
        assert!(title.size.width <= px(200.), "{title:?}");
        assert!(title.size.height > px(30.), "more than one line: {title:?}");
    }
}
