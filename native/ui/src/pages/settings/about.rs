//! The About tab: version, engines, folder, links and licences; and the page the how-to or a licence is read on.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, IntoElement, ListAlignment, ListOffset, ListState,
    ParentElement, Role, SharedString, Styled, Window, div, list as rows, prelude::*, px,
};
use routedock_core::i18n::tr;

use super::{MAX_CONTENT, SettingsPage};
use crate::{
    layout::SizeClass,
    theme::{Theme, look::Look, shape, typescale},
    ui::{
        IconButton, ListItem, StyledExt, Tabs, focus_ring_inside,
        list_item::list,
        select_text::{TextSelection, area, rich_text},
    },
    work::{
        about::{Block, Span, command_line, how_to, licenses, links},
        settings::{Tab, find::Hit},
    },
};

/// under this a table's cells stand under each other
const TABLE: f32 = 520.0;
/// how far an arrow key moves the text
const STEP: f32 = 48.0;

/// What is being read, over the settings.
pub(super) struct Reading {
    title: SharedString,
    /// its chapters (one without a name: no tabs)
    chapters: Vec<(SharedString, Rc<Vec<Block>>)>,
    at: usize,
    scroll: ListState,
    /// what of the chapter is selected
    selection: Entity<TextSelection>,
    focus: FocusHandle,
    /// what had the keyboard before
    back: Option<FocusHandle>,
}

impl SettingsPage {
    pub(super) fn about_groups(&self, cx: &mut Context<Self>) -> Vec<(usize, AnyElement)> {
        let c = *Theme::colors(cx);
        let color = c.surface_container;
        let icon = |name: &'static str| crate::ui::Icon::new(name).size(px(24.)).color(c.on_surface_variant);
        let app = [
            ListItem::new("about-version", "RouteDock").supporting(self.about.version()).leading("shield"),
            ListItem::new("about-help", tr("How to use"))
                .leading("help")
                .trailing(icon("chevron_right"))
                .mark(self.find.mark("about-help"))
                .on_click(cx.listener(|this, _, window, cx| this.read_help(window, cx))),
            ListItem::new("about-cli", tr("Command line"))
                .supporting(tr("How each RouteDock program is used"))
                .leading("terminal")
                .trailing(icon("chevron_right"))
                .mark(self.find.mark("about-cli"))
                .on_click(cx.listener(|this, _, window, cx| this.read_command_line(window, cx))),
        ];
        let words = div()
            .type_style(typescale::BODY_MEDIUM)
            .text_color(c.on_surface_variant)
            .child(tr("Makes and runs proxies, VPN servers and DNS servers from inbound and outbound blocks."));
        let engines = self.about.engines().into_iter().map(|(name, text)| {
            ListItem::new(format!("engine-{name}"), name).supporting(text).leading("memory").wrap()
        });
        let folder = self.about.folder().to_string();
        let open = folder.clone();
        let data = ListItem::new("about-folder", tr("Settings and data"))
            .supporting(folder.clone())
            .leading("folder_open")
            .wrap()
            .mark(self.find.mark("about-folder"))
            .when(!folder.is_empty(), |d| {
                d.trailing(
                    IconButton::new("about-folder-open", "open_in_new", tr("Open folder"))
                        .on_click(move |_, _, cx| cx.open_with_system(std::path::Path::new(&open))),
                )
            });
        let web = links().into_iter().map(|(id, name, to)| {
            ListItem::new(format!("about-{id}"), name)
                .supporting(to.trim_start_matches("https://").to_string())
                .leading("info")
                .trailing(icon("open_in_new"))
                .on_click(move |_, _, cx| cx.open_url(&to))
        });
        let texts = licenses().into_iter().enumerate().map(|(i, (name, _))| {
            let mark = (i == 0).then(|| self.find.mark("about-licenses")).flatten();
            ListItem::new(format!("license-{i}"), name)
                .leading("description")
                .trailing(icon("chevron_right"))
                .mark(mark)
                .on_click(cx.listener(move |this, _, window, cx| this.read_license(i, window, cx)))
        });
        let (engines, web, texts) = (list(color, engines), list(color, web), list(color, texts));
        let group = |title: &str, cx: &App| super::super::group(tr(title), None, cx);
        vec![
            (3, group("About", cx).child(words).child(list(color, app)).into_any_element()),
            (4, group("Engines", cx).child(engines).into_any_element()),
            (1, group("Settings folder", cx).child(list(color, [data])).into_any_element()),
            (2, group("Links", cx).child(web).into_any_element()),
            (7, group("Licenses", cx).child(texts).into_any_element()),
        ]
    }

