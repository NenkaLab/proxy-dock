//! Connection test: through a running card to a list of sites over HTTPS. Each site is a row with what it answered,
//! its times and its bar in the waterfall; pressed, it opens to say what that means. The core tests
//! (controller.rs `conn_test`); the state is `work::conn`, this only draws it.

use std::time::{Duration, Instant};

use gpui::{
    App, Context, Entity, Focusable, Hsla, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::*, px, relative,
};
use routedock_core::{i18n::tr, probe::TEST_METHODS, speedtest::TEST_PINGS};
use serde_json::{Value, json};

use super::section;
use crate::{
    theme::{ColorRoles, Theme, look::tall, typescale},
    ui::{
        Button, ButtonSize, ButtonStyle, Card, CardStyle, Dropdown, Icon, IconButton, LinearProgress, ListItem,
        StyledExt, TextField, icon_button::IconButtonStyle, list, motion,
    },
    work::conn::{Answer, ConnTest, ORDERS, PHASES, Site, ms},
};

pub struct ConnPage {
    test: ConnTest,
    core: Option<crate::panel::link::Sender>,
    /// a site to add
    site: Entity<TextField>,
    /// the host whose row is open
    open: Option<String>,
}

impl ConnPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let site = cx.new(|cx| TextField::new(tr("Add a site, e.g. example.com"), cx));
        Self { test: ConnTest::default(), core: None, site, open: None }
    }

    pub fn attach_core(&mut self, core: crate::panel::link::Sender) {
        self.core = Some(core);
    }

    fn send(&self, v: Value) {
        if let Some(c) = &self.core {
            c.send(&v);
        }
    }

    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.test.apply(v, Instant::now());
        match v["ev"].as_str() {
            // (the field was made before the core said the language)
            Some("hello") => self.site.update(cx, |f, _| f.set_label(tr("Add a site, e.g. example.com"))),
            // (taken: the list came with it)
            Some("conn_sites") => {
                let host = self.site.read(cx).text().trim().to_lowercase();
                if !host.is_empty() && self.test.sites.iter().any(|s| s.added && host.contains(&s.host)) {
                    self.site.update(cx, |f, cx| f.set_text("", cx));
                }
            }
            Some("conn_done") => self.tick(cx),
            _ => {}
        }
        cx.notify();
    }

    /// The wait after a run counts down once a second.
    fn tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go_on = this.update(cx, |this, cx| {
                    cx.notify();
                    this.test.cooldown(Instant::now()) > 0
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let text = self.site.read(cx).text().trim().to_string();
        if !text.is_empty() && !self.test.busy {
            self.send(json!({"cmd": "test_site_add", "text": text}));
        }
    }

    // ---- drawing ----

    fn controls(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let t = &self.test;
        let (label, enabled) = t.button(Instant::now());
        let cards: Vec<String> = t.cards.iter().map(|x| x.1.clone()).collect();
        let methods = [tr("Auto (HEAD, then GET)"), "HEAD".into(), "GET".into(), "OPTIONS".into(), tr("All methods")];
        let method = TEST_METHODS.iter().position(|m| *m == t.method).unwrap_or(0);
        let pings =
            TEST_PINGS.map(|n| if n == 0 { tr("No pings") } else { tr("{n} pings").replace("{n}", &n.to_string()) });
        let ping = TEST_PINGS.iter().position(|n| *n == t.pings).unwrap_or(2);
        let fields = [
            Dropdown::new("conn-card", tr("Measure through"), &cards, t.card_at())
                .disabled(t.busy || cards.is_empty())
                .on_pick(cx.listener(|this, i: &usize, _, cx| {
                    this.test.card = this.test.cards.get(*i).map(|x| x.0.clone());
                    cx.notify();
                })),
            Dropdown::new("conn-method", tr("Request method"), &methods, method).disabled(t.busy).on_pick(cx.listener(
                |this, i: &usize, _, _| this.send(json!({"cmd": "conn_method", "method": TEST_METHODS[*i]})),
            )),
            Dropdown::new("conn-pings", tr("Pings per site"), &pings, ping).disabled(t.busy).on_pick(
                cx.listener(|this, i: &usize, _, _| this.send(json!({"cmd": "conn_pings", "pings": TEST_PINGS[*i]}))),
            ),
        ];
        Card::new(CardStyle::Outlined)
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(crate::ui::tiles(if wide { 3 } else { 1 }, px(16.)).children(fields))
            .child(
                div()
                    .flex()
                    .when(wide, |d| d.items_center())
                    .when(!wide, |d| d.flex_col().items_start())
                    .gap(px(16.))
                    .child(
                        div()
                            .when(wide, |d| d.flex_1())
                            .min_w_0()
                            .type_style(typescale::BODY_MEDIUM)
                            .figures()
                            .text_color(c.on_surface_variant)
                            .child(t.summary()),
                    )
                    .child(
                        Button::new("conn-start", label)
                            .icon("network_check")
                            .size(ButtonSize::Medium)
                            .disabled(!enabled)
                            .on_click(cx.listener(|this, _, _, _| {
                                if let Some(id) = &this.test.card {
                                    this.send(json!({"cmd": "conn_test", "id": id}));
                                }
                            })),
                    ),
            )
            .when_some(t.progress(), |d, p| d.child(LinearProgress::new("conn-progress", tr("Connection test"), p)))
    }

    /// The order of the list, and a site of the user's own.
    fn tools(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let orders = ORDERS.map(tr);
        let order = Dropdown::new("conn-order", tr("Sort by"), &orders, self.test.order).on_pick(cx.listener(
            |this, i: &usize, _, cx| {
                this.test.order = *i;
                cx.notify();
            },
        ));
        let site = self.site.clone();
        let add = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .on_key_down(cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter" && site.read(cx).focus_handle(cx).is_focused(window) {
                    this.add(cx);
                }
            }))
            .child(div().flex_1().min_w_0().child(self.site.clone()))
            .child(if wide {
                Button::new("conn-add", tr("Add"))
                    .icon("add")
                    .style(ButtonStyle::Tonal)
                    .disabled(self.test.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.add(cx)))
                    .into_any_element()
            } else {
                IconButton::new("conn-add", "add", tr("Add"))
                    .style(IconButtonStyle::Tonal)
                    .disabled(self.test.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.add(cx)))
                    .into_any_element()
            });
        crate::ui::tiles(if wide { 2 } else { 1 }, px(16.)).child(order).child(add)
    }

    /// What the waterfall's colours stand for.
    fn legend(&self, c: &ColorRoles, cx: &App) -> impl IntoElement + use<> {
        let mut tones: Vec<(Hsla, String)> = self::tones(c, cx).into_iter().zip(PHASES.map(tr)).collect();
        if self.test.sites.iter().any(|s| s.answer.as_ref().is_some_and(|a| !a.ok)) {
            tones.push((c.error, tr("Failed")));
        }
        div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(4.)).children(tones.into_iter().map(|(color, name)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .type_style(typescale::LABEL_MEDIUM)
                .text_color(c.on_surface_variant)
                .child(div().size(px(10.)).rounded_full().bg(color))
                .child(name)
        }))
    }

    fn row(&self, s: &Site, whole: f64, wide: bool, c: &ColorRoles, cx: &mut Context<Self>) -> ListItem {
        let open = self.open.as_deref() == Some(&s.host);
        let (icon, color) = match &s.answer {
            Some(a) if a.ok => ("check", c.primary),
            Some(_) => ("warning", c.error),
            None => ("dns", c.on_surface_variant),
        };
        let more = match &s.answer {
            Some(a) => format!("{}\u{a0}· {}", s.host, a.text),
            None if self.test.busy => format!("{}\u{a0}· {}", s.host, tr("Waiting…")),
            None => s.host.clone(),
        };
        let host = s.host.clone();
        let mut row = ListItem::new(SharedString::from(format!("site-{}", s.host)), s.name.clone())
            .supporting(more)
            .leading_element(Icon::new(icon).size(px(20.)).color(color));
        if s.answer.is_some() || s.added {
            row = row.on_click(cx.listener(move |this, _, _, cx| {
                this.open = (this.open.as_ref() != Some(&host)).then(|| host.clone());
                cx.notify();
            }));
        }
        if open {
            row = row.wrap();
        }
        let figure = |v: Option<f64>, lost: bool| {
            div()
                .w(tall(72., cx))
                .flex_none()
                .flex()
                .justify_end()
                .type_style(typescale::LABEL_LARGE)
                .figures()
                .text_color(if lost { c.error } else { c.on_surface })
                .child(if lost { tr("Lost") } else { v.map_or("–".into(), ms) })
        };
        let tones = tones(c, cx);
        let bar = |a: &Answer| waterfall(a, whole, &tones, c);
        let answer = s.answer.as_ref();
        // (an open row says it all below: a narrow one needs the width for that)
        if let Some(a) = answer.filter(|_| wide || !open) {
            row = row.trailing(if wide {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(BAR)).child(bar(a)))
                    .child(figure(a.latency(), false))
                    .child(figure(a.ping, a.ping_lost))
                    .child(figure(a.all().filter(|_| a.ok), false))
            } else {
                figure(a.latency(), false)
            });
        }
        let details = open.then(|| self.details(s, c, cx));
        let under = answer.filter(|_| !wide).map(bar);
        if details.is_some() || under.is_some() {
            row = row.below(div().w_full().min_w_0().flex().flex_col().gap(px(8.)).children(under).children(details));
        }
        row
    }

    /// An open row's rest: its steps in words, what the answer means, and taking a site of one's own out again.
    fn details(&self, s: &Site, c: &ColorRoles, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut lines = vec![];
        if let Some(a) = &s.answer {
            lines.push(a.steps());
            if let (Some(p), Some(j)) = (a.ping, a.jitter) {
                lines.push(format!("{} {} · {} {}", tr("Ping"), ms(p), tr("Jitter"), ms(j)));
            }
            lines.extend(a.tip.lines().map(String::from));
        }
        let host = s.host.clone();
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .type_style(typescale::BODY_SMALL)
            .figures()
            .text_color(c.on_surface_variant)
            .children(lines.into_iter().filter(|l| !l.is_empty()).map(|l| div().child(l)))
            .when(s.added, |d| {
                d.child(
                    div().pt(px(4.)).flex().child(
                        Button::new(SharedString::from(format!("site-remove-{host}")), tr("Remove"))
                            .icon("delete")
                            .style(ButtonStyle::Tonal)
                            .disabled(self.test.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // (not the row's press as well)
                                cx.stop_propagation();
                                this.send(json!({"cmd": "test_site_remove", "host": host}));
                            })),
                    ),
                )
            });
        motion::appear(body, SharedString::from(format!("site-more-{}", s.host)), true, motion::From::Above(8.))
    }

    fn sites(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let whole = self.test.whole();
        let answered = self.test.answered();
        // (the figures' names, over their columns)
        let head = (wide && answered).then(|| {
            let name = |t: &str| div().w(tall(72., cx)).flex_none().flex().justify_end().child(tr(t));
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .type_style(typescale::LABEL_MEDIUM)
                .text_color(c.on_surface_variant)
                .child(div().flex_1().min_w_0().child(self.legend(&c, cx)))
                .child(name("Latency"))
                .child(name("Ping"))
                .child(name("All"))
        });
        let legend = (!wide && answered).then(|| self.legend(&c, cx));
        let groups: Vec<_> = self
            .test
            .groups()
            .into_iter()
            .map(|(region, sites)| {
                let rows: Vec<_> = sites.into_iter().map(|s| self.row(s, whole, wide, &c, cx)).collect();
                let rows = list(c.surface_container, rows);
                if region.is_empty() { div().child(rows) } else { section(region, cx).child(rows) }
            })
            .collect();
        div().flex().flex_col().gap(px(16.)).children(head).children(legend).children(groups)
    }
}

