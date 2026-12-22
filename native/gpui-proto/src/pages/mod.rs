//! The trial's pages. Each page is its own entity with its own state, so a busy page (the live log) re-renders
//! without touching the others.

pub mod canvas;
pub mod gallery;
pub mod home;
pub mod live;
pub mod settings;
pub mod speed;
pub mod theme;

use gpui::{App, Div, IntoElement, ParentElement, Role, SharedString, Styled, Window, div, prelude::*, px};

use crate::{
    layout::{NavKind, SizeClass},
    theme::{Theme, typescale},
    ui::StyledExt,
};

/// The widest a page's content gets; wider windows centre it.
pub const MAX_CONTENT: f32 = 1040.0;

/// Width available to a page's content in this window.
pub fn content_width(window: &Window) -> f32 {
    let w = f32::from(window.viewport_size().width);
    let class = SizeClass::of(w);
    let nav = match class.nav() {
        NavKind::Bar => 0.0,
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
pub fn section(title: &'static str, cx: &App) -> Div {
    let c = Theme::colors(cx);
    div().flex().flex_col().gap(px(12.)).child(
        div()
            .id(SharedString::from(format!("section-{title}")))
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(title)
            .type_style(typescale::TITLE_MEDIUM.emphasized())
            .text_color(c.on_surface_variant)
            .child(title),
    )
}

/// A group of settings: its title (with `end` at the row's end), what is in it goes under that.
pub fn group(title: impl Into<SharedString>, end: Option<gpui::AnyElement>, cx: &App) -> Div {
    let (c, title) = (Theme::colors(cx), title.into());
    div().w_full().flex().flex_col().gap(crate::theme::space::M).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id(SharedString::from(format!("group-{title}")))
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(title.clone())
                    .type_style(typescale::TITLE_SMALL)
                    .text_color(c.primary)
                    .child(title),
            )
            .children(end),
    )
}
