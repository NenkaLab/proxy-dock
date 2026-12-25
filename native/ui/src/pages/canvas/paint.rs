//! What the canvas page paints itself, worked out in `render`: the grid and the links under everything, then level by
//! level (`canvas::stack`) an open group's box with the links that lie on it, and on top the link being drawn and the
//! selection box. GPUI cannot blur what is behind an element; what a group's box covers is known here, so it is
//! painted again on the box, soft (blocks as blurred boxes, links as wide faint lines), and dimmed. So is a link of the
//! group's own from where it has left the box (`Board::link_behind`).

use std::{collections::HashMap, rc::Rc, time::Instant};

use gpui::{
    App, BorderStyle, Bounds, BoxShadow, ContentMask, Hsla, PathBuilder, Pixels, TransformationMatrix, Window, point,
    px, size,
};

use super::{CanvasPage, FAR, GRID, block_colors, groups, status_color, tone_color};
use crate::{
    canvas::{
        bends,
        board::{self, Gesture, Hit, Node, Side, Status},
        flow,
        geom::{P, Rect, Route, Stretch},
        stack::{Layer, loose_above},
    },
    curve::Cubic,
    theme::{ColorRoles, color::Custom},
};

/// below this zoom a block far out has one bar only
const BARS: f32 = 0.16;
/// how much an open group's box dims what is behind it
const DIM_LIGHT: f32 = 0.06;
const DIM_DARK: f32 = 0.24;
/// how many lines a blurred link is made of
const SOFT: usize = 9;
/// the corner of a group's box
const CORNER: f32 = 12.0;

/// a fin's outline in canvas pixels: its first point and the curves from it
type Fin = (P, Vec<Cubic>);
/// a link's fins of one way, each with how far along the line it is (as a `Stretch` counts)
type Row = Vec<(f32, Fin)>;
/// (line in canvas pixels, colour, width, dashed: several colours meet)
type Line = (Route, Hsla, f32, bool);
/// the links on a group's box, each with the stretch of it that is behind the box
type On = HashMap<usize, Option<Stretch>>;

/// What the paint step draws.
pub(super) struct Scene {
    grid: Option<(f32, P)>,
    grid_color: Hsla,
    lines: Rc<Lines>,
    levels: Vec<Level>,
    /// something of the traffic moves on
    pub flowing: bool,
    top: Top,
}

/// The links with their traffic.
struct Lines {
    links: Vec<Line>,
    /// under each link's line: its fins and their colour
    fins: Vec<(usize, Row, Hsla)>,
    /// new connections, each on its link's line, so far along it
    dots: Vec<(usize, f32, P)>,
    dot_r: f32,
    dot_color: Hsla,
    /// the points the links bend at, each on its link's line
    bends: Vec<Bend>,
}

/// A point a link bends at: a little box with a dot of the link's colour in it.
struct Bend {
    line: usize,
    along: f32,
    rect: Rect,
    fill: Hsla,
    outline: Hsla,
    width: f32,
    dot: Hsla,
}

/// One level of the stack, under its blocks' elements.
struct Level {
    far: Vec<Far>,
    panel: Option<Panel>,
    sel_color: Hsla,
    line_color: Hsla,
}

/// A block far out: its shape and colours, its kind's icon, a bar for each text (there is no room to read them).
struct Far {
    rect: Rect,
    corner: f32,
    fill: Hsla,
    selected: bool,
    /// on it, in order: box, corner, colour
    parts: Vec<(Rect, f32, Hsla)>,
    icon: Option<(Rect, &'static str, Hsla)>,
}

/// What of a link is behind a group's box.
struct Under {
    link: usize,
    line: Route,
    /// at which ends the link goes on, on the box: its blur begins softly there
    goes_on: [bool; 2],
}

struct Panel {
    rect: Rect,
    /// its name far out: a bar
    name: Option<(Rect, Hsla)>,
    base: Hsla,
    /// what it covers: boxes (corner, colour) and links
    behind: Vec<(Rect, f32, Hsla)>,
    under: Vec<Under>,
    blur: f32,
    dim: Hsla,
    tint: Hsla,
    outline: Hsla,
    width: f32,
    /// the links that lie on it
    on: On,
}

/// Over the blocks: the link being drawn (whether it would land) and the selection box.
pub(super) struct Top {
    wire: Option<(Route, bool)>,
    selection: Option<Rect>,
    color: Hsla,
}

/// what a level is worked out from
struct Look<'a> {
    c: &'a ColorRoles,
    tints: &'a HashMap<u32, Custom>,
    dark: bool,
    screen: &'a Rect,
    /// the ids of the links that are drawn, and how
    shown: &'a [u32],
    links: &'a [Line],
}

