//! What the canvas page paints itself, worked out in `render`: the grid and the links under everything, then level by
//! level (`canvas::stack`) an open group's box with the links that lie on it, and on top the link being drawn and the
//! selection box. GPUI cannot blur what is behind an element; what a group's box covers is known here, so it is
//! painted again on the box, soft (blocks as blurred boxes, links as wide faint lines), and dimmed.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Instant,
};

use gpui::{BorderStyle, Bounds, BoxShadow, ContentMask, Hsla, PathBuilder, Pixels, Window, point, px, size};

use super::{CanvasPage, FAR, GRID, block_colors, groups};
use crate::{
    canvas::{
        board::{self, Gesture, Hit, Side},
        flow,
        geom::{Bezier, P, Rect},
        stack::{Layer, loose_above},
    },
    curve::Cubic,
    theme::{ColorRoles, color::Custom},
};

/// how much an open group's box dims what is behind it
const DIM_LIGHT: f32 = 0.06;
const DIM_DARK: f32 = 0.24;
/// how many lines a blurred link is made of
const SOFT: usize = 9;
/// the corner of a group's box
const CORNER: f32 = 12.0;

/// a fin's outline in canvas pixels: its first point and the curves from it
type Fin = (P, Vec<Cubic>);
/// (curve in canvas pixels, colour, width, dashed: several colours meet)
type Line = (Bezier, Hsla, f32, bool);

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
    /// under each link's line: its fins (outline, where from, colour)
    fins: Vec<(usize, Vec<Fin>, Hsla)>,
    /// new connections, each on its link's line
    dots: Vec<(usize, P)>,
    dot_r: f32,
    dot_color: Hsla,
}

/// One level of the stack, under its blocks' elements.
struct Level {
    boxes: Vec<(Rect, Hsla, bool)>,
    panel: Option<Panel>,
    sel_color: Hsla,
}

struct Panel {
    rect: Rect,
    base: Hsla,
    /// what it covers: boxes (corner, colour) and links
    behind: Vec<(Rect, f32, Hsla)>,
    under: Vec<usize>,
    blur: f32,
    dim: Hsla,
    tint: Hsla,
    outline: Hsla,
    width: f32,
    /// the links that lie on it
    on: HashSet<usize>,
}