    /// What the search finds here.
    pub(super) fn about_finds(&self) -> Vec<Hit> {
        let of = |key: &str, name: &str, desc: &str| {
            let desc = if desc.is_empty() { String::new() } else { tr(desc) };
            Hit::new(key, tr(name), desc, Tab::About, String::new())
        };
        vec![
            of("about-help", "How to use", ""),
            of("about-cli", "Command line", "How each RouteDock program is used"),
            of("about-folder", "Settings folder", "Settings and data"),
            of(
                "about-licenses",
                "Licenses",
                "Licenses of the fonts and open source components included in this program",
            ),
        ]
    }

    fn read_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = how_to().into_iter().map(|(title, blocks)| (title.into(), Rc::new(blocks))).collect();
        self.read(tr("How to use").into(), all, window, cx);
    }

    fn read_command_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // (the window's program is beside the others)
        let exe = std::env::current_exe().unwrap_or_default();
        let all = command_line(exe.parent().unwrap_or(&exe));
        let all = all.into_iter().map(|(title, blocks)| (title.into(), Rc::new(blocks))).collect();
        self.read(tr("Command line").into(), all, window, cx);
    }

    fn read_license(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, text)) = licenses().into_iter().nth(i) else { return };
        let lines = text.lines().map(|l| Block::Plain(l.trim_end().into())).collect();
        self.read(name.into(), vec![("".into(), Rc::new(lines))], window, cx);
    }

    fn read(
        &mut self,
        title: SharedString,
        chapters: Vec<(SharedString, Rc<Vec<Block>>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (focus, back) = (cx.focus_handle(), window.focused(cx));
        window.focus(&focus, cx);
        let scroll = ListState::new(chapters.first().map_or(0, |c| c.1.len()), ListAlignment::Top, px(400.));
        let blocks = chapters.first().map_or(&[][..], |c| &c.1);
        let selection = cx.new(|_| TextSelection::new(texts(blocks), scroll.clone(), focus.clone()));
        cx.observe(&selection, |_, _, cx| cx.notify()).detach();
        self.reading = Some(Reading { title, chapters, at: 0, scroll, selection, focus, back });
        cx.notify();
    }

    /// Back to the settings, where the keyboard was.
    pub(super) fn stop_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.reading.take() else { return };
        if let Some(back) = r.back {
            // (its row is drawn again by then)
            window.defer(cx, move |window, cx| window.focus(&back, cx));
        }
        cx.notify();
    }

    fn chapter(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.reading.as_mut().filter(|r| r.at != i && i < r.chapters.len()) {
            r.at = i;
            r.scroll.reset(r.chapters[i].1.len());
            let new = TextSelection::new(texts(&r.chapters[i].1), r.scroll.clone(), r.focus.clone());
            r.selection.update(cx, |s, _| *s = new);
            cx.notify();
        }
    }

    fn reading_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.reading else { return };
        if r.selection.update(cx, |s, cx| s.key(e, window, cx)) {
            return cx.stop_propagation();
        }
        let page = r.scroll.viewport_bounds().size.height * 0.9;
        let text = r.focus.is_focused(window);
        match e.keystroke.key.as_str() {
            "escape" => self.stop_reading(window, cx),
            "down" if text => r.scroll.scroll_by(px(STEP)),
            "up" if text => r.scroll.scroll_by(px(-STEP)),
            "pagedown" => r.scroll.scroll_by(page),
            "space" if text => r.scroll.scroll_by(if e.keystroke.modifiers.shift { -page } else { page }),
            "pageup" => r.scroll.scroll_by(-page),
            "home" if text => r.scroll.scroll_to(ListOffset::default()),
            "end" if text => r.scroll.scroll_to_end(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn reading_page(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.reading.as_ref()?;
        let c = *Theme::colors(cx);
        let margin = SizeClass::of(f32::from(window.viewport_size().width)).margin();
        let column = |el: gpui::Div| {
            div().w_full().flex().justify_center().px(px(margin)).child(el.w_full().min_w_0().max_w(px(MAX_CONTENT)))
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            // (the button's picture, not its edge, is at the page's edge)
            .ml(px(-12.))
            .child(
                IconButton::new("reading-back", "arrow_back", tr("Back"))
                    .on_click(cx.listener(|this, _, window, cx| this.stop_reading(window, cx))),
            )
            .child(
                div()
                    .id("reading-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(r.title.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .type_style(typescale::HEADLINE_SMALL.emphasized())
                    .text_color(c.on_surface)
                    .child(r.title.clone()),
            );
        let tabs = (r.chapters.len() > 1).then(|| {
            let tabs = Tabs::new("reading-tabs", r.title.clone(), r.at)
                .on_select(cx.listener(|this, i: &usize, _, cx| this.chapter(*i, cx)));
            r.chapters.iter().fold(tabs, |t, (name, _)| t.item(name.clone()))
        });
        let blocks = r.chapters[r.at].1.clone();
        let (n, narrow) = (blocks.len(), width < TABLE);
        let selection = r.selection.clone();
        let text = rows(r.scroll.clone(), move |i, _, cx| {
            let last = if i + 1 == n { 32. } else { 0. };
            let el = block(i, &blocks[i], narrow, &selection, cx);
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(px(margin))
                .pb(px(last))
                .child(div().w_full().min_w_0().max_w(px(MAX_CONTENT)).child(el))
                .into_any_element()
        })
        .size_full();
        let text = area(&r.selection, div().size_full().child(text), cx);
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .on_key_down(cx.listener(|this, e, window, cx| this.reading_key(e, window, cx)))
                .child(column(head).pt(px(margin)))
                .children(tabs.map(|t| column(div().child(t)).pt(px(8.))))
                .child(
                    div()
                        .id("reading-text")
                        .debug_selector(|| "reading-text".into())
                        .role(Role::Group)
                        .aria_label(r.chapters[r.at].0.clone())
                        .track_focus(&r.focus)
                        .tab_stop(true)
                        .focus_visible(|s| s.shadow(focus_ring_inside(&c)))
                        .flex_1()
                        .min_h_0()
                        .pt(px(16.))
                        .child(text),
                )
                .child(crate::ui::scrollbar::over("reading-text", &r.scroll))
                .into_any_element(),
        )
    }
}

/// The text of each block's parts, as `block` draws them.
fn texts(blocks: &[Block]) -> Vec<Vec<String>> {
    let of = |spans: &Vec<Span>| spans.iter().map(|s| s.text.as_str()).collect::<String>();
    let text = |b: &Block| match b {
        Block::Heading(t) | Block::Plain(t) => vec![t.clone()],
        Block::Text(spans) | Block::Point(_, spans) => vec![of(spans)],
        Block::Row { cells, .. } => cells.iter().map(of).collect(),
    };
    blocks.iter().map(text).collect()
}

/// One block of what is read, with the space over it.
fn block(i: usize, b: &Block, narrow: bool, selection: &Entity<TextSelection>, cx: &App) -> AnyElement {
    let c = *Theme::colors(cx);
    let part = |k: usize, spans: &[Span]| rich_text(selection, i, k, spans, cx);
    let plain = |text: &String| part(0, &[Span { text: text.clone(), ..Default::default() }]);
    let body = || div().type_style(typescale::BODY_LARGE).text_color(c.on_surface);
    match b {
        Block::Heading(text) => div()
            .id(SharedString::from(format!("read-{i}")))
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(text.clone())
            .pt(px(if i == 0 { 0. } else { 32. }))
            .type_style(typescale::TITLE_LARGE.emphasized())
            .text_color(c.primary)
            .child(plain(text))
            .into_any_element(),
        Block::Text(spans) => body().pt(px(12.)).child(part(0, spans)).into_any_element(),
        Block::Point(depth, spans) => body()
            .pt(px(8.))
            .pl(px(*depth as f32 * 24.))
            .flex()
            .child(div().flex_none().w(px(24.)).text_color(c.on_surface_variant).child("•"))
            .child(div().flex_1().min_w_0().child(part(0, spans)))
            .into_any_element(),
        Block::Row { cells, head } => {
            let cell = |(k, spans): (usize, &Vec<Span>)| {
                let first = k == 0;
                div()
                    .min_w_0()
                    .when(!narrow && first, |d| d.flex_none().w(px(208.)))
                    .when(!narrow && !first, |d| d.flex_1())
                    .when(first || *head, |d| d.text_color(c.on_surface))
                    .child(part(k, spans))
            };
            div()
                .when(*head, |d| d.pt(px(16.)))
                .child(
                    div()
                        .px(px(16.))
                        .py(px(if *head { 8. } else { 12. }))
                        .flex()
                        .when(narrow, |d| d.flex_col().gap(px(4.)))
                        .when(!narrow, |d| d.gap(px(16.)))
                        .type_style(if *head { typescale::LABEL_LARGE } else { typescale::BODY_MEDIUM })
                        .text_color(c.on_surface_variant)
                        .when(*head, |d| d.rounded(shape::SMALL).bg(c.surface_container_high))
                        .when(!*head, |d| d.border_b_1().border_color(c.outline_variant))
                        .children(cells.iter().enumerate().map(cell)),
                )
                .into_any_element()
        }
        Block::Plain(line) => div()
            .type_style(typescale::BODY_MEDIUM)
            .font_family(Look::get(cx).mono())
            .text_color(c.on_surface)
            .child(plain(line))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};
    use serde_json::json;

    use super::*;

    #[gpui::test]
    fn the_how_to_is_read_by_keys_and_left(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::text_field::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| SettingsPage::new(cx));
        cx.simulate_resize(size(px(500.), px(600.)));
        page.update_in(cx, |p, window, cx| {
            p.core_settings(&json!({"values": {"timeout": 300}}), cx);
            p.core_about(&json!({"version": "3.0", "app_dir": "C:\\x", "engines": null}), cx);
            p.show(Tab::About, cx);
            assert_eq!(p.about_groups(cx).len(), 5);
            p.read_help(window, cx);
        });
        cx.run_until_parked();
        let top = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |p, _| p.reading.as_ref().map(|r| (r.at, r.scroll.logical_scroll_top().item_ix)))
        };
        assert_eq!(top(cx), Some((0, 0)));
        cx.simulate_keystrokes("pagedown pagedown");
        cx.run_until_parked();
        assert!(top(cx).is_some_and(|t| t.1 > 0), "{:?}", top(cx));
        // another chapter starts at its top, and has all it holds drawn (tables too)
        for i in 1..page.read_with(cx, |p, _| p.reading.as_ref().unwrap().chapters.len()) {
            page.update(cx, |p, cx| p.chapter(i, cx));
            cx.run_until_parked();
            assert_eq!(top(cx), Some((i, 0)));
            cx.simulate_keystrokes("end");
            cx.run_until_parked();
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(top(cx), None);
        // how the programs are used: every chapter is drawn, and all of one copied
        page.update_in(cx, |p, window, cx| p.read_command_line(window, cx));
        cx.run_until_parked();
        let programs = routedock_core::cli::programs();
        assert_eq!(page.read_with(cx, |p, _| p.reading.as_ref().unwrap().chapters.len()), programs.len());
        page.update(cx, |p, cx| p.chapter(1, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("secondary-a secondary-c");
        let all = cx.read_from_clipboard().unwrap().text().unwrap();
        for (what, _) in programs[1].parts.iter().flat_map(|p| p.rows) {
            assert!(all.contains(what), "{what}: {all}");
        }
        cx.simulate_keystrokes("escape");
        page.update_in(cx, |p, window, cx| p.read_license(1, window, cx));
        cx.run_until_parked();
        assert_eq!(top(cx), Some((0, 0)));
    }

    #[gpui::test]
    fn what_is_read_is_selected_and_copied(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| SettingsPage::new(cx));
        cx.simulate_resize(size(px(700.), px(500.)));
        page.update_in(cx, |p, window, cx| {
            p.core_settings(&json!({"values": {"timeout": 300}}), cx);
            let lines = (0..200).map(|i| Block::Plain(format!("line {i}"))).collect();
            p.show(Tab::About, cx);
            p.read("Text".into(), vec![("".into(), Rc::new(lines))], window, cx);
        });
        cx.run_until_parked();
        let copied = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |p, cx| p.reading.as_ref().unwrap().selection.read(cx).selected.copy())
        };
        let (text, none) = (cx.debug_bounds("reading-text").unwrap(), gpui::Modifiers::default());
        let (left, press) = (gpui::MouseButton::Left, gpui::point(px(30.), text.top() + px(20.)));
        // from the first line down, out of the window: it scrolls on for as long as the button is held
        cx.simulate_mouse_down(press, left, none);
        assert_eq!(copied(cx), None);
        cx.simulate_mouse_move(gpui::point(px(400.), text.top() + px(60.)), Some(left), none);
        assert!(copied(cx).unwrap().starts_with("line 0\nline 1"), "{:?}", copied(cx));
        cx.simulate_mouse_move(gpui::point(px(400.), text.bottom() + px(200.)), Some(left), none);
        let before = copied(cx).unwrap().lines().count();
        for _ in 0..40 {
            cx.executor().advance_clock(std::time::Duration::from_millis(16));
            cx.run_until_parked();
        }
        let after = copied(cx).unwrap().lines().count();
        assert!(after > before + 20, "{before} {after}");
        cx.simulate_mouse_up(gpui::point(px(400.), text.bottom() + px(200.)), left, none);
        cx.simulate_mouse_move(press, None, none);
        assert_eq!(copied(cx).unwrap().lines().count(), after);
        // all of it, onto the clipboard
        cx.simulate_keystrokes("secondary-a secondary-c");
        let all = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!((all.lines().count(), all.lines().last()), (200, Some("line 199")));
        cx.simulate_mouse_down(press, gpui::MouseButton::Right, none);
        cx.run_until_parked();
        assert_eq!(copied(cx).unwrap().lines().count(), 200);
    }
}