/// A fin set on a line at `at` (a point and the way the link goes there), its foot along the way it moves: right of
/// it, so on a link from left to right those going up stand above and those coming down below.
fn place((from, line): &Fin, (p, way): (P, P), up: bool, zoom: f32) -> Fin {
    let way = if up { way } else { (-way.0, -way.1) };
    let to = |(x, y): P| (p.0 + (way.0 * x + way.1 * y) * zoom, p.1 + (way.1 * x - way.0 * y) * zoom);
    (to(*from), line.iter().map(|Cubic(a, b, e)| Cubic(to(*a), to(*b), to(*e))).collect())
}

/// a box in the window, `r` being in canvas pixels
fn within(b: &Bounds<Pixels>, r: &Rect) -> Bounds<Pixels> {
    Bounds::new(point(b.origin.x + px(r.x), b.origin.y + px(r.y)), size(px(r.w), px(r.h)))
}

fn quad(at: Bounds<Pixels>, corner: f32, fill: Hsla, width: f32, outline: Hsla, window: &mut Window) {
    window.paint_quad(gpui::quad(at, px(corner), fill, px(width), outline, BorderStyle::default()));
}

fn stroke(b: &Bounds<Pixels>, line: &Route, width: f32, dash: bool, color: Hsla, window: &mut Window) {
    let at = |p: P| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
    let mut p = PathBuilder::stroke(px(width));
    if dash {
        p = p.dash_array(&[px(6.), px(5.)]);
    }
    for (i, bz) in line.pieces().iter().enumerate() {
        if i == 0 {
            p.move_to(at(bz.p0));
        }
        if bz.is_line() {
            p.line_to(at(bz.p3));
        } else {
            p.cubic_bezier_to(at(bz.p3), at(bz.p1), at(bz.p2));
        }
    }
    if let Ok(path) = p.build() {
        window.paint_path(path, color);
    }
}

/// about how wide `text` is on a block, for the bar that stands for it
pub(super) fn bar_width(text: &str, room: f32) -> f32 {
    text.chars().map(|c| if c.is_ascii() { 7.5 } else { 13.0 }).sum::<f32>().clamp(24.0, room)
}

impl Lines {
    /// The links (`only` those, if given, and of them what is not behind), their fins under the lines and new
    /// connections on them.
    fn paint(&self, b: &Bounds<Pixels>, only: Option<&On>, window: &mut Window) {
        let at = |p: P| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
        let wanted = |i: usize| only.is_none_or(|o| o.contains_key(&i));
        let gone = |i: usize| only.and_then(|o| o.get(&i)?.as_ref());
        let seen = |i: usize, along: f32| wanted(i) && gone(i).is_none_or(|s| !s.contains(&along));
        let mut fins = self.fins.iter().peekable();
        for (i, (line, color, width, dash)) in self.links.iter().enumerate() {
            while let Some((_, group, color)) = fins.next_if(|f| f.0 == i) {
                if !wanted(i) {
                    continue;
                }
                let mut p = PathBuilder::fill();
                for (_, (from, line)) in group.iter().filter(|f| seen(i, f.0)) {
                    p.move_to(at(*from));
                    for Cubic(a, b, to) in line {
                        p.cubic_bezier_to(at(*to), at(*a), at(*b));
                    }
                    p.close();
                }
                if let Ok(path) = p.build() {
                    window.paint_path(path, *color);
                }
            }
            match gone(i) {
                _ if !wanted(i) => {}
                None => stroke(b, line, *width, *dash, *color, window),
                Some(s) => line.without(s).for_each(|part| stroke(b, &part, *width, *dash, *color, window)),
            }
        }
        for p in self.bends.iter().filter(|p| seen(p.line, p.along)) {
            let (r, d) = (&p.rect, p.rect.w * 0.45);
            quad(within(b, r), r.w * 0.3, p.fill, p.width, p.outline, window);
            let dot = Rect::new(r.x + (r.w - d) / 2.0, r.y + (r.h - d) / 2.0, d, d);
            quad(within(b, &dot), d / 2.0, p.dot, 0.0, gpui::transparent_black(), window);
        }
        let r = self.dot_r;
        for (_, _, d) in self.dots.iter().filter(|d| seen(d.0, d.1)) {
            let dot = within(b, &Rect::new(d.0 - r, d.1 - r, 2.0 * r, 2.0 * r));
            quad(dot, r, self.dot_color, 0.0, gpui::transparent_black(), window);
        }
    }
}