/// Over the blocks: the link being drawn (whether it would land) and the selection box.
pub(super) struct Top {
    wire: Option<(Bezier, bool)>,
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

fn stroke(b: &Bounds<Pixels>, bz: &Bezier, width: f32, dash: bool, color: Hsla, window: &mut Window) {
    let at = |p: P| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
    let mut p = PathBuilder::stroke(px(width));
    if dash {
        p = p.dash_array(&[px(6.), px(5.)]);
    }
    p.move_to(at(bz.p0));
    p.cubic_bezier_to(at(bz.p3), at(bz.p1), at(bz.p2));
    if let Ok(path) = p.build() {
        window.paint_path(path, color);
    }
}

impl Lines {
    /// The links (`only` those, if given), their fins under the lines and new connections on them.
    fn paint(&self, b: &Bounds<Pixels>, only: Option<&HashSet<usize>>, window: &mut Window) {
        let at = |p: P| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
        let wanted = |i: usize| only.is_none_or(|o| o.contains(&i));
        let mut fins = self.fins.iter().peekable();
        for (i, (bz, color, width, dash)) in self.links.iter().enumerate() {
            while let Some((_, group, color)) = fins.next_if(|f| f.0 == i) {
                if !wanted(i) {
                    continue;
                }
                let mut p = PathBuilder::fill();
                for (from, line) in group {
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
            if wanted(i) {
                stroke(b, bz, *width, *dash, *color, window);
            }
        }
        let r = self.dot_r;
        for (_, d) in self.dots.iter().filter(|d| wanted(d.0)) {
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
        window.with_content_mask(Some(ContentMask { bounds: at }), |window| lines.paint(b, Some(&self.on), window));
    }

    /// What it covers, blurred.
    fn soft(&self, b: &Bounds<Pixels>, lines: &Lines, window: &mut Window) {
        for &i in &self.under {
            let (bz, color, width, _) = &lines.links[i];
            // (one over another: fainter to the edge)
            for k in (1..=SOFT).rev() {
                let more = self.blur * k as f32 / SOFT as f32;
                stroke(b, bz, width + more, false, color.opacity(0.055), window);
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
    fn paint(&self, b: &Bounds<Pixels>, lines: &Lines, window: &mut Window) {
        if let Some(p) = &self.panel {
            p.paint(b, lines, window);
        }
        // far out: the blocks as boxes
        for (r, fill, sel) in &self.boxes {
            let corner = (16.0 * r.w / board::NODE_W).max(1.0);
            quad(within(b, r), corner, *fill, if *sel { 2.0 } else { 0.0 }, self.sel_color, window);
        }
    }
}

impl Top {
    pub fn paint(&self, b: &Bounds<Pixels>, window: &mut Window) {
        if let Some((bz, landed)) = &self.wire {
            stroke(b, bz, 2.0, !landed, self.color, window);
        }
        if let Some(r) = &self.selection {
            quad(within(b, r), 4.0, self.color.opacity(0.08), 1.0, self.color, window);
        }
    }
}

/// a painter for one part of the scene, given where the canvas is
pub(super) type Painter = Box<dyn FnOnce(Bounds<Pixels>, &mut Window)>;

impl Scene {
    /// The painters: the ground (the grid and the links), each level of the stack, and what is on top.
    pub(super) fn painters(self) -> (Painter, Vec<Painter>, Painter) {
        let (lines, grid, grid_color) = (self.lines.clone(), self.grid, self.grid_color);
        let ground = move |b: Bounds<Pixels>, window: &mut Window| {
            paint_grid(&b, grid, grid_color, window);
            lines.paint(&b, None, window);
        };
        let lines = self.lines;
        let levels = self.levels.into_iter().map(|l| {
            let lines = lines.clone();
            Box::new(move |b: Bounds<Pixels>, window: &mut Window| l.paint(&b, &lines, window)) as Painter
        });
        let levels = levels.collect();
        let top = self.top;
        (Box::new(ground), levels, Box::new(move |b, window| top.paint(&b, window)))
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
        for l in &self.board.links {
            let (Some(a), Some(b)) = (self.board.node(l.from.0), self.board.node(l.to.0)) else { continue };
            let bz = Bezier::link(v.to_screen(a.pin(Side::Out, l.from.1)), v.to_screen(b.pin(Side::In, l.to.1)), z);
            if !bz.bounds().inflate(8.0).intersects(&screen) {
                continue;
            }
            let selected = self.board.selected_links.contains(&l.id);
            let hovered = self.hover == Hit::Link(l.id);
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
                let track = bz.track();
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
                            .map(|d| place(&shape, track.at(if up { d } else { total - d } * z), up, z))
                            .collect();
                        fins.push((links.len(), row, if up { color } else { back }));
                    }
                }
                let on = f.pulses.iter().filter(|d| (0.0..total).contains(*d));
                dots.extend(on.map(|d| (links.len(), track.at(d * z).0)));
            }
            links.push((bz, color, width, l.mixed));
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
                (Bezier::link(v.to_screen(a), v.to_screen(b), z), over.is_some())
            }),
            _ => None,
        };
        let look = Look { c, tints, dark, screen: &screen, shown: &shown, links: &links };
        let levels = (0..stack.len()).map(|k| self.level(stack, k, &look)).collect();
        Scene {
            grid,
            grid_color: c.outline_variant,
            lines: Rc::new(Lines { links, fins, dots, dot_r: (4.0 * z).max(1.5), dot_color: c.on_surface }),
            levels,
            flowing: flowing || lighting,
            top: Top { wire, selection: self.board.selection_box().map(|r| v.rect_to_screen(&r)), color: c.primary },
        }
    }

    /// Level `k` of the stack: the blocks as boxes (far out), and under them an open group's box.
    fn level(&self, stack: &[Layer], k: usize, look: &Look) -> Level {
        let (v, z, c) = (self.view, self.view.zoom, look.c);
        let mut boxes = Vec::new();
        if z < FAR {
            for n in stack[k].nodes.iter().filter_map(|&id| self.board.node(id)) {
                let r = v.rect_to_screen(&n.rect());
                if r.intersects(look.screen) {
                    // (far out a block is its fill colour, else its kind's)
                    let of = block_colors(n, c, look.tints);
                    let fill = if n.fill.is_some() { of.surface } else { of.badge };
                    boxes.push((r, fill.opacity(self.seen(n.id)), self.board.selected.contains(&n.id)));
                }
            }
        }
        let panel = stack[k].group.and_then(|g| self.panel(stack, k, g, look));
        Level { boxes, panel, sel_color: c.primary }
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
        let on: HashSet<u32> =
            self.board.links.iter().filter(|l| self.board.link_on(l, g, &world, &above)).map(|l| l.id).collect();
        let (on, under): (Vec<usize>, Vec<usize>) = (0..look.shown.len()).partition(|&i| on.contains(&look.shown[i]));
        let under = under.into_iter().filter(|&i| look.links[i].0.bounds().intersects(&rect)).collect();
        let selected = self.board.selected_group == Some(g);
        let (tint, outline, _) = groups::colors(self.board.groups[g].color, selected, c, look.tints);
        Some(Panel {
            rect,
            // (whole, also with a see-through window)
            base: Hsla { a: 1.0, ..c.surface_container_low },
            behind,
            blur: (18.0 * z).max(4.0),
            on: on.into_iter().collect(),
            under,
            dim: c.scrim.opacity(if look.dark { DIM_DARK } else { DIM_LIGHT }),
            tint,
            outline,
            width: if selected { 2.0 } else { (1.5 * z).max(1.0) },
        })
    }
}
