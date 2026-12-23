//! Statistics: the figures of all cards or one, and the traffic as a graph, live or over a longer time.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AppContext, Bounds, ClipboardItem, Context, Entity, EventEmitter, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, PathBuilder, Pixels, Point, Render, Role, Styled, Subscription, Window, anchored,
    canvas, deferred, div, point, prelude::*, px,
};
use proxydock_core::i18n::tr;
use serde_json::{Value, json};

use super::{page_title, settings::Tell};
use crate::{
    curve::chart_points,
    layout::columns,
    panel::link::Sender,
    theme::{ColorRoles, Theme, color, look::tall, shape, space, typescale},
    ui::{
        self, ButtonGroup, Card, CardStyle, Dropdown, StyledExt, curve,
        icon_button::IconButton,
        menu::{ContextMenu, MenuEntry},
    },
    work::stats::{self, MODES, RANGES, SPEEDS, Stats, Tint},
};

/// how old an answer about a longer time gets before the core is asked again
const FRESH: Duration = Duration::from_secs(30);

pub struct StatsPage {
    pub stats: Stats,
    core: Option<Sender>,
    /// what the core was last asked for, and when
    asked: Option<(Value, Instant)>,
    /// where the graph and its menu's button are, and the point under the pointer
    chart: Rc<Cell<Option<Bounds<Pixels>>>>,
    more: Rc<Cell<Option<Bounds<Pixels>>>>,
    hover: Option<usize>,
    menu: Option<(Entity<ContextMenu>, Point<Pixels>, Subscription)>,
}

type Act = Box<dyn Fn(&mut StatsPage, &mut Context<StatsPage>)>;

impl EventEmitter<Tell> for StatsPage {}