impl Panel {
    fn paint(&self, b: &Bounds<Pixels>, lines: &Lines, window: &mut Window) {
        let r = &self.rect;
        let at = within(b, r);
        let none = gpui::transparent_black();
        quad(at, CORNER, self.base, 0.0, none, window);
        if !self.behind.is_empty() || !self.under.is_empty() {
            // (a mask is a plain box: three of them leave the round corners out)
            let k = CORNER.min(r.w / 2.0).min(r.h / 2.0);
            let parts = [
                Rect::new(r.x + k, r.y, r.w - 2.0 * k, r.h),
                Rect::new(r.x, r.y + k, k, r.h - 2.0 * k),
                Rect::new(r.x + r.w - k, r.y + k, k, r.h - 2.0 * k),
            ];
            for part in parts {
                let mask = ContentMask { bounds: within(b, &part) };
                window.with_content_mask(Some(mask), |window| self.soft(b, lines, window));
            }
        }
        quad(at, CORNER, self.dim, 0.0, none, window);
        quad(at, CORNER, self.tint, self.width, self.outline, window);
        if let Some((r, color)) = &self.name {
            quad(within(b, r), r.h / 2.0, *color, 0.0, none, window);
        }
        window.with_content_mask(Some(ContentMask { bounds: at }), |window| lines.paint(b, Some(&self.on), window));
    }

    /// What it covers, blurred.
    fn soft(&self, b: &Bounds<Pixels>, lines: &Lines, window: &mut Window) {
        for Under { link, line, goes_on } in &self.under {
            let (_, color, width, _) = &lines.links[*link];
            // (one over another: fainter to the edge)
            for k in (1..=SOFT).rev() {
                let more = self.blur * k as f32 / SOFT as f32;
                let color = color.opacity(0.055);
                if *goes_on == [false, false] {
                    stroke(b, line, width + more, false, color, window);
                } else if let Some(line) = line.shorter(goes_on.map(|on| if on { more } else { 0.0 }).into()) {
                    stroke(b, &line, width + more, false, color, window);
                }
            }
        }
        for (r, corner, color) in &self.behind {
            let shadow = BoxShadow {
                color: *color,
                offset: point(px(0.), px(0.)),
                blur_radius: px(self.blur),
                spread_radius: px(0.),
                inset: false,
            };
            window.paint_drop_shadows(within(b, r), px(*corner).into(), &[shadow]);
        }
    }
}

impl Level {
    fn paint(&self, b: &Bounds<Pixels>, lines: &Lines, window: &mut Window, cx: &App) {
        if let Some(p) = &self.panel {
            p.paint(b, lines, window);
        }
        for f in &self.far {
            // (an outline: far out a block's surface alone hardly stands off the canvas)
            let (width, line) = if f.selected { (2.0, self.sel_color) } else { (1.0, self.line_color) };
            quad(within(b, &f.rect), f.corner, f.fill, width, line, window);
            for (r, corner, color) in &f.parts {
                quad(within(b, r), *corner, *color, 0.0, gpui::transparent_black(), window);
            }
            if let Some((r, name, color)) = &f.icon {
                let path = format!("icons/{name}.svg").into();
                let _ = window.paint_svg(within(b, r), path, None, TransformationMatrix::unit(), *color, cx);
            }
        }
    }
}

