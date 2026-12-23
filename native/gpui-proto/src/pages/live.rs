//! Live: a log stream from another thread at up to 100 000 lines a second, shown in a virtual list, with the cost
//! next to it (lines/s received, renders/s, memory, start-up time).

use std::{collections::VecDeque, ops::Range, time::Duration};

use gpui::{
    Context, FontWeight, IntoElement, ParentElement, Render, Styled, Task, UniformListScrollHandle, Window, div, px,
    uniform_list,
};

use super::{page_title, section};
use crate::{
    layout::{card_width, columns},
    theme::{Theme, look::Look, space, typescale},
    ui::{ButtonGroup, Card, CardStyle, StyledExt, Switch},
    work::{
        log_feed::LogFeed,
        metrics::{self, Memory},
    },
};

const RATES: [u32; 5] = [0, 100, 1_000, 10_000, 100_000];
const RING: usize = 20_000;

pub struct LivePage {
    feed: LogFeed,
    ring: VecDeque<String>,
    rate: usize,
    follow: bool,
    scroll: UniformListScrollHandle,
    total: u64,
    // the last second's figures
    per_sec: u64,
    renders: u32,
    renders_per_sec: u32,
    memory: Memory,
    first_frame_ms: Option<f64>,
    _pump: Task<()>,
}

impl LivePage {
    pub fn new(first_frame_ms: Option<f64>, cx: &mut Context<Self>) -> Self {
        let rate = 2;
        // drains the channel once a frame (~60 Hz) on the main thread; the lines are made on the feed's thread
        let pump = cx.spawn(async move |this, cx| {
            // timers are coarse on Windows (~15.6 ms), so the figures use the measured time, not a tick count
            let mut window_start = std::time::Instant::now();
            let mut count = 0u64;
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let alive = this.update(cx, |this, cx| {
                    let n = this.feed.drain_into(&mut this.ring, RING) as u64;
                    this.total += n;
                    count += n;
                    let secs = window_start.elapsed().as_secs_f64();
                    if secs >= 1.0 {
                        this.per_sec = (count as f64 / secs).round() as u64;
                        count = 0;
                        this.renders_per_sec = (std::mem::take(&mut this.renders) as f64 / secs).round() as u32;
                        window_start = std::time::Instant::now();
                        this.memory = metrics::memory();
                        cx.notify();
                    }
                    if n > 0 {
                        if this.follow {
                            this.scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            feed: LogFeed::start(RATES[rate]),
            ring: VecDeque::with_capacity(RING),
            rate,
            follow: true,
            scroll: UniformListScrollHandle::new(),
            total: 0,
            per_sec: 0,
            renders: 0,
            renders_per_sec: 0,
            memory: metrics::memory(),
            first_frame_ms,
            _pump: pump,
        }
    }

    pub fn set_first_frame(&mut self, ms: f64) {
        self.first_frame_ms = Some(ms);
    }
}

impl Render for LivePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let c = *Theme::colors(cx);
        let width = super::content_width(window);
        let gap = 16.0;
        let cols = columns(width, 160.0, gap, 4);
        let tile_w = card_width(width, cols, gap);
        let stats = [
            ("받은 줄/초", format!("{}", self.per_sec)),
            ("그린 횟수/초", format!("{}", self.renders_per_sec)),
            ("메모리 (전용)", format!("{:.0} MB", self.memory.private_mb)),
            ("첫 화면", self.first_frame_ms.map(|ms| format!("{ms:.0} ms")).unwrap_or("—".into())),
        ];
        let stat = |label: &'static str, value: String| {
            Card::new(CardStyle::Filled)
                .w(px(tile_w))
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().type_style(typescale::LABEL_MEDIUM).text_color(c.on_surface_variant).child(label))
                .child(
                    div()
                        .type_style(typescale::TITLE_LARGE.emphasized())
                        .figures()
                        .text_color(c.on_surface)
                        .child(value),
                )
        };

        let mut group =
            ButtonGroup::new("rate", "초당 줄 수", self.rate).on_select(cx.listener(|this, i: &usize, _, cx| {
                this.rate = *i;
                this.feed.set_rate(RATES[*i]);
                cx.notify();
            }));
        for r in RATES {
            group = group.item(
                match r {
                    0 => "정지".to_string(),
                    r if r >= 1000 => format!("{}k", r / 1000),
                    r => r.to_string(),
                },
                None,
            );
        }

        let look = Look::get(cx);
        let row = look.log * (5. / 3.);
        let line_color = c.on_surface;
        let list = uniform_list(
            "log-list",
            self.ring.len(),
            cx.processor(move |this, range: Range<usize>, _, _| {
                this.ring
                    .range(range)
                    .map(|l| div().h(row).px(px(12.)).whitespace_nowrap().text_color(line_color).child(l.clone()))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .font_family(look.mono())
        .text_size(look.log)
        .line_height(row)
        .h(px(420.))
        .w_full();

        div()
            .flex()
            .flex_col()
            .gap(space::XL)
            .child(page_title("실시간 로그", cx))
            .child(div().flex().flex_wrap().gap(px(gap)).children(stats.into_iter().map(|(l, v)| stat(l, v))))
            .child(
                section("다른 스레드에서 만드는 로그", cx).child(div().max_w(px(560.)).child(group)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(Switch::new("follow", "끝 따라가기", self.follow).on_toggle(cx.listener(
                            |this, on: &bool, _, cx| {
                                this.follow = *on;
                                cx.notify();
                            },
                        )))
                        .child(
                            div().type_style(typescale::BODY_MEDIUM).figures().text_color(c.on_surface_variant).child(
                                format!("끝 따라가기 · 보관 {} / {RING}줄 · 누적 {}줄", self.ring.len(), self.total),
                            ),
                        ),
                ),
            )
            .child(
                Card::new(CardStyle::Filled)
                    .bg(c.surface_container_low)
                    .py(px(8.))
                    .font_weight(FontWeight::NORMAL)
                    .child(list),
            )
    }
}
