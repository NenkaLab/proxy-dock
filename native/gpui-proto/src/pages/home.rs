//! Home: a status hero with the big connect toggle, a responsive grid of tiles, and reachability probes that run
//! in parallel on background threads and fill in as each one answers.

use std::time::Duration;

use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, prelude::*, px};

use proxydock_core::i18n::tr;

use super::{page_title, section};
use crate::{
    layout::{card_width, columns},
    theme::{Theme, space, typescale},
    ui::{
        Button, ButtonSize, ButtonStyle, Card, CardStyle, Icon, IconButton, LinearProgress, ListItem, StyledExt,
        icon_button::IconButtonStyle, list,
    },
    work::probe::{ProbeResult, TARGETS, probe},
};

pub struct HomePage {
    connected: bool,
    results: Vec<ProbeResult>,
    /// probe round, so answers of an older round are ignored
    round: u32,
}

impl HomePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self { connected: false, results: vec![ProbeResult::Pending; TARGETS.len()], round: 0 };
        this.run_probes(cx);
        this
    }

    fn run_probes(&mut self, cx: &mut Context<Self>) {
        self.round += 1;
        let round = self.round;
        self.results = vec![ProbeResult::Pending; TARGETS.len()];
        for (i, target) in TARGETS.iter().cloned().enumerate() {
            // the blocking connect runs on the background pool; the result comes back to this entity
            let job = cx.background_spawn(async move { probe(&target, Duration::from_secs(3)) });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                this.update(cx, |this, cx| {
                    if this.round == round {
                        this.results[i] = result;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn done(&self) -> usize {
        self.results.iter().filter(|r| !matches!(r, ProbeResult::Pending)).count()
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let width = super::content_width(window);
        let compact = width < 520.0;
        let on = self.connected;

        let hero = Card::new(CardStyle::Filled)
            .bg(if on { c.primary_container } else { c.surface_container_highest })
            .w_full()
            .p(px(if compact { 20. } else { 32. }))
            .flex()
            .when(compact, |d| d.flex_col().items_start())
            .when(!compact, |d| d.items_center())
            .gap(px(24.))
            .child(
                Button::new("connect", tr(if on { "Proxy on" } else { "Proxy off" }))
                    .icon("power_settings_new")
                    .size(if compact { ButtonSize::Large } else { ButtonSize::ExtraLarge })
                    .selected(on)
                    .icon_only(true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.connected = !this.connected;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .type_style(typescale::HEADLINE_MEDIUM.emphasized())
                            .text_color(if on { c.on_primary_container } else { c.on_surface })
                            .child(tr(if on { "Proxy on" } else { "Proxy off" })),
                    )
                    .child(div().type_style(typescale::BODY_LARGE).text_color(c.on_surface_variant).child(if on {
                        format!("127.0.0.1:7890 · {} (demo)", tr("{count} rules").replace("{count}", "32"))
                    } else {
                        format!("127.0.0.1:7890 · {} (demo)", tr("Stopped"))
                    })),
            );

        let tiles = [
            ("speed", "Download", if on { "48.2 Mbps" } else { "—" }),
            ("swap_vert", "Upload", if on { "11.7 Mbps" } else { "—" }),
            ("devices", "Connections", if on { "17" } else { "0" }),
            ("memory", "Memory", if on { "38 MB" } else { "—" }),
        ];
        let gap = 16.0;
        let cols = columns(width, 200.0, gap, 4);
        let tile_w = card_width(width, cols, gap);
        let grid = div().flex().flex_wrap().gap(px(gap)).children(tiles.into_iter().map(|(icon, label, value)| {
            Card::new(CardStyle::Outlined)
                .w(px(tile_w))
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(40.))
                        .rounded_full()
                        .bg(c.secondary_container)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(icon).color(c.on_secondary_container)),
                )
                .child(div().type_style(typescale::LABEL_LARGE).text_color(c.on_surface_variant).child(tr(label)))
                .child(
                    div()
                        .type_style(typescale::HEADLINE_SMALL.emphasized())
                        .figures()
                        .text_color(c.on_surface)
                        .child(value),
                )
        }));

        let done = self.done();
        let probes = Card::new(CardStyle::Outlined)
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(8.))
                    .child(
                        div().type_style(typescale::TITLE_MEDIUM).text_color(c.on_surface).child(tr("Connection test")),
                    )
                    .child(
                        IconButton::new("probe-refresh", "sync", tr("Test again"))
                            .style(IconButtonStyle::Tonal)
                            .on_click(cx.listener(|this, _, _, cx| this.run_probes(cx))),
                    ),
            )
            .child(div().px(px(16.)).pb(px(8.)).child(LinearProgress::new(
                "probe-progress",
                tr("Connection test"),
                done as f32 / TARGETS.len() as f32,
            )))
            .child(div().p(px(8.)).child(list(
                c.surface_container,
                TARGETS.iter().zip(&self.results).enumerate().map(|(i, (t, r))| {
                    let (text, color, icon) = match r {
                        ProbeResult::Pending => (tr("Checking…"), c.on_surface_variant, "sync"),
                        ProbeResult::Ok(d) => (format!("{} ms", d.as_millis()), c.primary, "check"),
                        ProbeResult::Failed(e) => (e.clone(), c.error, "warning"),
                    };
                    ListItem::new(SharedString::from(format!("probe-{i}")), t.name)
                        .leading("dns")
                        .supporting(format!("{}:{}", t.host, t.port))
                        .trailing(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_color(color)
                                .type_style(typescale::LABEL_LARGE)
                                .figures()
                                .child(text)
                                .child(Icon::new(icon).size(px(20.)).color(color)),
                        )
                }),
            )));

        div()
            .flex()
            .flex_col()
            .gap(space::XL)
            .child(page_title(tr("Home"), cx))
            .child(hero)
            .child(section(tr("Live"), cx).child(grid))
            .child(probes)
            .child(
                div().flex().gap(px(8.)).flex_wrap().child(
                    Button::new("probe-again", tr("Test again"))
                        .icon("network_check")
                        .style(ButtonStyle::Tonal)
                        .on_click(cx.listener(|this, _, _, cx| this.run_probes(cx))),
                ),
            )
    }
}