impl Top {
    pub fn paint(&self, b: &Bounds<Pixels>, window: &mut Window) {
        if let Some((line, landed)) = &self.wire {
            stroke(b, line, 2.0, !landed, self.color, window);
        }
        if let Some(r) = &self.selection {
            quad(within(b, r), 4.0, self.color.opacity(0.08), 1.0, self.color, window);
        }
    }
}

/// a painter for one part of the scene, given where the canvas is
pub(super) type Painter = Box<dyn FnOnce(Bounds<Pixels>, &mut Window, &App)>;

impl Scene {
    /// The painters: the ground (the grid and the links), each level of the stack, and what is on top.
    pub(super) fn painters(self) -> (Painter, Vec<Painter>, Painter) {
        let (lines, grid, grid_color) = (self.lines.clone(), self.grid, self.grid_color);
        let ground = move |b: Bounds<Pixels>, window: &mut Window, _: &App| {
            paint_grid(&b, grid, grid_color, window);
            lines.paint(&b, None, window);
        };
        let lines = self.lines;
        let levels = self.levels.into_iter().map(|l| {
            let lines = lines.clone();
            Box::new(move |b: Bounds<Pixels>, window: &mut Window, cx: &App| l.paint(&b, &lines, window, cx)) as Painter
        });
        let levels = levels.collect();
        let top = self.top;
        (Box::new(ground), levels, Box::new(move |b, window, _| top.paint(&b, window)))
    }
}

/// a dot every GRID world units
fn paint_grid(b: &Bounds<Pixels>, grid: Option<(f32, P)>, color: Hsla, window: &mut Window) {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let Some((step, start)) = grid else { return };
    let d = 2.0;
    let mut y = start.1;
    while y < h {
        let mut x = start.0;
        while x < w {
            window.paint_quad(gpui::fill(within(b, &Rect::new(x - d / 2.0, y - d / 2.0, d, d)), color));
            x += step;
        }
        y += step;
    }
}

