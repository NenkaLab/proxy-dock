//! The window: our own 48px title bar (Windows keeps snap layouts through the caption hit test), then the
//! navigation and the current page, laid out by the window's size class.

use gpui::{
    AnimationExt as _, AnimationPhase, AnyView, AppContext, Context, Entity, FocusHandle, IntoElement, ParentElement,
    Render, Role, SharedString, SpringAnimation, Styled, Window, WindowControlArea, div, prelude::*, px,
};

use crate::{
    layout::{NavKind, SizeClass},
    pages::{MAX_CONTENT, canvas::CanvasPage, gallery::GalleryPage, home::HomePage, live::LivePage, theme::ThemePage},
    theme::{Theme, motion, typescale},
    ui::{Icon, StyledExt, nav::NavItem, nav::Navigation},
    work::metrics,
};

pub struct AppView {
    page: usize,
    home: Entity<HomePage>,
    gallery: Entity<GalleryPage>,
    live: Entity<LivePage>,
    canvas: Entity<CanvasPage>,
    theme: Entity<ThemePage>,
    focus: FocusHandle,
    first_frame: bool,
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // follow the system's light/dark switch and accent colour
        cx.observe_window_appearance(window, |_, _, cx| Theme::sync_system(cx)).detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let canvas = cx.new(CanvasPage::new);
        connect_core(canvas.downgrade(), cx);
        Self {
            page: 0,
            home: cx.new(HomePage::new),
            gallery: cx.new(GalleryPage::new),
            live: cx.new(|cx| LivePage::new(None, cx)),
            canvas,
            theme: cx.new(|_| ThemePage),
            focus,
            first_frame: true,
        }
    }

    fn items() -> Vec<NavItem> {
        [
            ("홈", "home"),
            ("구성 요소", "tune"),
            ("실시간", "monitoring"),
            ("캔버스", "account_tree"),
            ("테마", "palette"),
        ]
        .into_iter()
        .map(|(l, i)| NavItem { label: l.into(), icon: i })
        .collect()
    }

    fn page_view(&self) -> AnyView {
        match self.page {
            0 => self.home.clone().into(),
            1 => self.gallery.clone().into(),
            2 => self.live.clone().into(),
            3 => self.canvas.clone().into(),
            _ => self.theme.clone().into(),
        }
    }

    fn title_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let maximized = window.is_maximized();
        let caption = |id: &'static str, area: WindowControlArea, glyph: gpui::AnyElement, close: bool| {
            let hover = if close { gpui::Hsla::from(gpui::rgb(0xc42b1c)) } else { c.on_surface.opacity(0.08) };
            div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .hover(move |s| s.bg(hover))
                .child(glyph)
        };
        let line = |w: f32, h: f32| div().w(px(w)).h(px(h)).bg(c.on_surface);
        let max_glyph =
            div().size(px(10.)).border_1().border_color(c.on_surface).when(maximized, |d| d.rounded(px(2.)));
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.))
            .w_full()
            .bg(c.surface)
            .child(
                div()
                    .id("drag")
                    .flex()
                    .flex_1()
                    .h_full()
                    .items_center()
                    .gap(px(12.))
                    .pl(px(16.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(Icon::new("shield").size(px(20.)).color(c.primary))
                    .child(
                        div()
                            .type_style(typescale::TITLE_SMALL)
                            .text_color(c.on_surface)
                            .child("ProxyDock · GPUI 시험"),
                    ),
            )
            .when(cfg!(windows), |d| {
                d.child(caption("min", WindowControlArea::Min, line(10., 1.).into_any_element(), false))
                    .child(caption("max", WindowControlArea::Max, max_glyph.into_any_element(), false))
                    .child(caption(
                        "close",
                        WindowControlArea::Close,
                        Icon::new("close").size(px(18.)).color(c.on_surface).into_any_element(),
                        true,
                    ))
            })
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_frame {
            self.first_frame = false;
            let live = self.live.clone();
            window.on_next_frame(move |_, cx| {
                let ms = metrics::since_start_ms();
                eprintln!("first frame: {ms:.0} ms");
                live.update(cx, |l, _| l.set_first_frame(ms));
            });
        }
        let c = *Theme::colors(cx);
        let width = f32::from(window.viewport_size().width);
        let class = SizeClass::of(width);
        let nav_kind = class.nav();
        let margin = class.margin();

        let nav =
            Navigation::new(nav_kind, Self::items(), self.page).on_select(cx.listener(|this, i: &usize, _, cx| {
                this.page = *i;
                cx.notify();
            }));

        // the page fades and rises in (Expressive fade-through); keyed by page so each switch replays it
        let rise = div().w_full().child(self.page_view()).with_spring(
            SharedString::from(format!("page-rise-{}", self.page)),
            SpringAnimation::new(motion::SPATIAL_DEFAULT).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
            |d, p| d.mt(px(24.0 * (1.0 - p.0))),
        );
        let page = div().w_full().max_w(px(MAX_CONTENT)).child(rise).with_spring(
            SharedString::from(format!("page-fade-{}", self.page)),
            SpringAnimation::new(motion::EFFECTS_DEFAULT).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
            |d, p| d.opacity(p.0.clamp(0.0, 1.0)),
        );
        // the canvas fills the space (it pans itself); the other pages scroll in a centred column
        let full = self.page == 3;
        let content = div()
            .id("content")
            .role(Role::Main)
            .aria_label("내용")
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .when(full, |d| {
                d.overflow_hidden().child(div().size_full().child(self.page_view()).with_spring(
                    SharedString::from("page-fade-3"),
                    SpringAnimation::new(motion::EFFECTS_DEFAULT).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
                    |d, p| d.opacity(p.0.clamp(0.0, 1.0)),
                ))
            })
            .when(!full, |d| {
                d.overflow_y_scroll()
                    .child(div().flex().justify_center().p(px(margin)).pb(px(margin + 24.)).child(page))
            });

        let body = match nav_kind {
            NavKind::Bar => div().flex().flex_col().flex_1().min_h(px(0.)).child(content).child(nav),
            _ => div().flex().flex_1().min_h(px(0.)).child(nav).child(content),
        };

        div()
            .id("root")
            .role(Role::Application)
            .aria_label("ProxyDock GPUI 시험")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &crate::FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &crate::FocusPrev, window, cx| window.focus_prev(cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .text_color(c.on_surface)
            .font_family(".SystemUIFont")
            .type_style(typescale::BODY_MEDIUM)
            .child(self.title_bar(window, cx))
            .child(body)
            .child(
                // the size class, for checking the breakpoints while resizing
                div()
                    .absolute()
                    .bottom(px(if nav_kind == NavKind::Bar { 88. } else { 8. }))
                    .right(px(12.))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(c.surface_container_highest)
                    .text_color(c.on_surface_variant)
                    .type_style(typescale::LABEL_SMALL)
                    .child(format!("{} · {:.0}px", class.label(), width)),
            )
    }
}

/// Started by ProxyDock as its window (PROXYDOCK_IPC): says hello as the window and keeps the canvas page fed with
/// the core's canvas. Waiting runs on the background pool, so nothing polls; the core going away closes the app.
fn connect_core(canvas: gpui::WeakEntity<CanvasPage>, cx: &mut Context<AppView>) {
    if std::env::var_os(crate::panel::link::ENV).is_none() {
        return;
    }
    let mut link = match crate::panel::link::Link::connect_as(false) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("no core: {e}");
            return;
        }
    };
    let mut events = Some(link.take_events());
    let sender = link.sender();
    let _ = canvas.update(cx, |p, _| p.attach_core(sender));
    cx.spawn(async move |_, cx| {
        // (the link stays here: dropping it would close the connection)
        let _link = link;
        loop {
            let rx = events.take().expect("events");
            let (rx, ev) = cx
                .background_spawn(async move {
                    let ev = rx.recv().ok();
                    (rx, ev)
                })
                .await;
            events = Some(rx);
            let Some(v) = ev else { break };
            let go_on = cx.update(|cx| match v["ev"].as_str().unwrap_or("") {
                "hello" | "graph" => {
                    if v.get("language").is_some() {
                        proxydock_core::i18n::apply(&v);
                    }
                    canvas
                        .update(cx, |p, cx| {
                            p.core_canvas(&v["canvas"]);
                            cx.notify();
                        })
                        .is_ok()
                }
                "language" => {
                    proxydock_core::i18n::apply(&v);
                    true
                }
                "close_window" => false,
                _ => true,
            });
            if !go_on {
                break;
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}
