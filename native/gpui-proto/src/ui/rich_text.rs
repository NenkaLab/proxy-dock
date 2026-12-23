//! Text with bold, fixed-width and linked parts in it, wrapped as one. A link opens in the browser.

use gpui::{
    AnyElement, App, ElementId, FontWeight, HighlightStyle, InteractiveText, IntoElement, StyledText, UnderlineStyle,
    px,
};

use crate::{
    theme::{Theme, look::Look},
    work::about::Span,
};

pub fn rich_text(id: impl Into<ElementId>, spans: &[Span], cx: &App) -> AnyElement {
    let c = *Theme::colors(cx);
    let (mut text, mut marks, mut fixed) = (String::new(), Vec::new(), Vec::new());
    let (mut linked, mut to) = (Vec::new(), Vec::new());
    for s in spans {
        let at = text.len();
        text.push_str(&s.text);
        let range = at..text.len();
        if s.bold || s.code || s.link.is_some() {
            let line = UnderlineStyle { thickness: px(1.), color: Some(c.primary), wavy: false };
            marks.push((
                range.clone(),
                HighlightStyle {
                    font_weight: s.bold.then_some(FontWeight::BOLD),
                    background_color: s.code.then_some(c.surface_container_highest),
                    color: s.link.is_some().then_some(c.primary),
                    underline: s.link.is_some().then_some(line),
                    ..Default::default()
                },
            ));
        }
        if s.code {
            fixed.push((range.clone(), Look::get(cx).mono()));
        }
        if let Some(link) = &s.link {
            linked.push(range);
            to.push(link.clone());
        }
    }
    let text = StyledText::new(text).with_highlights(marks).with_font_family_overrides(fixed);
    if linked.is_empty() {
        return text.into_any_element();
    }
    InteractiveText::new(id, text).on_click(linked, move |i, _, cx| cx.open_url(&to[i])).into_any_element()
}