impl CanvasPage {
    /// What is painted for the board now, on `stack`.
    pub(super) fn scene(
        &mut self,
        c: &ColorRoles,
        tints: &HashMap<u32, Custom>,
        stack: &[Layer],
        dark: bool,
        still: bool,
    ) -> Scene {
        let v = self.view;
        let z = v.zoom;
        let (w, h) = self.size();
        let screen = Rect::new(0.0, 0.0, w, h);
        let mut step = GRID * z;
        while step < 12.0 {
            step *= 2.0;
        }
        let o = v.to_screen((0.0, 0.0));
        let grid = Some((step, (o.0.rem_euclid(step), o.1.rem_euclid(step))));

        // (far out there is no room for any of it)
        let traffic = self.traffic && z >= FAR;
        let dt = self.flowed.elapsed().as_secs_f32().min(0.1);
        self.flowed = Instant::now();
        let flowing = self.flow.step(dt, self.fins, still) && traffic;
        let (lighting, over) = self.way.as_mut().map_or((false, false), |w| w.step(dt, still));
        if over {
            self.way = None;
        }
        let way = self.way.as_ref();
        let mut lens = HashMap::new();
        let mut links = Vec::new();
        // (of the board's links, those in `links`)
        let mut shown = Vec::new();
        let mut fins = Vec::new();
        let mut dots = Vec::new();
        let mut boxes = Vec::new();
        let bend = self.board.bend();
        for l in &self.board.links {
            let Some(line) = self.board.route(l, &v) else { continue };
            if !line.bounds().inflate(8.0).intersects(&screen) {
                continue;
            }
            // (a point of it selected: that is what the keys act on)
            let on_bend = bend.filter(|b| b.0 == l.id).map(|b| b.1);
            let selected = self.board.selected_links.contains(&l.id) && on_bend.is_none();
            let hovered = self.hover == Hit::Link(l.id) || on_bend.is_some();
            let own = l.color.and_then(|k| tints.get(&k)).map_or(c.outline, |t| t.accent);
            let (color, width) = if selected {
                (c.primary, (3.0 * z).max(2.0))
            } else if hovered {
                (c.on_surface_variant, (2.5 * z).max(1.5))
            } else {
                (own, (2.0 * z).max(1.0))
            };
            // (a connection's way is lit, and the other links fade)
            let (color, width) = match way {
                Some(w) if w.has(l) => (
                    crate::ui::motion::blend(color, c.primary, w.amount()),
                    width + ((4.0 * z).max(2.5) - width).max(0.0) * w.amount(),
                ),
                Some(w) => (color.opacity(w.link_rest()), width),
                None => (color, width),
            };
            let flow = self.flow.get(l.id).filter(|_| traffic);
            let width = flow.map_or(width, |f| width.max(f.width * z));
            if let Some(f) = flow {
                let track = line.track();
                let total = track.len() / z;
                lens.insert(l.id, total);
                // coming down in a stronger shade: told apart by the side and by the colour
                let back = crate::ui::motion::blend(color, c.on_surface.opacity(color.a), 0.55);
                for (way, up) in [(&f.up, true), (&f.down, false)] {
                    if way.out > 0.0 {
                        // (the two ways start half a spacing apart, so they pass between each other)
                        let first = if up { way.shift } else { (way.shift + flow::SPACING / 2.0) % flow::SPACING };
                        let shape = flow::fin(width / z, way.out);
                        let row = std::iter::successors(Some(first), |d| Some(d + flow::SPACING))
                            .take_while(|d| *d < total)
                            .map(|d| if up { d } else { total - d } * z)
                            .map(|d| (track.along(d), place(&shape, track.at(d), up, z)))
                            .collect();
                        fins.push((links.len(), row, if up { color } else { back }));
                    }
                }
                let on = f.pulses.iter().filter(|d| (0.0..total).contains(*d));
                dots.extend(on.map(|d| (links.len(), track.along(d * z), track.at(d * z).0)));
            }
            for (i, p) in l.points.iter().enumerate().filter(|_| z >= bends::SEEN) {
                let (at, d) = (v.to_screen(*p), bends::BOX * z);
                let picked = on_bend == Some(i) || selected;
                let lit = picked || self.hover == Hit::Bend { link: l.id, point: i };
                let outline = if picked { c.primary } else { c.on_surface_variant };
                boxes.push(Bend {
                    line: links.len(),
                    along: line.along(i, at),
                    rect: Rect::new(at.0 - d / 2.0, at.1 - d / 2.0, d, d),
                    fill: c.surface_container_highest.opacity(color.a),
                    outline: if lit { outline } else { color },
                    width: if lit { 2.0 } else { 1.0 },
                    dot: if picked { c.primary } else { color },
                });
            }
            links.push((line, color, width, l.mixed));
            shown.push(l.id);
        }
        self.flow.arrived(|id| lens.get(&id).copied());
        let wire = match &self.board.gesture {
            Gesture::Wire { from, to, over, .. } => self.board.pin_pos(*from).map(|p| {
                let (a, b) = if from.side == Side::Out { (p, *to) } else { (*to, p) };
                let (a, b) = match over.and_then(|o| self.board.pin_pos(o)) {
                    Some(q) if from.side == Side::Out => (p, q),
                    Some(q) => (q, p),
                    None => (a, b),
                };
                (Route::link(self.board.drawn_shape(), v.to_screen(a), &[], v.to_screen(b), z, 0.0), over.is_some())
            }),
            _ => None,
        };
        let look = Look { c, tints, dark, screen: &screen, shown: &shown, links: &links };
        let levels = (0..stack.len()).map(|k| self.level(stack, k, &look)).collect();
        Scene {
            grid,
            grid_color: c.outline_variant,
            lines: Rc::new(Lines {
                links,
                fins,
                dots,
                dot_r: (4.0 * z).max(1.5),
                dot_color: c.on_surface,
                bends: boxes,
            }),
            levels,
            flowing: flowing || lighting,
            top: Top { wire, selection: self.board.selection_box().map(|r| v.rect_to_screen(&r)), color: c.primary },
        }
    }