impl StatsPage {
    pub fn new(core: Option<Sender>) -> Self {
        Self {
            stats: Stats::default(),
            core,
            asked: None,
            chart: Rc::default(),
            more: Rc::default(),
            hover: None,
            menu: None,
        }
    }

    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.stats.apply(v);
        cx.notify();
    }

    /// Asks for the time shown when that changed or the answer is old (called while the page is drawn, so nothing
    /// is asked for while it is not).
    fn ask(&mut self) {
        let q = self.stats.question();
        if self.asked.as_ref().is_some_and(|(a, at)| *a == q && at.elapsed() < FRESH) {
            return;
        }
        if let Some(core) = &self.core {
            core.send(&q);
        }
        self.asked = Some((q, Instant::now()));
    }

    fn choose(&mut self, key: &str, mode: usize, range: usize, cx: &mut Context<Self>) {
        self.stats.choose(key, mode, range);
        self.hover = None;
        cx.notify();
    }

    fn open_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let act = |f: Act| {
            let page = page.clone();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |this, cx| f(this, cx));
            }
        };
        let mut entries = vec![
            MenuEntry::item(
                tr("Copy the values"),
                act(Box::new(|this, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(this.stats.table()));
                    let message = tr("Copied the graph's values to the clipboard.");
                    cx.emit(Tell(json!({"ev": "info", "message": message})));
                })),
            )
            .icon("content_copy")
            .disabled(self.stats.lines.is_empty()),
        ];
        // (a longer time is the core's to keep)
        if self.stats.range == 0 {
            entries.push(
                MenuEntry::item(
                    tr("Clear the graph"),
                    act(Box::new(|this, cx| {
                        this.stats.clear();
                        cx.notify();
                    })),
                )
                .icon("delete"),
            );
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::caption(tr("Update speed")));
            entries.extend(SPEEDS.iter().enumerate().map(|(i, (name, _))| {
                MenuEntry::item(
                    tr(name),
                    act(Box::new(move |this, cx| {
                        this.stats.set_speed(i);
                        cx.notify();
                    })),
                )
                .checked(i == self.stats.speed)
            }));
        }
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx));
        let sub = cx.subscribe(&menu, |this, _, _: &gpui::DismissEvent, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }

    fn tiles(&self, width: f32, c: &ColorRoles) -> impl IntoElement + use<> {
        let compact = width < 560.;
        let cols = if compact { 2 } else { columns(width, 200., 12., 3) };
        let figure = if compact { typescale::TITLE_MEDIUM } else { typescale::TITLE_LARGE }.emphasized();
        ui::tiles(cols, px(12.)).children(self.stats.tiles().into_iter().map(|t| {
            Card::new(CardStyle::Filled)
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().type_style(typescale::LABEL_LARGE).text_color(c.on_surface_variant).child(t.title))
                .child(div().type_style(figure).figures().whitespace_nowrap().text_color(c.on_surface).child(t.value))
                .when(!t.more.is_empty(), |d| {
                    d.child(
                        div()
                            .type_style(typescale::BODY_SMALL)
                            .figures()
                            .text_color(c.on_surface_variant)
                            .child(t.more),
                    )
                })
        }))
    }

    /// The graph's lines in the theme's colours.
    fn colors(&self, c: &ColorRoles, cx: &Context<Self>) -> Vec<Hsla> {
        let t = Theme::get(cx);
        let own = |rgb: u32| color::custom(rgb, t.seed, t.dark, t.settings.contrast).accent;
        let of = |tint: &Tint| match tint {
            Tint::Down => c.primary,
            // (the theme's tertiary is too like its primary for two lines that cross)
            Tint::Up => own(0xe3008c),
            Tint::Own(rgb) => own(*rgb),
        };
        self.stats.lines.iter().map(|l| of(&l.tint)).collect()
    }

    fn graph(&self, width: f32, c: &ColorRoles, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.stats;
        let quiet = |text: String| {
            div().type_style(typescale::BODY_MEDIUM).figures().text_color(c.on_surface_variant).child(text)
        };
        let wide = width >= 720.;
        let choice = |id: &'static str, label: String, names: &[&str], at: usize| {
            names.iter().fold(ButtonGroup::new(id, label, at), |g, n| g.item(tr(n), None))
        };
        let pick = |this: &mut Self, i: &usize, _: &mut Window, cx: &mut Context<Self>| {
            let (key, range) = (this.stats.key.clone(), this.stats.range);
            this.choose(&key, *i, range, cx)
        };
        // (three names side by side need some room: with large text in a narrow window they are a drop-down)
        let modes = if px(width) < tall(300., cx) {
            let names = MODES.map(tr);
            Dropdown::new("stats-mode", tr("Kind"), &names, s.mode).on_pick(cx.listener(pick)).into_any_element()
        } else {
            choice("stats-mode", tr("Kind"), &MODES, s.mode).on_select(cx.listener(pick)).into_any_element()
        };
        let ranges =
            choice("stats-range", tr("Time"), &RANGES, s.range).on_select(cx.listener(|this, i: &usize, _, cx| {
                let (key, mode) = (this.stats.key.clone(), this.stats.mode);
                this.choose(&key, mode, *i, cx)
            }));
        let more = {
            let slot = self.more.clone();
            div()
                .relative()
                .flex_none()
                .child(canvas(move |b, _, _| slot.set(Some(b)), |_, _, _, _| {}).absolute().size_full())
                .child(IconButton::new("stats-more", "more_vert", tr("More options")).on_click(cx.listener(
                    |this, _, window, cx| {
                        if let Some(b) = this.more.get() {
                            this.open_menu(ui::select::menu_at(&b), window, cx);
                        }
                    },
                )))
        };
        let colors = self.colors(c, cx);
        let legend = div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(4.)).children(s.lines.iter().zip(&colors).map(
            |(l, color)| {
                let dot = div().flex_none().size(px(8.)).rounded_full().bg(*color);
                let name = div().min_w_0().truncate().child(l.name.clone());
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .type_style(typescale::LABEL_MEDIUM)
                    .text_color(c.on_surface_variant)
                    .child(dot)
                    .child(name)
            },
        ));
        let peak = tr("max {fmt_rate}").replace("{fmt_rate}", &stats::rate(s.peak()));
        Card::new(CardStyle::Filled)
            .w_full()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().type_style(typescale::TITLE_MEDIUM).text_color(c.on_surface).child(s.title()))
                            .child(quiet(if s.lines.is_empty() { "\u{a0}".into() } else { peak })),
                    )
                    .child(more),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .when(!wide, |d| d.flex_col())
                    .child(div().min_w_0().when(wide, |d| d.flex_1()).child(modes))
                    .child(div().min_w_0().when(wide, |d| d.flex_1()).child(ranges)),
            )
            .child(self.chart(colors, if width < 560. { 200. } else { 260. }, c, cx))
            .child(legend)
    }

    fn chart(&self, colors: Vec<Hsla>, h: f32, c: &ColorRoles, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.stats;
        let (n, top) = (s.points(), stats::top(s.peak()));
        let label = tall(16., cx);
        let small = |d: gpui::Div| d.type_style(typescale::LABEL_SMALL).figures().text_color(c.on_surface_variant);
        // each grid line's rate, level with it
        let axis = small(div()).flex_none().flex().flex_col().justify_between().items_end().h(px(h) + label).children(
            (0..5).rev().map(|i| {
                let text = if n == 0 { String::new() } else { stats::axis(top * i as f64 / 4.) };
                div().h(label).flex().items_center().whitespace_nowrap().child(text)
            }),
        );
        let heights: Vec<Vec<f32>> =
            s.lines.iter().map(|l| l.values.iter().map(|v| 1. - (v / top).clamp(0., 1.) as f32).collect()).collect();
        let (slot, grid, hover) = (self.chart.clone(), c.outline_variant, self.hover.filter(|i| *i < n));
        let filled = s.mode == 0;
        let paint = canvas(
            move |b, _, _| slot.set(Some(b)),
            move |b, _, window, _| {
                let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                for i in 0..5 {
                    let y = b.origin.y + b.size.height * (i as f32 / 4.);
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(b.origin.x, y), gpui::size(b.size.width, px(1.))),
                        grid,
                    ));
                }
                for (i, (ys, color)) in heights.iter().zip(&colors).enumerate() {
                    if ys.len() < 2 {
                        continue;
                    }
                    let pts = chart_points(ys, w, h);
                    if filled && i == 0 {
                        let mut area = PathBuilder::fill();
                        curve::area(&mut area, b.origin, &pts, h);
                        if let Ok(p) = area.build() {
                            window.paint_path(p, color.opacity(0.12));
                        }
                    }
                    let mut line = PathBuilder::stroke(px(2.));
                    curve::line(&mut line, b.origin, &pts, false);
                    if let Ok(p) = line.build() {
                        window.paint_path(p, *color);
                    }
                }
            },
        );
        let spoken: Vec<String> = s
            .lines
            .iter()
            .map(|l| format!("{}: {}", l.name, stats::rate(l.values.last().copied().unwrap_or(0.))))
            .collect();
        let graph = div()
            .id("stats-chart")
            .debug_selector(|| "stats-chart".into())
            .role(Role::Figure)
            .aria_label(s.title())
            .aria_description(if s.empty.is_empty() { spoken.join(", ") } else { s.empty.clone() })
            .relative()
            .h(px(h))
            .w_full()
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let Some(b) = this.chart.get().filter(|_| n > 1) else { return };
                let part = ((e.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                let at = Some((part * (n - 1) as f32).round() as usize);
                if this.hover != at {
                    this.hover = at;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if !on && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, window, cx| this.open_menu(e.position, window, cx)),
            )
            .child(paint.size_full())
            .when(!s.empty.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .type_style(typescale::BODY_MEDIUM)
                        .text_color(c.on_surface_variant)
                        .child(s.empty.clone()),
                )
            })
            .when_some(hover, |d, i| d.child(self.tip(i, n, c, cx)));
        let ends = small(div())
            .flex()
            .justify_between()
            .pt(px(4.))
            .when(n > 1, |d| d.child(div().child(s.ago(0))).child(div().child(s.ago(n - 1))));
        div()
            .w_full()
            .flex()
            .gap(px(8.))
            .child(axis)
            .child(div().flex_1().min_w_0().pt(label / 2.).child(graph).child(ends))
    }

    /// The point under the pointer: a line there, and what each line of the graph was then.
    fn tip(&self, i: usize, n: usize, c: &ColorRoles, cx: &Context<Self>) -> impl IntoElement + use<> {
        let x = if n < 2 { 1. } else { i as f32 / (n - 1) as f32 };
        let rows = self.stats.lines.iter().zip(self.colors(c, cx)).filter_map(|(l, color)| {
            let v = (i + l.values.len()).checked_sub(n).and_then(|j| l.values.get(j))?;
            // (a light ring: the graph's colours are for the page's surface, not for this one)
            let dot =
                div().size(px(10.)).flex_none().rounded_full().bg(color).border_1().border_color(c.inverse_on_surface);
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(dot)
                    .child(div().flex_1().min_w_0().truncate().child(l.name.clone()))
                    .child(div().flex_none().child(stats::rate(*v))),
            )
        });
        let tip = div()
            .absolute()
            .top(px(8.))
            .map(|d| {
                if x > 0.5 {
                    d.right(gpui::relative(1. - x)).mr(px(12.))
                } else {
                    d.left(gpui::relative(x)).ml(px(12.))
                }
            })
            .max_w(px(260.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(shape::EXTRA_SMALL)
            .bg(c.inverse_surface)
            .text_color(c.inverse_on_surface)
            .type_style(typescale::BODY_SMALL)
            .figures()
            .child(div().type_style(typescale::LABEL_LARGE).child(self.stats.ago(i)))
            .children(rows);
        let line = div().absolute().top_0().bottom_0().left(gpui::relative(x)).w(px(1.)).bg(c.outline);
        div().absolute().inset_0().child(line).child(tip)
    }

    fn sums(&self, c: &ColorRoles) -> impl IntoElement + use<> {
        let sums = self.stats.sums();
        div().flex().flex_wrap().gap_x(px(24.)).gap_y(px(4.)).children(sums.into_iter().map(|(title, [down, up])| {
            div()
                .flex()
                .gap(px(8.))
                .type_style(typescale::BODY_MEDIUM)
                .figures()
                .child(div().text_color(c.on_surface_variant).child(title))
                .child(div().text_color(c.on_surface).child(format!("↓\u{a0}{down}  ↑\u{a0}{up}")))
        }))
    }
}