/// the waterfall's width beside a row's figures
const BAR: f32 = 220.0;

/// A step's colour (None: where a failed one stopped).
fn tones(c: &ColorRoles, cx: &App) -> [Hsla; 5] {
    // (steps next to each other are told apart in any theme, as a graph's lines are, and show on the bar's track)
    let s = crate::ui::chart::series(cx);
    [c.outline, s.jitter, s.up, s.ping, s.down]
}

/// One site's bar: its steps end to end, where they fell in the whole test.
fn waterfall(a: &Answer, whole: f64, tones: &[Hsla; 5], c: &ColorRoles) -> impl IntoElement + use<> {
    let pieces = a.bar(whole);
    div().relative().w_full().h(px(8.)).rounded_full().bg(c.surface_container_highest).children(pieces.into_iter().map(
        |p| {
            div()
                .absolute()
                .top_0()
                .h_full()
                .left(relative(p.from))
                .w(relative(p.to - p.from))
                // (a step too short to see is still there)
                .min_w(px(2.))
                .rounded(px(2.))
                .bg(p.phase.map_or(c.error, |i| tones[i.min(4)]))
        },
    ))
}

impl Render for ConnPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = super::content_width(window);
        // (larger text needs the room sooner)
        let (wide, roomy) = (px(width) >= tall(640., cx), px(width) >= tall(720., cx));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(self.controls(wide, cx))
            .child(self.tools(wide, cx))
            .child(self.sites(roomy, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn a_row_with_an_answer_opens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, cx| ConnPage::new(cx));
        page.update(cx, |p, cx| {
            p.core_event(
                &json!({"ev": "hello", "cards": [{"id": "a", "name": "Mixed", "state": "running"}],
                    "conn": {"sites": [["Global", "One", "one.com", true]]}}),
                cx,
            );
            p.core_event(&json!({"ev": "conn_start"}), cx);
            p.core_event(
                &json!({"ev": "conn_result", "row": 0, "result": ["OK", "", "", true], "tip": "a\nb", "again": false,
                    "timing": {"start": 0.0, "tcp": 1.0, "connect": 9.0, "tls": 20.0, "first_byte": 40.0, "total": 41.0}}),
                cx,
            );
            p.open = Some("one.com".into());
            cx.notify();
        });
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.test.answered() && p.test.progress() == Some(1.0)));
    }
}