    /// Block `n` far out, at `rect`.
    fn far(&self, n: &Node, rect: Rect, look: &Look) -> Far {
        let (z, c) = (self.view.zoom, look.c);
        let of = block_colors(n, c, look.tints);
        let seen = self.seen(n.id);
        let selected = self.board.selected.contains(&n.id);
        // (in the block's own units; what would be thinner than it can be seen is drawn thicker)
        let at_least = |world: f32, px: f32| world.max(px / z);
        let part = |x: f32, y: f32, w: f32, h: f32| Rect::new(rect.x + x * z, rect.y + y * z, w * z, h * z);
        let mut parts = Vec::new();
        let mut add = |r: Rect, corner: f32, color: Hsla| parts.push((r, corner, color.opacity(seen)));
        let mut bar = |x: f32, mid: f32, room: f32, text: &str, h: f32, color: Hsla| {
            add(part(x, mid - h / 2.0, bar_width(text, room), h), h * z / 2.0, color);
        };
        let icon_of = |r: Rect, name, color: Hsla| (r.w >= 7.0).then_some((r, name, color.opacity(seen)));
        let icon;
        if let Some(side) = n.port {
            let (h, d) = (rect.h / z, at_least(18.0, 7.0).min(rect.h / z));
            bar(24.0 + d, h / 2.0, board::PORT_W - 40.0 - d, &n.title, at_least(10.0, 2.0), of.title.opacity(0.6));
            let name = if side == Side::In { "login" } else { "logout" };
            icon = icon_of(part(16.0, (h - d) / 2.0, d, d), name, of.text);
        } else {
            let badge = at_least(40.0, 12.0).min(board::HEAD - 8.0);
            let (edge, mid) = ((board::HEAD - badge) / 2.0, board::HEAD / 2.0);
            let left = edge + badge + 12.0;
            let room = board::NODE_W - left - if n.switch.is_some() { 72.0 } else { 16.0 };
            let (h, two) = (at_least(12.0, 2.0), z >= BARS);
            bar(left, if two { mid - 10.0 } else { mid }, room, &n.title, h, of.title.opacity(0.7));
            if two {
                bar(left, mid + 12.0, room, &n.detail, h * 0.75, of.text.opacity(0.45));
                for (i, (line, tone)) in n.lines.iter().take(board::MAX_LINES).enumerate() {
                    let y = board::HEAD + board::LINE * (i as f32 + 0.5);
                    bar(16.0, y, board::NODE_W - 32.0, line, h * 0.75, tone_color(*tone, c, &of).opacity(0.45));
                }
            }
            add(part(edge, edge, badge, badge), 12.0 * z, of.badge);
            if n.status != Status::Unknown {
                let d = at_least(14.0, 4.0);
                let at = edge + badge - d * 0.75;
                // (a ring of the block's own colour sets it off)
                add(part(at - d * 0.15, at - d * 0.15, d * 1.3, d * 1.3), d * z, of.surface);
                add(part(at, at, d, d), d * z, status_color(n.status, c));
            }
            if let Some(on) = n.switch {
                let (x, y) = (board::NODE_W - 64.0, mid - 16.0);
                add(part(x, y, 52.0, 32.0), 16.0 * z, if on { c.primary } else { c.outline });
                let (d, knob) = if on { (24.0, c.on_primary) } else { (20.0, c.surface_container_highest) };
                let x = if on { x + 52.0 - 4.0 - d } else { x + 6.0 };
                add(part(x, mid - d / 2.0, d, d), d * z, knob);
            }
            let d = badge * 0.7;
            icon = icon_of(part(edge + (badge - d) / 2.0, edge + (badge - d) / 2.0, d, d), of.icon, of.on_badge);
        }
        // its pins, on its edges
        if z >= BARS {
            let head = n.head();
            let d = 12.0;
            for (count, x) in [(n.ins.len(), 0.0), (n.outs.len(), n.width())] {
                for i in 0..count {
                    let y = head + board::LANE * (i as f32 + 0.5);
                    add(part(x - d / 2.0, y - d / 2.0, d, d), d * z, c.outline);
                }
            }
        }
        let corner = if n.port.is_some() { rect.h / 2.0 } else { (16.0 * z).max(1.0) };
        let fill = if selected { of.surface_selected } else { of.surface };
        Far { rect, corner, fill: fill.opacity(seen), selected, parts, icon }
    }