impl Render for StatsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ask();
        let c = *Theme::colors(cx);
        let width = super::content_width(window);
        let s = &self.stats;
        let names: Vec<String> = std::iter::once(tr("Total")).chain(s.sources.iter().map(|x| x.name.clone())).collect();
        let at = s.sources.iter().position(|x| x.id == s.key).map_or(0, |i| i + 1);
        let source =
            Dropdown::new("stats-card", tr("Source"), &names, at).on_pick(cx.listener(|this, i: &usize, _, cx| {
                let key =
                    i.checked_sub(1).and_then(|i| this.stats.sources.get(i)).map_or(String::new(), |x| x.id.clone());
                let (mode, range) = (this.stats.mode, this.stats.range);
                this.choose(&key, mode, range, cx)
            }));
        div()
            .flex()
            .flex_col()
            .gap(space::XL)
            .child(page_title(tr("Statistics"), cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(24.))
                    .gap_y(px(12.))
                    .child(div().w_full().when(width >= 560., |d| d.max_w(px(320.))).child(source))
                    .child(self.sums(&c)),
            )
            .child(self.tiles(width, &c))
            .child(self.graph(width, &c, cx))
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(anchored().position(*at).snap_to_window_with_margin(px(8.)).child(menu.clone()))
                        .priority(2),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};

    use super::*;

    #[gpui::test]
    fn the_pointer_reads_the_graph_and_the_menu_opens(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::menu::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, _| StatsPage::new(None));
        page.update(cx, |p, cx| {
            p.core_event(
                &json!({"ev": "hello", "history": {"cards": {"": [[1, 2], [3, 4], [5, 6]]}, "exits": {},
                    "meta": {"cards": [["a", "Mixed", ""]], "exits": []}}, "stats": {}}),
                cx,
            )
        });
        cx.run_until_parked();
        let b = cx.debug_bounds("stats-chart").unwrap();
        cx.simulate_mouse_move(b.center(), None, Modifiers::default());
        page.read_with(cx, |p, _| assert_eq!(p.hover, Some(1)));
        cx.simulate_mouse_down(b.center(), MouseButton::Right, Modifiers::default());
        page.read_with(cx, |p, _| assert!(p.menu.is_some()));
        // (a longer time without an answer yet is drawn too)
        page.update(cx, |p, cx| p.choose("a", 2, 3, cx));
        cx.run_until_parked();
        page.read_with(cx, |p, _| {
            assert_eq!((p.hover, p.asked.as_ref().unwrap().0["range"].clone()), (None, json!("month")))
        });
    }
}