    /// Level `k` of the stack: the blocks far out, and under them an open group's box.
    fn level(&self, stack: &[Layer], k: usize, look: &Look) -> Level {
        let (v, z, c) = (self.view, self.view.zoom, look.c);
        let mut far = Vec::new();
        if z < FAR {
            for n in stack[k].nodes.iter().filter_map(|&id| self.board.node(id)) {
                let r = v.rect_to_screen(&n.rect());
                if r.intersects(look.screen) {
                    far.push(self.far(n, r, look));
                }
            }
        }
        let panel = stack[k].group.and_then(|g| self.panel(stack, k, g, look));
        Level { far, panel, sel_color: c.primary, line_color: c.outline_variant }
    }

    /// Open group `g`'s box: what it covers shows through it only blurred and dimmed.
    fn panel(&self, stack: &[Layer], k: usize, g: usize, look: &Look) -> Option<Panel> {
        let (v, z, c) = (self.view, self.view.zoom, look.c);
        let world = self.board.group_rect(g)?;
        let rect = v.rect_to_screen(&world);
        if !rect.intersects(look.screen) {
            return None;
        }
        let mut behind = Vec::new();
        for l in &stack[..k] {
            if let Some(r) = l.group.and_then(|i| self.board.group_rect(i)).map(|r| v.rect_to_screen(&r))
                && r.intersects(&rect)
            {
                behind.push((r, 12.0, c.surface_container_high));
            }
            for n in l.nodes.iter().filter_map(|&id| self.board.node(id)) {
                let r = v.rect_to_screen(&n.rect());
                if !r.intersects(&rect) {
                    continue;
                }
                let of = block_colors(n, c, look.tints);
                behind.push((r, 16.0 * z, of.surface));
                if n.port.is_none() {
                    let part = |x: f32, y: f32, w: f32, h: f32| Rect::new(r.x + x * z, r.y + y * z, w * z, h * z);
                    behind.push((part(12.0, 12.0, 40.0, 40.0), 12.0 * z, of.badge));
                    behind.push((part(64.0, 18.0, 110.0, 12.0), 6.0 * z, of.title.opacity(0.55)));
                }
            }
        }
        let above = loose_above(stack, k);
        let (mut on, mut under) = (On::new(), Vec::new());
        for (i, (id, (line, ..))) in look.shown.iter().zip(look.links).enumerate() {
            let Some(l) = self.board.link(*id).filter(|_| line.bounds().intersects(&rect)) else { continue };
            let gone = self.board.link_behind(l, line, g, &v, &above);
            if let Some(s) = &gone
                && let Some(part) = line.part(s).filter(|r| r.bounds().intersects(&rect))
            {
                under.push(Under { link: i, line: part, goes_on: [*s.start() > 0.0, *s.end() < line.end()] });
            }
            if gone.as_ref().is_none_or(|s| *s != (0.0..=line.end())) {
                on.insert(i, gone);
            }
        }
        // (one that blocks are about to go into stands out as a chosen one does, and is filled too)
        let takes = self.board.takes_drop(g);
        let selected = self.board.selected_group == Some(g) || takes;
        let (tint, outline, title) = groups::colors(self.board.groups[g].color, selected, c, look.tints);
        let tint = if takes { c.primary.opacity(0.16) } else { tint };
        let name = (z < FAR).then(|| {
            let w = (self.board.groups[g].name.chars().count() as f32 * 12.0).clamp(48.0, world.w * 0.6);
            let h = 14.0_f32.max(3.0 / z);
            (Rect::new(rect.x + 16.0 * z, rect.y + 20.0 * z, w * z, h * z), title.opacity(0.7))
        });
        Some(Panel {
            rect,
            name,
            // (whole, also with a see-through window)
            base: Hsla { a: 1.0, ..c.surface_container_low },
            behind,
            blur: (18.0 * z).max(4.0),
            on,
            under,
            dim: c.scrim.opacity(if look.dark { DIM_DARK } else { DIM_LIGHT }),
            tint,
            outline,
            width: if selected { 2.0 } else { (1.5 * z).max(1.0) },
        })
    }
}
