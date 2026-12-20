// proxydock-ui.exe: the ProxyDock window. Started by proxydock.exe (the tray + core process) with
// PROXYDOCK_IPC="<port> <token>"; it draws what the core sends and sends the user's commands back. Closing the
// window ends this process; the cards keep running in the core.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// (the settings message is one large json! literal)
#![recursion_limit = "256"]

use proxydock::ipc;
use proxydock_core::form::CAPTION;
use proxydock_core::i18n::tr;
use proxydock_core::log::fmt_size;
use serde_json::{Value, json};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use slint_node_editor::{
    Dragged, GroupData, GroupLogic, GroupMember, LinkData, LinkPath, MinimapNode, MovableNode, NodeEditorSetup,
    PinGrab, wire_node_editor, wire_selection,
};
use std::collections::HashMap;
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

// the app lock's screens (src/ui_lock.rs: not part of the library)
#[path = "../ui_lock.rs"]
mod ui_lock;

slint::include_modules!();

const LOG_CAP: usize = 5000;

impl MovableNode for NodeData {
    fn id(&self) -> i32 {
        self.id
    }
    fn x(&self) -> f32 {
        self.x
    }
    fn y(&self) -> f32 {
        self.y
    }
    fn selected(&self) -> bool {
        self.selected
    }
    fn set_x(&mut self, x: f32) {
        self.x = x;
    }
    fn set_y(&mut self, y: f32) {
        self.y = y;
    }
}

impl GroupMember for NodeData {
    fn group_id(&self) -> i32 {
        self.group_id
    }
    fn set_group_id(&mut self, group_id: i32) {
        self.group_id = group_id;
    }
}

/// a group sheet's room around its blocks, and above them for its title band
const GROUP_PAD: f32 = 20.0;
const GROUP_HEAD: f32 = 36.0;

thread_local! {
    /// canvas groups: the core's id of each group row (row n has id n + 1), its member node ids, collapsed
    static GROUPS: std::cell::RefCell<Vec<(String, Vec<i32>, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// a link picked up at its input end (see grab-input-link): its source pin, input pin, row and colour
    static GRAB: std::cell::Cell<Option<(i32, i32, usize, Color)>> = const { std::cell::Cell::new(None) };
    /// a collapsed group's stand-in block: its pins -> the member pins they stand for
    static STANDIN_PINS: std::cell::RefCell<HashMap<i32, i32>> = std::cell::RefCell::new(HashMap::new());
    /// the last size seen of each block (a collapsed group's members are not measured while hidden)
    static SIZES: std::cell::RefCell<HashMap<i32, (f32, f32)>> = std::cell::RefCell::new(HashMap::new());
}

/// a pin of a stand-in block as the member pin it stands for (other pins as they are)
fn real_pin(p: i32) -> i32 {
    STANDIN_PINS.with(|s| s.borrow().get(&p).copied().unwrap_or(p))
}

fn pin_in(node: i32, lane: i32) -> i32 {
    node * 64 + lane * 2
}

fn pin_out(node: i32, lane: i32) -> i32 {
    node * 64 + lane * 2 + 1
}

fn strings(v: &Value) -> ModelRc<SharedString> {
    let items: Vec<SharedString> =
        v.as_array().into_iter().flatten().map(|x| SharedString::from(x.as_str().unwrap_or(""))).collect();
    ModelRc::new(VecModel::from(items))
}

/// "#rrggbb" (or a wider "oklch(...)", drawn as its nearest sRGB colour) -> colour; links without one take the
/// app's default wire colour
fn hex_color(text: &str) -> Option<Color> {
    if text.starts_with("oklch(") {
        return proxydock_core::colors::display_hex(text).and_then(|h| hex_color(&h));
    }
    let h = text.strip_prefix('#')?;
    let n = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)?;
    Some(Color::from_rgb_u8((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

const WIRE: Color = Color::from_rgb_u8(90, 160, 240);

/// links with a mix of colours: (link index, colour), and the block positions they were drawn for
/// what back (false) / forward (true) runs
type NavCallback = Rc<dyn Fn(bool)>;
type MixedLinks = (Vec<(usize, Color)>, Vec<(i32, i32, i32)>);
/// the log as shown: the lines the filters let through
type LogView = Rc<slint::FilterModel<ModelRc<LogRow>, Box<dyn Fn(&LogRow) -> bool>>>;

/// the open colour picker and what its OK does with the chosen colour
type OpenPicker = (proxydock::colorpick::Picker, Rc<dyn Fn(String)>);

/// the block colours the palette offers (Python `PALETTE`)
const PALETTE: [(&str, &str); 10] = [
    ("#e5534b", "Red"),
    ("#e8912d", "Orange"),
    ("#d9b92f", "Yellow"),
    ("#57ab5a", "Green"),
    ("#39c5bb", "Teal"),
    ("#4f8ef7", "Blue"),
    ("#7c6cf2", "Indigo"),
    ("#b76de0", "Purple"),
    ("#e26ba5", "Pink"),
    ("#9aa0a6", "Gray"),
];

thread_local! {
    /// what the open palette colours: the block key, the router output ("" = the block), its colour now
    static PALETTE_FOR: std::cell::RefCell<(String, String, String)> = const { std::cell::RefCell::new((String::new(), String::new(), String::new())) };
    /// the theme colour in use ("" / "system" / a colour), and what redoes it when Windows' accent changes
    static THEME_COLOR: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static ON_ACCENT: std::cell::RefCell<Option<Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// each block's stored own colour by (node id, router output key or ""): what the picker starts from
    static RAW_COLORS: std::cell::RefCell<HashMap<(i32, String), String>> = std::cell::RefCell::new(HashMap::new());
    /// the open colour picker and what its OK does
    static COLOR_PICKER: std::cell::RefCell<Option<OpenPicker>> = const { std::cell::RefCell::new(None) };
    /// links carrying a mix of colours: their index and colour (drawn dotted), and the geometry they were drawn for
    static MIXED: std::cell::RefCell<MixedLinks> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// bytes per second as "1.2 MB/s"
fn rate_text(bps: f64) -> String {
    if bps <= 0.0 {
        return String::new();
    }
    format!("{}/s", fmt_size(bps))
}

fn state_text(state: &str) -> String {
    match state {
        "running" => tr("Running"),
        "starting" => tr("Starting…"),
        "error" => tr("Error"),
        _ => tr("Stopped"),
    }
}

/// a card's state line on its block (Python: "● Running", "○ error - the message", at most 60 characters)
fn node_state_text(state: &str, error: &str) -> SharedString {
    let text = if error.is_empty() { state_text(state) } else { format!("{} - {error}", state_text(state)) };
    let text = if text.chars().count() > 60 { text.chars().take(60).collect::<String>() + "…" } else { text };
    text.into()
}

/// a block's info lines from the core: [text, tone] pairs
fn info_lines(v: &Value) -> ModelRc<InfoLine> {
    let lines: Vec<InfoLine> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| InfoLine { text: l[0].as_str().unwrap_or("").into(), tone: l[1].as_i64().unwrap_or(0) as i32 })
        .collect();
    ModelRc::new(VecModel::from(lines))
}

fn card_row(c: &Value) -> CardRow {
    let s = |k: &str| SharedString::from(c[k].as_str().unwrap_or(""));
    let state = c["state"].as_str().unwrap_or("stopped");
    let on = matches!(state, "running" | "starting");
    CardRow {
        id: s("id"),
        name: s("name"),
        summary: s("summary"),
        state: state.into(),
        state_text: state_text(state).into(),
        error: if state == "error" { s("error") } else { SharedString::new() },
        traffic: SharedString::new(),
        traffic_up: SharedString::new(),
        traffic_down: SharedString::new(),
        traffic_conns: SharedString::new(),
        action: if on { tr("Stop") } else { tr("Run") }.into(),
        menu: ModelRc::default(),
        menu_sub_title: SharedString::new(),
        menu_sub: ModelRc::default(),
        menu_cut: false,
        menu_tail: false,
    }
}

fn log_row(e: &Value) -> LogRow {
    let s = |k: &str| e[k].as_str().unwrap_or("");
    let name = if s("name").is_empty() { String::new() } else { format!("[{}] ", s("name")) };
    let level = s("level");
    let tone = match level {
        "FAIL" | "AUTH" | "BLOCK" | "ERROR" => 2,
        "WARN" => 1,
        "TCP" | "UDP" => 3,
        _ => 0,
    };
    // a card's connection line can show its way on the canvas
    let routable = !s("id").is_empty() && proxydock::controller::conn_of_line(s("message")).is_some();
    LogRow {
        text: format!("[{}] {:<5} {name}{}", s("time"), level, s("message")).into(),
        tone,
        card: s("id").into(),
        message: s("message").into(),
        routable,
        level: level.into(),
        seq: LOG_SEQ.with(|n| {
            n.set(n.get().wrapping_add(1));
            n.get()
        }),
        selected: false,
    }
}

/// menu entries from the core ([{action, title}])
fn leaves(v: &Value) -> ModelRc<MenuLeaf> {
    let items: Vec<MenuLeaf> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| MenuLeaf {
            action: e["action"].as_str().unwrap_or("").into(),
            title: e["title"].as_str().unwrap_or("").into(),
            checked: e["checked"] == json!(true),
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

/// [[type, name]] -> menu entries (the add menus)
/// the saved snippets' names as menu entries (action = index)
fn snippet_leaves(v: &Value) -> ModelRc<MenuLeaf> {
    let items: Vec<MenuLeaf> = v
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, n)| MenuLeaf { action: i.to_string().into(), title: n.as_str().unwrap_or("").into(), checked: false })
        .collect();
    ModelRc::new(VecModel::from(items))
}

fn type_leaves(v: &Value) -> ModelRc<MenuLeaf> {
    let items: Vec<MenuLeaf> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| MenuLeaf {
            action: e[0].as_str().unwrap_or("").into(),
            title: e[1].as_str().unwrap_or("").into(),
            checked: false,
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

/// The view that shows every block (Python `fit_view`), from the blocks' rectangles the editor knows
fn fit_canvas(app: &App, rects: &[(f32, f32, f32, f32)]) {
    if rects.is_empty() {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y, w, h) in rects {
        x0 = x0.min(*x);
        y0 = y0.min(*y);
        x1 = x1.max(x + w);
        y1 = y1.max(y + h);
    }
    let (vw, vh) = (app.get_width_(), app.get_height_());
    // room around, and above the floating toolbar
    let (pad, bottom) = (48.0, 110.0);
    let zoom = ((vw - pad * 2.0) / (x1 - x0).max(1.0)).min((vh - pad - bottom) / (y1 - y0).max(1.0)).clamp(0.25, 1.25);
    app.set_canvas_zoom(zoom);
    app.set_canvas_pan_x(vw / 2.0 - (x0 + x1) / 2.0 * zoom);
    app.set_canvas_pan_y((vh - bottom + pad) / 2.0 - (y0 + y1) / 2.0 * zoom);
}

/// the saved profiles and the board's one
fn show_profiles(app: &App, p: &Value) {
    app.set_profiles(ModelRc::new(VecModel::from(strings_of(&p["list"]))));
    routines_profiles(app, strings_of(&p["list"]).iter().map(|x| x.to_string()).collect());
    app.set_profile(p["current"].as_str().unwrap_or("").into());
}

/// the first-run guide's words
fn welcome_labels(app: &App) {
    let w = app.global::<Welcome>();
    w.set_title(tr("Welcome to ProxyDock").into());
    w.set_intro(
        tr("ProxyDock runs proxies on this PC: a card takes connections in, blocks on the canvas decide where they go. How would you like to start?")
            .into(),
    );
    w.set_t_skip(tr("Skip").into());
    let ch = |key: &str, icon: &str, title: &str, desc: &str| WelcomeChoice {
        key: key.into(),
        icon: slint::Image::load_from_svg_data(icon.as_bytes()).unwrap_or_default(),
        title: tr(title).into(),
        desc: tr(desc).into(),
    };
    let choices = vec![
        ch(
            "local",
            ICON_LOGIN,
            "Make a proxy for this PC",
            "A SOCKS5 proxy on 127.0.0.1:1080 that goes straight out: set it in a browser or app",
        ),
        ch(
            "link",
            ICON_COPY,
            "Use a server from a share link",
            "Copy a vless://, vmess://, trojan://, ss://, hysteria2://... link first, then choose this",
        ),
        ch(
            "subscription",
            ICON_SYNC,
            "Add a subscription",
            "A subscription address from your provider: its servers become a group to pick from",
        ),
        ch(
            "skip",
            ICON_TREE,
            "Look around the canvas myself",
            "Right-click the empty canvas to add blocks; Help in Settings explains each one",
        ),
    ];
    w.set_choices(ModelRc::new(VecModel::from(choices)));
}

const ICON_LOGIN: &str = include_str!("../../ui/icons/login.svg");
const ICON_COPY: &str = include_str!("../../ui/icons/content_copy.svg");
const ICON_SYNC: &str = include_str!("../../ui/icons/sync.svg");
const ICON_TREE: &str = include_str!("../../ui/icons/account_tree.svg");

/// the canvas notes from the core's canvas
fn show_notes(app: &App, c: &Value) {
    let notes: Vec<NoteData> = c["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| NoteData {
            id: n["id"].as_str().unwrap_or("").into(),
            x: n["x"].as_f64().unwrap_or(0.0) as f32,
            y: n["y"].as_f64().unwrap_or(0.0) as f32,
            text: n["text"].as_str().unwrap_or("").into(),
        })
        .collect();
    app.set_notes(ModelRc::new(VecModel::from(notes)));
}

/// The minimap's blocks and the board's extent (with room around) from the rectangles the editor measured
fn minimap_update(app: &App, models: &Models, rects: &HashMap<i32, (f32, f32, f32, f32)>) {
    if !app.get_minimap() {
        return;
    }
    let mut nodes = vec![];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    // a collapsed group shows as its stand-in block: its members (hidden, last measured where they were) stay out
    let collapsed: Vec<bool> = GROUPS.with(|g| g.borrow().iter().map(|x| x.2).collect());
    for i in 0..models.nodes.row_count() {
        let Some(n) = models.nodes.row_data(i) else { continue };
        if n.group_id > 0 && collapsed.get(n.group_id as usize - 1).copied().unwrap_or(false) {
            continue;
        }
        let Some((x, y, w, h)) = rects.get(&n.id).copied() else { continue };
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x + w);
        y1 = y1.max(y + h);
        nodes.push(MinimapNode { id: n.id, x, y, width: w, height: h, color: n.swatch });
    }
    for i in 0..app.get_notes().row_count() {
        let Some(n) = app.get_notes().row_data(i) else { continue };
        x0 = x0.min(n.x);
        y0 = y0.min(n.y);
        x1 = x1.max(n.x + 220.0);
        y1 = y1.max(n.y + 80.0);
    }
    if nodes.is_empty() {
        app.set_mini_nodes(ModelRc::new(VecModel::from(nodes)));
        return;
    }
    let pad = 200.0;
    app.set_mini_x0(x0 - pad);
    app.set_mini_y0(y0 - pad);
    app.set_mini_x1(x1 + pad);
    app.set_mini_y1(y1 + pad);
    app.set_mini_nodes(ModelRc::new(VecModel::from(nodes)));
}

thread_local! {
    /// the canvas search: the matching blocks and the one shown
    static SEARCH: std::cell::RefCell<(Vec<i32>, usize)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
    /// a note's text waiting to be saved (sent after a pause in typing)
    static NOTE_TEXT: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
    static NOTE_TIMER: slint::Timer = slint::Timer::default();
}

/// The canvas search: blocks whose title or lines have every word; "next" / "prev" select and show one
fn canvas_search(app: &App, models: &Models, rects: &HashMap<i32, (f32, f32, f32, f32)>, what: &str) {
    let words: Vec<String> = app.get_search_text().to_lowercase().split_whitespace().map(String::from).collect();
    let mut hits = vec![];
    if !words.is_empty() {
        for i in 0..models.nodes.row_count() {
            let Some(n) = models.nodes.row_data(i) else { continue };
            let mut hay = format!("{} {}", n.title, n.detail);
            for l in n.lines.iter() {
                hay.push(' ');
                hay.push_str(&l.text);
            }
            let hay = hay.to_lowercase();
            if words.iter().all(|w| hay.contains(w.as_str())) {
                hits.push((n.y, n.x, n.id));
            }
        }
    }
    // (top to bottom, left to right)
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let hits: Vec<i32> = hits.into_iter().map(|h| h.2).collect();
    let at = SEARCH.with(|s| {
        let mut s = s.borrow_mut();
        let changed = s.0 != hits;
        let n = hits.len().max(1);
        s.1 = match what {
            "next" if !changed => (s.1 + 1) % n,
            "prev" if !changed => (s.1 + n - 1) % n,
            _ => 0,
        };
        s.0 = hits.clone();
        s.1
    });
    app.set_search_count(
        if words.is_empty() {
            String::new()
        } else if hits.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", at + 1, hits.len())
        }
        .into(),
    );
    if let Some(id) = hits.get(at) {
        select_block(app, models, *id, rects.get(id).copied());
        // (shown even when it was in view: the search moves to it)
        if let Some((x, y, w, h)) = rects.get(id).copied() {
            let z = app.get_canvas_zoom();
            app.set_canvas_pan_x(app.get_width_() / 2.0 - (x + w / 2.0) * z);
            app.set_canvas_pan_y((app.get_height_() - 100.0) / 2.0 - (y + h / 2.0) * z);
        }
    }
}

/// a card's traffic: in words (the screen reader's), sent, received, connections; all empty before any
fn traffic_parts(st: &Value) -> [String; 4] {
    let n = |k: &str| st[k].as_u64().unwrap_or(0);
    if n("total") == 0 && n("up") == 0 && n("down") == 0 {
        return Default::default();
    }
    let (up, down) = (fmt_size(n("up") as f64), fmt_size(n("down") as f64));
    let conns = format!("TCP {}  UDP {}", n("tcp"), n("udp"));
    [format!("{} {up}, {} {down}, {conns}", tr("Upload"), tr("Download")), up, down, conns]
}

thread_local! {
    /// the timer that waits for the native window (then colours and takes over its title bar)
    static FIRST_PAINT: std::cell::RefCell<Option<slint::Timer>> = const { std::cell::RefCell::new(None) };
}

trait StopTimer {
    fn stop(&self);
}

impl StopTimer for std::cell::RefCell<Option<slint::Timer>> {
    fn stop(&self) {
        if let Some(t) = self.borrow().as_ref() {
            t.stop();
        }
    }
}

thread_local! {
    /// arrow-key navigation: the choices of the last step and where each block was reached from
    static NAV: std::cell::RefCell<(Vec<i32>, HashMap<i32, i32>)> = std::cell::RefCell::new((Vec::new(), HashMap::new()));
}

/// Only block `id` selected, brought into view when it is not (Python `_select`)
fn select_block(app: &App, models: &Models, id: i32, rect: Option<(f32, f32, f32, f32)>) {
    for i in 0..models.nodes.row_count() {
        let Some(mut n) = models.nodes.row_data(i) else { continue };
        if n.selected != (n.id == id) {
            n.selected = n.id == id;
            models.nodes.set_row_data(i, n);
        }
    }
    let Some((x, y, w, h)) = rect else { return };
    let (z, px, py) = (app.get_canvas_zoom(), app.get_canvas_pan_x(), app.get_canvas_pan_y());
    let (vw, vh) = (app.get_width_(), app.get_height_());
    let (sx, sy) = (px + x * z, py + y * z);
    if sx < 0.0 || sy < 0.0 || sx + w * z > vw || sy + h * z > vh - 100.0 {
        app.set_canvas_pan_x(vw / 2.0 - (x + w / 2.0) * z);
        app.set_canvas_pan_y((vh - 100.0) / 2.0 - (y + h / 2.0) * z);
    }
}

/// Python `nav_key`: → the block the selected one links to, ← one linking into it (back where the last step
/// came from first); ↑ / ↓ the other choices of that step, else the nearest block above / below.
fn canvas_nav(app: &App, models: &Models, rects: &HashMap<i32, (f32, f32, f32, f32)>, dir: &str) {
    let sel: Vec<i32> = models.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect();
    let [cur] = sel[..] else { return };
    let keys = models.keys.borrow().clone();
    let key = |id: i32| keys.get((id - 1).max(0) as usize).cloned().unwrap_or_default();
    let id_of = |k: &str| keys.iter().position(|x| x == k).map(|i| i as i32 + 1);
    let y_of = |id: i32| rects.get(&id).map_or(0.0, |r| r.1);
    if dir == "left" || dir == "right" {
        let forward = dir == "right";
        let mut options: Vec<i32> = vec![];
        // the other half of a wireless pair counts as linked
        let k = key(cur);
        let partner = if forward && !k.ends_with("/out") {
            id_of(&format!("{k}/out"))
        } else if !forward {
            k.strip_suffix("/out").and_then(id_of)
        } else {
            None
        };
        options.extend(partner);
        // links out of (into) it, by port, then top to bottom
        let mut linked: Vec<(i32, f32, i32)> = vec![];
        for (i, (_, a, b)) in models.link_meta.borrow().iter().enumerate() {
            let Some(l) = models.links.row_data(i) else { continue };
            if forward && *a == cur {
                linked.push((l.start_pin_id, y_of(*b), *b));
            } else if !forward && *b == cur {
                linked.push((l.end_pin_id, y_of(*a), *a));
            }
        }
        linked.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)));
        for (_, _, n) in linked {
            if n != cur && !options.contains(&n) {
                options.push(n);
            }
        }
        let back = NAV.with(|nav| nav.borrow().1.get(&cur).copied());
        options.sort_by_key(|n| Some(*n) != back);
        if let Some(first) = options.first().copied() {
            NAV.with(|nav| {
                let mut nav = nav.borrow_mut();
                nav.0 = options.clone();
                nav.1.insert(first, cur);
            });
            select_block(app, models, first, rects.get(&first).copied());
        }
        return;
    }
    let up = dir == "up";
    let choices = NAV.with(|nav| nav.borrow().0.clone());
    if choices.len() > 1 && choices.contains(&cur) {
        let i = choices.iter().position(|n| *n == cur).unwrap() as i32;
        let next = choices[((i + if up { -1 } else { 1 }).rem_euclid(choices.len() as i32)) as usize];
        NAV.with(|nav| {
            let mut nav = nav.borrow_mut();
            if let Some(prev) = nav.1.get(&cur).copied() {
                nav.1.insert(next, prev);
            }
        });
        select_block(app, models, next, rects.get(&next).copied());
        return;
    }
    // the nearest block above / below; one in the same column wins over one beside
    let Some(here) = rects.get(&cur).copied() else { return };
    let mut best: Option<(f32, i32)> = None;
    for (id, r) in rects {
        if *id == cur {
            continue;
        }
        let dy = if up { here.1 - (r.1 + r.3) } else { r.1 - (here.1 + here.3) };
        if dy < -here.3 / 2.0 {
            continue;
        }
        let overlap = (here.0 + here.2).min(r.0 + r.2) - here.0.max(r.0);
        let dx = if overlap > 0.0 { 0.0 } else { ((r.0 + r.2 / 2.0) - (here.0 + here.2 / 2.0)).abs() };
        let score = dy.max(0.0) + 3.0 * dx;
        if best.is_none_or(|(s, _)| score < s) {
            best = Some((score, *id));
        }
    }
    if let Some((_, id)) = best {
        NAV.with(|nav| nav.borrow_mut().0.clear());
        select_block(app, models, id, rects.get(&id).copied());
    }
}

thread_local! {
    /// the selection the wireless-pair focus was last worked out for
    static PAIR_SEL: std::cell::RefCell<Vec<i32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A selected half of a wireless pair (Python): the pair stays bright, the other blocks dim, and a dotted arc
/// joins the halves. Checked a few times a second while the canvas shows (the selection has many writers).
fn pair_focus(app: &App, models: &Models, rects: &HashMap<i32, (f32, f32, f32, f32)>) {
    let sel: Vec<i32> = models.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect();
    let same = PAIR_SEL.with(|p| *p.borrow() == sel);
    if same {
        return;
    }
    PAIR_SEL.with(|p| *p.borrow_mut() = sel.clone());
    let keys = models.keys.borrow().clone();
    let id_of = |k: &str| keys.iter().position(|x| x == k).map(|i| i as i32 + 1);
    let pair = match sel[..] {
        [one] => {
            let k = keys.get((one - 1).max(0) as usize).cloned().unwrap_or_default();
            match k.strip_suffix("/out") {
                Some(base) => id_of(base).map(|a| (a, one)),
                None => id_of(&format!("{k}/out")).map(|b| (one, b)),
            }
        }
        _ => None,
    };
    let Some((a, b)) = pair else {
        app.set_focus_a(0);
        app.set_focus_b(0);
        app.set_pair_dots(ModelRc::default());
        return;
    };
    app.set_focus_a(a);
    app.set_focus_b(b);
    // from the input half's right edge to the output half's left edge, sagging a little
    let (Some(ra), Some(rb)) = (rects.get(&a), rects.get(&b)) else { return };
    let (x0, y0) = (ra.0 + ra.2, ra.1 + ra.3 / 2.0);
    let (x1, y1) = (rb.0, rb.1 + rb.3 / 2.0);
    let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0 + ((x1 - x0).abs() + (y1 - y0).abs()) * 0.15 + 30.0);
    let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt().max(1.0);
    let steps = (len / 16.0).ceil().clamp(4.0, 400.0) as usize;
    let dark = app.get_dark();
    let color = if dark { Color::from_rgb_u8(0xa8, 0xc7, 0xfa) } else { Color::from_rgb_u8(0x0b, 0x57, 0xd0) };
    let dots: Vec<FlowDot> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            FlowDot {
                x: u * u * x0 + 2.0 * u * t * mx + t * t * x1,
                y: u * u * y0 + 2.0 * u * t * my + t * t * y1,
                size: 5.0,
                color,
                arrow: SharedString::new(),
                z: 0.0,
            }
        })
        .collect();
    app.set_pair_dots(ModelRc::new(VecModel::from(dots)));
}

/// a group's sheet around its members (their positions and last measured sizes)
fn group_bounds(nodes: &[NodeData], members: &[i32]) -> (f32, f32, f32, f32) {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    SIZES.with(|s| {
        let s = s.borrow();
        for n in nodes.iter().filter(|n| members.contains(&n.id)) {
            let (w, h) = s.get(&n.id).copied().unwrap_or((260.0, 120.0));
            x0 = x0.min(n.x);
            y0 = y0.min(n.y);
            x1 = x1.max(n.x + w);
            y1 = y1.max(n.y + h);
        }
    });
    if x0 > x1 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    (x0 - GROUP_PAD, y0 - GROUP_PAD - GROUP_HEAD, x1 - x0 + GROUP_PAD * 2.0, y1 - y0 + GROUP_PAD * 2.0 + GROUP_HEAD)
}

/// The sheets follow their blocks (sizes measured, blocks moved); the toolbar learns the selection.
fn groups_follow(app: &App, models: &Models, rects: &HashMap<i32, (f32, f32, f32, f32)>) {
    SIZES.with(|s| {
        let mut s = s.borrow_mut();
        for (id, r) in rects {
            s.insert(*id, (r.2, r.3));
        }
    });
    let nodes: Vec<NodeData> = models.nodes.iter().collect();
    let groups = GROUPS.with(|g| g.borrow().clone());
    for (i, (_, members, _)) in groups.iter().enumerate() {
        let Some(mut row) = models.groups.row_data(i) else { continue };
        let (x, y, w, h) = group_bounds(&nodes, members);
        if (row.x - x).abs() > 0.5
            || (row.y - y).abs() > 0.5
            || (row.width - w).abs() > 0.5
            || (row.height - h).abs() > 0.5
        {
            row.x = x;
            row.y = y;
            row.width = w;
            row.height = h;
            models.groups.set_row_data(i, row);
        }
    }
    let sel_count = nodes.iter().filter(|n| n.selected && n.kind != 5).count() as i32;
    if app.get_sel_count() != sel_count {
        app.set_sel_count(sel_count);
    }
    // the selected group: its sheet, or (collapsed) the block standing in for it
    let sel = models.groups.iter().find(|g| g.selected).or_else(|| {
        let keys = models.keys.borrow();
        let key = nodes.iter().find(|n| n.selected && n.kind == 5).and_then(|n| keys.get(n.id as usize - 1))?;
        let core = key.strip_prefix("group:")?;
        let i = groups.iter().position(|g| g.0 == core)?;
        models.groups.row_data(i)
    });
    let (gid, collapsed) = sel.map_or((0, false), |g| (g.id, g.collapsed));
    if app.get_group_sel() != gid || app.get_group_sel_collapsed() != collapsed {
        app.set_group_sel(gid);
        app.set_group_sel_collapsed(collapsed);
    }
}

thread_local! {
    /// the group a dragged block is over (row id), for the preview, and that box as it was
    static DROP_TARGET: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static DROP_BASE: std::cell::Cell<(f32, f32, f32, f32)> = const { std::cell::Cell::new((0.0, 0.0, 0.0, 0.0)) };
}

/// the expanded group row a block's rectangle (world) would drop into: its centre inside the box, not its own
/// group, not collapsed
fn drop_group(groups: &VecModel<GroupData>, own: i32, rect: (f32, f32, f32, f32)) -> Option<GroupData> {
    let (cx, cy) = (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0);
    groups
        .iter()
        .find(|g| g.id != own && !g.collapsed && cx >= g.x && cx <= g.x + g.width && cy >= g.y && cy <= g.y + g.height)
}

/// While a block is dragged: over another group's box, an outline grows from the box to take the block in; it
/// goes back to the box (and fades) when the block leaves or the drag ends.
fn drop_preview(app: &App, models: &Models) {
    let ds = app.global::<DragState>();
    let node = ds.get_dragged_node_id();
    let dragging = ds.get_is_dragging() && node != 0;
    let hit = dragging.then(|| models.nodes.iter().find(|n| n.id == node && n.kind < 5)).flatten().and_then(|n| {
        let (w, h) = SIZES.with(|s| s.borrow().get(&n.id).copied().unwrap_or((260.0, 120.0)));
        let rect = (n.x + ds.get_drag_offset_x(), n.y + ds.get_drag_offset_y(), w, h);
        drop_group(&models.groups, n.group_id, rect).map(|g| (g, rect))
    });
    match hit {
        Some((g, r)) => {
            if DROP_TARGET.with(|t| t.get()) != g.id {
                // start from the box as it is (no animation for this jump), then grow
                app.set_drop_show(false);
                app.set_drop_x(g.x);
                app.set_drop_y(g.y);
                app.set_drop_w(g.width);
                app.set_drop_h(g.height);
                DROP_TARGET.with(|t| t.set(g.id));
                DROP_BASE.with(|b| b.set((g.x, g.y, g.width, g.height)));
            }
            let x0 = g.x.min(r.0 - GROUP_PAD);
            let y0 = g.y.min(r.1 - GROUP_PAD);
            let x1 = (g.x + g.width).max(r.0 + r.2 + GROUP_PAD);
            let y1 = (g.y + g.height).max(r.1 + r.3 + GROUP_PAD);
            app.set_drop_show(true);
            app.set_drop_x(x0);
            app.set_drop_y(y0);
            app.set_drop_w(x1 - x0);
            app.set_drop_h(y1 - y0);
        }
        None => {
            if DROP_TARGET.with(|t| t.replace(0)) != 0 {
                // back to the box's own size, fading out
                let (x, y, w, h) = DROP_BASE.with(|b| b.get());
                app.set_drop_x(x);
                app.set_drop_y(y);
                app.set_drop_w(w);
                app.set_drop_h(h);
                app.set_drop_show(false);
            }
        }
    }
}

/// After a new canvas: every block asks again whether its group hides it, and every block and pin reports
/// itself again. A collapsed group's sheet is not drawn, so its own "collapsed changed" may never reach the
/// blocks: without this, blocks of a group just expanded stay hidden to the links (no wires drawn to them).
fn reproject(app: &App, models: &Models) {
    // (a block of a group just expanded is not told it is visible again: the links' hidden set is set here, from
    // the rows, for every block)
    let collapsed: Vec<bool> = GROUPS.with(|g| g.borrow().iter().map(|x| x.2).collect());
    EDITOR_CTRL.with(|c| {
        if let Some(ctrl) = c.borrow().as_ref() {
            for n in models.nodes.iter() {
                let hidden = n.group_id > 0 && collapsed.get(n.group_id as usize - 1).copied().unwrap_or(false);
                ctrl.set_node_hidden(n.id, hidden);
            }
        }
    });
    let v = app.global::<GroupVisibility>();
    v.set_version(v.get_version() + 1);
    let g = app.global::<GeometryVersion>();
    g.set_projection_version(g.get_projection_version() + 1);
    g.set_request_version(g.get_request_version() + 1);
}

thread_local! {
    /// the canvas's node editor controller (its geometry cache), for `reproject`
    static EDITOR_CTRL: std::cell::RefCell<Option<slint_node_editor::NodeEditorController>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// when a group command was sent: once its canvas is in and measured, blocks under a group's box move out
    static SETTLE_AT: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// After a group was made or grew (a port added): a block in no group that its box now covers moves to just
/// below the box, so the box never seems to hold a block that is not in it.
fn settle_groups(
    models: &Models,
    rects: &HashMap<i32, (f32, f32, f32, f32)>,
    send: &dyn Fn(Value),
    key_of: &dyn Fn(i32) -> String,
) {
    let Some(at) = SETTLE_AT.with(|t| t.get()) else { return };
    if at.elapsed() < std::time::Duration::from_millis(450) {
        return;
    }
    SETTLE_AT.with(|t| t.set(None));
    let boxes: Vec<GroupData> = models.groups.iter().filter(|g| !g.collapsed && g.width > 0.0).collect();
    let mut moved = vec![];
    for i in 0..models.nodes.row_count() {
        let Some(mut n) = models.nodes.row_data(i) else { continue };
        if n.group_id != 0 || n.kind >= 5 {
            continue;
        }
        let Some(&(x, y, w, h)) = rects.get(&n.id) else { continue };
        let Some(b) = boxes.iter().find(|b| x < b.x + b.width && x + w > b.x && y < b.y + b.height && y + h > b.y)
        else {
            continue;
        };
        n.y = b.y + b.height + 24.0;
        moved.push(json!({"key": key_of(n.id), "x": n.x, "y": n.y}));
        models.nodes.set_row_data(i, n);
    }
    if !moved.is_empty() {
        send(json!({"cmd": "move", "blocks": moved}));
    }
}

// --- stacking: the block or group selected last is drawn on top; in a group, its block selected last ---

#[derive(Default)]
struct Raise {
    counter: u64,
    /// when each group ("group:<id>") or block in no group (its key) was last raised
    entity: HashMap<String, u64>,
    /// when each block in a group was last raised among its group's blocks
    member: HashMap<String, u64>,
    /// what was selected at the last look (node ids, group row ids)
    selected: (Vec<i32>, Vec<i32>),
}

thread_local! {
    static RAISE: std::cell::RefCell<Raise> = std::cell::RefCell::new(Raise::default());
}

/// Raise what has just been selected (a block in a group raises the group too); true when anything rose.
fn raise_selection(models: &Models) -> bool {
    let nodes: Vec<i32> = models.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect();
    let groups: Vec<i32> = models.groups.iter().filter(|g| g.selected).map(|g| g.id).collect();
    let keys = models.keys.borrow();
    let core = |gid: i32| GROUPS.with(|g| g.borrow().get(gid as usize - 1).map(|x| x.0.clone()));
    RAISE.with(|r| {
        let mut r = r.borrow_mut();
        if r.selected == (nodes.clone(), groups.clone()) {
            return false;
        }
        let (old_nodes, old_groups) = r.selected.clone();
        let mut rose = false;
        for gid in groups.iter().filter(|g| !old_groups.contains(g)) {
            if let Some(c) = core(*gid) {
                r.counter += 1;
                let t = r.counter;
                r.entity.insert(format!("group:{c}"), t);
                rose = true;
            }
        }
        for id in nodes.iter().filter(|n| !old_nodes.contains(n)) {
            let Some(n) = models.nodes.iter().find(|n| n.id == *id) else { continue };
            let Some(key) = keys.get(*id as usize - 1).cloned() else { continue };
            r.counter += 1;
            let t = r.counter;
            match (n.group_id > 0).then(|| core(n.group_id)).flatten() {
                Some(c) => {
                    r.entity.insert(format!("group:{c}"), t);
                    r.member.insert(key, t);
                }
                None => {
                    r.entity.insert(key, t);
                }
            }
            rose = true;
        }
        r.selected = (nodes, groups);
        rose
    })
}

/// Each block's, group sheet's and link's `z` from when they were raised: groups and blocks in no group are
/// stacked by when they were last raised (a group's sheet just under its blocks, which are stacked among
/// themselves); a link sits just under the lower of its two blocks.
fn apply_z(models: &Models) {
    let keys = models.keys.borrow().clone();
    let cores: Vec<String> = GROUPS.with(|g| g.borrow().iter().map(|x| x.0.clone()).collect());
    let nodes: Vec<NodeData> = models.nodes.iter().collect();
    let key = |id: i32| keys.get(id as usize - 1).cloned().unwrap_or_default();
    // the stack a block belongs to: its group's, or its own (a collapsed group's stand-in has its group's key)
    let entity_of = |n: &NodeData| -> String {
        if n.group_id > 0
            && let Some(c) = cores.get(n.group_id as usize - 1)
        {
            return format!("group:{c}");
        }
        key(n.id)
    };
    let (entity_t, member_t) = RAISE.with(|r| {
        let r = r.borrow();
        (r.entity.clone(), r.member.clone())
    });
    let mut entities: Vec<String> = cores.iter().map(|c| format!("group:{c}")).collect();
    for n in &nodes {
        let e = entity_of(n);
        if !entities.contains(&e) {
            entities.push(e);
        }
    }
    let mut order: Vec<(u64, usize)> =
        entities.iter().enumerate().map(|(i, e)| (entity_t.get(e).copied().unwrap_or(0), i)).collect();
    order.sort();
    let rank: HashMap<String, f32> =
        order.iter().enumerate().map(|(r, (_, i))| (entities[*i].clone(), r as f32)).collect();
    // in a group: its blocks by when they were raised
    let mut member_rank: HashMap<i32, f32> = HashMap::new();
    for gid in 1..=cores.len() as i32 {
        let mut m: Vec<(u64, i32)> = nodes
            .iter()
            .filter(|n| n.group_id == gid)
            .map(|n| (member_t.get(&key(n.id)).copied().unwrap_or(0), n.id))
            .collect();
        m.sort();
        for (r, (_, id)) in m.iter().enumerate() {
            member_rank.insert(*id, r as f32 + 1.0);
        }
    }
    let z_of = |n: &NodeData| -> f32 {
        1.0 + rank.get(&entity_of(n)).copied().unwrap_or(0.0) * 1000.0 + member_rank.get(&n.id).copied().unwrap_or(0.0)
    };
    let mut z_by_id: HashMap<i32, f32> = HashMap::new();
    for i in 0..models.nodes.row_count() {
        let Some(mut n) = models.nodes.row_data(i) else { continue };
        let z = z_of(&n);
        z_by_id.insert(n.id, z);
        if n.z != z {
            n.z = z;
            models.nodes.set_row_data(i, n);
        }
    }
    for i in 0..models.groups.row_count() {
        let Some(mut g) = models.groups.row_data(i) else { continue };
        let c = cores.get(i).cloned().unwrap_or_default();
        let z = 0.5 + rank.get(&format!("group:{c}")).copied().unwrap_or(0.0) * 1000.0;
        if g.z != z {
            g.z = z;
            models.groups.set_row_data(i, g);
        }
    }
    let meta = models.link_meta.borrow();
    for i in 0..models.links.row_count() {
        let Some(mut l) = models.links.row_data(i) else { continue };
        let Some(&(_, a, b)) = meta.get(i) else { continue };
        let za = z_by_id.get(&a).copied().unwrap_or(1.0);
        let zb = z_by_id.get(&b).copied().unwrap_or(1.0);
        let z = za.min(zb) - 0.25;
        if l.z != z {
            l.z = z;
            models.links.set_row_data(i, l);
        }
    }
}

/// A canvas group's menu (on its box, and on its block while collapsed): rename, colour, collapse / expand, its
/// settings (name, the order of its ports), ungroup.
fn group_menu(collapsed: bool) -> ModelRc<MenuLeaf> {
    let leaf = |action: &str, title: &str| MenuLeaf { action: action.into(), title: tr(title).into(), checked: false };
    ModelRc::new(VecModel::from(vec![
        leaf("group.rename", "Rename"),
        leaf("group.color", "Colour"),
        if collapsed { leaf("group.expand", "Expand") } else { leaf("group.collapse", "Collapse") },
        leaf("group.edit", "Settings"),
        leaf("group.ungroup", "Ungroup"),
        leaf("group.delete", "Delete"),
    ]))
}

/// What a group menu entry does to group row `gid` (the group bar's actions, or its settings)
fn group_menu_action(app: &App, gid: i32, action: &str) {
    let collapsed = GROUPS.with(|g| g.borrow().get(gid as usize - 1).map(|x| x.2)).unwrap_or(false);
    app.set_group_sel(gid);
    app.set_group_sel_collapsed(collapsed);
    match action {
        "group.rename" => app.invoke_group_rename(),
        "group.color" => {
            let size = app.window().size().to_logical(app.window().scale_factor());
            app.invoke_group_color(size.width / 2.0 - 150.0, size.height / 3.0);
        }
        "group.collapse" | "group.expand" => app.invoke_group_collapse(),
        "group.ungroup" => app.invoke_ungroup(),
        "group.delete" => app.invoke_group_delete(),
        "group.edit" => app.invoke_edit_card(format!("group:{}", group_key(gid)).into()),
        _ => {}
    }
}

/// the core's id of group row `gid`
fn group_key(gid: i32) -> String {
    GROUPS.with(|g| g.borrow().get((gid - 1).max(0) as usize).map(|x| x.0.clone()).unwrap_or_default())
}

/// The links that carry a mix of colours as dotted lines (Python: dashed), drawn again when blocks move.
fn mix_dots(app: &App, models: &Models, rects: &HashMap<i32, (f32, f32, f32, f32)>) {
    let mut geo: Vec<(i32, i32, i32)> = rects.iter().map(|(id, r)| (*id, r.0 as i32, r.1 as i32)).collect();
    geo.sort_unstable();
    let todo = MIXED.with(|m| {
        let m = m.borrow();
        (m.1 != geo).then(|| m.0.clone())
    });
    let Some(mixed) = todo else { return };
    MIXED.with(|m| m.borrow_mut().1 = geo);
    let mut dots = vec![];
    CURVE.with(|c| {
        let c = c.borrow();
        let Some(curve_of) = c.as_ref() else { return };
        for (i, color) in &mixed {
            let Some(l) = models.links.row_data(*i) else { continue };
            let Some(curve) = curve_of(l.start_pin_id, l.end_pin_id) else { continue };
            // a dot every ~10 world px along the curve
            let pts: Vec<(f32, f32)> = (0..=48).map(|k| curve.eval(k as f32 / 48.0)).collect();
            let mut carry = 0.0f32;
            for w in pts.windows(2) {
                let ((x0, y0), (x1, y1)) = (w[0], w[1]);
                let seg = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
                let mut d = carry;
                while d < seg {
                    let t = d / seg.max(0.001);
                    dots.push(FlowDot {
                        x: x0 + (x1 - x0) * t,
                        y: y0 + (y1 - y0) * t,
                        size: 4.0,
                        color: *color,
                        arrow: SharedString::new(),
                        z: 0.0,
                    });
                    d += 10.0;
                }
                carry = d - seg;
            }
        }
    });
    app.set_mix_dots(ModelRc::new(VecModel::from(dots)));
}

// --- the back / forward history (Python `go_back / go_forward`, Alt+← / →, the mouse's back / forward buttons) ---

#[derive(Default)]
struct History {
    back: Vec<i32>,
    forward: Vec<i32>,
    current: i32,
    jumping: bool,
}

thread_local! {
    static HISTORY: std::cell::RefCell<History> = std::cell::RefCell::new(History::default());
    /// what the window's message hook calls for back (false) / forward (true)
    static NAV_CB: std::cell::RefCell<Option<NavCallback>> = const { std::cell::RefCell::new(None) };
}

/// the editor's page: leaving it returns to where it was opened from
const EDITOR_PAGE: i32 = 3;

fn page_changed(new: i32) {
    HISTORY.with(|h| {
        let mut h = h.borrow_mut();
        let old = std::mem::replace(&mut h.current, new);
        if h.jumping || old == new {
            return;
        }
        if old == EDITOR_PAGE {
            if h.back.last() == Some(&new) {
                h.back.pop();
            }
        } else {
            h.back.push(old);
            let n = h.back.len();
            if n > 30 {
                h.back.drain(..n - 30);
            }
        }
        h.forward.clear();
    });
}

fn jump(app: &App, page: i32) {
    HISTORY.with(|h| h.borrow_mut().jumping = true);
    app.set_page(page);
    HISTORY.with(|h| {
        let mut h = h.borrow_mut();
        h.jumping = false;
        h.current = page;
    });
}

fn go_back(app: &App) {
    // back in the editor = cancel, unless it has unsaved changes (then its bar shakes)
    if app.get_page() == EDITOR_PAGE {
        if app.get_form_dirty() {
            app.invoke_shake_bar();
        } else {
            app.invoke_form_cancel();
        }
        return;
    }
    let Some(page) = HISTORY.with(|h| h.borrow_mut().back.pop()) else { return };
    HISTORY.with(|h| h.borrow_mut().forward.push(app.get_page()));
    jump(app, page);
}

fn go_forward(app: &App) {
    let Some(page) = HISTORY.with(|h| h.borrow_mut().forward.pop()) else { return };
    let cur = app.get_page();
    if cur != EDITOR_PAGE {
        HISTORY.with(|h| h.borrow_mut().back.push(cur));
    }
    jump(app, page);
}

// --- the window's size and place (Python `restore_state / save_state`, window.json) ---

fn window_state_path() -> std::path::PathBuf {
    proxydock_core::paths::app_dir().join("window.json")
}

#[cfg(windows)]
mod placement {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SetWindowPlacement, WINDOWPLACEMENT,
    };

    /// (left, top, right, bottom of the normal place, maximized)
    pub fn get(hwnd: usize) -> Option<(i32, i32, i32, i32, bool)> {
        let mut p: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if unsafe { GetWindowPlacement(hwnd as HWND, &mut p) } == 0 {
            return None;
        }
        let r = p.rcNormalPosition;
        Some((r.left, r.top, r.right, r.bottom, p.showCmd == SW_SHOWMAXIMIZED as u32))
    }

    /// back where it was (the place is kept only when it is still on a screen)
    pub fn set(hwnd: usize, l: i32, t: i32, r: i32, b: i32, maximized: bool) {
        if r - l < 200 || b - t < 150 {
            return;
        }
        let mut p: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if unsafe { GetWindowPlacement(hwnd as HWND, &mut p) } == 0 {
            return;
        }
        let rc = RECT { left: l, top: t, right: r, bottom: b };
        if unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONULL) }.is_null() {
            // off every screen now: the size only, where Windows put it
            let cur = p.rcNormalPosition;
            p.rcNormalPosition =
                RECT { left: cur.left, top: cur.top, right: cur.left + (r - l), bottom: cur.top + (b - t) };
        } else {
            p.rcNormalPosition = rc;
        }
        p.showCmd = if maximized { SW_SHOWMAXIMIZED as u32 } else { SW_SHOWNORMAL as u32 };
        unsafe { SetWindowPlacement(hwnd as HWND, &p) };
    }
}

fn save_window_state(app: &App) {
    #[cfg(windows)]
    {
        let Some((l, t, r, b, max)) = placement::get(owner_hwnd(app)) else { return };
        write_window_state(json!({"left": l, "top": t, "right": r, "bottom": b, "maximized": max}));
    }
    // macOS / Linux: the window's own place and size (physical pixels; a maximised window keeps its last normal
    // size, as Windows' placement does)
    #[cfg(not(windows))]
    {
        let w = app.window();
        let (p, s) = (w.position(), w.size());
        let max = w.is_maximized();
        let old = read_window_state();
        let normal = if max && old["right"].is_i64() {
            (old["left"].clone(), old["top"].clone(), old["right"].clone(), old["bottom"].clone())
        } else {
            (json!(p.x), json!(p.y), json!(p.x + s.width as i32), json!(p.y + s.height as i32))
        };
        write_window_state(
            json!({"left": normal.0, "top": normal.1, "right": normal.2, "bottom": normal.3, "maximized": max}),
        );
    }
}

/// window.json's "rust" entry (the Python app's "geometry" stays as it was)
fn read_window_state() -> Value {
    std::fs::read_to_string(window_state_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| v["rust"].clone())
        .unwrap_or(Value::Null)
}

/// `rust`'s keys into window.json's "rust" entry (the others there stay: place, pin, see-through)
fn write_window_state(rust: Value) {
    let path = window_state_path();
    let mut data: serde_json::Map<String, Value> =
        std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let mut entry = data.get("rust").and_then(Value::as_object).cloned().unwrap_or_default();
    if let Value::Object(m) = rust {
        entry.extend(m);
    }
    data.insert("rust".into(), Value::Object(entry));
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, Value::Object(data).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Keep the window on top of others (`on`) or not
fn apply_pinned(app: &App, on: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };
        let h = owner_hwnd(app);
        if h != 0 {
            let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
            unsafe { SetWindowPos(h as _, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
    }
    #[cfg(not(windows))]
    {
        use slint::winit_030::{WinitWindowAccessor, winit::window::WindowLevel};
        app.window().with_winit_window(|w| {
            w.set_window_level(if on { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
        });
    }
}

/// How see-through the window is (0.3 .. 1): Windows' layered window alpha (the whole window, its shadow too)
fn apply_opacity(app: &App, value: f32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED,
        };
        let h = owner_hwnd(app);
        if h == 0 {
            return;
        }
        let value = value.clamp(0.3, 1.0);
        unsafe {
            let ex = GetWindowLongPtrW(h as _, GWL_EXSTYLE);
            if value >= 1.0 {
                if ex & WS_EX_LAYERED as isize != 0 {
                    SetWindowLongPtrW(h as _, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
                }
            } else {
                if ex & WS_EX_LAYERED as isize == 0 {
                    SetWindowLongPtrW(h as _, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
                }
                SetLayeredWindowAttributes(h as _, 0, (value * 255.0).round() as u8, LWA_ALPHA);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (app, value);
}

/// "Opaque under the mouse": while it is on and the window is see-through, a timer looks where the mouse is and
/// fades the window to fully opaque over it (and back when it leaves). Not while the opacity is being set: the
/// window shows the value being chosen.
mod see_through {
    use super::App;
    #[cfg(windows)]
    use super::{WindowLook, owner_hwnd};
    #[cfg(windows)]
    use slint::ComponentHandle;

    #[cfg(windows)]
    thread_local! {
        static TIMER: slint::Timer = slint::Timer::default();
        /// the alpha the window has now (0.3 .. 1)
        static NOW: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
        /// when the opacity was last changed
        static CHANGED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    }

    /// the opacity was just set (from the title bar or Settings)
    pub fn changed() {
        #[cfg(windows)]
        CHANGED.with(|c| c.set(Some(std::time::Instant::now())));
    }

    /// Start or stop following the mouse, as the settings now are
    pub fn update(app: &App) {
        #[cfg(windows)]
        {
            let look = app.global::<WindowLook>();
            let base = look.get_opacity().clamp(0.3, 1.0);
            NOW.with(|n| n.set(base));
            if !(look.get_opaque_hover() && base < 1.0) {
                // (back to the set value, if the mouse had made it opaque)
                if TIMER.with(|t| t.running()) {
                    TIMER.with(|t| t.stop());
                    super::apply_opacity(app, base);
                }
                return;
            }
            let weak = app.as_weak();
            TIMER.with(|t| {
                t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(30), move || {
                    if let Some(a) = weak.upgrade() {
                        tick(&a);
                    }
                })
            });
        }
        #[cfg(not(windows))]
        let _ = app;
    }

    #[cfg(windows)]
    fn tick(app: &App) {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::System::Threading::GetCurrentProcessId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, GetWindowThreadProcessId, LWA_ALPHA,
            SetLayeredWindowAttributes, SetWindowLongPtrW, WS_EX_LAYERED, WindowFromPoint,
        };
        let h = owner_hwnd(app);
        if h == 0 {
            return;
        }
        let base = app.global::<WindowLook>().get_opacity().clamp(0.3, 1.0);
        let adjusting = app.get_op_adjusting()
            || CHANGED.with(|c| c.get()).is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(1500));
        // over the window, or over one of its own (a menu, a popup)
        let over = unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt) != 0 && {
                let w = WindowFromPoint(pt);
                let mut pid = 0u32;
                !w.is_null() && {
                    GetWindowThreadProcessId(w, &mut pid);
                    pid == GetCurrentProcessId()
                }
            }
        };
        let target = if over && !adjusting { 1.0 } else { base };
        let now = NOW.with(|n| n.get());
        if (now - target).abs() < 0.001 {
            return;
        }
        // about 150 ms from end to end
        let step = 0.2f32.max((1.0 - base) / 5.0);
        let next = if now < target { (now + step).min(target) } else { (now - step).max(target) };
        NOW.with(|n| n.set(next));
        unsafe {
            let ex = GetWindowLongPtrW(h as _, GWL_EXSTYLE);
            // (stays layered at full alpha: taking the style off and on again flashes the window)
            if ex & WS_EX_LAYERED as isize == 0 {
                SetWindowLongPtrW(h as _, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
            }
            SetLayeredWindowAttributes(h as _, 0, (next * 255.0).round() as u8, LWA_ALPHA);
        }
    }
}

fn restore_window_state(app: &App) {
    {
        // keep on top and see-through, as they were
        let w = read_window_state();
        let pinned = w["pinned"] == json!(true);
        let opacity = w["opacity"].as_f64().unwrap_or(1.0).clamp(0.3, 1.0) as f32;
        app.set_pinned(pinned);
        app.set_win_opacity(opacity);
        app.global::<WindowLook>().set_opaque_hover(w["opaque_hover"] == json!(true));
        if pinned {
            apply_pinned(app, true);
        }
        if opacity < 1.0 {
            apply_opacity(app, opacity);
        }
        see_through::update(app);
    }
    #[cfg(windows)]
    {
        let w = &read_window_state();
        let n = |k: &str| w[k].as_i64().unwrap_or(0) as i32;
        if w.is_object() {
            placement::set(
                owner_hwnd(app),
                n("left"),
                n("top"),
                n("right"),
                n("bottom"),
                w["maximized"] == json!(true),
            );
        }
    }
    #[cfg(not(windows))]
    {
        let w = read_window_state();
        let n = |k: &str| w[k].as_i64().unwrap_or(0) as i32;
        let (width, height) = (n("right") - n("left"), n("bottom") - n("top"));
        if w.is_object() && width >= 400 && height >= 300 {
            let win = app.window();
            win.set_size(slint::PhysicalSize::new(width as u32, height as u32));
            win.set_position(slint::PhysicalPosition::new(n("left"), n("top")));
            if w["maximized"] == json!(true) {
                win.set_maximized(true);
            }
        }
    }
}

/// the mouse's back / forward buttons and Alt+← / → anywhere in the window (Python `_MouseNavFilter` and the
/// shortcuts), and the window's largest size: a hook on the window's messages
#[cfg(windows)]
mod nav_hook {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MINMAXINFO, SWP_NOSIZE, WINDOWPOS, WM_GETMINMAXINFO, WM_WINDOWPOSCHANGING,
    };

    /// The largest window side (physical px). The GPU renderer's surface can't be larger than its biggest
    /// texture (16384 on Direct3D 12, and wgpu panics on a larger one), but Windows lets another program
    /// resize the window up to 65535 px with SetWindowPos, which crashed the window.
    pub const MAX_SIDE: i32 = 16384;

    /// the largest size Windows (and winit, from the layout) allow, made no larger than `MAX_SIDE`
    pub fn cap_max_track(max: (i32, i32)) -> (i32, i32) {
        let cap = |v: i32| if v <= 0 { MAX_SIDE } else { v.min(MAX_SIDE) };
        (cap(max.0), cap(max.1))
    }

    /// a new window size, made no larger than `MAX_SIDE`
    pub fn cap_size(size: (i32, i32)) -> (i32, i32) {
        (size.0.min(MAX_SIDE), size.1.min(MAX_SIDE))
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        const WM_XBUTTONUP: u32 = 0x020C;
        const WM_SYSKEYDOWN: u32 = 0x0104;
        let go = |forward: bool| {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(cb) = super::NAV_CB.with(|c| c.borrow().clone()) {
                    cb(forward);
                }
            });
        };
        match msg {
            WM_XBUTTONUP => {
                let button = (wp >> 16) & 0xffff;
                if button == 1 || button == 2 {
                    go(button == 2);
                    return 1;
                }
            }
            // Windows' accent colour changed
            0x0320 => {
                let _ = slint::invoke_from_event_loop(|| {
                    if let Some(cb) = super::ON_ACCENT.with(|c| c.borrow().clone()) {
                        cb();
                    }
                });
            }
            // Alt+← / →: (with Alt, keys come as system keys)
            WM_SYSKEYDOWN if wp == 0x25 || wp == 0x27 => {
                go(wp == 0x27);
                return 0;
            }
            // a dragged edge stops at `MAX_SIDE`
            WM_GETMINMAXINFO => unsafe {
                let r = DefSubclassProc(hwnd, msg, wp, lp);
                let info = lp as *mut MINMAXINFO;
                if !info.is_null() {
                    let t = &mut (*info).ptMaxTrackSize;
                    (t.x, t.y) = cap_max_track((t.x, t.y));
                }
                return r;
            },
            // and so does every other new size (SetWindowPos from this or another program, which Windows does
            // not hold to the size above, snapping, a DPI change)
            WM_WINDOWPOSCHANGING => unsafe {
                let pos = lp as *mut WINDOWPOS;
                if !pos.is_null() && (*pos).flags & SWP_NOSIZE == 0 {
                    ((*pos).cx, (*pos).cy) = cap_size(((*pos).cx, (*pos).cy));
                }
            },
            _ => {}
        }
        unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
    }

    pub fn install(hwnd: usize) {
        if hwnd != 0 {
            unsafe { SetWindowSubclass(hwnd as HWND, Some(proc_), 7, 0) };
        }
    }
}

/// the window's HWND as a number (0 = none yet), the owner of the file dialogs
fn owner_hwnd(w: &impl slint::ComponentHandle) -> usize {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let slint_handle = w.window().window_handle();
        if let Ok(handle) = slint_handle.window_handle()
            && let RawWindowHandle::Win32(h) = handle.as_raw()
        {
            return h.hwnd.get() as usize;
        }
    }
    let _ = w;
    0
}

/// an editor field's text now: as typed, else as the core sent it
fn field_text(app: &App, key: &str) -> String {
    if let Some(v) = EDITOR.with(|e| e.borrow().values.get(key).cloned()) {
        return v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
    }
    app.get_form_fields().iter().find(|r| r.key == key).map(|r| r.text.to_string()).unwrap_or_default()
}

/// put a value into an editor field (a chosen file, programs) and ask the core for the form again
fn preview_with(send: &dyn Fn(Value), key: &str, value: &str) {
    let msg = EDITOR.with(|e| {
        let mut e = e.borrow_mut();
        e.values.insert(key.to_string(), json!(value));
        json!({"cmd": "edit_preview", "id": e.id, "values": e.values})
    });
    send(msg);
}

/// the file types a "Browse" button offers, by its field
fn browse_filter(key: &str) -> String {
    if key.ends_with("tls_key") {
        tr("Private keys (*.key *.pem);;All files (*)")
    } else {
        tr("Certificates (*.crt *.pem *.cer);;All files (*)")
    }
}

#[derive(Default)]
struct Picker {
    /// the field the programs go into; the running programs (name, the files it runs from); the field's programs
    /// as the picker has them now; files added by hand or dropped (lower-case name -> path)
    key: String,
    running: Vec<(String, Vec<String>)>,
    chosen: Vec<String>,
    files: HashMap<String, String>,
}

thread_local! {
    static PICKER: std::cell::RefCell<Picker> = std::cell::RefCell::new(Picker::default());
    /// program icons by lower-case path (None: the file has none), kept while the window lives
    static PICK_ICONS: std::cell::RefCell<HashMap<String, Option<slint::Image>>> = std::cell::RefCell::new(HashMap::new());
}

/// the icons' size in pixels: 32 px at the window's scale
fn pick_icon_size(app: &App) -> u32 {
    (32.0 * app.window().scale_factor()).ceil().clamp(16.0, 256.0) as u32
}

fn split_list(text: &str) -> Vec<String> {
    text.replace(';', ",").split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()
}

/// the program picker for field `key`: the field's programs on the left, the running ones on the right
fn open_picker(app: &App, key: &str) {
    let mut chosen: Vec<String> = vec![];
    for n in split_list(&field_text(app, key)) {
        if !chosen.iter().any(|c| c.eq_ignore_ascii_case(&n)) {
            chosen.push(n);
        }
    }
    let running = proxydock_core::netinfo::running_programs_with_paths();
    let mut paths: Vec<String> = running.iter().filter_map(|(_, p)| p.first().cloned()).collect();
    paths.extend(chosen.iter().filter(|e| proxydock_core::singbox::compile::is_program_path(e)).cloned());
    PICKER.with(|p| *p.borrow_mut() = Picker { key: key.to_string(), running, chosen, files: HashMap::new() });
    app.set_picker_search(SharedString::new());
    app.set_picker_drop_hover(false);
    app.set_picker_error(SharedString::new());
    picker_rows(app);
    app.set_picker_open(true);
    load_pick_icons(app, paths);
}

/// read the icons of `paths` not seen yet on a thread of its own, then show them
fn load_pick_icons(app: &App, paths: Vec<String>) {
    let todo: Vec<String> =
        PICK_ICONS.with(|c| paths.into_iter().filter(|p| !c.borrow().contains_key(&p.to_lowercase())).collect());
    if todo.is_empty() {
        return;
    }
    let size = pick_icon_size(app);
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let got: Vec<(String, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)> = todo
            .into_iter()
            .map(|path| {
                let buf = proxydock::progicon::exe_icon(&path, size)
                    .map(|(w, h, px)| slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&px, w, h));
                (path.to_lowercase(), buf)
            })
            .collect();
        let _ = weak.upgrade_in_event_loop(move |a| {
            PICK_ICONS.with(|c| {
                let mut c = c.borrow_mut();
                for (path, buf) in got {
                    c.insert(path, buf.map(slint::Image::from_rgba8));
                }
            });
            if a.get_picker_open() {
                picker_rows(&a);
            }
        });
    });
}

/// the file name of a program entry (a name, or a path of one file)
fn entry_name(entry: &str) -> &str {
    entry.rsplit(['\\', '/']).next().unwrap_or(entry)
}

/// a picker row for `entry` as the field keeps it: its file name, where it runs from (and how many others), its
/// icon; `exact`: the entry is that one file; `known`: a path it can be made into
fn pick_row(entry: &str, paths: &[String], running: bool, exact: bool, known: bool) -> PickItem {
    let name = entry_name(entry);
    let path = paths.first().cloned().unwrap_or_default();
    let icon = PICK_ICONS.with(|c| c.borrow().get(&path.to_lowercase()).cloned().flatten()).unwrap_or_default();
    let mut sub = path.clone();
    if paths.len() > 1 {
        sub = format!("{sub}  {}", tr("and {n} more").replace("{n}", &(paths.len() - 1).to_string()));
    }
    let letter = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    PickItem {
        key: entry.into(),
        name: name.into(),
        sub: sub.into(),
        icon,
        letter: letter.into(),
        stopped: !running,
        exact,
        can_exact: known,
    }
}

/// the path a program name could be made into: where it runs from now, else the file it was added from
fn known_path(p: &Picker, name: &str) -> Option<String> {
    p.running
        .iter()
        .find(|(r, _)| r.eq_ignore_ascii_case(name))
        .and_then(|(_, paths)| paths.first().cloned())
        .or_else(|| p.files.get(&name.to_lowercase()).cloned())
}

fn picker_rows(app: &App) {
    let words = app.get_picker_search().trim().to_lowercase();
    let (chosen, items): (Vec<PickItem>, Vec<PickItem>) = PICKER.with(|p| {
        let p = p.borrow();
        let chosen = p
            .chosen
            .iter()
            .map(|e| {
                if proxydock_core::singbox::compile::is_program_path(e) {
                    let running = p.running.iter().any(|(_, paths)| paths.iter().any(|x| x.eq_ignore_ascii_case(e)));
                    pick_row(e, std::slice::from_ref(e), running, true, true)
                } else {
                    match p.running.iter().find(|(r, _)| r.eq_ignore_ascii_case(e)) {
                        Some((_, paths)) => pick_row(e, paths, true, false, !paths.is_empty()),
                        None => {
                            let file: Vec<String> = p.files.get(&e.to_lowercase()).cloned().into_iter().collect();
                            let known = !file.is_empty();
                            pick_row(e, &file, false, false, known)
                        }
                    }
                }
            })
            .collect();
        let items = p
            .running
            .iter()
            .filter(|(n, _)| !p.chosen.iter().any(|c| entry_name(c).eq_ignore_ascii_case(n)))
            .filter(|(n, paths)| {
                words.is_empty()
                    || n.to_lowercase().contains(&words)
                    || paths.iter().any(|x| x.to_lowercase().contains(&words))
            })
            .map(|(n, paths)| pick_row(n, paths, true, false, false))
            .collect();
        (chosen, items)
    });
    app.set_picker_chosen(ModelRc::new(VecModel::from(chosen)));
    app.set_picker_items(ModelRc::new(VecModel::from(items)));
}

/// move an entry to the rule's side (`add`) or back
fn picker_move(app: &App, entry: &str, add: bool) {
    PICKER.with(|p| {
        let mut p = p.borrow_mut();
        let at = p.chosen.iter().position(|c| c.eq_ignore_ascii_case(entry));
        match (add, at) {
            (true, None) => p.chosen.push(entry.to_string()),
            (false, Some(i)) => {
                p.chosen.remove(i);
            }
            _ => {}
        }
    });
    picker_rows(app);
}

/// "This file only": a rule's entry becomes the path of its file (`on`) or its file name again
fn picker_exact(app: &App, entry: &str, on: bool) {
    PICKER.with(|p| {
        let mut p = p.borrow_mut();
        let Some(i) = p.chosen.iter().position(|c| c.eq_ignore_ascii_case(entry)) else { return };
        let new = if on {
            let Some(path) = known_path(&p, entry) else { return };
            path
        } else {
            let name = entry_name(entry).to_string();
            // (the path stays known, to be chosen again)
            p.files.insert(name.to_lowercase(), entry.to_string());
            name
        };
        if p.chosen.iter().enumerate().any(|(j, c)| j != i && c.eq_ignore_ascii_case(&new)) {
            p.chosen.remove(i);
        } else {
            p.chosen[i] = new;
        }
    });
    picker_rows(app);
}

/// a program file (or a shortcut to one) chosen or dropped: on the rule's side, with its icon
fn picker_add_file(app: &App, path: std::path::PathBuf) {
    let weak = app.as_weak();
    // a shortcut is read through COM: a thread of its own
    std::thread::spawn(move || {
        let program = proxydock::progicon::program_of(&path);
        let _ = weak.upgrade_in_event_loop(move |a| {
            if !a.get_picker_open() {
                return;
            }
            let Some(program) = program else {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                a.set_picker_error(tr("{name} is not a program").replace("{name}", &name).into());
                return;
            };
            let name = program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() {
                return;
            }
            a.set_picker_error(SharedString::new());
            let full = program.to_string_lossy().into_owned();
            PICKER.with(|p| {
                p.borrow_mut().files.insert(name.to_lowercase(), full.clone());
            });
            picker_move(&a, &name, true);
            load_pick_icons(&a, vec![full]);
        });
    });
}

/// the field set to the rule's side of the picker (in its order)
fn picker_apply(send: &dyn Fn(Value)) {
    let (key, chosen) = PICKER.with(|p| {
        let p = p.borrow();
        (p.key.clone(), p.chosen.clone())
    });
    preview_with(send, &key, &chosen.join(", "));
}

/// the native window exists (winit makes it after the event loop starts)
fn has_native_window(w: &App) -> bool {
    use raw_window_handle::HasWindowHandle;
    w.window().window_handle().window_handle().is_ok()
}

/// Windows 11: caption, border and caption text in the app's colours (ignored before Windows 11)
fn apply_title_bar(w: &App) {
    #[cfg(not(windows))]
    let _ = w;
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        let slint_handle = w.window().window_handle();
        let Ok(handle) = slint_handle.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as *mut core::ffi::c_void;
        let colorref = |c: Color| (c.red() as u32) | ((c.green() as u32) << 8) | ((c.blue() as u32) << 16);
        let set = |attr: u32, value: u32| unsafe {
            DwmSetWindowAttribute(hwnd, attr, &value as *const u32 as *const _, 4);
        };
        set(20, w.get_dark() as u32); // USE_IMMERSIVE_DARK_MODE
        set(35, colorref(w.get_caption_color())); // CAPTION_COLOR
        set(34, colorref(w.get_caption_color())); // BORDER_COLOR
        set(36, colorref(w.get_caption_text())); // TEXT_COLOR
    }
}

struct Models {
    cards: Rc<VecModel<CardRow>>,
    logs: Rc<VecModel<LogRow>>,
    nodes: Rc<VecModel<NodeData>>,
    links: Rc<VecModel<LinkData>>,
    /// per link (same order as `links`): its colour, and the link's two block ids (for the rate on blocks)
    link_meta: std::cell::RefCell<Vec<(Color, i32, i32)>>,
    /// canvas key of each block (node id - 1)
    keys: std::cell::RefCell<Vec<String>>,
    /// per link (same order as `links`): bytes per second up and down, for the moving dots
    rates: std::cell::RefCell<Vec<(f64, f64)>>,
    /// each block's right-click menu by its key (the list page's ⋯ buttons)
    menus: std::cell::RefCell<HashMap<String, Value>>,
    /// the list page's outbound blocks and routers
    out_rows: Rc<VecModel<BlockRow>>,
    router_rows: Rc<VecModel<BlockRow>>,
    /// the home page's switch blocks
    home_switches: Rc<VecModel<HomeSwitch>>,
    /// the canvas groups' sheets
    groups: Rc<VecModel<GroupData>>,
}

impl Models {
    /// the canvas from the core's description (blocks keyed by block id, links by lanes)
    fn set_canvas(&self, c: &Value) {
        let mut ids: HashMap<String, i32> = HashMap::new();
        let mut nodes: Vec<NodeData> = vec![];
        RAW_COLORS.with(|r| r.borrow_mut().clear());
        for (i, n) in c["nodes"].as_array().into_iter().flatten().enumerate() {
            let id = i as i32 + 1;
            RAW_COLORS.with(|r| {
                let mut r = r.borrow_mut();
                r.insert((id, String::new()), n["color"].as_str().unwrap_or("").to_string());
                for c in n["out_colors"].as_array().into_iter().flatten() {
                    r.insert((id, c[0].as_str().unwrap_or("").to_string()), c[1].as_str().unwrap_or("").to_string());
                }
            });
            ids.insert(n["key"].as_str().unwrap_or("").to_string(), id);
            let card = n["card"].as_str().unwrap_or("");
            let state = n["state"].as_str().unwrap_or("");
            let error = self.cards.iter().find(|r| r.id == card).map(|r| r.error.to_string()).unwrap_or_default();
            // the PC block: its status as its line
            let lines = if n["lines"].as_array().is_some_and(|l| !l.is_empty())
                || n["detail"].as_str().unwrap_or("").is_empty()
            {
                info_lines(&n["lines"])
            } else {
                info_lines(&json!([[n["detail"], 0]]))
            };
            let wires: Vec<Wire> = n["wires"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|w| Wire { i: w[0].as_i64().unwrap_or(0) as i32, o: w[1].as_i64().unwrap_or(0) as i32 })
                .collect();
            nodes.push(NodeData {
                id,
                z: 0.0,
                title: n["title"].as_str().unwrap_or("").into(),
                detail: n["detail"].as_str().unwrap_or("").into(),
                kind: n["kind"].as_i64().unwrap_or(2) as i32,
                x: n["x"].as_f64().unwrap_or(0.0) as f32,
                y: n["y"].as_f64().unwrap_or(0.0) as f32,
                selected: false,
                ins: n["ins"].as_i64().unwrap_or(0).min(31) as i32,
                outs: n["outs"].as_i64().unwrap_or(0).min(31) as i32,
                in_labels: strings(&n["in_labels"]),
                out_labels: strings(&n["out_labels"]),
                wires: ModelRc::new(VecModel::from(wires)),
                routed: n["routed"] == json!(true),
                open: n["open"] == json!(true),
                card: card.into(),
                state: state.into(),
                state_text: node_state_text(state, &error),
                lines,
                autostart: n["autostart"] == json!(true),
                auto_restart: n["auto_restart"] == json!(true),
                group_id: 0,
                fill: c["fills"]
                    .get(n["key"].as_str().unwrap_or(""))
                    .and_then(Value::as_str)
                    .and_then(hex_color)
                    .unwrap_or(Color::from_argb_u8(0, 0, 0, 0)),
                swatch: hex_color(n["swatch"].as_str().unwrap_or("")).unwrap_or(WIRE),
                own_color: n["color"].as_str().is_some_and(|c| !c.is_empty()),
                out_colors: ModelRc::new(VecModel::from(
                    n["out_colors"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| OutColor {
                            key: c[0].as_str().unwrap_or("").into(),
                            own: c[1].as_str().is_some_and(|x| !x.is_empty()),
                            color: hex_color(c[2].as_str().unwrap_or("")).unwrap_or(WIRE),
                        })
                        .collect::<Vec<_>>(),
                )),
                has_switch: n["switch"].is_boolean(),
                switch_on: n["switch"] == json!(true),
                rate: SharedString::new(),
                badge: SharedString::new(),
                badge_tone: 0,
                menu: leaves(&n["menu"]["head"]),
                menu_sub_title: n["menu"]["sub_title"].as_str().unwrap_or("").into(),
                menu_sub: leaves(&n["menu"]["sub"]),
                menu_cut: n["menu"]["cut"] == json!(true),
                menu_tail: n["menu"]["tail"] == json!(true),
            });
        }
        // canvas groups: each block's group, the rows (bounds are fitted once the blocks are measured)
        let groups_raw: Vec<&Value> = c["groups"].as_array().into_iter().flatten().collect();
        let mut group_rows: Vec<(String, Vec<i32>, bool)> = vec![];
        // each group's blocks (not counting its ports) and its ports: (port block, name) in and out
        let mut block_counts: Vec<usize> = vec![];
        let mut group_ports: Vec<[Vec<(i32, String)>; 2]> = vec![];
        for (gi, gr) in groups_raw.iter().enumerate() {
            let ids_of = |v: &Value| -> Vec<i32> {
                v.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter_map(|k| ids.get(k).copied())
                    .collect()
            };
            let mut members = ids_of(&gr["members"]);
            block_counts.push(members.len());
            let mut sides: [Vec<(i32, String)>; 2] = [vec![], vec![]];
            for (side, k) in ["in", "out"].iter().enumerate() {
                for pid in ids_of(&gr["ports"][*k]) {
                    // a port: a small chip with its name, its outer dot on the group's edge
                    if let Some(n) = nodes.iter_mut().find(|n| n.id == pid) {
                        n.kind = 6;
                        n.detail = SharedString::from(*k);
                        n.in_labels = ModelRc::default();
                        n.out_labels = ModelRc::default();
                        n.lines = ModelRc::default();
                        n.wires = ModelRc::default();
                        sides[side].push((pid, n.title.to_string()));
                    }
                    members.push(pid);
                }
            }
            group_ports.push(sides);
            for n in nodes.iter_mut().filter(|n| members.contains(&n.id)) {
                n.group_id = gi as i32 + 1;
            }
            group_rows.push((gr["id"].as_str().unwrap_or("").to_string(), members, gr["collapsed"] == json!(true)));
        }
        let selected_groups: Vec<String> = GROUPS.with(|g| {
            let g = g.borrow();
            self.groups
                .iter()
                .filter(|r| r.selected)
                .filter_map(|r| g.get(r.id as usize - 1).map(|x| x.0.clone()))
                .collect()
        });
        let rows: Vec<GroupData> = groups_raw
            .iter()
            .enumerate()
            .map(|(gi, gr)| {
                let (x, y, w, h) = group_bounds(&nodes, &group_rows[gi].1);
                GroupData {
                    id: gi as i32 + 1,
                    title: gr["name"].as_str().unwrap_or("").into(),
                    x,
                    y,
                    width: w,
                    height: h,
                    color: hex_color(gr["color"].as_str().unwrap_or("")).unwrap_or(Color::from_argb_u8(0, 0, 0, 0)),
                    collapsed: group_rows[gi].2,
                    selected: selected_groups.contains(&group_rows[gi].0),
                    z: 0.0,
                }
            })
            .collect();
        // a collapsed group: a block stands in for its members, with a port per link crossing its edge
        let mut standin_pins: HashMap<i32, i32> = HashMap::new();
        let mut reroute: HashMap<usize, (i32, i32, i32, i32)> = HashMap::new(); // link index -> new (a, out pin, b, in pin)
        let raw_links: Vec<&Value> = c["links"].as_array().into_iter().flatten().collect();
        for (gi, (_, members, collapsed)) in group_rows.iter().enumerate() {
            if !*collapsed {
                continue;
            }
            let sid = nodes.len() as i32 + 1;
            // member pin, label: the group's ports first, in order (an unwired one too), then any other link
            // crossing its edge
            let mut ins: Vec<(i32, String)> =
                group_ports[gi][0].iter().map(|(p, t)| (pin_in(*p, 0), t.clone())).collect();
            let mut outs: Vec<(i32, String)> =
                group_ports[gi][1].iter().map(|(p, t)| (pin_out(*p, 0), t.clone())).collect();
            for (k, (p, _)) in ins.iter().enumerate() {
                standin_pins.insert(pin_in(sid, k as i32), *p);
            }
            for (k, (p, _)) in outs.iter().enumerate() {
                standin_pins.insert(pin_out(sid, k as i32), *p);
            }
            let title_of = |id: i32| nodes.iter().find(|n| n.id == id).map(|n| n.title.to_string()).unwrap_or_default();
            for (k, l) in raw_links.iter().enumerate() {
                let (Some(a), Some(b)) = (
                    ids.get(l["from"].as_str().unwrap_or("")).copied(),
                    ids.get(l["to"].as_str().unwrap_or("")).copied(),
                ) else {
                    continue;
                };
                let (out, inp) = (l["out"].as_i64().unwrap_or(0) as i32, l["in"].as_i64().unwrap_or(0) as i32);
                let (ain, bin) = (members.contains(&a), members.contains(&b));
                if ain == bin {
                    continue;
                }
                let entry = reroute.entry(k).or_insert((a, pin_out(a, out), b, pin_in(b, inp)));
                if ain {
                    let real = pin_out(a, out);
                    let port = outs.iter().position(|(p, _)| *p == real).unwrap_or_else(|| {
                        outs.push((real, title_of(a)));
                        outs.len() - 1
                    }) as i32;
                    let pin = pin_out(sid, port.min(31));
                    standin_pins.insert(pin, real);
                    entry.0 = sid;
                    entry.1 = pin;
                } else {
                    let real = pin_in(b, inp);
                    let port = ins.iter().position(|(p, _)| *p == real).unwrap_or_else(|| {
                        ins.push((real, title_of(b)));
                        ins.len() - 1
                    }) as i32;
                    let pin = pin_in(sid, port.min(31));
                    standin_pins.insert(pin, real);
                    entry.2 = sid;
                    entry.3 = pin;
                }
            }
            let r = &rows[gi];
            let lines = vec![InfoLine {
                text: tr("{count} blocks").replace("{count}", &block_counts[gi].to_string()).into(),
                tone: 2,
            }];
            nodes.push(NodeData {
                id: sid,
                title: r.title.clone(),
                kind: 5,
                x: r.x,
                y: r.y,
                ins: ins.len().min(31) as i32,
                outs: outs.len().min(31) as i32,
                in_labels: ModelRc::new(VecModel::from(
                    ins.iter().map(|(_, t)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
                )),
                out_labels: ModelRc::new(VecModel::from(
                    outs.iter().map(|(_, t)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
                )),
                lines: ModelRc::new(VecModel::from(lines)),
                swatch: r.color,
                fill: r.color,
                menu: group_menu(true),
                ..Default::default()
            });
            ids.insert(format!("group:{}", group_rows[gi].0), sid);
        }
        GROUPS.with(|g| *g.borrow_mut() = group_rows);
        STANDIN_PINS.with(|s| *s.borrow_mut() = standin_pins);
        self.groups.set_vec(rows);
        let mut links = vec![];
        let mut meta = vec![];
        let mut mixed = vec![];
        for (k, l) in c["links"].as_array().into_iter().flatten().enumerate() {
            let (Some(a), Some(b)) =
                (ids.get(l["from"].as_str().unwrap_or("")), ids.get(l["to"].as_str().unwrap_or("")))
            else {
                continue;
            };
            let full = hex_color(l["color"].as_str().unwrap_or("")).unwrap_or(WIRE);
            // a mix: the line faint, dots in the mixed colour over it
            let color = if l["mixed"] == json!(true) {
                mixed.push((links.len(), full));
                full.with_alpha(0.3)
            } else {
                full
            };
            let (out, inp) = (l["out"].as_i64().unwrap_or(0) as i32, l["in"].as_i64().unwrap_or(0) as i32);
            // (a link crossing a collapsed group's edge: to / from its stand-in block)
            let (a, pa, b, pb) = reroute.get(&k).copied().unwrap_or((*a, pin_out(*a, out), *b, pin_in(*b, inp)));
            links.push(LinkData::new(k as i32 + 1, pa, pb, color));
            meta.push((color, a, b));
        }
        let mut keys = vec![String::new(); nodes.len()];
        for (k, id) in &ids {
            if let Some(slot) = keys.get_mut(*id as usize - 1) {
                *slot = k.clone();
            }
        }
        // the list page: each block's menu, the outbound blocks and the routers
        let mut menus = HashMap::new();
        let (mut outs, mut routers) = (vec![], vec![]);
        // a switch's key -> where it sends traffic now (for the home page)
        let mut switch_to = HashMap::new();
        for n in c["nodes"].as_array().into_iter().flatten() {
            let key = n["key"].as_str().unwrap_or("").to_string();
            menus.insert(key.clone(), n["menu"].clone());
            if let Some(to) = n["switch_to"].as_str() {
                switch_to.insert(key.clone(), to.to_string());
            }
            let kind = n["kind"].as_i64().unwrap_or(0) as i32;
            if kind == 1 || kind == 2 {
                let row = BlockRow {
                    key: key.into(),
                    title: n["title"].as_str().unwrap_or("").into(),
                    detail: n["detail"].as_str().unwrap_or("").into(),
                    kind,
                    has_switch: n["switch"].is_boolean(),
                    switch_on: n["switch"] == json!(true),
                    menu: leaves(&n["menu"]["head"]),
                    menu_sub_title: n["menu"]["sub_title"].as_str().unwrap_or("").into(),
                    menu_sub: leaves(&n["menu"]["sub"]),
                    menu_cut: n["menu"]["cut"] == json!(true),
                    menu_tail: n["menu"]["tail"] == json!(true),
                };
                if kind == 2 { outs.push(row) } else { routers.push(row) }
            }
        }
        *self.menus.borrow_mut() = menus;
        self.out_rows.set_vec(outs);
        // the home page's switches: the routers and IFs that are switches
        self.home_switches.set_vec(
            routers
                .iter()
                .filter(|r| r.has_switch)
                .map(|r| HomeSwitch {
                    key: r.key.clone(),
                    name: r.title.clone(),
                    on: r.switch_on,
                    to: switch_to
                        .get(r.key.as_str())
                        .map(|to| tr("Now going to: {name}").replace("{name}", to))
                        .unwrap_or_default()
                        .into(),
                })
                .collect::<Vec<_>>(),
        );
        self.router_rows.set_vec(routers);
        for i in 0..self.cards.row_count() {
            if let Some(row) = self.cards.row_data(i) {
                self.cards.set_row_data(i, self.with_menu(row));
            }
        }
        self.nodes.set_vec(nodes);
        self.links.set_vec(links);
        *self.link_meta.borrow_mut() = meta;
        *self.keys.borrow_mut() = keys;
        MIXED.with(|m| *m.borrow_mut() = (mixed, Vec::new()));
        self.apply_badges();
    }

    /// the latency badges (kept from the core's last "latency") on their blocks
    fn apply_badges(&self) {
        let keys = self.keys.borrow();
        BADGES.with(|b| {
            let b = b.borrow();
            for i in 0..self.nodes.row_count() {
                let Some(mut n) = self.nodes.row_data(i) else { continue };
                let key = keys.get(i).map(String::as_str).unwrap_or("");
                let (text, tone) = b.get(key).cloned().unwrap_or_default();
                if n.badge != text.as_str() || n.badge_tone != tone {
                    n.badge = text.into();
                    n.badge_tone = tone;
                    self.nodes.set_row_data(i, n);
                }
            }
        });
    }

    /// a card's state on its canvas block
    fn set_node_state(&self, card: &str, state: &str, error: &str) {
        let text = node_state_text(state, error);
        for i in 0..self.nodes.row_count() {
            let Some(mut n) = self.nodes.row_data(i) else { continue };
            if n.card == card && (n.state != state || n.state_text != text) {
                n.state = state.into();
                n.state_text = text.clone();
                self.nodes.set_row_data(i, n);
            }
        }
    }

    /// bytes per second up and down and connections opened on each link: links with traffic get wider and
    /// brighter, blocks show what passes them, each new connection sends a small dot along its links
    fn set_flow(&self, v: &Value) {
        let at = |k: &str, i: usize| v[k].get(i).and_then(Value::as_f64).unwrap_or(0.0);
        let meta = self.link_meta.borrow();
        let mut per_node: HashMap<i32, (f64, f64)> = HashMap::new(); // (in, out)
        let mut link_rates = self.rates.borrow_mut();
        link_rates.clear();
        for i in 0..self.links.row_count() {
            let Some(mut l) = self.links.row_data(i) else { continue };
            let Some((color, a, b)) = meta.get(i).copied() else { continue };
            let j = l.id as usize - 1;
            let (up, down) = (at("up", j), at("down", j));
            let r = up + down;
            link_rates.push((up, down));
            let conns = at("conns", j);
            if conns > 0.0 {
                add_pulses(i, conns);
            }
            per_node.entry(a).or_default().1 += r;
            per_node.entry(b).or_default().0 += r;
            // 2 px idle; with traffic 3..8 px on a log scale (1 KB/s .. 100 MB/s)
            let (width, c) = if r > 0.0 {
                let t = ((r.max(1024.0).log10() - 3.0) / 5.0).clamp(0.0, 1.0) as f32;
                (3.0 + 5.0 * t, color.brighter(0.35))
            } else {
                (2.0, color)
            };
            if l.line_width != width || l.color != c {
                l.line_width = width;
                l.color = c;
                self.links.set_row_data(i, l);
            }
        }
        for i in 0..self.nodes.row_count() {
            let Some(mut n) = self.nodes.row_data(i) else { continue };
            let (inp, out) = per_node.get(&n.id).copied().unwrap_or_default();
            // what passes a block: what comes in, or for a card (nothing comes in) what leaves it
            let text: SharedString = rate_text(if inp > 0.0 { inp } else { out }).into();
            if n.rate != text {
                n.rate = text;
                self.nodes.set_row_data(i, n);
            }
        }
    }

    /// a card row with its block's ⋯ menu
    fn with_menu(&self, mut row: CardRow) -> CardRow {
        if let Some(m) = self.menus.borrow().get(row.id.as_str()) {
            row.menu = leaves(&m["head"]);
            row.menu_sub_title = m["sub_title"].as_str().unwrap_or("").into();
            row.menu_sub = leaves(&m["sub"]);
            row.menu_cut = m["cut"] == json!(true);
            row.menu_tail = m["tail"] == json!(true);
        }
        row
    }

    fn set_card(&self, c: &Value) {
        let state = c["state"].as_str().unwrap_or("");
        let error = if state == "error" { c["error"].as_str().unwrap_or("") } else { "" };
        self.set_node_state(c["id"].as_str().unwrap_or(""), state, error);
        let row = self.with_menu(card_row(c));
        match (0..self.cards.row_count()).find(|i| self.cards.row_data(*i).is_some_and(|r| r.id == row.id)) {
            Some(i) => {
                let mut row = row;
                if let Some(old) = self.cards.row_data(i) {
                    row.traffic = old.traffic;
                    row.traffic_up = old.traffic_up;
                    row.traffic_down = old.traffic_down;
                    row.traffic_conns = old.traffic_conns;
                }
                self.cards.set_row_data(i, row);
            }
            None => self.cards.push(row),
        }
    }

    fn set_stats(&self, stats: &Value) {
        for i in 0..self.cards.row_count() {
            let Some(mut r) = self.cards.row_data(i) else { continue };
            let [t, up, down, conns] = traffic_parts(&stats[r.id.as_str()]);
            if t != r.traffic.as_str() {
                r.traffic = t.into();
                r.traffic_up = up.into();
                r.traffic_down = down.into();
                r.traffic_conns = conns.into();
                self.cards.set_row_data(i, r);
            }
        }
    }

    fn add_logs(&self, entries: &[Value]) {
        for e in entries {
            self.logs.push(log_row(e));
        }
        let over = self.logs.row_count().saturating_sub(LOG_CAP);
        if over > 0 {
            // drop the oldest lines in one go
            let keep: Vec<LogRow> = self.logs.iter().skip(over).collect();
            self.logs.set_vec(keep);
        }
    }
}

/// the open block editor: the block, the values typed so far, each choice field's option values
#[derive(Default)]
struct Editor {
    id: String,
    back_to: i32,
    values: serde_json::Map<String, Value>,
    options: HashMap<String, Vec<String>>,
    rerender: std::collections::HashSet<String>,
    kinds: HashMap<String, String>,
    /// a row's buttons' actions (an item's, or the buttons drawn on a field's row)
    actions: HashMap<String, Vec<String>>,
    /// each field's value as the form came (as the window reports it: "true", a choice's index, the text)
    shown: HashMap<String, String>,
    /// the fields typed into since the form came that now differ from it
    edited: std::collections::HashSet<String>,
    /// the core's draft differs from the block as it was opened
    core_dirty: bool,
}

impl Editor {
    /// unsaved changes: in the core's draft, or typed here and not sent yet
    fn dirty(&self) -> bool {
        self.core_dirty || !self.edited.is_empty()
    }
}

thread_local! {
    static EDIT_REQUEST: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static EDITOR: std::cell::RefCell<Editor> = std::cell::RefCell::new(Editor::default());
}

fn field_rows(fields: &[Value]) -> Vec<FieldRow> {
    let mut rows = EDITOR.with(|e| {
        let mut e = e.borrow_mut();
        e.options.clear();
        e.rerender.clear();
        e.kinds.clear();
        e.actions.clear();
        e.shown.clear();
        e.edited.clear();
        fields
            .iter()
            .map(|f| {
                let key = f["key"].as_str().unwrap_or("").to_string();
                let kind = f["kind"].as_str().unwrap_or("text").to_string();
                let opts: Vec<(String, String)> = f["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| (o[0].as_str().unwrap_or("").to_string(), o[1].as_str().unwrap_or("").to_string()))
                    .collect();
                let value = &f["value"];
                let text = match value {
                    Value::String(t) => t.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                let index = opts.iter().position(|(v, _)| *v == text).map_or(-1, |i| i as i32);
                // a choice's captions over the options that follow (not choosable)
                let heads: Vec<bool> = opts.iter().map(|(v, _)| v.starts_with(CAPTION)).collect();
                let head_count = heads.iter().filter(|h| **h).count() as i32;
                // an item's buttons: labels for the window, actions kept here
                let buttons: Vec<SharedString> = if kind == "item" {
                    opts.iter().map(|(_, l)| SharedString::from(l.as_str())).collect()
                } else {
                    vec![]
                };
                // (moving an item up / down: an arrow icon, its label the accessible name)
                let button_icons: Vec<SharedString> = if kind == "item" {
                    opts.iter()
                        .map(|(a, _)| {
                            SharedString::from(if a.contains(".up.") {
                                "up"
                            } else if a.contains(".down.") {
                                "down"
                            } else {
                                ""
                            })
                        })
                        .collect()
                } else {
                    vec![]
                };
                if f["rerender"] == json!(true) {
                    e.rerender.insert(key.clone());
                }
                e.options.insert(key.clone(), opts.iter().map(|(v, _)| v.clone()).collect());
                if kind == "item" {
                    e.actions.insert(key.clone(), opts.iter().map(|(v, _)| v.clone()).collect());
                }
                e.kinds.insert(key.clone(), kind.clone());
                let shown = match kind.as_str() {
                    "bool" => (value == &json!(true)).to_string(),
                    "choice" => index.to_string(),
                    _ => text.clone(),
                };
                e.shown.insert(key.clone(), shown);
                FieldRow {
                    key: key.into(),
                    label: f["label"].as_str().unwrap_or("").into(),
                    desc: f["desc"].as_str().unwrap_or("").into(),
                    kind: kind.as_str().into(),
                    minimum: if kind == "int" { f["options"][0].as_i64().unwrap_or(0) as i32 } else { 0 },
                    maximum: if kind == "int" { f["options"][1].as_i64().unwrap_or(i32::MAX as i64) as i32 } else { 0 },
                    text: text.into(),
                    checked: value == &json!(true),
                    heads: ModelRc::new(VecModel::from(heads)),
                    head_count,
                    options: ModelRc::new(VecModel::from(
                        opts.into_iter().map(|(_, l)| SharedString::from(l)).collect::<Vec<_>>(),
                    )),
                    index,
                    visible: f["visible"] == json!(true),
                    buttons: ModelRc::new(VecModel::from(buttons)),
                    button_icons: ModelRc::new(VecModel::from(button_icons)),
                    busy: f["busy"] == json!(true),
                    tone: f["tone"].as_i64().unwrap_or(0) as i32,
                    first: false,
                    last: false,
                    joined: false,
                    held: false,
                }
            })
            .collect::<Vec<_>>()
    });
    mark_groups(&mut rows);
    merge_buttons(&mut rows);
    mark_groups(&mut rows);
    rows
}

/// A button that continues a field's card (Generate, Browse, Refresh, Add...) is drawn on that field's row,
/// beside its box, instead of on a line of its own.
fn merge_buttons(rows: &mut [FieldRow]) {
    let shown: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].visible).collect();
    let mut target: Option<usize> = None;
    let mut added: HashMap<usize, Vec<(String, String)>> = HashMap::new();
    for &i in &shown {
        let r = &rows[i];
        if r.kind == "button"
            && r.joined
            && let Some(t) = target
        {
            added.entry(t).or_default().push((r.key.to_string(), r.label.to_string()));
            rows[i].visible = false;
            continue;
        }
        target = matches!(r.kind.as_str(), "text" | "secret" | "int" | "choice" | "bool").then_some(i);
    }
    EDITOR.with(|e| {
        let mut e = e.borrow_mut();
        for (t, buttons) in added {
            let key = rows[t].key.to_string();
            e.actions.insert(key, buttons.iter().map(|(a, _)| a.clone()).collect());
            rows[t].buttons = ModelRc::new(VecModel::from(
                buttons.into_iter().map(|(_, l)| SharedString::from(l)).collect::<Vec<_>>(),
            ));
        }
    });
}

/// The cards' places in their groups: the rows shown between headings make one group (its first and
/// last cards get round outer corners); a heading that is the first row shown has no room above it.
/// A row that continues the one above (a second box, a button) shares its card.
fn mark_groups(rows: &mut [FieldRow]) {
    let shown: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].visible).collect();
    let heads: Vec<bool> = shown.iter().map(|&i| rows[i].kind == "heading").collect();
    let joins: Vec<bool> = shown
        .iter()
        .enumerate()
        .map(|(n, &i)| {
            n > 0
                && !heads[n]
                && !heads[n - 1]
                && (rows[i].label.is_empty() || (rows[i].kind == "button" && rows[i].desc.is_empty()))
        })
        .collect();
    for (n, &i) in shown.iter().enumerate() {
        let prev_head = n.checked_sub(1).map(|m| heads[m]);
        let next_head = heads.get(n + 1).copied();
        rows[i].first = if heads[n] { prev_head.is_none() } else { prev_head.unwrap_or(true) };
        rows[i].last = !heads[n] && next_head.unwrap_or(true);
        rows[i].joined = joins[n];
        rows[i].held = joins.get(n + 1).copied().unwrap_or(false);
    }
}

type CurveOf = Box<dyn Fn(i32, i32) -> Option<slint_node_editor::path::CubicBezier>>;

thread_local! {
    /// a link's curve on the canvas (world units) by its two pins
    static CURVE: std::cell::RefCell<Option<CurveOf>> = const { std::cell::RefCell::new(None) };
    /// the moving dots: their timer and state
    static FLOW_TIMER: slint::Timer = slint::Timer::default();
    static FLOW_STATE: std::cell::RefCell<FlowAnim> = std::cell::RefCell::new(FlowAnim::default());
}

#[derive(Default)]
struct FlowAnim {
    /// each link's offset along its curve: the dots going up (toward the exit) and coming down (back to the card)
    up: Vec<f32>,
    down: Vec<f32>,
    last: Option<std::time::Instant>,
    /// dots for new connections: (link index, distance along it; below 0 = still waiting to start)
    pulses: Vec<(usize, f32)>,
    dots: Vec<FlowDot>,
}

/// new-connection dots run at this speed (world px/s), at most this many on a link per second (spread over the second)
const PULSE_SPEED: f32 = 320.0;
const PULSES_PER_TICK: f64 = 4.0;

/// `count` connections opened on link `i` in the last second: as many dots, spread over the next second
fn add_pulses(i: usize, count: f64) {
    let n = count.min(PULSES_PER_TICK).round().max(1.0) as usize;
    FLOW_STATE.with(|st| {
        let mut st = st.borrow_mut();
        for k in 0..n {
            st.pulses.push((i, -(k as f32 / n as f32) * PULSE_SPEED));
        }
    });
}

/// Marks along the links, 20 frames a second: fins on one side of the line in its colour for bytes going up
/// (toward the exit), fins on the other side in a darker shade for bytes coming down (back to the card), both
/// faster with more traffic, and a small pale dot on the line for each new connection. They run only while the canvas is shown, the window is not minimised and something moves: the timer
/// stops itself otherwise and the next "flow" (every second) starts it again.
fn start_flow_dots(app: &App) {
    if FLOW_TIMER.with(|t| t.running()) {
        return;
    }
    let weak = app.as_weak();
    FLOW_TIMER.with(|t| {
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(50), move || {
            let Some(app) = weak.upgrade() else { return };
            if !flow_dots_tick(&app) {
                FLOW_TIMER.with(|t| t.stop());
                FLOW_STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.last = None;
                    s.pulses.clear();
                });
                if app.get_flow_dots().row_count() > 0 {
                    app.set_flow_dots(ModelRc::default());
                }
            }
        });
    });
}

/// a link's curve as 24 straight pieces, with the length up to each point
struct Polyline {
    pts: [(f32, f32); 25],
    lens: [f32; 25],
}

impl Polyline {
    fn of(curve: &slint_node_editor::path::CubicBezier) -> Self {
        let mut p = Polyline { pts: [(0.0, 0.0); 25], lens: [0.0; 25] };
        for k in 0..25 {
            p.pts[k] = curve.eval(k as f32 / 24.0);
            if k > 0 {
                let (dx, dy) = (p.pts[k].0 - p.pts[k - 1].0, p.pts[k].1 - p.pts[k - 1].1);
                p.lens[k] = p.lens[k - 1] + (dx * dx + dy * dy).sqrt();
            }
        }
        p
    }

    fn total(&self) -> f32 {
        self.lens[24]
    }

    /// the curve's direction (a unit vector) `d` along it
    fn dir(&self, d: f32) -> (f32, f32) {
        let k = (1..25).find(|k| self.lens[*k] >= d).unwrap_or(24);
        let (a, b) = (self.pts[k - 1], self.pts[k]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        (dx / len, dy / len)
    }

    /// the point `d` along the curve (from its start)
    fn at(&self, d: f32) -> (f32, f32) {
        let k = (1..25).find(|k| self.lens[*k] >= d).unwrap_or(24);
        let seg = (self.lens[k] - self.lens[k - 1]).max(1e-3);
        let f = ((d - self.lens[k - 1]) / seg).clamp(0.0, 1.0);
        let (a, b) = (self.pts[k - 1], self.pts[k]);
        (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
    }
}

/// `c` mixed with white (`f` 0 = c, 1 = white)
fn toward_white(c: Color, f: f32) -> Color {
    let m = |v: u8| (v as f32 + (255.0 - v as f32) * f).round() as u8;
    Color::from_rgb_u8(m(c.red()), m(c.green()), m(c.blue()))
}

/// a flow triangle's size (world px): wider than the widest line (8)
const ARROW: f32 = 30.0;

/// A shark fin standing on the line's right side as it moves along (dx, dy) (a unit vector): its foot under the
/// line (`width` is the line's), its tip leaning back, its front edge curved. In an ARROW x ARROW box
/// centred on the point on the line (the Path's view box). Bytes going up move toward the exit and bytes coming
/// down the other way, so on a line running left to right the ones going up stand above it and the others below.
fn arrow_path(dx: f32, dy: f32, width: f32) -> String {
    let c = ARROW / 2.0;
    // right of the way it moves (y grows downward): left to right -> up
    let (nx, ny) = (dy, -dx);
    // its foot starts at the line's middle: the fin is drawn under the line, which covers the overlap (no gap
    // at the edge, and a darker fin does not cut into the line)
    let edge = width / 2.0;
    let at = |along: f32, out: f32| (c + dx * along + nx * out, c + dy * along + ny * out);
    let front = at(8.0, 0.0);
    let back = at(-7.0, 0.0);
    let tip = at(-4.0, edge + 9.0);
    let bend = at(4.0, edge + 7.0);
    format!(
        "M {:.1} {:.1} Q {:.1} {:.1} {:.1} {:.1} L {:.1} {:.1} Z",
        front.0, front.1, bend.0, bend.1, tip.0, tip.1, back.0, back.1
    )
}

/// a colour's lightness (0 black .. 1 white)
fn luma(c: Color) -> f32 {
    (0.2126 * c.red() as f32 + 0.7152 * c.green() as f32 + 0.0722 * c.blue() as f32) / 255.0
}

/// One frame of the dots; false when there is nothing to move (or nothing to show it on)
fn flow_dots_tick(app: &App) -> bool {
    const SPACING: f32 = 44.0; // world px between dots
    if app.get_page() != 0 || app.window().is_minimized() {
        return false;
    }
    let Some(m) = MODELS.with(|m| m.borrow().clone()) else { return false };
    let rates = m.rates.borrow();
    // (off in Settings > Display: only the new connections' dots)
    let fins = FLOW_FINS.with(|f| f.get());
    FLOW_STATE.with(|st| {
        let mut st = st.borrow_mut();
        if !(fins && rates.iter().any(|(u, d)| *u > 0.0 || *d > 0.0)) && st.pulses.is_empty() {
            return false;
        }
        let st = &mut *st;
        let now = std::time::Instant::now();
        let dt = st.last.map_or(0.0, |l| (now - l).as_secs_f32().min(0.1));
        st.last = Some(now);
        st.up.resize(rates.len(), 0.0);
        st.down.resize(rates.len(), 0.0);
        st.dots.clear();
        CURVE.with(|c| {
            let c = c.borrow();
            let Some(curve_of) = c.as_ref() else {
                st.pulses.clear();
                return;
            };
            let line = |i: usize| {
                let l = m.links.row_data(i)?;
                let curve = curve_of(l.start_pin_id, l.end_pin_id)?;
                let p = Polyline::of(&curve);
                // (just over its own link, under the blocks it joins)
                (p.total() >= 1.0).then_some((l.color, l.z + 0.01, l.line_width, p))
            };
            // 1 KB/s .. 100 MB/s on a log scale (the line is 3..8 wide then)
            let scale = |r: f64| ((r.max(1024.0).log10() - 3.0) / 5.0).clamp(0.0, 1.0) as f32;
            for (i, (up, down)) in rates.iter().enumerate() {
                if *up <= 0.0 && *down <= 0.0 {
                    continue;
                }
                let Some((color, z, width, p)) = line(i) else { continue };
                let total = p.total();
                // coming down: darker than the line, or lighter when the line is already dark
                let back = if luma(color) < 0.35 { color.brighter(0.8) } else { color.darker(1.0) };
                for (rate, going_up) in [(*up, true), (*down, false)] {
                    if rate <= 0.0 || !fins {
                        continue;
                    }
                    let t = scale(rate);
                    let off = if going_up { &mut st.up[i] } else { &mut st.down[i] };
                    *off = (*off + (40.0 + 160.0 * t) * dt) % SPACING;
                    // the two ways start half a spacing apart, so they pass between each other
                    let mut d = if going_up { *off } else { (*off + SPACING / 2.0) % SPACING };
                    while d < total {
                        let at = if going_up { d } else { total - d };
                        let (x, y) = p.at(at);
                        let (dx, dy) = p.dir(at);
                        let (dx, dy) = if going_up { (dx, dy) } else { (-dx, -dy) };
                        st.dots.push(FlowDot {
                            x,
                            y,
                            size: ARROW,
                            color: if going_up { color } else { back },
                            arrow: arrow_path(dx, dy, width).into(),
                            // (under its line: see arrow_path)
                            z: z - 0.02,
                        });
                        d += SPACING;
                    }
                }
            }
            // new connections: one run along their link, then gone
            let mut kept = Vec::with_capacity(st.pulses.len());
            for (i, d) in std::mem::take(&mut st.pulses) {
                let d = d + PULSE_SPEED * dt;
                let Some((color, z, _, p)) = line(i) else { continue };
                if d >= p.total() {
                    continue;
                }
                if d >= 0.0 {
                    let (x, y) = p.at(d);
                    st.dots.push(FlowDot {
                        x,
                        y,
                        size: 8.0,
                        color: toward_white(color, 0.7),
                        arrow: SharedString::new(),
                        z,
                    });
                }
                kept.push((i, d));
            }
            st.pulses = kept;
        });
        app.set_flow_dots(ModelRc::new(VecModel::from(st.dots.clone())));
        true
    })
}

thread_local! {
    /// latency badges by block key: (text, tone)
    static BADGES: std::cell::RefCell<HashMap<String, (String, i32)>> = std::cell::RefCell::new(HashMap::new());
    /// Settings > Display > "Flow fins": the fins beside the canvas links
    static FLOW_FINS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// "Quit with the X button"
    static CLOSE_EXITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TOAST_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// the block whose title the rename box edits
    static RENAME_KEY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

thread_local! {
    static ROUTE_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A logged connection's way on the canvas: its links stand out (the others fade) for a while
fn show_route(app: &App, m: &Models, v: &Value) {
    let err = v["error"].as_str().unwrap_or("");
    let ways: std::collections::HashSet<usize> =
        v["links"].as_array().into_iter().flatten().filter_map(|l| l.as_u64()).map(|l| l as usize).collect();
    if ways.is_empty() {
        show_toast(app, if err.is_empty() { "?" } else { err }, false, 5.0);
        return;
    }
    set_route(m, Some(&ways));
    app.set_page(0);
    show_toast(app, &tr("The connection's way is lit on the canvas"), true, 4.0);
    ROUTE_SEQ.with(|n| n.set(n.get() + 1));
    let seq = ROUTE_SEQ.with(|n| n.get());
    let weak = app.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(12), move || {
        if ROUTE_SEQ.with(|n| n.get()) != seq || weak.upgrade().is_none() {
            return;
        }
        if let Some(m) = MODELS.with(|m| m.borrow().clone()) {
            set_route(&m, None);
        }
    });
}

/// lights the links of `ways` (by their index in the core's canvas links) and fades the rest; None: all as usual
fn set_route(m: &Models, ways: Option<&std::collections::HashSet<usize>>) {
    for i in 0..m.links.row_count() {
        let Some(mut l) = m.links.row_data(i) else { continue };
        // (link ids are the core's link index + 1)
        let on = ways.is_some_and(|w| w.contains(&(l.id as usize - 1)));
        let dim = ways.is_some() && !on;
        if l.selected != on || l.dimmed != dim {
            l.selected = on;
            l.dimmed = dim;
            m.links.set_row_data(i, l);
        }
    }
}

thread_local! {
    /// what "yes" in the question box does (a message to the core)
    static CONFIRM: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
}

/// Ask before deleting blocks (Python `confirm_delete`): "yes" sends `then`
fn ask_delete(weak: &slint::Weak<App>, names: &[String], then: Value) {
    let Some(a) = weak.upgrade() else { return };
    let list = names.join(", ");
    CONFIRM.with(|c| *c.borrow_mut() = Some(then));
    a.set_t_yes(tr("Delete").into());
    a.set_confirm_text(tr("Delete '{name}'? It will be stopped if it is running.").replace("{name}", &list).into());
}

// --- the log's filters (Python `logs.LogsInterface._matcher`) ---

/// the level groups (Python `LEVEL_FILTERS`): name, level tags ([] = all)
fn level_filters() -> Vec<(String, &'static [&'static str])> {
    vec![
        (tr("All"), &[]),
        (tr("Connections (TCP+UDP)"), &["TCP", "UDP"]),
        ("TCP".into(), &["TCP"]),
        ("UDP".into(), &["UDP"]),
        (tr("All problems"), &["BLOCK", "AUTH", "FAIL", "ERROR", "WARN"]),
        (tr("Blocked"), &["BLOCK"]),
        (tr("Auth failures"), &["AUTH"]),
        (tr("Connection failures"), &["FAIL"]),
        (tr("Errors & warnings"), &["ERROR", "WARN"]),
        (tr("Settings"), &["SET"]),
        (tr("Info"), &["INFO"]),
    ]
}

#[derive(Default)]
struct LogFilter {
    /// the card shown ("" = the app and every card), the level group, the words (lower case)
    card: String,
    levels: Vec<&'static str>,
    words: String,
    /// the cards in the source list (after "All"), by id
    cards: Vec<String>,
}

thread_local! {
    static LOG_FILTER: std::cell::RefCell<LogFilter> = std::cell::RefCell::new(LogFilter::default());
    static LOG_VIEW: std::cell::RefCell<Option<LogView>> = const { std::cell::RefCell::new(None) };
    static LOG_SEQ: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static LOG_SEL: std::cell::RefCell<LogSel> = std::cell::RefCell::new(LogSel::default());
}

/// the log lines selected (by their numbers: they stay selected while lines come and go and the filters change)
#[derive(Default)]
struct LogSel {
    set: std::collections::HashSet<i32>,
    /// where a Shift range starts, and the line the keys are on
    anchor: Option<i32>,
    cursor: Option<i32>,
}

/// the lines the log page shows now
fn log_view_rows() -> Vec<LogRow> {
    LOG_VIEW.with(|v| v.borrow().as_ref().map(|v| v.iter().collect()).unwrap_or_default())
}

/// change the selection (`f` gets the lines shown), then mark the lines and scroll to the cursor
fn log_select(app: &App, logs: &VecModel<LogRow>, f: impl FnOnce(&mut LogSel, &[LogRow])) {
    let rows = log_view_rows();
    let (set, cursor) = LOG_SEL.with(|s| {
        let mut s = s.borrow_mut();
        f(&mut s, &rows);
        (s.set.clone(), s.cursor)
    });
    for i in 0..logs.row_count() {
        let Some(mut r) = logs.row_data(i) else { continue };
        let on = set.contains(&r.seq);
        if r.selected != on {
            r.selected = on;
            logs.set_row_data(i, r);
        }
    }
    app.set_log_selected(set.len() as i32);
    let at = cursor.and_then(|c| rows.iter().position(|r| r.seq == c)).map_or(-1, |i| i as i32);
    // (set again even when the same: the line is scrolled into view)
    app.set_log_cursor(-1);
    app.set_log_cursor(at);
}

/// the lines from the anchor to `to` (positions in `rows`; no anchor shown: `to` alone)
fn log_range(s: &mut LogSel, rows: &[LogRow], to: usize) {
    let from = s.anchor.and_then(|a| rows.iter().position(|r| r.seq == a)).unwrap_or(to);
    let (a, b) = if from <= to { (from, to) } else { (to, from) };
    s.set = rows[a..=b].iter().map(|r| r.seq).collect();
    if s.anchor.is_none() {
        s.anchor = Some(rows[to].seq);
    }
    s.cursor = Some(rows[to].seq);
}

/// the selected lines shown (all lines shown when none is) to the clipboard
fn copy_logs(app: &App) {
    let rows = log_view_rows();
    let chosen: Vec<&LogRow> = rows.iter().filter(|r| r.selected).collect();
    let (text, done) = if chosen.is_empty() {
        (
            rows.iter().map(|r| r.text.to_string()).collect::<Vec<_>>().join("\n"),
            tr("Copied the visible log to the clipboard."),
        )
    } else {
        (
            chosen.iter().map(|r| r.text.to_string()).collect::<Vec<_>>().join("\n"),
            tr("Copied {n} log lines to the clipboard.").replace("{n}", &chosen.len().to_string()),
        )
    };
    if set_clipboard_text(&text) {
        show_toast(app, &done, true, 2.5);
    } else {
        show_toast(app, &tr("Cannot use the clipboard"), false, 5.0);
    }
}

fn log_shown(r: &LogRow) -> bool {
    LOG_FILTER.with(|f| {
        let f = f.borrow();
        (f.card.is_empty() || r.card == f.card.as_str())
            && (f.levels.is_empty() || f.levels.contains(&r.level.as_str()))
            && (f.words.is_empty() || r.text.to_lowercase().contains(&f.words) || r.level.to_lowercase() == f.words)
    })
}

/// the filters from the page's controls, then the view again
fn apply_log_filter(app: &App) {
    LOG_FILTER.with(|f| {
        let mut f = f.borrow_mut();
        let src = app.get_log_source();
        f.card = if src <= 0 { String::new() } else { f.cards.get(src as usize - 1).cloned().unwrap_or_default() };
        f.levels = level_filters().get(app.get_log_level().max(0) as usize).map(|l| l.1.to_vec()).unwrap_or_default();
        f.words = app.get_log_search().trim().to_lowercase();
    });
    LOG_VIEW.with(|v| {
        if let Some(v) = v.borrow().as_ref() {
            v.reset();
        }
    });
}

/// the card list of the source filter (kept on the same card when it is still there)
fn log_sources(app: &App, cards: &[(String, String)]) {
    let keep = LOG_FILTER.with(|f| f.borrow().card.clone());
    let mut names = vec![SharedString::from(tr("All (app + all proxies)"))];
    names.extend(cards.iter().map(|(_, n)| SharedString::from(n.as_str())));
    app.set_log_sources(ModelRc::new(VecModel::from(names)));
    LOG_FILTER.with(|f| f.borrow_mut().cards = cards.iter().map(|(id, _)| id.clone()).collect());
    let pos = cards.iter().position(|(id, _)| *id == keep).map_or(0, |i| i as i32 + 1);
    app.set_log_source(pos);
}

thread_local! {
    // what the toast's button does ("" = no button)
    static TOAST_ACTION: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// a toast with a button (Python's bar with "Restart now")
fn show_toast_action(app: &App, text: &str, button: &str, action: &str, secs: f32) {
    TOAST_ACTION.with(|t| *t.borrow_mut() = action.to_string());
    show_toast(app, text, false, secs);
    app.set_toast_action(button.into());
}

/// an RGBA picture from the picker as a Slint image
fn pick_image(img: proxydock::colorpick::Rgba) -> slint::Image {
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(img.w, img.h);
    buf.make_mut_bytes().copy_from_slice(&img.px);
    slint::Image::from_rgba8(buf)
}

/// `text` as a QR code (black modules on white, a 2-module margin; the card under it is white too); None when it
/// is too long for one
fn qr_image(text: &str) -> Option<slint::Image> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let (w, margin, scale) = (code.width(), 2usize, 4usize);
    let side = (w + margin * 2) * scale;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side as u32, side as u32);
    let px = buf.make_mut_slice();
    px.fill(slint::Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 });
    for (i, c) in code.to_colors().into_iter().enumerate() {
        if c != qrcode::Color::Dark {
            continue;
        }
        let (mx, my) = ((i % w + margin) * scale, (i / w + margin) * scale);
        for y in my..my + scale {
            px[y * side + mx..y * side + mx + scale].fill(slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: 255 });
        }
    }
    Some(slint::Image::from_rgba8(buf))
}

/// Show `text` as a QR code in a dialog (or say why not)
fn show_qr(app: &App, title: &str, text: &str) {
    let Some(img) = qr_image(text) else {
        show_toast(app, &tr("Too long for a QR code"), false, 5.0);
        return;
    };
    let q = app.global::<Qr>();
    q.set_title(title.into());
    q.set_text(text.into());
    q.set_code(img);
    q.set_open(true);
}

/// Open the colour picker at `initial` ("#rrggbb" / "oklch(...)"); OK hands the stored colour to `apply`
fn open_color_picker(app: &App, initial: &str, title: &str, apply: Rc<dyn Fn(String)>) {
    let monitor = proxydock::gamut::monitor_of(owner_hwnd(app) as isize);
    let picker = proxydock::colorpick::Picker::new(initial, monitor);
    let p = app.global::<Pick>();
    p.set_title(if title.is_empty() { tr("Colour") } else { format!("{} · {title}", tr("Colour")) }.into());
    p.set_t_monitor(
        match picker.monitor_name() {
            n if n.is_empty() => tr("Monitor colour profile unknown: sRGB assumed"),
            n => tr("Monitor colour profile: {name}").replace("{name}", &n),
        }
        .into(),
    );
    COLOR_PICKER.with(|k| *k.borrow_mut() = Some((picker, apply)));
    picker_show(app, true);
    p.set_open(true);
}

/// Put the picker's colour on the dialog (`ring`: the hue ring too, which only changes with the space)
fn picker_show(app: &App, ring: bool) {
    COLOR_PICKER.with(|k| {
        let k = k.borrow();
        let Some((picker, _)) = k.as_ref() else { return };
        let p = app.global::<Pick>();
        // pictures at the screen's own pixels
        let scale = app.window().scale_factor();
        if ring {
            p.set_ring(pick_image(picker.ring_image((264.0 * scale) as u32, (22.0 * scale) as f64)));
        }
        let sq = ((264.0 / 2.0 - 22.0 - 6.0) * 1.414 * scale) as u32;
        p.set_square(pick_image(picker.square_image(sq.max(16))));
        let v = picker.view();
        p.set_space(picker.space as i32);
        p.set_hue(v.hue as f32);
        p.set_square_x(v.square_x as f32);
        p.set_square_y(v.square_y as f32);
        p.set_sliders(ModelRc::new(VecModel::from(v.sliders.map(|x| x as f32).to_vec())));
        p.set_slider_labels(ModelRc::new(VecModel::from(v.slider_labels.map(SharedString::from).to_vec())));
        p.set_slider_values(ModelRc::new(VecModel::from(v.slider_values.map(SharedString::from).to_vec())));
        p.set_slider_images(ModelRc::new(VecModel::from(v.slider_images.map(pick_image).to_vec())));
        p.set_fields(ModelRc::new(VecModel::from(v.fields.map(SharedString::from).to_vec())));
        p.set_new_color(hex(&v.new_hex));
        p.set_old_color(hex(&v.old_hex));
        p.set_wide(v.wide);
        p.set_unseen(v.unseen);
    });
}

/// Windows' accent colour (the DWM's "AccentColor", 0xAABBGGRR) as "#rrggbb"
fn system_accent() -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
        let key: Vec<u16> = "Software\\Microsoft\\Windows\\DWM".encode_utf16().chain(Some(0)).collect();
        let name: Vec<u16> = "AccentColor".encode_utf16().chain(Some(0)).collect();
        let (mut v, mut len) = (0u32, 4u32);
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut v as *mut u32).cast(),
                &mut len,
            )
        };
        if r == 0 {
            return Some(format!("#{:02x}{:02x}{:02x}", v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff));
        }
    }
    #[cfg(not(windows))]
    {
        let out = |cmd: &[&str]| -> Option<String> {
            let o = std::process::Command::new(cmd[0]).args(&cmd[1..]).output().ok()?;
            o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        // macOS: the accent's number (none = multicolour: blue), in Apple's system colours
        if cfg!(target_os = "macos") {
            let n = out(&["defaults", "read", "-g", "AppleAccentColor"]).and_then(|s| s.parse::<i32>().ok());
            return Some(
                match n {
                    Some(-1) => "#8e8e93",
                    Some(0) => "#ff3b30",
                    Some(1) => "#ff9500",
                    Some(2) => "#ffcc00",
                    Some(3) => "#28cd41",
                    Some(5) => "#af52de",
                    Some(6) => "#ff2d55",
                    _ => "#007aff",
                }
                .into(),
            );
        }
        // KDE: kdeglobals' AccentColor "r,g,b"
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase();
        if desktop.contains("KDE") {
            for tool in ["kreadconfig6", "kreadconfig5"] {
                if let Some(rgb) = out(&[tool, "--file", "kdeglobals", "--group", "General", "--key", "AccentColor"]) {
                    let c: Vec<u8> = rgb.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if c.len() >= 3 {
                        return Some(format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
                    }
                }
            }
        }
        // GNOME 47+: a named accent, in libadwaita's colours
        if let Some(name) = out(&["gsettings", "get", "org.gnome.desktop.interface", "accent-color"]) {
            let hex = match name.trim_matches('\'') {
                "blue" => "#3584e4",
                "teal" => "#2190a4",
                "green" => "#3a944a",
                "yellow" => "#c88800",
                "orange" => "#ed5b00",
                "red" => "#e62d42",
                "pink" => "#d56199",
                "purple" => "#9141ac",
                "slate" => "#6f8396",
                _ => "",
            };
            if !hex.is_empty() {
                return Some(hex.into());
            }
        }
    }
    None
}

/// The window's colours from the theme colour ("" = the app's, "system" = Windows' accent, else a colour)
fn apply_theme_color(app: &App, value: &str) {
    use proxydock_core::theme;
    THEME_COLOR.with(|t| *t.borrow_mut() = value.to_string());
    let m = app.global::<M3>();
    set_theme_roles(&m, value);
    // the menus (Slint's own, in the vendored Material style) in the same roles
    let mc = app.global::<MenuColors>();
    mc.set_l_container(m.get_l_surface_container_highest());
    mc.set_d_container(m.get_d_surface_container_highest());
    mc.set_l_on_surface(m.get_l_on_surface());
    mc.set_d_on_surface(m.get_d_on_surface());
    mc.set_l_on_surface_variant(m.get_l_on_surface_variant());
    mc.set_d_on_surface_variant(m.get_d_on_surface_variant());
    mc.set_l_outline_variant(m.get_l_outline_variant());
    mc.set_d_outline_variant(m.get_d_outline_variant());
    // the settings page's own dots
    let st = app.global::<Settings>();
    st.set_system_accent(hex(&system_accent().unwrap_or_else(|| theme::APP_SEED.to_string())));
    let custom = value != "system" && !value.is_empty() && !theme::PRESETS.contains(&value);
    st.set_theme_color_custom(custom);
    if custom {
        st.set_custom_color(hex_color(value).unwrap_or(hex(theme::APP_SEED)));
    }
}

/// the colour roles from the theme colour ("" the app's, "system" the system's accent, else #rrggbb)
fn set_theme_roles(m: &M3<'_>, value: &str) {
    use proxydock_core::theme;
    let seed = match value {
        "" => theme::APP_SEED.to_string(),
        "system" => system_accent().unwrap_or_else(|| theme::APP_SEED.to_string()),
        c => c.to_string(),
    };
    for (role, l, d) in theme::scheme(&seed) {
        let (l, d) = (hex(&l), hex(&d));
        match role {
            "primary" => {
                m.set_l_primary(l);
                m.set_d_primary(d);
            }
            "on-primary" => {
                m.set_l_on_primary(l);
                m.set_d_on_primary(d);
            }
            "primary-container" => {
                m.set_l_primary_container(l);
                m.set_d_primary_container(d);
            }
            "on-primary-container" => {
                m.set_l_on_primary_container(l);
                m.set_d_on_primary_container(d);
            }
            "secondary-container" => {
                m.set_l_secondary_container(l);
                m.set_d_secondary_container(d);
            }
            "on-secondary-container" => {
                m.set_l_on_secondary_container(l);
                m.set_d_on_secondary_container(d);
            }
            "tertiary-container" => {
                m.set_l_tertiary_container(l);
                m.set_d_tertiary_container(d);
            }
            "on-tertiary-container" => {
                m.set_l_on_tertiary_container(l);
                m.set_d_on_tertiary_container(d);
            }
            "secondary" => {
                m.set_l_secondary(l);
                m.set_d_secondary(d);
            }
            "on-secondary" => {
                m.set_l_on_secondary(l);
                m.set_d_on_secondary(d);
            }
            "tertiary" => {
                m.set_l_tertiary(l);
                m.set_d_tertiary(d);
            }
            "on-tertiary" => {
                m.set_l_on_tertiary(l);
                m.set_d_on_tertiary(d);
            }
            "outline" => {
                m.set_l_outline(l);
                m.set_d_outline(d);
            }
            "surface-container-lowest" => {
                m.set_l_surface_container_lowest(l);
                m.set_d_surface_container_lowest(d);
            }
            "inverse-surface" => {
                m.set_l_inverse_surface(l);
                m.set_d_inverse_surface(d);
            }
            "inverse-on-surface" => {
                m.set_l_inverse_on_surface(l);
                m.set_d_inverse_on_surface(d);
            }
            "inverse-primary" => {
                m.set_l_inverse_primary(l);
                m.set_d_inverse_primary(d);
            }
            "surface" => {
                m.set_l_surface(l);
                m.set_d_surface(d);
            }
            "surface-container-low" => {
                m.set_l_surface_container_low(l);
                m.set_d_surface_container_low(d);
            }
            "surface-container" => {
                m.set_l_surface_container(l);
                m.set_d_surface_container(d);
            }
            "surface-container-high" => {
                m.set_l_surface_container_high(l);
                m.set_d_surface_container_high(d);
            }
            "surface-container-highest" => {
                m.set_l_surface_container_highest(l);
                m.set_d_surface_container_highest(d);
            }
            "on-surface" => {
                m.set_l_on_surface(l);
                m.set_d_on_surface(d);
            }
            "on-surface-variant" => {
                m.set_l_on_surface_variant(l);
                m.set_d_on_surface_variant(d);
            }
            "outline-variant" => {
                m.set_l_outline_variant(l);
                m.set_d_outline_variant(d);
            }
            _ => {}
        }
    }
}

/// the toast closed before its time (its close button, Escape)
fn dismiss_toast(app: &App) {
    TOAST_SEQ.with(|n| n.set(n.get() + 1));
    app.set_toast(SharedString::new());
    app.set_toast_action(SharedString::new());
}

/// a message at the bottom of the canvas for `secs` (a newer one replaces it and its timer)
fn show_toast(app: &App, text: &str, info: bool, secs: f32) {
    app.set_toast_action(SharedString::new());
    app.set_toast(text.into());
    app.set_toast_info(info);
    TOAST_SEQ.with(|n| n.set(n.get() + 1));
    let seq = TOAST_SEQ.with(|n| n.get());
    let weak = app.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs_f32(secs), move || {
        if let Some(a) = weak.upgrade()
            && TOAST_SEQ.with(|n| n.get()) == seq
        {
            a.set_toast(SharedString::new());
        }
    });
}

/// puts `text` on the clipboard; false if it could not
fn set_clipboard_text(text: &str) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
        const CF_UNICODETEXT: u32 = 13;
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        let mut ok = false;
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                GlobalUnlock(h);
                // the clipboard owns the memory once it takes it
                ok = !SetClipboardData(CF_UNICODETEXT, h).is_null();
            }
            if !ok {
                GlobalFree(h);
            }
        }
        CloseClipboard();
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

/// the text on the clipboard ("" if there is none)
fn clipboard_text() -> String {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
        use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        const CF_UNICODETEXT: u32 = 13;
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return String::new();
        }
        let mut out = String::new();
        let h = GetClipboardData(CF_UNICODETEXT);
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 1 << 20 {
                    n += 1;
                }
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
    #[cfg(not(windows))]
    String::new()
}

/// the settings page from the core's "settings" (values, choices, what it found)
fn show_settings(app: &App, v: &Value) {
    let hk = app.global::<Hotkeys>();
    let h = &v["hotkeys"];
    let text = |k: &str| SharedString::from(h[k].as_str().unwrap_or(""));
    hk.set_app(text("app"));
    hk.set_switch_key(text("switch"));
    hk.set_group_key(text("group"));
    hk.set_switches(ModelRc::new(VecModel::from(strings_of(&h["switches"]))));
    hk.set_groups(ModelRc::new(VecModel::from(strings_of(&h["groups"]))));
    hk.set_switch_index(h["switch_index"].as_i64().unwrap_or(0) as i32);
    hk.set_group_index(h["group_index"].as_i64().unwrap_or(0) as i32);
    hk.set_error(text("error"));
    let st = app.global::<Settings>();
    let vals = &v["values"];
    let b = |k: &str| vals[k] == json!(true);
    let i = |k: &str| vals[k].as_i64().unwrap_or(0) as i32;
    let list = |k: &str| -> ModelRc<SharedString> { ModelRc::new(VecModel::from(strings_of(&v[k]))) };
    st.set_languages(list("languages"));
    st.set_themes(list("themes"));
    st.set_scales(list("scales"));
    st.set_allowed(vals["allowed_domains"].as_str().unwrap_or("").into());
    st.set_private(b("block_private"));
    st.set_timeout(i("timeout"));
    st.set_logconn(b("log_connections"));
    st.set_logclose(b("log_close"));
    st.set_dns(vals["dns_server"].as_str().unwrap_or("").into());
    st.set_dnsvia(b("dns_via_outbound"));
    routines_from_settings(app, v);
    st.set_watch(b("watch_exits"));
    st.set_watchmin(i("watch_minutes"));
    st.set_subserve(b("sub_serve"));
    app.set_minimap(b("canvas_minimap"));
    st.set_subport(i("sub_serve_port"));
    st.set_suburl(vals["sub_serve_url"].as_str().unwrap_or("").into());
    st.set_webui(b("web_ui"));
    st.set_webport(i("web_ui_port"));
    st.set_webhost(vals["web_ui_host"].as_str().unwrap_or("0.0.0.0").into());
    st.set_webauto(b("web_ui_port_auto"));
    st.set_weburl(vals["web_ui_url"].as_str().unwrap_or("").into());
    let txt = |k: &str| SharedString::from(vals[k].as_str().unwrap_or(""));
    st.set_webtls_names(ModelRc::new(VecModel::from(vec![
        SharedString::from(tr("Off")),
        tr("Self-signed").into(),
        tr("Certificate files").into(),
        tr("Let's Encrypt").into(),
    ])));
    st.set_acmechal_names(ModelRc::new(VecModel::from(vec![
        SharedString::from(tr("HTTP (port 80)")),
        tr("DNS (Cloudflare)").into(),
    ])));
    st.set_webtls(i("web_ui_tls"));
    st.set_saved_webtls(i("web_ui_tls"));
    st.set_certnames(txt("web_ui_cert_names"));
    st.set_saved_certnames(txt("web_ui_cert_names"));
    st.set_certdays(i("web_ui_cert_days"));
    st.set_saved_certdays(i("web_ui_cert_days"));
    st.set_certfile(txt("web_ui_cert_file"));
    st.set_saved_certfile(txt("web_ui_cert_file"));
    st.set_keyfile(txt("web_ui_key_file"));
    st.set_saved_keyfile(txt("web_ui_key_file"));
    st.set_acmedomain(txt("web_ui_acme_domain"));
    st.set_saved_acmedomain(txt("web_ui_acme_domain"));
    st.set_acmeemail(txt("web_ui_acme_email"));
    st.set_saved_acmeemail(txt("web_ui_acme_email"));
    st.set_acmechal(i("web_ui_acme_challenge"));
    st.set_saved_acmechal(i("web_ui_acme_challenge"));
    st.set_acmecf("".into());
    st.set_acmecf_set(b("web_ui_acme_cf_set"));
    st.set_acmestaging(b("web_ui_acme_staging"));
    st.set_saved_acmestaging(b("web_ui_acme_staging"));
    st.set_acmerenew(b("web_ui_acme_auto_renew"));
    st.set_saved_acmerenew(b("web_ui_acme_auto_renew"));
    st.set_acmedays(i("web_ui_acme_renew_days"));
    st.set_saved_acmedays(i("web_ui_acme_renew_days"));
    st.set_acmetos(b("web_ui_acme_tos"));
    st.set_saved_acmetos(b("web_ui_acme_tos"));
    st.set_webcert(txt("web_ui_cert"));
    st.set_acmestatus(txt("web_ui_acme_status"));
    st.set_certread("".into());
    st.set_weblogin(b("web_ui_login"));
    st.set_saved_weblogin(b("web_ui_login"));
    st.set_webpass("".into());
    st.set_pass_set(b("web_ui_pass_set"));
    st.set_key_set(b("web_ui_key_set"));
    st.set_remdays(i("web_ui_remember_days"));
    st.set_saved_remdays(i("web_ui_remember_days"));
    st.set_logfile(b("log_to_file"));
    st.set_logmask(b("log_mask"));
    st.set_language(i("language"));
    st.set_terms(b("tech_terms"));
    st.set_theme(i("theme"));
    st.set_scale(i("ui_scale"));
    st.set_logsize(i("log_font_size"));
    st.set_close(b("close_exits"));
    st.set_fins(b("flow_fins"));
    st.set_latest(b("singbox_latest"));
    st.set_saved_allowed(vals["allowed_domains"].as_str().unwrap_or("").into());
    st.set_saved_private(b("block_private"));
    st.set_saved_timeout(i("timeout"));
    st.set_saved_logconn(b("log_connections"));
    st.set_saved_logclose(b("log_close"));
    st.set_saved_dns(vals["dns_server"].as_str().unwrap_or("").into());
    st.set_saved_dnsvia(b("dns_via_outbound"));
    st.set_saved_watch(b("watch_exits"));
    st.set_saved_watchmin(i("watch_minutes"));
    st.set_saved_subserve(b("sub_serve"));
    st.set_saved_subport(i("sub_serve_port"));
    st.set_saved_webui(b("web_ui"));
    st.set_saved_webport(i("web_ui_port"));
    st.set_saved_webhost(vals["web_ui_host"].as_str().unwrap_or("0.0.0.0").into());
    st.set_saved_webauto(b("web_ui_port_auto"));
    st.set_saved_logfile(b("log_to_file"));
    st.set_saved_logmask(b("log_mask"));
    st.set_saved_language(i("language"));
    st.set_saved_terms(b("tech_terms"));
    st.set_saved_theme(i("theme"));
    let tc = vals["theme_color"].as_str().unwrap_or("").to_string();
    st.set_theme_color(tc.as_str().into());
    st.set_saved_theme_color(tc.as_str().into());
    st.set_saved_scale(i("ui_scale"));
    st.set_saved_logsize(i("log_font_size"));
    st.set_saved_close(b("close_exits"));
    st.set_saved_fins(b("flow_fins"));
    st.set_saved_latest(b("singbox_latest"));
    st.set_saved_admin(b("run_as_admin"));
    st.set_check_updates(b("check_updates"));
    st.set_saved_check_updates(b("check_updates"));
    st.set_sizes(list("text_sizes"));
    st.set_text_size(i("text_size"));
    st.set_saved_text_size(i("text_size"));
    // the fonts: by name in this window's lists of the PC's fonts (0 = built in)
    let (ui_font, mono_font) =
        (vals["ui_font"].as_str().unwrap_or("").to_string(), vals["mono_font"].as_str().unwrap_or("").to_string());
    FONTS.with(|f| {
        let mut f = f.borrow_mut();
        f.ui_choice = ui_font.clone();
        let code = proxydock_core::i18n::current();
        let builtin = tr("Built-in · {builtin_ui}")
            .replace("{builtin_ui}", if lang_font(&code).is_empty() { system_ui_font() } else { lang_font(&code) });
        let ui_names: Vec<SharedString> = std::iter::once(SharedString::from(builtin))
            .chain(f.ui.iter().map(|x| SharedString::from(x.as_str())))
            .collect();
        let mono_names: Vec<SharedString> = std::iter::once(SharedString::from(
            tr("Built-in · {builtin_mono}").replace("{builtin_mono}", "JetBrains Mono"),
        ))
        .chain(f.mono.iter().map(|x| SharedString::from(x.as_str())))
        .collect();
        st.set_ui_fonts(ModelRc::new(VecModel::from(ui_names)));
        st.set_mono_fonts(ModelRc::new(VecModel::from(mono_names)));
        let ui_i = f.ui.iter().position(|x| *x == ui_font).map_or(0, |k| k as i32 + 1);
        let mono_i = f.mono.iter().position(|x| *x == mono_font).map_or(0, |k| k as i32 + 1);
        st.set_ui_font(ui_i);
        st.set_saved_ui_font(ui_i);
        st.set_mono_font(mono_i);
        st.set_saved_mono_font(mono_i);
    });
    // text size: Python's 115% is this window's own size
    let size = proxydock_core::config::TEXT_SIZES.get(i("text_size").max(0) as usize).copied().unwrap_or(115);
    app.global::<Type>().set_scale(size as f32 / 115.0);
    app.global::<Type>().set_mono(if mono_font.is_empty() {
        "JetBrains Mono".into()
    } else {
        mono_font.as_str().into()
    });
    apply_fonts(app, &proxydock_core::i18n::current());
    st.set_admin(b("run_as_admin"));
    st.set_windows(v["windows"] == json!(true));
    st.set_startup_supported(v["startup_supported"] == json!(true));
    st.set_login(v["startup"]["registered"] == json!(true));
    st.set_hidden(v["startup"]["hidden"] == json!(true));
    let fw = match v["firewall"].as_bool() {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    };
    st.set_fw_state(fw);
    st.set_fw_text(
        tr(match fw {
            1 => "On",
            0 => "Off",
            _ => "Checking…",
        })
        .into(),
    );
    st.set_engine(v["engine"].as_str().unwrap_or("").into());
    show_bypass(app, &v["bypass"]);
    app.global::<Home>().set_on(v["app_on"] != json!(false));
    st.set_log_dir(v["log_dir"].as_str().unwrap_or("").into());
    show_backups(app, v);
    st.set_log_files_text(v["log_files"]["text"].as_str().unwrap_or("").into());
    st.set_log_files_count(v["log_files"]["count"].as_i64().unwrap_or(0) as i32);
    // what applies to this window right away
    app.set_theme(i("theme"));
    apply_theme_color(app, &tc);
    app.set_log_px(i("log_font_size") as f32 * 1.2);
    CLOSE_EXITS.with(|c| c.set(b("close_exits")));
    FLOW_FINS.with(|c| c.set(b("flow_fins")));
}

/// the core's latency badges and the test's progress
fn show_latency(app: &App, m: &Models, v: &Value) {
    BADGES.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        for (k, x) in v["badges"].as_object().into_iter().flatten() {
            b.insert(k.clone(), (x[0].as_str().unwrap_or("").to_string(), x[1].as_i64().unwrap_or(0) as i32));
        }
    });
    m.apply_badges();
    app.set_latency_progress(v["progress"].as_str().unwrap_or("").into());
}

/// The font a language's UI is usually set in, in its country: Korean Pretendard (bundled), Japanese and Chinese
/// the system's UI font for them (Python `_CJK_UI_FONTS`; the bundled ones would cost 13-17 MB each), the other
/// languages the system's own UI font (""). Characters a font lacks come from the system's fallback fonts.
fn lang_font(code: &str) -> &'static str {
    let windows = cfg!(windows);
    let mac = cfg!(target_os = "macos");
    match code {
        "ko" => "Pretendard Variable",
        "ja" => {
            if windows {
                "Yu Gothic UI"
            } else if mac {
                "Hiragino Sans"
            } else {
                "Noto Sans CJK JP"
            }
        }
        "zh_CN" => {
            if windows {
                "Microsoft YaHei UI"
            } else if mac {
                "PingFang SC"
            } else {
                "Noto Sans CJK SC"
            }
        }
        "zh_TW" => {
            if windows {
                "Microsoft JhengHei UI"
            } else if mac {
                "PingFang TC"
            } else {
                "Noto Sans CJK TC"
            }
        }
        // Segoe UI on Windows, San Francisco on macOS, the desktop's font elsewhere
        _ => "",
    }
}

/// the PC's font families: all, and the fixed-width ones (for the log); and the UI font the user chose
#[derive(Default)]
struct Fonts {
    ui: Vec<String>,
    mono: Vec<String>,
    ui_choice: String,
}

thread_local! {
    static FONTS: std::cell::RefCell<Fonts> = std::cell::RefCell::new(Fonts::default());
}

/// the font families installed on this PC (Windows GDI), sorted; the fixed-width ones apart
fn system_fonts() -> (Vec<String>, Vec<String>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Graphics::Gdi::{
            DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW,
        };
        unsafe extern "system" fn each(lf: *const LOGFONTW, _tm: *const TEXTMETRICW, _ty: u32, data: isize) -> i32 {
            let (out, lf) = unsafe { (&mut *(data as *mut Vec<(String, bool)>), &*lf) };
            let n = lf.lfFaceName.iter().position(|c| *c == 0).unwrap_or(32);
            let name = String::from_utf16_lossy(&lf.lfFaceName[..n]);
            if !name.starts_with('@') && !name.is_empty() {
                out.push((name, lf.lfPitchAndFamily & 3 == 1));
            }
            1
        }
        let mut found: Vec<(String, bool)> = vec![];
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            let mut lf: LOGFONTW = std::mem::zeroed();
            lf.lfCharSet = DEFAULT_CHARSET;
            EnumFontFamiliesExW(dc, &lf, Some(each), &mut found as *mut _ as isize, 0);
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        found.sort_by_key(|(n, _)| n.to_lowercase());
        found.dedup_by(|a, b| a.0 == b.0);
        let mono = found.iter().filter(|(_, m)| *m).map(|(n, _)| n.clone()).collect();
        (found.into_iter().map(|(n, _)| n).collect(), mono)
    }
    #[cfg(not(windows))]
    (vec![], vec![])
}

/// the system's own UI font, for "Built-in" in languages that use it
fn system_ui_font() -> &'static str {
    if cfg!(windows) {
        "Segoe UI"
    } else if cfg!(target_os = "macos") {
        "SF Pro"
    } else {
        "Sans"
    }
}

/// the window's font for the language, and each language's name in its own font
fn apply_fonts(app: &App, code: &str) {
    // the user's UI font, else the language's own
    let chosen = FONTS.with(|f| f.borrow().ui_choice.clone());
    app.set_ui_font(if chosen.is_empty() { lang_font(code).into() } else { chosen.as_str().into() });
    let fonts: Vec<SharedString> =
        proxydock_core::i18n::LANGUAGES.iter().map(|(c, _)| SharedString::from(lang_font(c))).collect();
    app.global::<Settings>().set_language_fonts(ModelRc::new(VecModel::from(fonts)));
}

fn strings_of(v: &Value) -> Vec<SharedString> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(SharedString::from).collect()
}

/// the settings page's texts (Python `SettingsInterface`)
fn settings_text() -> SettingsText {
    use proxydock_core::singbox::latest;
    let t = |s: &str| SharedString::from(tr(s));
    SettingsText {
        search: t("Search settings (Ctrl+F)"),
        search_none: t("No setting matches"),
        advanced: t("Advanced"),
        cat_general: t("General"),
        cat_proxy: t("Proxy"),
        cat_remote: t("Remote access"),
        cat_logbackup: t("Logs and backup"),
        title: t("Settings"),
        apply: t("Apply"),
        changed: t("Settings have unsaved changes"),
        revert: t("Revert"),
        defaults: t("Proxy defaults (apply to items set to 'Use global' in each proxy)"),
        allowed: t("Allowed domains"),
        allowed_desc: t("Comma separated · * = all · *.example.com = including subdomains"),
        private: t("Block private network destinations"),
        private_desc: t("Refuses connections to loopback, private and link-local addresses"),
        timeout: t("Idle timeout (s)"),
        timeout_desc: t("Time after which an idle TCP connection is closed"),
        logconn: t("Log connections"),
        logconn_desc: t("When off, successful connections are not logged (errors always are)"),
        logclose: t("Log connection close details"),
        logclose_desc: t("Upload/download amount, duration and reason when a connection ends"),
        dns: t("DNS server"),
        dns_desc: SharedString::from(format!(
            "{} {}",
            tr(
                "Empty = the PC's DNS. Otherwise 1.1.1.1 (UDP), tcp://, tls:// (DoT), https://…/dns-query (DoH), quic:// or h3://. Used where ProxyDock looks names up itself (Direct, IP rules, TUN). Needs the sing-box engine"
            ),
            tr("Several servers (separated by commas): all are asked at once and the first answer is used.")
        )),
        dnsvia: t("DNS through the outbound"),
        dnsvia_desc: t(
            "The card's own lookups go through its tunnel or upstream instead of leaving this PC directly (needs a DNS server above)",
        ),
        watch: t("Watch exits"),
        watch_desc: t(
            "Every few minutes the exits of running cards are measured; when one stops answering, or answers again, a notification and a log line say so",
        ),
        watch_minutes: t("Minutes between checks"),
        subserve: t("Subscription for other devices"),
        subserve_desc: t(
            "Phones and other PCs on the network add one address as a subscription and get the running server cards they can reach (share links, or a Clash file with /clash at the end)",
        ),
        subserve_port: t("Port"),
        subserve_url: t("Subscription address (keep it private: it gives the passwords)"),
        webui: t("Web dashboard"),
        webui_desc: t(
            "A page for a phone's browser: start, stop and edit cards, flip switches, pick group members and profiles, run tests and read the log. Anyone with the address can use it unless sign-in is on",
        ),
        webui_url: t("Dashboard address (keep it private: it controls ProxyDock)"),
        webhost: t("Dashboard listens on"),
        webhost_desc: t(
            "The address of this PC the dashboard takes connections on: 0.0.0.0 for phones and PCs on every network, 127.0.0.1 for this PC only, or one of this PC's addresses for that network only",
        ),
        webhost_all: t("Every network"),
        g_dns: t("DNS"),
        turn_on: t("Turn it on"),
        webport: t("Port"),
        webport_desc: t(
            "Automatic: ProxyDock picks a free port no card uses and keeps it while it stays free. Off: this port is kept for the dashboard, and a card on it is refused",
        ),
        auto: t("Automatic"),
        webtls: t("HTTPS"),
        webtls_desc: t(
            "Encrypts the dashboard. Self-signed works at once but browsers warn until you trust it; Let's Encrypt needs a domain that points at this PC. With HTTPS on, browsers that can use it are sent there; HTTP/3 is used with a certificate browsers trust",
        ),
        certnames: t("Names in the certificate"),
        certnames_desc: t(
            "The addresses and names you open the dashboard with, separated by commas (empty: localhost, this PC's address and its name)",
        ),
        certdays: t("Valid for (days)"),
        certfile: t("Certificate file (PEM, with its chain)"),
        keyfile: t("Private key file (PEM)"),
        browse: t("Browse"),
        acmedomain: t("Domain"),
        acmedomain_desc: t(
            "The name that points at this PC (several: separated by commas; *.example.com needs the DNS check)",
        ),
        acmeemail: t("E-mail for expiry notices (optional)"),
        acmechal: t("How Let's Encrypt checks the domain"),
        acmechal_desc: t(
            "HTTP: Let's Encrypt connects to port 80 of this PC (forward port 80 on the router). DNS: a TXT record in the domain's Cloudflare zone, no port to open",
        ),
        acmecf: t("Cloudflare API token"),
        acmecf_desc: t(
            "A token that may edit the zone's DNS (Zone.DNS: Edit). It is kept encrypted for this Windows user",
        ),
        acmecf_saved: t("Saved (type to replace)"),
        acmestaging: t("Test service"),
        acmestaging_desc: t(
            "Let's Encrypt's staging service: for trying the setup; browsers do not trust its certificates",
        ),
        acmerenew: t("Renew automatically"),
        acmerenew_desc: t("Renews when the certificate runs out within this many days"),
        acmetos: t("I agree to Let's Encrypt's terms"),
        acmetos_desc: t("The Let's Encrypt Subscriber Agreement: letsencrypt.org/repository"),
        acme_get: t("Get certificate now"),
        acme_apply_first: t("Apply the settings first"),
        certinfo: t("Certificate in use"),
        certread: t("Read certificate"),
        weblogin: t("Sign-in"),
        weblogin_desc: t(
            "The address alone is not enough: the page asks for the password or the key file. Without \"Remember this device\" a sign-in lasts until the tab closes",
        ),
        webpass: t("Password (at least 8 characters)"),
        webpass_saved: t("Saved (type a new one to replace it)"),
        remove: t("Remove"),
        webkey: t("Key file"),
        webkey_desc: t(
            "A file you upload on the sign-in page instead of typing a password. A new one replaces the old",
        ),
        webkey_make: t("Make key file"),
        webkey_none: t("None made yet"),
        webkey_set: t("A key file is set"),
        remdays: t("Remember a device for (days)"),
        remdays_desc: t("\"Remember this device\" keeps one cookie for this long. 0: never remembered"),
        signout_all: t("Sign out every device"),
        signout_all_desc: t("Every browser signed in, remembered or not, must sign in again"),
        rotate: t("New address"),
        webhost_local: t("This PC only"),
        qr: t("QR code"),
        copy: t("Copy"),
        engine: t("Proxy engine"),
        latest: t(latest::SETTING_LABEL),
        latest_badge: t(latest::SETTING_BADGE),
        latest_desc: t(latest::SETTING_HELP),
        logs: t("Logs"),
        logfile: t("Save to file"),
        open_folder: t("Open folder"),
        logmask: t("Hide addresses in saved logs"),
        logmask_desc: t(
            "The log files keep only the first part of public IP addresses, and a short code for site names (the same site, the same code). The log page still shows them in full",
        ),
        saved_logs: t("Saved logs"),
        delete_logs: t("Delete log files"),
        display: t("Display"),
        language: t("Language"),
        language_desc: t("Applies right away"),
        terms: t("Technical terms"),
        terms_desc: t(
            "Networking words as tools and documents write them (inbound, outbound, router) instead of plain words",
        ),
        theme: t("Theme"),
        theme_desc: t("Follow the system or force light/dark"),
        scale: t("App scale"),
        scale_desc: t("Scales text and UI elements together (applies after the window is opened again)"),
        logsize: t("Log font size"),
        logsize_desc: t("Font size of the log and license views (pt)"),
        close: t("Quit with the X button"),
        close_desc: t("When off, the app keeps running in the tray after X"),
        fins: t("Flow fins"),
        fins_desc: t("Fins beside the canvas links show traffic going up (above) and coming down (below)"),
        text_size: t("Text size"),
        text_size_desc: t("Size of the text in menus and pages (applies right away)"),
        fonts: t("Fonts"),
        ui_font: t("UI font"),
        ui_font_desc: t("Menus, settings and the whole window"),
        mono_font: t("Log font"),
        mono_font_desc: t("Monospace font of the log view (CJK text uses the UI font)"),
        startup: t("Startup (applied immediately)"),
        login: t("Start at login"),
        login_desc: t("Runs ProxyDock automatically when you sign in"),
        hidden: t("Hide startup notification"),
        hidden_desc: t("Do not show the 'running' notification when started automatically"),
        admin: t("Run as administrator"),
        admin_desc: t(
            "ProxyDock restarts itself with administrator rights (UAC prompt) when it starts, so TUN cards start without asking. Applies from the next start.",
        ),
        updates: t("Updates"),
        check_updates: t("Check for updates at startup"),
        check_updates_desc: t(
            "Asks GitHub for the latest release at most once a day. Only the app version is sent (as the User-Agent).",
        ),
        firewall: t("Windows Firewall"),
        fw_block: t("Block external access"),
        fw_block_desc: t(
            "Blocks connections from other PCs to ProxyDock (all proxies, needs administrator rights). Turn off to use servers for other devices (Shadowsocks, Hysteria2, etc.)",
        ),
        fw_on: t("Turn block on"),
        fw_off: t("Turn block off"),
        cat_system: t("System and startup"),
    }
}

/// The settings search: the settings whose name, description or tab hold every word typed (letters compared
/// without case); those whose name holds them all first, each kind in the order they are on the pages
fn find_settings(query: &str, all: &[SettingHit]) -> Vec<SettingHit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let has_all = |text: String| words.iter().all(|w| text.contains(w.as_str()));
    let (mut by_name, mut rest) = (Vec::new(), Vec::new());
    for h in all {
        if has_all(h.label.to_lowercase()) {
            by_name.push(h.clone());
        } else if has_all(format!("{}\n{}\n{}", h.label, h.desc, h.place).to_lowercase()) {
            rest.push(h.clone());
        }
    }
    by_name.extend(rest);
    by_name.truncate(40);
    by_name
}

/// Settings > Logs / Backup: the log folder and the automatic backups, as saved
fn show_backups(app: &App, v: &Value) {
    let bk = app.global::<Bk>();
    let vals = &v["values"];
    let b = |k: &str| vals[k] == json!(true);
    let i = |k: &str| vals[k].as_i64().unwrap_or(0) as i32;
    let t = |k: &str| SharedString::from(vals[k].as_str().unwrap_or(""));
    bk.set_log_folder(t("log_dir"));
    bk.set_saved_log_folder(t("log_dir"));
    bk.set_log_backup(b("log_backup"));
    bk.set_saved_log_backup(b("log_backup"));
    bk.set_log_backup_dir(t("log_backup_dir"));
    bk.set_saved_log_backup_dir(t("log_backup_dir"));
    bk.set_log_keep(i("log_backup_keep"));
    bk.set_saved_log_keep(i("log_backup_keep"));
    bk.set_log_unit(i("log_backup_unit"));
    bk.set_saved_log_unit(i("log_backup_unit"));
    bk.set_log_prune(b("log_backup_prune"));
    bk.set_saved_log_prune(b("log_backup_prune"));
    bk.set_set_backup(b("settings_backup"));
    bk.set_saved_set_backup(b("settings_backup"));
    bk.set_set_backup_dir(t("settings_backup_dir"));
    bk.set_saved_set_backup_dir(t("settings_backup_dir"));
    bk.set_set_every(i("settings_backup_every"));
    bk.set_saved_set_every(i("settings_backup_every"));
    bk.set_set_keep(i("settings_backup_keep"));
    bk.set_saved_set_keep(i("settings_backup_keep"));
    bk.set_set_unit(i("settings_backup_unit"));
    bk.set_saved_set_unit(i("settings_backup_unit"));
    bk.set_set_prune(b("settings_backup_prune"));
    bk.set_saved_set_prune(b("settings_backup_prune"));
    bk.set_set_plain(b("settings_backup_plain"));
    bk.set_saved_set_plain(b("settings_backup_plain"));
    let top = |k: &str| SharedString::from(v[k].as_str().unwrap_or(""));
    bk.set_default_log_folder(top("default_log_dir"));
    bk.set_default_log_backup_dir(top("default_log_backup_dir"));
    bk.set_default_set_backup_dir(top("default_settings_backup_dir"));
    bk.set_log_last(top("log_backup_last"));
    bk.set_set_last(top("settings_backup_last"));
    bk.set_busy(v["backup_busy"] == json!(true));
    DATA_DIR.with(|d| *d.borrow_mut() = v["data_dir"].as_str().unwrap_or("").to_string());
}

thread_local! {
    /// the folder ProxyDock keeps its files in (the core's config.json folder): where folder dialogs start
    static DATA_DIR: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// where a folder or backup dialog starts: ProxyDock's own folder (`sub` in it), unless the user chose one
fn dialog_start(chosen: &str, sub: &[&str]) -> std::path::PathBuf {
    if !chosen.trim().is_empty() {
        return std::path::PathBuf::from(chosen.trim());
    }
    let base = DATA_DIR.with(|d| d.borrow().clone());
    let mut p = if base.is_empty() { proxydock_core::paths::app_dir() } else { std::path::PathBuf::from(base) };
    for s in sub {
        p.push(s);
    }
    p
}

fn bk_labels(app: &App) {
    let bk = app.global::<Bk>();
    let list =
        |xs: &[&str]| ModelRc::new(VecModel::from(xs.iter().map(|x| SharedString::from(tr(x))).collect::<Vec<_>>()));
    bk.set_units(list(&["Days", "Months", "Years"]));
    bk.set_every(list(&["Every day", "Every week", "Every month"]));
    bk.set_t_log_folder(tr("Log folder").into());
    bk.set_t_change(tr("Change").into());
    bk.set_t_default(tr("Back to the default folder").into());
    bk.set_t_open(tr("Open folder").into());
    bk.set_t_log_backup(tr("Back up the logs every day").into());
    bk.set_t_log_backup_desc(
        tr("Each day's logs are packed into one file (logs-YYYY-MM-DD.tar.xz, strongest compression). Days missed while ProxyDock was closed are packed the next time it runs.")
            .into(),
    );
    bk.set_t_backup_folder(tr("Backup folder").into());
    bk.set_t_keep(tr("Keep backups for").into());
    bk.set_t_keep_desc(tr("Counted by the calendar from today").into());
    bk.set_t_prune(tr("Delete older backups automatically").into());
    bk.set_t_prune_desc(tr("Backups older than the period above are deleted when the next backup runs").into());
    bk.set_t_now(tr("Back up now").into());
    bk.set_t_auto(tr("Automatic backup").into());
    bk.set_t_set_backup(tr("Back up the settings automatically").into());
    bk.set_t_set_backup_desc(
        tr("Every block, card and setting in ProxyDock-settings-YYYY-MM-DD.json; skipped when nothing changed since the last one")
            .into(),
    );
    bk.set_t_every(tr("How often").into());
    bk.set_t_every_desc(tr("Checked every hour while ProxyDock runs").into());
    bk.set_t_plain(tr("Restorable on other PCs").into());
    bk.set_t_plain_desc(
        tr("Off: passwords and keys stay locked to this PC and Windows account. On: they are saved as plain text, so anyone who gets the file can read them.")
            .into(),
    );
    bk.set_t_last(tr("Last backup").into());
    bk.set_t_never(tr("Not yet").into());
}

fn labels(app: &App) {
    app.global::<Settings>().set_text(settings_text());
    bk_labels(app);
    // (here, not where the window look is set up: a language change redoes them)
    // a group's header: "Add input port" / "Add output port" (a port at the bottom of the box's left / right
    // side); its sheet's right-click menu: the same entries as a collapsed group's block (but Collapse)
    let gs = app.global::<GroupStyleDefaults>();
    gs.set_header_actions(ModelRc::new(VecModel::from(vec![
        SharedString::from(tr("Add input port")),
        SharedString::from(tr("Add output port")),
    ])));
    gs.set_menu_items(ModelRc::new(VecModel::from(group_menu(false).iter().map(|l| l.title).collect::<Vec<_>>())));
    let look = app.global::<WindowLook>();
    let t = |s: &str| SharedString::from(tr(s));
    look.set_t_title(t("Window"));
    look.set_t_opacity(t("Opacity"));
    look.set_t_opacity_desc(t("How much of what is behind the window shows through it"));
    look.set_t_hover(t("Opaque under the mouse"));
    look.set_t_hover_desc(t("A see-through window turns fully opaque while the mouse is over it"));
    let hk = app.global::<Hotkeys>();
    hk.set_t_title(t("Hotkeys"));
    hk.set_t_desc(t("Click the field and press the keys, e.g. Ctrl+Alt+P. They work in any program while ProxyDock runs. Backspace clears, Esc cancels"));
    hk.set_t_app(t("Turn ProxyDock on or off"));
    hk.set_t_switch(t("Flip an IF switch"));
    hk.set_t_switch_desc(t("Turns the chosen IF block's switch on or off"));
    hk.set_t_group(t("Next member of a group"));
    hk.set_t_group_desc(t("The chosen hand-picked group uses its next member"));
    hk.set_t_none(t("Not set"));
    hk.set_t_press(t("Press the keys…"));
    hk.set_t_clear(t("Clear"));
    hk.set_t_no_switch(t("No IF block is in switch mode"));
    hk.set_t_no_group(t("No group picks its member by hand"));
    ui_lock::labels(app);
    app.set_t_opacity(tr("Opacity").into());
    app.set_t_pin(tr("Keep on top").into());
    app.set_t_unpin(tr("Stop keeping on top").into());
    bypass_labels(app);
    stats_labels(app);
    conn_labels(app);
    info_labels(app, &proxydock_core::i18n::current());
    let q = app.global::<Qr>();
    q.set_t_hint(tr("Scan it with the phone's camera or its app (WireGuard, v2rayNG, Shadowrocket...)").into());
    q.set_t_copy(tr("Copy").into());
    q.set_t_close(tr("Close").into());
    let u = app.global::<Upd>();
    u.set_t_check(tr("Check for updates").into());
    u.set_t_details(tr("Details").into());
    u.set_t_later(tr("Later").into());
    u.set_t_downloading(tr("Downloading the update").into());
    u.set_t_cancel(tr("Cancel").into());
    u.set_t_install_title(tr("Install the update?").into());
    u.set_t_fail_title(tr("The update did not go through").into());
    u.set_t_close(tr("Close").into());
    install_text(&u);

    u.set_t_install(tr("Install").into());
    app.set_t_latency(tr("Test latency").into());
    app.set_t_close(tr("Close").into());
    app.set_t_save(tr("Save").into());
    app.set_t_cancel(tr("Cancel").into());
    app.set_t_add_inbound(tr("Inbound").into());
    app.set_t_add_router(tr("Router").into());
    app.set_t_add_relay(tr("Pass-through").into());
    app.set_t_add_outbound(tr("Outbound").into());
    app.set_t_delete(tr("Delete").into());
    app.set_t_undo(tr("Undo").into());
    app.set_t_redo(tr("Redo").into());
    app.set_t_rename(tr("Rename").into());
    app.set_t_duplicate(tr("Duplicate").into());
    app.set_t_snippet_save(tr("Save as snippet").into());
    app.set_t_canvas(tr("Canvas").into());
    app.set_t_no_graph(tr("No proxies yet. Create one with 'New proxy'.").into());
    app.set_t_proxy(tr("Proxy").into());
    app.set_t_logs(tr("Logs").into());
    app.set_t_stop_all(tr("Stop all proxies").into());
    {
        let t = app.global::<CanvasText>();
        t.set_run(tr("Run").into());
        t.set_at_start(tr("At start").into());
        t.set_auto_restart(tr("Auto-restart").into());
        t.set_switched_on(tr("Switched on").into());
        t.set_switched_off(tr("Switched off").into());
        t.set_stop(tr("Stop").into());
        t.set_add_inbound(tr("Add inbound").into());
        t.set_add_outbound(tr("Add outbound").into());
        t.set_add_router(tr("Add router").into());
        t.set_from_link(tr("From a share link (clipboard)").into());
        t.set_snippets_title(tr("Snippets").into());
        t.set_snippets_none(tr("None saved yet: select blocks, then More options → Save as snippet").into());
        t.set_snippet_delete(tr("Delete a snippet").into());
    }
    {
        let r = app.global::<RuleTest>();
        r.set_t_title(tr("Test rules").into());
        r.set_t_card(tr("Card").into());
        r.set_t_host(tr("Site or address").into());
        r.set_t_port(tr("Port").into());
        r.set_t_process(tr("Program (optional)").into());
        r.set_t_source(tr("Client address (optional)").into());
        r.set_t_run(tr("Test").into());
        r.set_t_close(tr("Close").into());
        r.set_t_none(tr("No cards yet").into());
    }
    {
        let u = app.global::<UiText>();
        u.set_more(tr("More options").into());
        u.set_show(tr("Show").into());
        u.set_hide(tr("Hide").into());
        u.set_latest(tr("Go to the latest").into());
        u.set_no_logs(tr("No log lines yet").into());
        u.set_no_match(tr("Nothing matches").into());
        u.set_remove(tr("Remove").into());
        u.set_copy(tr("Copy").into());
        u.set_select_all(tr("Select all").into());
        u.set_show_way(tr("Show its way on the canvas").into());
        u.set_unapplied(tr("Apply or undo the changes first").into());
        u.set_unsaved(tr("This block has unsaved changes").into());
        u.set_unsaved_leave(tr("Save or cancel the changes first").into());
        u.set_vm_in_use(tr("Stop the cards that use this direct line first").into());
        u.set_backup(tr("Backup").into());
        u.set_backup_save(tr("Back up the settings").into());
        u.set_backup_save_desc(tr("Every block, card and setting in one file, to move to another PC or keep. The file holds the passwords as they are: keep it somewhere safe").into());
        u.set_backup_restore(tr("Restore from a backup").into());
        u.set_backup_restore_desc(tr("Replaces the blocks, cards and settings with the backup's (running cards restart as needed); Undo brings the blocks back").into());
        u.set_save_as(tr("Save as...").into());
        u.set_open_file(tr("Open...").into());
    }
    {
        let t = app.global::<CanvasText>();
        t.set_router(tr("Router (several rules)").into());
        t.set_if_block(tr("IF (one condition: then / else)").into());
        t.set_relay(tr("Pass-through (tidy up the wiring)").into());
        t.set_dns(tr("DNS (servers, rules and records for the cards that pass it)").into());
        t.set_wireless(tr("Wireless pair (linked without a wire)").into());
        t.set_fit(tr("Fit").into());
        app.set_t_note(tr("Note").into());
        app.set_t_add_note(tr("Add a note").into());
        app.set_t_import_config(tr("Import a Clash / sing-box config...").into());
        app.set_t_delete_note(tr("Delete the note").into());
        app.set_t_minimap(tr("Minimap").into());
        app.set_t_find_block(tr("Find a block (Ctrl+F)").into());
        t.set_latency(tr("Test latency").into());
        t.set_undo(tr("Undo").into());
        t.set_redo(tr("Redo").into());
        t.set_cut(tr("Disconnect all links").into());
        t.set_add_lane(tr("Add a lane").into());
        t.set_add_input(tr("Input").into());
        t.set_add_output(tr("Output").into());
        let st = app.global::<Settings>();
        st.set_t_theme_color(tr("Theme colour").into());
        st.set_t_system(tr("System").into());
        st.set_t_custom(tr("Custom").into());
        let pick = app.global::<Pick>();
        pick.set_t_cancel(tr("Cancel").into());
        pick.set_t_ok(tr("Apply").into());
        pick.set_t_wide(tr("Beyond sRGB: saved as an OKLCH colour (Display P3)").into());
        pick.set_t_unseen(tr("This monitor cannot show this colour exactly; it is drawn as the nearest one").into());
        t.set_duplicate(tr("Duplicate").into());
        t.set_delete(tr("Delete").into());
    }
    app.set_t_copy(tr("Copy address/link for clients").into());
    app.set_t_search(tr("Search").into());
    app.set_t_pc(tr("PC (system proxy)").into());
    app.set_t_pc_restore(tr("Restore previous").into());
    app.set_t_pc_off(tr("Off (default)").into());
    app.set_t_group(tr("Group blocks").into());
    app.set_t_ungroup(tr("Ungroup").into());
    app.set_t_collapse(tr("Collapse").into());
    app.set_t_expand(tr("Expand").into());
    app.set_t_colour(tr("Colour").into());
    app.set_palette_colors(ModelRc::new(VecModel::from(
        PALETTE.iter().map(|(h, _)| hex_color(h).unwrap()).collect::<Vec<_>>(),
    )));
    app.set_palette_names(ModelRc::new(VecModel::from(
        PALETTE.iter().map(|(_, n)| SharedString::from(tr(n))).collect::<Vec<_>>(),
    )));
    app.set_t_palette_custom(tr("Custom colour…").into());
    app.set_t_pick_title(tr("Choose programs").into());
    app.set_t_pick_chosen(tr("Programs for this rule").into());
    app.set_t_pick_running(tr("Running programs").into());
    app.set_t_pick_search(tr("Search running programs").into());
    app.set_t_pick_file(tr("Find a program...").into());
    app.set_t_pick_note(tr("A program's name matches it in any folder, and \"This file only\" that one file. It does not need to be running now.").into());
    app.set_t_pick_empty(tr("Pick from the running programs, or drop a program file or a shortcut here").into());
    app.set_t_pick_empty_admin(tr("Pick from the running programs, or find a program file").into());
    app.set_t_pick_add(tr("Add to this rule").into());
    app.set_t_pick_remove(tr("Remove from this rule").into());
    app.set_t_pick_stopped(tr("Not running now").into());
    app.set_t_pick_exact(tr("This file only").into());
    app.set_t_pick_exact_tip(tr("Match only the program at this path, not every program with this name").into());
    app.set_t_pick_drop(tr("Let go to add").into());
    app.set_t_pick_apply(tr("Apply").into());
    app.set_t_add(tr("Add").into());
    // (the level groups' names: in the language set by now)
    let levels: Vec<SharedString> = level_filters().into_iter().map(|(n, _)| SharedString::from(n)).collect();
    app.set_log_levels(ModelRc::new(VecModel::from(levels)));
    app.set_t_copy_log(tr("Copy").into());
    app.set_t_clear_log(tr("Clear").into());
    app.set_t_sec_inbound(tr("Inbound").into());
    app.set_t_sec_outbound(tr("Outbound").into());
    app.set_t_sec_routers(tr("Routers").into());
    app.set_t_no_outbound(tr("No outbound blocks.").into());
    app.set_t_new_proxy(tr("New proxy").into());
    app.set_t_new_outbound(tr("New outbound").into());
    app.set_t_empty(tr("No proxies yet. Create one with 'New proxy'.").into());
}

/// macOS: the title bar made transparent with the window's content under it, so the app's own bar (the app, the
/// page, its buttons) sits beside the window buttons as on Windows 11 (PROXYDOCK_NATIVE_CAPTION: the usual bar)
fn mac_merged_bar() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("PROXYDOCK_NATIVE_CAPTION").is_none()
}

fn mac_title_bar(b: slint::BackendSelector) -> slint::BackendSelector {
    #[cfg(target_os = "macos")]
    if mac_merged_bar() {
        return b.with_winit_window_attributes_hook(|a| {
            use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
            a.with_titlebar_transparent(true).with_fullsize_content_view(true).with_title_hidden(true)
        });
    }
    b
}

/// PROXYDOCK_PANEL="x y": this process is the tray's status panel, opened by a click on the icon at x, y (physical
/// pixels)
fn panel_anchor() -> Option<(i32, i32)> {
    let v = std::env::var("PROXYDOCK_PANEL").ok()?;
    let mut it = v.split_whitespace();
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// the panel's size in logical pixels (as in app.slint `Panel`)
const PANEL_SIZE: (f64, f64) = (360.0, 600.0);

/// Where the panel goes: by the clicked icon, inside the work area of its display (the taskbar at the bottom, top
/// or a side), a gap from its edges
fn panel_place(at: (i32, i32), size: (i32, i32)) -> (i32, i32) {
    let (w, h) = size;
    #[cfg(windows)]
    let (left, top, right, bottom) = unsafe {
        use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*};
        let mon = MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return (at.0 - w / 2, at.1 - h);
        }
        (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom)
    };
    #[cfg(not(windows))]
    let (left, top, right, bottom) = (0, 0, at.0 + w, at.1 + h);
    let gap = (12.0 * (w as f64 / PANEL_SIZE.0)).round() as i32;
    let x = if at.0 >= right {
        right - w - gap // the taskbar on the right
    } else if at.0 < left {
        left + gap
    } else {
        (at.0 - w / 2).clamp(left + gap, (right - w - gap).max(left + gap))
    };
    let y = if at.1 >= bottom {
        bottom - h - gap
    } else if at.1 < top {
        top + gap
    } else {
        (at.1 - h / 2).clamp(top + gap, (bottom - h - gap).max(top + gap))
    };
    (x, y)
}

/// The panel's window as winit makes it: no taskbar button, by the icon, its size in physical pixels
fn panel_window(b: slint::BackendSelector, at: (i32, i32)) -> slint::BackendSelector {
    let scale = std::env::var("SLINT_SCALE_FACTOR").ok().and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.0);
    let size = ((PANEL_SIZE.0 * scale).round() as i32, (PANEL_SIZE.1 * scale).round() as i32);
    let (x, y) = panel_place(at, size);
    b.with_winit_window_attributes_hook(move |a| {
        #[cfg(windows)]
        let a = {
            use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
            a.with_skip_taskbar(true)
        };
        a.with_position(slint::winit_030::winit::dpi::PhysicalPosition::new(x, y))
            .with_resizable(false)
            .with_visible(true)
    })
}

thread_local! {
    /// the panel's last minute: (up, down) bytes per second
    static PANEL_HIST: std::cell::RefCell<std::collections::VecDeque<(f64, f64)>> = Default::default();
}

/// the panel's state from the core (ev "panel", and the hello's)
fn panel_show(p: &Panel, v: &Value) {
    p.set_locked(v["locked"] == json!(true));
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let on = v["app_on"] != json!(false);
    p.set_on(on);
    let (running, errors, total) = (n("running"), n("errors"), n("total"));
    let mut status = tr("{running} of {total} proxies running")
        .replace("{running}", &running.to_string())
        .replace("{total}", &total.to_string());
    if errors > 0 {
        status += &format!(" · {}", tr("{n} with errors").replace("{n}", &errors.to_string()));
    }
    p.set_status(status.into());
    p.set_has_errors(errors > 0);
    let (up, down) = (v["up"].as_f64().unwrap_or(0.0), v["down"].as_f64().unwrap_or(0.0));
    p.set_down_rate(format!("{}/s", fmt_size(down)).into());
    p.set_up_rate(format!("{}/s", fmt_size(up)).into());
    p.set_conns(format!("{} · TCP {} · UDP {}", tr("Connections"), n("tcp"), n("udp")).into());
    let switches: Vec<PanelSwitch> = v["switches"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| PanelSwitch {
            id: s["id"].as_str().unwrap_or("").into(),
            name: s["name"].as_str().unwrap_or("").into(),
            on: s["on"] == json!(true),
        })
        .collect();
    p.set_switches(ModelRc::new(VecModel::from(switches)));
    let mut picks: Vec<PanelPick> = vec![];
    for g in v["groups"].as_array().into_iter().flatten() {
        let gid: SharedString = g["id"].as_str().unwrap_or("").into();
        picks.push(PanelPick {
            header: true,
            group: gid.clone(),
            id: SharedString::new(),
            name: g["name"].as_str().unwrap_or("").into(),
            current: false,
        });
        for m in g["members"].as_array().into_iter().flatten() {
            let id = m["id"].as_str().unwrap_or("");
            picks.push(PanelPick {
                header: false,
                group: gid.clone(),
                id: id.into(),
                name: m["name"].as_str().unwrap_or("").into(),
                current: g["current"].as_str() == Some(id),
            });
        }
    }
    p.set_picks(ModelRc::new(VecModel::from(picks)));
}

/// the last minute's lines (download filled, upload as a line) on one scale
fn panel_chart(p: &Panel) {
    PANEL_HIST.with(|h| {
        let h = h.borrow();
        let ups: Vec<f64> = h.iter().map(|x| x.0).collect();
        let downs: Vec<f64> = h.iter().map(|x| x.1).collect();
        let top = nice_top(ups.iter().chain(&downs).copied().fold(1024.0, f64::max));
        // (the points are spread over the whole minute even before it is full: the newest on the right)
        let pad = |v: Vec<f64>| -> Vec<f64> {
            let mut out = vec![0.0; panel_points().saturating_sub(v.len())];
            out.extend(v);
            out
        };
        let (dl, da) = chart_path(&pad(downs), top, 300.0, 60.0);
        let (ul, _) = chart_path(&pad(ups), top, 300.0, 60.0);
        p.set_down_line(dl.into());
        p.set_down_area(da.into());
        p.set_up_line(ul.into());
        p.set_chart_top(axis_rate(top).into());
    });
}

/// seconds the panel's graph shows
fn panel_points() -> usize {
    proxydock::controller::STAT_POINTS
}

fn panel_labels(p: &Panel) {
    let t = |s: &str| SharedString::from(tr(s));
    p.set_t_on(t("ProxyDock is on"));
    p.set_t_locked(t("ProxyDock is locked"));
    p.set_t_unlock(t("Unlock"));
    p.set_t_off(t("ProxyDock is off"));
    p.set_t_open(t("Open ProxyDock"));
    p.set_t_settings(t("Settings"));
    p.set_t_down(t("Download"));
    p.set_t_up(t("Upload"));
    p.set_t_minute(t("Last 60 seconds"));
    p.set_t_tabs(ModelRc::new(VecModel::from(vec![t("Switches"), t("Groups")])));
    p.set_t_no_switch(t("No switch yet: an IF block set as a switch shows up here"));
    p.set_t_no_group(t("No group yet: a group that picks its member by hand shows up here"));
    ui_lock::labels(p);
}

/// the panel takes the focus back (after Windows Hello, a key or a dialog had it: it closes when it loses it)
fn panel_refocus(p: &Panel) {
    use slint::winit_030::WinitWindowAccessor;
    p.window().with_winit_window(|w| w.focus_window());
}

/// the theme, the colours, the text size and the font from the settings
fn panel_settings(p: &Panel, v: &Value) {
    let vals = &v["values"];
    p.set_theme(vals["theme"].as_i64().unwrap_or(0) as i32);
    set_theme_roles(&p.global::<M3>(), vals["theme_color"].as_str().unwrap_or(""));
    let size = proxydock_core::config::TEXT_SIZES
        .get(vals["text_size"].as_i64().unwrap_or(0).max(0) as usize)
        .copied()
        .unwrap_or(115);
    p.global::<Type>().set_scale(size as f32 / 115.0);
    let font = vals["ui_font"].as_str().unwrap_or("");
    let code = proxydock_core::i18n::current();
    p.set_ui_font(if font.is_empty() { lang_font(&code).into() } else { font.into() });
}

/// The tray's status panel: a small window by the icon (ProxyDock's switch, the rates, the switch blocks and the
/// groups). It ends when it loses the focus, on Esc, or when it opens the window.
fn run_panel(writer: Arc<Mutex<TcpStream>>, stream: TcpStream) -> Result<(), slint::PlatformError> {
    let p = Panel::new()?;
    let send = move |v: Value| {
        let _ = ipc::send(&mut writer.lock().unwrap(), &v);
    };
    let s = send.clone();
    p.on_power(move |on| s(json!({"cmd": "home_power", "on": on})));
    let s = send.clone();
    p.on_set_switch(move |id, on| s(json!({"cmd": "set_switch", "id": id.as_str(), "on": on})));
    let s = send.clone();
    p.on_pick(move |g, m| s(json!({"cmd": "select_member", "group": g.as_str(), "member": m.as_str()})));
    ui_lock::panel_callbacks(&p, send.clone());
    p.on_open(move |page| {
        // (the panel has the foreground: the window it opens may take it)
        proxydock::front::allow_any();
        send(json!({"cmd": "open_window", "page": page}));
        let _ = slint::quit_event_loop();
    });
    p.on_dismiss(|| {
        let _ = slint::quit_event_loop();
    });
    {
        // the arrows a control leaves: Tab / Shift+Tab (as in the window)
        let weak = p.as_weak();
        p.global::<Keys>().on_move(move |d| {
            let weak = weak.clone();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                let Some(p) = weak.upgrade() else { return };
                let key: SharedString =
                    if d > 0 { slint::platform::Key::Tab } else { slint::platform::Key::Backtab }.into();
                p.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: key.clone() });
                p.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: key });
            });
        });
    }
    {
        // away once another window takes the focus (it had it first: the tray let it take it)
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
        // (not while it waits for Windows Hello, a key, the phone or a file dialog: they take the focus)
        let had = std::cell::Cell::new(false);
        let weak = p.as_weak();
        p.window().on_winit_window_event(move |_, e| {
            if let WindowEvent::Focused(f) = e {
                let busy = weak.upgrade().is_some_and(|p| p.global::<AppLock>().get_busy());
                if *f {
                    had.set(true);
                } else if had.get() && !busy {
                    let _ = slint::quit_event_loop();
                }
            }
            EventResult::Propagate
        });
    }
    panel_labels(&p);
    // the core's events
    let weak = p.as_weak();
    std::thread::spawn(move || {
        for v in ipc::messages(stream) {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(p) = weak.upgrade() else { return };
                match v["ev"].as_str().unwrap_or("") {
                    "hello" => {
                        proxydock_core::i18n::apply(&v);
                        panel_labels(&p);
                        panel_settings(&p, &v["settings"]);
                        PANEL_HIST.with(|h| {
                            *h.borrow_mut() = v["history"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|x| (x[0].as_f64().unwrap_or(0.0), x[1].as_f64().unwrap_or(0.0)))
                                .collect();
                        });
                        ui_lock::show(&p, &v["lock"]);
                        panel_show(&p, &v["state"]);
                        panel_chart(&p);
                    }
                    // the tray's unlock: the ways, the second step, a refusal
                    "lock" | "lock_otp" | "lock_error" => {
                        ui_lock::event(&p, &v);
                        panel_refocus(&p);
                    }
                    "panel" => {
                        let st = &v["state"];
                        PANEL_HIST.with(|h| {
                            let mut h = h.borrow_mut();
                            h.push_back((st["up"].as_f64().unwrap_or(0.0), st["down"].as_f64().unwrap_or(0.0)));
                            while h.len() > panel_points() {
                                h.pop_front();
                            }
                        });
                        panel_show(&p, st);
                        panel_chart(&p);
                    }
                    "settings" => panel_settings(&p, &v["settings"]),
                    "language" => {
                        proxydock_core::i18n::apply(&v);
                        panel_labels(&p);
                    }
                    "close_window" => {
                        let _ = slint::quit_event_loop();
                    }
                    _ => {}
                }
            });
        }
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    });
    p.show()?;
    panel_corners(&p);
    slint::run_event_loop()?;
    let _ = p.hide();
    Ok(())
}

/// Windows 11: the panel's corners rounded and its border drawn by the system, as for its own flyouts
fn panel_corners(p: &Panel) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::{Graphics::Dwm::DwmSetWindowAttribute, UI::WindowsAndMessaging::SetForegroundWindow};
        let slint_handle = p.window().window_handle();
        let Ok(handle) = slint_handle.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as *mut core::ffi::c_void;
        let round: u32 = 2; // DWMWCP_ROUND
        unsafe {
            DwmSetWindowAttribute(hwnd, 33, &round as *const u32 as *const _, 4); // WINDOW_CORNER_PREFERENCE
            SetForegroundWindow(hwnd);
        }
    }
    let _ = p;
}

fn main() -> Result<(), slint::PlatformError> {
    // Slint draws its own context menus
    unsafe { std::env::set_var("SLINT_NO_MUDA", "1") };
    // Skia on the GPU: the CPU renderer redraws every pixel of the canvas on each pan or zoom, which gets slow
    // on large windows (measured: 59 ms a frame at 1900x1100). The CPU renderer stays as the fallback.
    let panel = panel_anchor();
    let hooks = |b: slint::BackendSelector| match panel {
        Some(at) => panel_window(b, at),
        None => mac_title_bar(b),
    };
    if std::env::var_os("SLINT_BACKEND").is_none() {
        let gpu =
            hooks(slint::BackendSelector::new()).backend_name("winit".into()).renderer_name("skia".into()).select();
        if gpu.is_err() {
            let _ = hooks(slint::BackendSelector::new())
                .backend_name("winit".into())
                .renderer_name("software".into())
                .select();
        }
    }
    let Some((port, token)) = std::env::var(ipc::ENV).ok().and_then(|v| {
        let mut it = v.split_whitespace();
        Some((it.next()?.parse::<u16>().ok()?, it.next()?.to_string()))
    }) else {
        eprintln!("proxydock-ui is started by proxydock.exe");
        std::process::exit(2);
    };
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    ipc::send(&mut stream, &json!({"cmd": "hello", "token": token, "panel": panel.is_some()}))
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    let writer = Arc::new(Mutex::new(stream.try_clone().map_err(|e| slint::PlatformError::Other(e.to_string()))?));
    if panel.is_some() {
        return run_panel(writer, stream);
    }

    let app = App::new()?;
    app.set_app_zoom(app_zoom());
    FONTS.with(|f| {
        let (ui, mono) = system_fonts();
        let mut f = f.borrow_mut();
        f.ui = ui;
        f.mono = mono;
    });
    let models = Rc::new(Models {
        cards: Rc::new(VecModel::default()),
        logs: Rc::new(VecModel::default()),
        nodes: Rc::new(VecModel::default()),
        links: Rc::new(VecModel::default()),
        link_meta: Default::default(),
        keys: Default::default(),
        rates: Default::default(),
        menus: Default::default(),
        out_rows: Rc::new(VecModel::default()),
        router_rows: Rc::new(VecModel::default()),
        home_switches: Rc::new(VecModel::default()),
        groups: Rc::new(VecModel::default()),
    });
    app.set_groups(ModelRc::from(models.groups.clone()));
    app.set_cards(ModelRc::from(models.cards.clone()));
    {
        // the log page shows the lines its filters let through
        let view: Box<dyn Fn(&LogRow) -> bool> = Box::new(log_shown);
        let filtered = Rc::new(slint::FilterModel::new(ModelRc::from(models.logs.clone()), view));
        app.set_logs(ModelRc::from(filtered.clone()));
        LOG_VIEW.with(|v| *v.borrow_mut() = Some(filtered));
    }
    app.set_nodes(ModelRc::from(models.nodes.clone()));
    let send = {
        let w = writer.clone();
        move |v: Value| {
            let _ = ipc::send(&mut w.lock().unwrap(), &v);
        }
    };
    {
        let send = send.clone();
        CORE_SEND.with(|c| *c.borrow_mut() = Some(Rc::new(send)));
    }
    let key_of = {
        let models = models.clone();
        move |node: i32| models.keys.borrow().get((node - 1).max(0) as usize).cloned().unwrap_or_default()
    };
    app.set_links(ModelRc::from(models.links.clone()));
    app.set_out_rows(ModelRc::from(models.out_rows.clone()));
    app.set_router_rows(ModelRc::from(models.router_rows.clone()));
    app.global::<Home>().set_switches(ModelRc::from(models.home_switches.clone()));
    {
        // the log's selection: a press (Shift: a range, Ctrl: one more or less), a drag, the keys
        let (logs, weak) = (models.logs.clone(), app.as_weak());
        app.on_log_press(move |i, shift, ctrl| {
            let Some(a) = weak.upgrade() else { return };
            log_select(&a, &logs, |s, rows| {
                let Some(r) = rows.get(i.max(0) as usize) else { return };
                if shift {
                    log_range(s, rows, i as usize);
                } else if ctrl {
                    if !s.set.remove(&r.seq) {
                        s.set.insert(r.seq);
                    }
                    s.anchor = Some(r.seq);
                    s.cursor = Some(r.seq);
                } else {
                    s.set = [r.seq].into();
                    s.anchor = Some(r.seq);
                    s.cursor = Some(r.seq);
                }
            });
        });
        let (logs, weak) = (models.logs.clone(), app.as_weak());
        app.on_log_drag(move |i| {
            let Some(a) = weak.upgrade() else { return };
            log_select(&a, &logs, |s, rows| {
                if !rows.is_empty() {
                    log_range(s, rows, (i.max(0) as usize).min(rows.len() - 1));
                }
            });
        });
        let (logs, weak) = (models.logs.clone(), app.as_weak());
        app.on_log_key(move |key, shift, page| {
            let Some(a) = weak.upgrade() else { return };
            if key == "copy" {
                copy_logs(&a);
                return;
            }
            log_select(&a, &logs, |s, rows| {
                if key == "none" {
                    *s = LogSel::default();
                    return;
                }
                if rows.is_empty() {
                    return;
                }
                let last = rows.len() - 1;
                if key == "all" {
                    s.set = rows.iter().map(|r| r.seq).collect();
                    s.anchor = Some(rows[0].seq);
                    return;
                }
                let at = s.cursor.and_then(|c| rows.iter().position(|r| r.seq == c));
                let page = page.max(1) as usize;
                let to = match (key.as_str(), at) {
                    ("home", _) => 0,
                    ("end", _) => last,
                    // (nothing chosen yet: up starts at the newest line, down at the oldest)
                    ("up", None) | ("pageup", None) => last,
                    ("down", None) | ("pagedown", None) => 0,
                    ("up", Some(c)) => c.saturating_sub(1),
                    ("down", Some(c)) => (c + 1).min(last),
                    ("pageup", Some(c)) => c.saturating_sub(page),
                    ("pagedown", Some(c)) => (c + page).min(last),
                    _ => return,
                };
                if shift {
                    log_range(s, rows, to);
                } else {
                    s.set = [rows[to].seq].into();
                    s.anchor = Some(rows[to].seq);
                    s.cursor = Some(rows[to].seq);
                }
            });
        });
        // a line's right-click menu: on the selection when the line is in it, else on the line alone
        let (logs, weak, send) = (models.logs.clone(), app.as_weak(), send.clone());
        app.on_log_menu(move |action, i| {
            let Some(a) = weak.upgrade() else { return };
            let Some(r) = log_view_rows().get(i.max(0) as usize).cloned() else { return };
            match action.as_str() {
                // ask the core which way the connection went (its links light up on the canvas)
                "route" => send(json!({"cmd": "route_of", "id": r.card.as_str(), "message": r.message.as_str()})),
                "all" => a.invoke_log_key("all".into(), false, 0),
                _ => {
                    if !r.selected {
                        log_select(&a, &logs, |s, _| {
                            s.set = [r.seq].into();
                            s.anchor = Some(r.seq);
                            s.cursor = Some(r.seq);
                        });
                    }
                    copy_logs(&a);
                }
            }
        });
    }
    // canvas: moving and selecting blocks (a move is saved by the core when the drag ends)
    {
        let nodes = models.nodes.clone();
        let links = models.links.clone();
        let setup = NodeEditorSetup::with_drag_commit({
            let (nodes, send, key_of, groups) = (nodes.clone(), send.clone(), key_of.clone(), models.groups.clone());
            move |dragged, dx, dy| {
                let before: Vec<(f32, f32)> = nodes.iter().map(|n| (n.x, n.y)).collect();
                GroupLogic::commit_drag(&*nodes, &*groups, dragged, dx, dy);
                // a collapsed group's stand-in carries its (hidden) members
                let carried: Vec<i32> = nodes
                    .iter()
                    .enumerate()
                    .filter(|(i, n)| n.kind == 5 && before.get(*i) != Some(&(n.x, n.y)))
                    .map(|(_, n)| n.id)
                    .collect();
                for sid in carried {
                    let key = key_of(sid);
                    let members = GROUPS.with(|g| {
                        g.borrow()
                            .iter()
                            .find(|x| format!("group:{}", x.0) == key)
                            .map(|x| x.1.clone())
                            .unwrap_or_default()
                    });
                    for i in 0..nodes.row_count() {
                        let Some(mut n) = nodes.row_data(i) else { continue };
                        if members.contains(&n.id) && before.get(i) == Some(&(n.x, n.y)) {
                            n.x += dx;
                            n.y += dy;
                            nodes.set_row_data(i, n);
                        }
                    }
                }
                let moved: Vec<Value> = nodes
                    .iter()
                    .enumerate()
                    .filter(|(i, n)| n.kind != 5 && before.get(*i) != Some(&(n.x, n.y)))
                    .map(|(_, n)| json!({"key": key_of(n.id), "x": n.x, "y": n.y}))
                    .collect();
                if !moved.is_empty() {
                    send(json!({"cmd": "move", "blocks": moved}));
                }
                // a single block dropped onto another group's box joins that group
                if let Dragged::Node(id) = dragged {
                    let selected = nodes.iter().filter(|n| n.selected).count();
                    if let Some(n) = nodes.iter().find(|n| n.id == id && n.kind < 5).filter(|_| selected <= 1) {
                        let (w, h) = SIZES.with(|s| s.borrow().get(&n.id).copied().unwrap_or((260.0, 120.0)));
                        if let Some(g) = drop_group(&groups, n.group_id, (n.x, n.y, w, h)) {
                            send(json!({"cmd": "group_add", "id": group_key(g.id), "key": key_of(n.id)}));
                        }
                    }
                }
            }
        });
        let controller = setup.controller().clone();
        EDITOR_CTRL.with(|c| *c.borrow_mut() = Some((*controller).clone()));
        {
            // fit: every block in view, from the rectangles the editor measured
            let (controller, weak) = (controller.clone(), app.as_weak());
            // notes: a move or delete now, typing after a pause
            let send_n = send.clone();
            app.on_note_op(move |op, id, text, x, y| {
                if op == "text" {
                    NOTE_TEXT.with(|t| *t.borrow_mut() = Some((id.to_string(), text.to_string())));
                    let send_n = send_n.clone();
                    NOTE_TIMER.with(|t| {
                        t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(600), move || {
                            if let Some((id, text)) = NOTE_TEXT.with(|t| t.borrow_mut().take()) {
                                send_n(json!({"cmd": "note", "op": "text", "id": id, "text": text}));
                            }
                        })
                    });
                    return;
                }
                send_n(json!({"cmd": "note", "op": op.as_str(), "id": id.as_str(), "x": x, "y": y}));
            });
            let rects_of = {
                let controller = controller.clone();
                move || -> HashMap<i32, (f32, f32, f32, f32)> {
                    controller
                        .cache()
                        .borrow()
                        .node_rects
                        .iter()
                        .map(|(id, r)| {
                            use slint_node_editor::NodeGeometry;
                            (*id, r.rect())
                        })
                        .collect()
                }
            };
            let (models_s, weak_s, rects_s) = (models.clone(), app.as_weak(), rects_of.clone());
            app.on_search(move |what| {
                if let Some(a) = weak_s.upgrade() {
                    canvas_search(&a, &models_s, &rects_s(), what.as_str());
                }
            });
            let (models_m, weak_m, send_m) = (models.clone(), app.as_weak(), send.clone());
            app.on_minimap_toggled(move |on| {
                send_m(json!({"cmd": "canvas_minimap", "on": on}));
                if let Some(a) = weak_m.upgrade() {
                    minimap_update(&a, &models_m, &rects_of());
                }
            });
            // the minimap follows the blocks (twice a second while the canvas shows)
            let (models_t, weak_t, controller_t) = (models.clone(), app.as_weak(), controller.clone());
            let mini_timer = slint::Timer::default();
            mini_timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), move || {
                let Some(a) = weak_t.upgrade() else { return };
                if a.get_page() != 0 || !a.get_minimap() {
                    return;
                }
                let rects: HashMap<i32, (f32, f32, f32, f32)> = controller_t
                    .cache()
                    .borrow()
                    .node_rects
                    .iter()
                    .map(|(id, r)| {
                        use slint_node_editor::NodeGeometry;
                        (*id, r.rect())
                    })
                    .collect();
                minimap_update(&a, &models_t, &rects);
            });
            std::mem::forget(mini_timer);
            app.on_canvas_fit(move || {
                let Some(a) = weak.upgrade() else { return };
                let rects: Vec<(f32, f32, f32, f32)> = controller
                    .cache()
                    .borrow()
                    .node_rects
                    .values()
                    .map(|r| {
                        use slint_node_editor::NodeGeometry;
                        r.rect()
                    })
                    .collect();
                fit_canvas(&a, &rects);
            });
        }
        {
            // a selected wireless pair: focus on it
            let (controller, weak, models) = (controller.clone(), app.as_weak(), models.clone());
            let (send_s, key_of_s) = (send.clone(), key_of.clone());
            let t = slint::Timer::default();
            t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(150), move || {
                let Some(a) = weak.upgrade() else { return };
                if a.get_page() != 0 {
                    return;
                }
                let rects: HashMap<i32, (f32, f32, f32, f32)> = controller
                    .cache()
                    .borrow()
                    .node_rects
                    .iter()
                    .map(|(id, r)| {
                        use slint_node_editor::NodeGeometry;
                        (*id, r.rect())
                    })
                    .collect();
                pair_focus(&a, &models, &rects);
                mix_dots(&a, &models, &rects);
                groups_follow(&a, &models, &rects);
                if raise_selection(&models) {
                    apply_z(&models);
                }
                settle_groups(&models, &rects, &|v| send_s(v), &|id| key_of_s(id));
            });
            std::mem::forget(t);
        }
        {
            // a block dragged over a group: the drop preview, 30 times a second while dragging
            let (weak, models) = (app.as_weak(), models.clone());
            let t = slint::Timer::default();
            t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(33), move || {
                if let Some(a) = weak.upgrade()
                    && a.get_page() == 0
                    && (a.global::<DragState>().get_is_dragging() || a.get_drop_show())
                {
                    drop_preview(&a, &models);
                }
            });
            std::mem::forget(t);
        }
        {
            // the arrow keys, over the rectangles the editor measured
            let (controller, weak, models) = (controller.clone(), app.as_weak(), models.clone());
            app.on_canvas_nav(move |dir| {
                let Some(a) = weak.upgrade() else { return };
                let rects: HashMap<i32, (f32, f32, f32, f32)> = controller
                    .cache()
                    .borrow()
                    .node_rects
                    .iter()
                    .map(|(id, r)| {
                        use slint_node_editor::NodeGeometry;
                        (*id, r.rect())
                    })
                    .collect();
                canvas_nav(&a, &models, &rects, dir.as_str());
            });
        }
        {
            // the links' curves, for the moving dots
            let controller = controller.clone();
            CURVE.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |a, b| {
                    controller.cache().borrow().link_curve_world(a, b, controller.bezier_offset())
                }));
            });
        }
        wire_node_editor!(app, setup);
        let groups = models.groups.clone();
        wire_selection!(app, setup, nodes, links, groups);
        {
            // groups: which move with a drag, which hide their members; the sheet's toggle goes to the core
            let computations = app.global::<NodeEditorComputations>();
            let g1 = groups.clone();
            computations.on_group_in_drag(move |gid, node, group| {
                GroupLogic::group_moves(&*g1, gid, Dragged::from_ids(node, group))
            });
            let g2 = groups.clone();
            computations.on_group_collapsed(move |gid, _| GroupLogic::is_collapsed(&*g2, gid));
            let send_c = send.clone();
            app.global::<NodeEditorEvents>().on_group_collapse_requested(move |gid, collapsed| {
                send_c(json!({"cmd": "group_collapse", "id": group_key(gid), "collapsed": collapsed}));
            });
            // (the header's port buttons and the sheet's menu get their text in `labels`)
            let weak_m = app.as_weak();
            app.global::<NodeEditorEvents>().on_group_menu_requested(move |gid, i| {
                let Some(a) = weak_m.upgrade() else { return };
                if let Some(l) = group_menu(false).row_data(i as usize) {
                    group_menu_action(&a, gid, &l.action);
                }
            });
            let (send_p, g3, models_p, key_of_p) = (send.clone(), groups.clone(), models.clone(), key_of.clone());
            app.global::<NodeEditorEvents>().on_group_action_requested(move |gid, i| {
                let Some(row) = g3.iter().find(|g| g.id == gid) else { return };
                let side = if i == 0 { "in" } else { "out" };
                let size = |id: i32| SIZES.with(|s| s.borrow().get(&id).copied().unwrap_or((180.0, 46.0)));
                // a new port goes under the ports already on that side; the first input port takes the blocks'
                // place on the left (they move right), the first output port goes right of the blocks
                let nodes: Vec<NodeData> = models_p.nodes.iter().collect();
                let same: Vec<&NodeData> =
                    nodes.iter().filter(|n| n.kind == 6 && n.group_id == gid && n.detail == side).collect();
                let (x, y) = if let Some(last) =
                    same.iter().max_by(|a, b| (a.y + size(a.id).1).total_cmp(&(b.y + size(b.id).1)))
                {
                    (last.x, last.y + size(last.id).1 + 12.0)
                } else if side == "in" {
                    let members: Vec<&NodeData> = nodes.iter().filter(|n| n.group_id == gid && n.kind != 6).collect();
                    let moved: Vec<Value> =
                        members.iter().map(|n| json!({"key": key_of_p(n.id), "x": n.x + 220.0, "y": n.y})).collect();
                    if !moved.is_empty() {
                        send_p(json!({"cmd": "move", "blocks": moved}));
                    }
                    (row.x + GROUP_PAD, row.y + GROUP_HEAD + GROUP_PAD)
                } else {
                    (row.x + row.width - GROUP_PAD + 40.0, row.y + GROUP_HEAD + GROUP_PAD)
                };
                send_p(json!({"cmd": "group_port_add", "id": group_key(gid), "side": side, "x": x, "y": y}));
                SETTLE_AT.with(|t| t.set(Some(std::time::Instant::now())));
            });
            let (send_r, weak_r) = (send.clone(), app.as_weak());
            let _ = send_r;
            app.global::<NodeEditorEvents>().on_group_double_clicked(move |gid| {
                if let Some(a) = weak_r.upgrade() {
                    a.set_group_sel(gid);
                    a.invoke_group_rename();
                }
            });
        }
        app.on_compute_link_at({
            let links = links.clone();
            let controller = controller.clone();
            move |x, y| {
                let rows = (0..links.row_count()).filter_map(|i| {
                    let l = links.row_data(i)?;
                    Some((l.id, l.start_pin_id, l.end_pin_id))
                });
                controller.cache().borrow().find_bezier_link_at_world(
                    x,
                    y,
                    rows,
                    controller.screen_distance_to_world(8.0),
                    50.0,
                    20,
                )
            }
        });
        // a link dragged between two pins: the core decides (and answers with the new canvas or a reason)
        {
            let (send, key_of) = (send.clone(), key_of.clone());
            // (a stand-in block's pin: the member pin it stands for)
            let link_cmd = move |cmd: &str, out: i32, inp: i32| {
                let (out, inp) = (real_pin(out), real_pin(inp));
                json!({"cmd": cmd, "from": key_of(out / 64), "out": (out % 64) / 2, "to": key_of(inp / 64), "in": (inp % 64) / 2})
            };
            // a link picked up at its input end: shown again where it was (dropped back, or nowhere useful)
            let put_back = {
                let links = links.clone();
                move || {
                    if let Some((_, _, row, color)) = GRAB.take()
                        && let Some(mut l) = links.row_data(row)
                    {
                        l.color = color;
                        links.set_row_data(row, l);
                    }
                }
            };
            // pressing an input pin that has a link picks that link up there: it hangs from its source pin and
            // follows the mouse until dropped on another input (moved), on nothing (removed) or back (kept)
            let (links_g, ctl_g, weak_g) = (links.clone(), controller.clone(), app.as_weak());
            app.global::<NodeEditorInternalCallbacks>().on_grab_input_link(move |pin| {
                let none = PinGrab { pin: 0, x: 0.0, y: 0.0 };
                let Some(app) = weak_g.upgrade() else { return none };
                let Some(row) =
                    (0..links_g.row_count()).rev().find(|&i| links_g.row_data(i).is_some_and(|l| l.end_pin_id == pin))
                else {
                    return none;
                };
                let mut l = links_g.row_data(row).unwrap();
                let cache = ctl_g.cache();
                let Some(p) = cache.borrow().get_absolute_pins().find(|p| p.id == l.start_pin_id) else { return none };
                let z = app.get_canvas_zoom();
                GRAB.set(Some((l.start_pin_id, pin, row, l.color)));
                let start = l.start_pin_id;
                l.color = Color::from_argb_u8(0, 0, 0, 0);
                links_g.set_row_data(row, l);
                PinGrab { pin: start, x: p.x * z + app.get_canvas_pan_x(), y: p.y * z + app.get_canvas_pan_y() }
            });
            // a link dragged by its line (when several links meet at one pin, the one under the mouse): picked up by
            // the end nearer the press. Near its input: it hangs from its source pin and its input end follows the
            // mouse; near its source: it hangs from its input pin and its source end follows, to another output
            let (links_l, ctl_l, weak_l) = (links.clone(), controller.clone(), app.as_weak());
            app.global::<NodeEditorInternalCallbacks>().on_grab_link(move |id, px, py| {
                let none = PinGrab { pin: 0, x: 0.0, y: 0.0 };
                let Some(app) = weak_l.upgrade() else { return none };
                let Some(row) = (0..links_l.row_count()).find(|&i| links_l.row_data(i).is_some_and(|l| l.id == id))
                else {
                    return none;
                };
                let mut l = links_l.row_data(row).unwrap();
                let cache = ctl_l.cache();
                let (z, pan_x, pan_y) = (app.get_canvas_zoom(), app.get_canvas_pan_x(), app.get_canvas_pan_y());
                let at = |pin: i32| {
                    cache.borrow().get_absolute_pins().find(|p| p.id == pin).map(|p| (p.x * z + pan_x, p.y * z + pan_y))
                };
                let (Some(from), Some(to)) = (at(l.start_pin_id), at(l.end_pin_id)) else { return none };
                let dist = |(x, y): (f32, f32)| (x - px).hypot(y - py);
                // the end that stays put
                let (anchor, (x, y)) = if dist(from) <= dist(to) { (l.end_pin_id, to) } else { (l.start_pin_id, from) };
                GRAB.set(Some((l.start_pin_id, l.end_pin_id, row, l.color)));
                l.color = Color::from_argb_u8(0, 0, 0, 0);
                links_l.set_row_data(row, l);
                PinGrab { pin: anchor, x, y }
            });
            let (send_r, cmd_r, back_r) = (send.clone(), link_cmd.clone(), put_back.clone());
            app.on_link_requested(move |a, b| {
                let grabbed = GRAB.get();
                let (out, inp) = if a % 2 == 1 && b % 2 == 0 {
                    (a, b)
                } else if b % 2 == 1 && a % 2 == 0 {
                    (b, a)
                } else {
                    (0, 0)
                };
                if out == 0 || out / 64 == inp / 64 || grabbed.is_some_and(|(o, i, ..)| (o, i) == (out, inp)) {
                    back_r();
                    return;
                }
                if let Some((o, i, ..)) = grabbed {
                    GRAB.set(None);
                    send_r(cmd_r("disconnect", o, i));
                }
                send_r(cmd_r("connect", out, inp));
            });
            let (send_d, cmd_d) = (send.clone(), link_cmd.clone());
            app.on_link_dropped(move |_, _, _| {
                if let Some((o, i, ..)) = GRAB.take() {
                    send_d(cmd_d("disconnect", o, i));
                }
            });
            app.on_link_cancelled(put_back);
        }
    }
    if let Ok(p) = std::env::var("PROXYDOCK_PAGE") {
        // (0: the window's default page, which is home; "canvas" for the canvas, page 0)
        match p.parse::<i32>() {
            Ok(n) => app.set_page(if n == 0 { 10 } else { n }),
            Err(_) if p == "canvas" => app.set_page(0),
            Err(_) => {}
        }
    }
    labels(&app);
    // debug builds (screenshots without clicking): PROXYDOCK_SETTINGS_CAT=<n> picks a settings category,
    // PROXYDOCK_BYPASS_CONSENT=1 opens the VPN bypass warning
    if cfg!(debug_assertions) {
        if let Some(c) = std::env::var("PROXYDOCK_SETTINGS_CAT").ok().and_then(|c| c.parse::<i32>().ok()) {
            app.set_page(4);
            app.set_settings_cat(c);
        }
        // PROXYDOCK_SETTINGS_FIND=<words> types them in the settings search; PROXYDOCK_SETTINGS_GO=1 then goes to
        // the first setting found (after a while: the texts and values come first)
        if let Ok(q) = std::env::var("PROXYDOCK_SETTINGS_FIND") {
            app.set_page(4);
            app.set_set_query(q.into());
            if std::env::var("PROXYDOCK_SETTINGS_GO").is_ok_and(|v| v == "1") {
                let weak = app.as_weak();
                slint::Timer::single_shot(std::time::Duration::from_millis(3000), move || {
                    if let Some(a) = weak.upgrade() {
                        a.invoke_set_go_pick();
                    }
                });
            }
        }
        if std::env::var("PROXYDOCK_BYPASS_CONSENT").is_ok_and(|v| v == "1") {
            open_bypass_consent(&app, &json!({"name": "", "adapter": "Wi-Fi", "memory_mb": 200}));
        }
    }
    {
        // the page title bar moves the window (winit: Windows, macOS, Linux alike)
        // (the press starts the system's move, which takes the release: a second press soon after is the
        // double click that maximises / restores)
        let weak = app.as_weak();
        let last = std::cell::Cell::new(None::<std::time::Instant>);
        app.on_drag_window(move || {
            use slint::winit_030::WinitWindowAccessor;
            let Some(a) = weak.upgrade() else { return };
            if last.get().is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(500)) {
                last.set(None);
                a.invoke_toggle_maximized();
                return;
            }
            last.set(Some(std::time::Instant::now()));
            a.window().with_winit_window(|w| {
                let _ = w.drag_window();
            });
        });
        let weak = app.as_weak();
        app.on_set_pinned(move |on| {
            let Some(a) = weak.upgrade() else { return };
            apply_pinned(&a, on);
            write_window_state(json!({"pinned": on}));
        });
        // see-through: from the title bar's icon or from Settings > Display > Window (one value, WindowLook's)
        let weak = app.as_weak();
        let set_opacity = move |v: f32| {
            let Some(a) = weak.upgrade() else { return };
            see_through::changed();
            apply_opacity(&a, v);
            write_window_state(json!({"opacity": (v * 100.0).round() / 100.0}));
            see_through::update(&a);
        };
        let set_opacity2 = set_opacity.clone();
        app.on_set_opacity(set_opacity);
        let look = app.global::<WindowLook>();
        look.on_set_opacity(set_opacity2);
        let weak = app.as_weak();
        look.on_set_opaque_hover(move |on| {
            let Some(a) = weak.upgrade() else { return };
            write_window_state(json!({"opaque_hover": on}));
            see_through::update(&a);
        });
        look.set_available(cfg!(windows));
        app.set_show_opacity(cfg!(windows));
        let weak = app.as_weak();
        app.on_toggle_maximized(move || {
            if let Some(a) = weak.upgrade() {
                let w = a.window();
                w.set_maximized(!w.is_maximized());
            }
        });
    }
    {
        let w = writer.clone();
        app.on_toggle(move |id| {
            // the card's own state decides: the core starts a stopped card and stops a running one
            let _ = ipc::send(&mut w.lock().unwrap(), &json!({"cmd": "toggle", "id": id.as_str()}));
        });
    }
    // block editor
    {
        let (send1, key_of1) = (send.clone(), key_of.clone());
        app.on_edit_block(move |node| {
            let key = key_of1(node);
            match key.strip_prefix("group:") {
                Some(gid) => send1(json!({"cmd": "group_collapse", "id": gid, "collapsed": false})),
                None => send1(json!({"cmd": "edit_open", "id": key})),
            }
        });
        let send2 = send.clone();
        app.on_edit_card(move |id| send2(json!({"cmd": "edit_open", "id": id.as_str()})));
        let send3 = send.clone();
        app.on_copy_card(move |id| send3(json!({"cmd": "copy_client", "id": id.as_str()})));
        // the log page: filters, copy what is shown, clear (one card's lines, or all)
        let weak11 = app.as_weak();
        app.on_log_filter(move || {
            if let Some(a) = weak11.upgrade() {
                apply_log_filter(&a);
            }
        });
        let weak12 = app.as_weak();
        // (the selected lines, or all shown when none is)
        app.on_log_copy(move || {
            if let Some(a) = weak12.upgrade() {
                copy_logs(&a);
            }
        });
        let (send13, models13, weak13) = (send.clone(), models.clone(), app.as_weak());
        app.on_log_clear(move || {
            let card = LOG_FILTER.with(|f| f.borrow().card.clone());
            // (the core forgets them too: a window opened later does not get them back)
            send13(json!({"cmd": "log_clear", "id": card}));
            let kept: Vec<LogRow> = if card.is_empty() {
                vec![]
            } else {
                models13.logs.iter().filter(|r| r.card != card.as_str()).collect()
            };
            models13.logs.set_vec(kept);
            if let Some(a) = weak13.upgrade() {
                a.set_log_count(models13.logs.row_count() as i32);
                log_select(&a, &models13.logs, |s, _| *s = LogSel::default());
            }
        });
        // the question box's "yes"
        let send4 = send.clone();
        app.on_confirm_yes(move || {
            if let Some(m) = CONFIRM.with(|c| c.borrow_mut().take()) {
                send4(m);
            }
        });
        // a block double-clicked: its editor (Python); a group's port: its name; a collapsed group: expanded
        let (send5, key_of5, models5, weak5) = (send.clone(), key_of.clone(), models.clone(), app.as_weak());
        app.global::<NodeEditorEvents>().on_node_double_clicked(move |node| {
            let key = key_of5(node);
            if let Some(gid) = key.strip_prefix("group:") {
                send5(json!({"cmd": "group_collapse", "id": gid, "collapsed": false}));
                return;
            }
            if let Some(n) = models5.nodes.iter().find(|n| n.id == node && n.kind == 6) {
                let Some(a) = weak5.upgrade() else { return };
                RENAME_KEY.with(|k| *k.borrow_mut() = key);
                a.set_rename_text(n.title.clone());
                a.set_rename_title(tr("Port name").into());
                a.set_rename_open(true);
                return;
            }
            if key != "pc" {
                send5(json!({"cmd": "edit_open", "id": key}));
            }
        });
        // the empty canvas's menu: a block where it was opened (a share link from the clipboard)
        let send6 = send.clone();
        let weak_imp = app.as_weak();
        app.on_canvas_add_at(move |what, t, x, y| {
            // a config file: picked and read off the window's thread
            if what == "import" {
                let Some(a) = weak_imp.upgrade() else { return };
                let owner = owner_hwnd(&a);
                let send = send6.clone();
                let (title, filter) =
                    (tr("Import a Clash / sing-box config..."), tr("Configs (*.yaml *.yml *.json);;All files (*)"));
                std::thread::spawn(move || {
                    let Some(path) = proxydock::filedlg::open(owner, &title, &filter) else { return };
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    send(json!({"cmd": "add", "what": "import", "text": text, "name": name, "x": x, "y": y}));
                });
                return;
            }
            let text = if what == "link" { clipboard_text() } else { String::new() };
            send6(json!({"cmd": "add", "what": what.as_str(), "type": t.as_str(), "text": text, "x": x - 115.0, "y": y - 34.0}));
        });
        // a block's menu: most entries go to the core; delete asks first; "go to the partner" is the window's
        let (key_of8, weak8) = (key_of.clone(), app.as_weak());
        app.on_node_action(move |node, action| {
            if let Some(a) = weak8.upgrade() {
                a.invoke_block_action(key_of8(node).into(), action);
            }
        });
        // the list page's add buttons
        let send9 = send.clone();
        app.on_list_add(move |what, t| {
            let index: u64 = t.parse().unwrap_or(0);
            let text = if what == "link" { clipboard_text() } else { String::new() };
            send9(json!({"cmd": "add", "what": what.as_str(), "type": t.as_str(), "index": index, "text": text,
                "x": 0.0, "y": 0.0}));
        });
        // an IF's switch on the list page
        let send10 = send.clone();
        app.on_set_switch(move |key, on| send10(json!({"cmd": "set_switch", "id": key.as_str(), "on": on})));
        // a swatch clicked: the palette for the block, or for one router output
        let (models12, key_of12, weak12) = (models.clone(), key_of.clone(), app.as_weak());
        app.on_open_palette(move |id, out, x, y| {
            let Some(a) = weak12.upgrade() else { return };
            let key = key_of12(id);
            let Some(n) = models12.nodes.iter().find(|n| n.id == id) else { return };
            let (title, cur, own) = if out.is_empty() {
                (String::new(), n.swatch, n.own_color)
            } else {
                let i = n.out_colors.iter().position(|c| c.key == out).unwrap_or(0);
                let c = n.out_colors.row_data(i);
                (
                    n.out_labels.row_data(i).map(|s| s.to_string()).unwrap_or_else(|| n.title.to_string()),
                    c.as_ref().map_or(WIRE, |c| c.color),
                    c.is_some_and(|c| c.own),
                )
            };
            let cur_hex = format!("#{:02x}{:02x}{:02x}", cur.red(), cur.green(), cur.blue());
            let index = if own { PALETTE.iter().position(|(h, _)| *h == cur_hex).map_or(-1, |i| i as i32) } else { -1 };
            let raw = RAW_COLORS
                .with(|r| r.borrow().get(&(id, out.to_string())).cloned())
                .filter(|r| !r.is_empty())
                .unwrap_or(cur_hex);
            PALETTE_FOR.with(|p| *p.borrow_mut() = (key, out.to_string(), raw));
            a.set_palette_title(title.into());
            a.set_palette_current(index);
            a.set_palette_auto_current(!own);
            // an output without its own colour uses the block's (an IF: the incoming links)
            let auto = if out.is_empty() || n.detail == "IF" || n.kind == 3 || n.kind == 6 {
                tr("Automatic (follow the incoming links)")
            } else {
                tr("Same as the block")
            };
            a.set_t_palette_auto(auto.into());
            a.set_palette_x(x);
            a.set_palette_y(y);
            a.set_palette_open(true);
        });
        let (send12, weak13) = (send.clone(), app.as_weak());
        app.on_palette_pick(move |i| {
            let (key, out, cur) = PALETTE_FOR.with(|p| p.borrow().clone());
            let apply = {
                let send = send12.clone();
                move |color: String| {
                    if let Some(gid) = key.strip_prefix("group:") {
                        send(json!({"cmd": "group_color", "id": gid, "color": color}));
                        return;
                    }
                    if let Some(keys) = key.strip_prefix("fill:") {
                        send(json!({"cmd": "fill", "keys": keys.split(',').collect::<Vec<_>>(), "color": color}));
                        return;
                    }
                    let mut msg = json!({"cmd": "color", "key": key, "color": color});
                    if !out.is_empty() {
                        msg["out"] = json!(out);
                    }
                    send(msg);
                }
            };
            match i {
                -1 => apply(String::new()),
                -2 => {
                    // any colour: the colour picker
                    let Some(a) = weak13.upgrade() else { return };
                    let title = a.get_palette_title().to_string();
                    open_color_picker(&a, &cur, &title, Rc::new(apply));
                }
                i => apply(PALETTE.get(i as usize).map(|p| p.0.to_string()).unwrap_or_default()),
            }
        });
        // the list page's PC bar: "Restore previous" / "Off (default)"
        let send_pc = send.clone();
        app.on_pc_action(move |what| send_pc(json!({"cmd": if what == "off" { "pc_off" } else { "pc_restore" }})));
        // the colour picker: every change goes through its model, then the dialog is filled in again
        {
            let pick = app.global::<Pick>();
            let with = |weak: slint::Weak<App>, f: Box<dyn Fn(&mut proxydock::colorpick::Picker) -> bool>| {
                move || {
                    let Some(a) = weak.upgrade() else { return };
                    let ring = COLOR_PICKER.with(|k| k.borrow_mut().as_mut().map(|(p, _)| f(p)).unwrap_or(false));
                    picker_show(&a, ring);
                }
            };
            let w = app.as_weak();
            pick.on_ring_drag(move |deg| {
                with(
                    w.clone(),
                    Box::new(move |p| {
                        p.ring(deg as f64);
                        false
                    }),
                )()
            });
            let w = app.as_weak();
            pick.on_square_drag(move |fx, fy| {
                with(
                    w.clone(),
                    Box::new(move |p| {
                        p.square(fx as f64, fy as f64);
                        false
                    }),
                )()
            });
            let w = app.as_weak();
            pick.on_slider_drag(move |i, f| {
                with(
                    w.clone(),
                    Box::new(move |p| {
                        p.slider(i.max(0) as usize, f as f64);
                        false
                    }),
                )()
            });
            let w = app.as_weak();
            pick.on_text(move |i, t| {
                let t = t.to_string();
                with(
                    w.clone(),
                    Box::new(move |p| {
                        p.text(i.max(0) as usize, &t);
                        false
                    }),
                )()
            });
            let w = app.as_weak();
            pick.on_space_picked(move |i| {
                with(
                    w.clone(),
                    Box::new(move |p| {
                        p.set_space(i.max(0) as usize);
                        true
                    }),
                )()
            });
            let w = app.as_weak();
            pick.on_ok(move || {
                if let Some(a) = w.upgrade() {
                    a.global::<Pick>().set_open(false);
                }
                if let Some((p, apply)) = COLOR_PICKER.with(|k| k.borrow_mut().take()) {
                    apply(p.stored());
                }
            });
            let w = app.as_weak();
            pick.on_cancel(move || {
                if let Some(a) = w.upgrade() {
                    a.global::<Pick>().set_open(false);
                }
                COLOR_PICKER.with(|k| k.borrow_mut().take());
            });
        }
        let send11 = send.clone();
        app.on_set_flag(move |card, key, on| {
            send11(json!({"cmd": "set_flag", "id": card.as_str(), "key": key.as_str(), "on": on}))
        });
        let key_of11 = key_of.clone();
        app.on_node_key(move |id| key_of11(id).into());
        let (send7, key_of7, models7, weak7) = (send.clone(), key_of.clone(), models.clone(), app.as_weak());
        app.on_block_action(move |key, action| {
            let key = key.to_string();
            match action.as_str() {
                "delete" => {
                    let names: Vec<String> =
                        models7.nodes.iter().filter(|n| key_of7(n.id) == key).map(|n| n.title.to_string()).collect();
                    ask_delete(&weak7, &names, json!({"cmd": "delete", "keys": [key], "links": []}));
                }
                // "Block colour": the selection, with this block; the palette in the middle of the window
                "fill" => {
                    let Some(a) = weak7.upgrade() else { return };
                    let mut keys: Vec<String> =
                        models7.nodes.iter().filter(|n| n.selected && n.kind != 5).map(|n| key_of7(n.id)).collect();
                    if !keys.contains(&key) {
                        keys = vec![key.clone()];
                    }
                    let first = models7.nodes.iter().find(|n| key_of7(n.id) == key);
                    let cur = first.as_ref().map(|n| n.fill).filter(|c| c.alpha() > 0);
                    let hex =
                        cur.map(|c| format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())).unwrap_or_default();
                    PALETTE_FOR
                        .with(|p| *p.borrow_mut() = (format!("fill:{}", keys.join(",")), String::new(), hex.clone()));
                    a.set_palette_title(if keys.len() == 1 {
                        first.map(|n| n.title.clone()).unwrap_or_default()
                    } else {
                        tr("{count} blocks").replace("{count}", &keys.len().to_string()).into()
                    });
                    a.set_palette_current(PALETTE.iter().position(|(h, _)| *h == hex).map_or(-1, |i| i as i32));
                    a.set_palette_auto_current(cur.is_none());
                    a.set_t_palette_auto(tr("Default").into());
                    let size = a.window().size().to_logical(a.window().scale_factor());
                    a.set_palette_x(size.width / 2.0 - 150.0);
                    a.set_palette_y(size.height / 3.0);
                    a.set_palette_open(true);
                }
                // a collapsed group's block: its group's menu
                a if a.starts_with("group.") && key.starts_with("group:") => {
                    let Some(app) = weak7.upgrade() else { return };
                    let core = &key["group:".len()..];
                    if let Some(i) = GROUPS.with(|g| g.borrow().iter().position(|x| x.0 == core)) {
                        group_menu_action(&app, i as i32 + 1, a);
                    }
                }
                // "Group blocks": the selection, with this block
                "group.make" => {
                    let mut keys: Vec<String> =
                        models7.nodes.iter().filter(|n| n.selected && n.kind < 5).map(|n| key_of7(n.id)).collect();
                    if !keys.contains(&key) {
                        keys.push(key.clone());
                    }
                    send7(json!({"cmd": "group", "keys": keys}));
                    SETTLE_AT.with(|t| t.set(Some(std::time::Instant::now())));
                }
                a if a.starts_with("wireless.partner.") => {
                    let id = key.strip_suffix("/out").unwrap_or(&key).to_string();
                    let partner = if a.ends_with(".out") { format!("{id}/out") } else { id };
                    for i in 0..models7.nodes.row_count() {
                        let Some(mut n) = models7.nodes.row_data(i) else { continue };
                        let on = key_of7(n.id) == partner;
                        if n.selected != on {
                            n.selected = on;
                            models7.nodes.set_row_data(i, n.clone());
                        }
                        if on && let Some(app) = weak7.upgrade() {
                            // the partner in the middle of the view
                            let z = app.get_canvas_zoom();
                            app.set_canvas_pan_x(app.get_width_() / 2.0 - (n.x + 100.0) * z);
                            app.set_canvas_pan_y(app.get_height_() / 2.0 - (n.y + 34.0) * z);
                        }
                    }
                }
                // a pass-through lane's chip double-clicked: "lane.rename.<inputs|outputs>.<index>", the rename box
                a if a.starts_with("lane.rename.") => {
                    let Some(a_) = weak7.upgrade() else { return };
                    let Some((side, i)) = a["lane.rename.".len()..].split_once('.') else { return };
                    let i: usize = i.parse().unwrap_or(0);
                    let cur = models7
                        .nodes
                        .iter()
                        .find(|n| key_of7(n.id) == key)
                        .and_then(
                            |n| if side == "outputs" { n.out_labels.row_data(i) } else { n.in_labels.row_data(i) },
                        )
                        .unwrap_or_default();
                    // (a lane without a name shows its number: the box starts empty)
                    let cur = if cur.parse::<usize>().is_ok_and(|k| k == i + 1) { SharedString::new() } else { cur };
                    RENAME_KEY.with(|k| *k.borrow_mut() = format!("lane:{key}:{side}:{i}"));
                    a_.set_rename_text(cur);
                    a_.set_rename_title(tr("Lane name").into());
                    a_.set_rename_open(true);
                }
                // a pass-through's inside wire dragged on the block: "lane.wire.<input>.<output or -1>"
                a if a.starts_with("lane.wire.") => {
                    let mut it = a["lane.wire.".len()..].split('.').map(|x| x.parse::<i64>().unwrap_or(-1));
                    let (i, o) = (it.next().unwrap_or(-1), it.next().unwrap_or(-1));
                    if i >= 0 {
                        let out = if o >= 0 { json!(o) } else { Value::Null };
                        send7(json!({"cmd": "lane_map", "id": key, "in": i, "out": out}));
                    }
                }
                _ => send7(json!({"cmd": "node_action", "key": key, "action": action.as_str()})),
            }
        });
    }
    {
        let (send, weak) = (send.clone(), app.as_weak());
        app.on_field_changed(move |key, value| {
            let msg = EDITOR.with(|e| {
                let mut e = e.borrow_mut();
                let key = key.to_string();
                let v = match e.kinds.get(&key).map(String::as_str) {
                    Some("bool") => json!(value == "true"),
                    Some("choice") => {
                        let i = value.parse::<usize>().unwrap_or(0);
                        json!(e.options.get(&key).and_then(|o| o.get(i)).cloned().unwrap_or_default())
                    }
                    _ => json!(value.as_str()),
                };
                e.values.insert(key.clone(), v);
                if e.shown.get(&key).is_some_and(|s| *s == value.as_str()) {
                    e.edited.remove(&key);
                } else {
                    e.edited.insert(key.clone());
                }
                // the visible fields depend on this one: ask for the form again
                let msg =
                    e.rerender.contains(&key).then(|| json!({"cmd": "edit_preview", "id": e.id, "values": e.values}));
                (msg, e.dirty())
            });
            if let Some(a) = weak.upgrade() {
                a.set_form_dirty(msg.1);
            }
            if let Some(m) = msg.0 {
                send(m);
            }
        });
    }
    {
        let send_s = send.clone();
        app.on_form_save(move || {
            let msg = EDITOR.with(|e| {
                let e = e.borrow();
                json!({"cmd": "edit_save", "id": e.id, "values": e.values})
            });
            send_s(msg);
        });
        let send_p = send.clone();
        let weak_p = app.as_weak();
        app.on_form_pressed(move |key, i| {
            // a plain button's key is its action; a row's button n has its action kept here
            let action = if i < 0 {
                key.to_string()
            } else {
                EDITOR.with(|e| {
                    e.borrow().actions.get(key.as_str()).and_then(|o| o.get(i as usize)).cloned().unwrap_or_default()
                })
            };
            // "ui.…": done here (a file dialog, the program picker), the result goes into the draft
            if let Some(what) = action.strip_prefix("ui.") {
                let Some(a) = weak_p.upgrade() else { return };
                let owner = owner_hwnd(&a);
                if let Some(field) = what.strip_prefix("pick.") {
                    open_picker(&a, field);
                } else if let Some(field) = what.strip_prefix("browse.") {
                    let (field, send, weak) = (field.to_string(), send_p.clone(), weak_p.clone());
                    let (title, filter) = (tr("Choose file"), browse_filter(&field));
                    std::thread::spawn(move || {
                        if let Some(path) = proxydock::filedlg::open(owner, &title, &filter) {
                            let _ = weak
                                .upgrade_in_event_loop(move |_| preview_with(&send, &field, &path.to_string_lossy()));
                        }
                    });
                } else if what == "wg.import" {
                    let (send, weak) = (send_p.clone(), weak_p.clone());
                    let (title, filter) = (tr("Choose file"), tr("WireGuard config (*.conf);;All files (*)"));
                    std::thread::spawn(move || {
                        let Some(path) = proxydock::filedlg::open(owner, &title, &filter) else { return };
                        let read = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned());
                        let _ = weak.upgrade_in_event_loop(move |a| match read {
                            Ok(text) => {
                                let msg = EDITOR.with(|e| {
                                    let e = e.borrow();
                                    let mut values = e.values.clone();
                                    values.insert("conf_text".into(), json!(text));
                                    values.insert(
                                        "conf_name".into(),
                                        json!(
                                            path.file_name()
                                                .map(|n| n.to_string_lossy().into_owned())
                                                .unwrap_or_default()
                                        ),
                                    );
                                    json!({"cmd": "edit_action", "id": e.id, "action": "wg.import", "values": values})
                                });
                                send(msg);
                            }
                            Err(err) => show_toast(&a, &format!("{}\n{err}", tr("Cannot import")), false, 6.0),
                        });
                    });
                }
                return;
            }
            let msg = EDITOR.with(|e| {
                let e = e.borrow();
                let mut values = e.values.clone();
                if action == "link.paste" {
                    values.insert("clipboard".into(), json!(clipboard_text()));
                }
                json!({"cmd": "edit_action", "id": e.id, "action": action, "values": values})
            });
            send_p(msg);
        });
        // program files and shortcuts dropped on the window go to the open program picker. An elevated window
        // gets no drops from Explorer (Windows keeps them from a normal-level process), so the picker says so.
        app.set_picker_no_drop(cfg!(windows) && proxydock_core::manager::is_admin());
        {
            use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
            let weak = app.as_weak();
            app.window().on_winit_window_event(move |_, ev| {
                let Some(a) = weak.upgrade() else { return EventResult::Propagate };
                match ev {
                    WindowEvent::HoveredFile(_) => a.set_picker_drop_hover(a.get_picker_open()),
                    WindowEvent::HoveredFileCancelled => a.set_picker_drop_hover(false),
                    WindowEvent::DroppedFile(path) => {
                        a.set_picker_drop_hover(false);
                        if a.get_picker_open() {
                            picker_add_file(&a, path.clone());
                        }
                    }
                    _ => {}
                }
                EventResult::Propagate
            });
        }
        let weak_f = app.as_weak();
        app.on_picker_filter(move || {
            if let Some(a) = weak_f.upgrade() {
                picker_rows(&a);
            }
        });
        let weak_t = app.as_weak();
        app.on_picker_add(move |name| {
            if let Some(a) = weak_t.upgrade() {
                picker_move(&a, &name, true);
            }
        });
        let weak_r = app.as_weak();
        app.on_picker_remove(move |name| {
            if let Some(a) = weak_r.upgrade() {
                picker_move(&a, &name, false);
            }
        });
        let weak_x = app.as_weak();
        app.on_picker_exact(move |entry, on| {
            if let Some(a) = weak_x.upgrade() {
                picker_exact(&a, &entry, on);
            }
        });
        let send_d = send.clone();
        app.on_picker_done(move || picker_apply(&send_d));
        // "Find a program...": the file (or what a shortcut opens) goes on the rule's side
        let weak_b = app.as_weak();
        app.on_picker_browse(move || {
            let Some(a) = weak_b.upgrade() else { return };
            let owner = owner_hwnd(&a);
            let weak = weak_b.clone();
            let (title, filter) = (tr("Find a program..."), tr("Programs (*.exe);;All files (*)"));
            std::thread::spawn(move || {
                let Some(path) = proxydock::filedlg::open(owner, &title, &filter) else { return };
                let _ = weak.upgrade_in_event_loop(move |a| picker_add_file(&a, path));
            });
        });
        let send_c = send.clone();
        let weak = app.as_weak();
        let send_l = send.clone();
        app.on_form_leave(move || send_l(json!({"cmd": "edit_close"})));
        app.on_form_cancel(move || {
            send_c(json!({"cmd": "edit_close"}));
            if let Some(a) = weak.upgrade() {
                a.set_page(EDITOR.with(|e| e.borrow().back_to));
            }
        });
    }
    {
        let (send, models, weak) = (send.clone(), models.clone(), app.as_weak());
        app.on_add_block(move |kind| {
            let Some(a) = weak.upgrade() else { return };
            // centred on the visible part of the canvas, a little staggered
            let k = models.nodes.row_count() as f32 % 5.0 * 24.0;
            send(json!({"cmd": "add", "kind": kind, "x": a.get_view_center_x() - 115.0 + k, "y": a.get_view_center_y() - 34.0 + k}));
        });
    }
    {
        let (send, models, key_of) = (send.clone(), models.clone(), key_of.clone());
        let weak = app.as_weak();
        app.on_delete_selected(move || {
            // one message (one undo step): selected links are cut first, then selected blocks deleted (blocks
            // only after the question, as in Python `confirm_delete`)
            let links: Vec<Value> = models
                .links
                .iter()
                .filter(|l| l.selected)
                .map(|l| {
                    let (a, b) = (real_pin(l.start_pin_id), real_pin(l.end_pin_id));
                    json!({"from": key_of(a / 64), "out": (a % 64) / 2, "to": key_of(b / 64), "in": (b % 64) / 2})
                })
                .collect();
            let keys: Vec<String> =
                models.nodes.iter().filter(|n| n.selected && n.kind != 5).map(|n| key_of(n.id)).collect();
            if keys.is_empty() {
                if !links.is_empty() {
                    send(json!({"cmd": "delete", "keys": keys, "links": links}));
                } else if let Some(a) = weak.upgrade()
                    && a.get_group_sel() != 0
                {
                    // only a group selected: the group with its blocks
                    a.invoke_group_delete();
                }
                return;
            }
            let names: Vec<String> = models.nodes.iter().filter(|n| n.selected).map(|n| n.title.to_string()).collect();
            ask_delete(&weak, &names, json!({"cmd": "delete", "keys": keys, "links": links}));
        });
    }
    {
        let send = send.clone();
        app.on_undo({
            let send = send.clone();
            move || send(json!({"cmd": "undo"}))
        });
        app.on_redo({
            let send = send.clone();
            move || send(json!({"cmd": "redo"}))
        });
        let (models2, key_of2) = (models.clone(), key_of.clone());
        let send2 = send.clone();
        app.on_duplicate_selected(move || {
            let keys: Vec<String> = models2
                .nodes
                .iter()
                // (a group's port belongs to its group: not copied on its own)
                .filter(|n| n.selected && n.kind < 5)
                .map(|n| key_of2(n.id))
                .filter(|k| k != "pc")
                .collect();
            if !keys.is_empty() {
                send2(json!({"cmd": "duplicate", "keys": keys}));
            }
        });
        let (models_s, key_of_s, send_s) = (models.clone(), key_of.clone(), send.clone());
        app.on_snippet_save(move || {
            let keys: Vec<String> = models_s
                .nodes
                .iter()
                .filter(|n| n.selected && n.kind < 5)
                .map(|n| key_of_s(n.id))
                .filter(|k| k != "pc")
                .collect();
            if !keys.is_empty() {
                send_s(json!({"cmd": "snippet_save", "keys": keys}));
            }
        });
        // the rule tester: the cards to choose from when it opens; its answer lights the way; closing clears it
        {
            let rt = app.global::<RuleTest>();
            let (models_r, send_r, weak_r) = (models.clone(), send.clone(), app.as_weak());
            rt.on_run(move || {
                let Some(a) = weak_r.upgrade() else { return };
                let t = a.global::<RuleTest>();
                let Some(card) = models_r.cards.row_data(t.get_card().max(0) as usize) else { return };
                send_r(json!({"cmd": "rule_test", "card": card.id.as_str(), "host": t.get_host().as_str(),
                    "port": t.get_port().as_str(), "process": t.get_process().as_str(), "source": t.get_source().as_str()}));
            });
            let models_c = models.clone();
            rt.on_closed(move || {
                ROUTE_SEQ.with(|n| n.set(n.get() + 1));
                set_route(&models_c, None);
            });
        }
        let send_d = send.clone();
        app.on_snippet_delete(move |i| {
            send_d(json!({"cmd": "snippet_delete", "index": i.parse::<u64>().unwrap_or(u64::MAX)}))
        });
        let (models3, key_of3, weak) = (models.clone(), key_of.clone(), app.as_weak());
        app.on_rename_selected(move || {
            // one selected block (not the PC block): its title in the rename box
            let sel: Vec<NodeData> = models3.nodes.iter().filter(|n| n.selected).collect();
            let [n] = sel.as_slice() else { return };
            let key = key_of3(n.id);
            if key == "pc" {
                return;
            }
            let Some(a) = weak.upgrade() else { return };
            RENAME_KEY.with(|k| *k.borrow_mut() = key);
            a.set_rename_text(n.title.clone());
            a.set_rename_title(SharedString::new());
            a.set_rename_open(true);
        });
        // canvas groups: make one of the selection, and the selected group's bar
        let (models4, key_of4, send4) = (models.clone(), key_of.clone(), send.clone());
        app.on_group_make(move || {
            let keys: Vec<String> =
                models4.nodes.iter().filter(|n| n.selected && n.kind < 5).map(|n| key_of4(n.id)).collect();
            send4(json!({"cmd": "group", "keys": keys}));
            SETTLE_AT.with(|t| t.set(Some(std::time::Instant::now())));
        });
        let weak = app.as_weak();
        // a wireless pair's number: the rename box with the number
        let (models9, key_of9, weak9) = (models.clone(), key_of.clone(), weak.clone());
        app.on_edit_number(move |id| {
            let Some(a) = weak9.upgrade() else { return };
            let Some(n) = models9.nodes.iter().find(|n| n.id == id) else { return };
            RENAME_KEY.with(|k| *k.borrow_mut() = format!("number:{}", key_of9(id)));
            a.set_rename_text(n.detail.trim_start_matches('#').into());
            a.set_rename_title(tr("Pair number").into());
            a.set_rename_open(true);
        });
        let weak5 = weak.clone();
        app.on_group_rename(move || {
            let Some(a) = weak5.upgrade() else { return };
            let gid = a.get_group_sel();
            let Some(row) = a.get_groups().iter().find(|g| g.id == gid) else { return };
            RENAME_KEY.with(|k| *k.borrow_mut() = format!("group:{}", group_key(gid)));
            a.set_rename_text(row.title.clone());
            a.set_rename_title(SharedString::new());
            a.set_rename_open(true);
        });
        let send6 = send.clone();
        let weak6 = weak.clone();
        app.on_group_collapse(move || {
            let Some(a) = weak6.upgrade() else { return };
            send6(json!({"cmd": "group_collapse", "id": group_key(a.get_group_sel()), "collapsed": !a.get_group_sel_collapsed()}));
        });
        let send7 = send.clone();
        let weak7 = weak.clone();
        app.on_ungroup(move || {
            let Some(a) = weak7.upgrade() else { return };
            send7(json!({"cmd": "ungroup", "id": group_key(a.get_group_sel())}));
        });
        // the selected group with its blocks and ports, after the question (its name, then its blocks')
        let (models10, weak10) = (models.clone(), weak.clone());
        app.on_group_delete(move || {
            let Some(a) = weak10.upgrade() else { return };
            let gid = a.get_group_sel();
            let Some(row) = a.get_groups().iter().find(|g| g.id == gid) else { return };
            let members: Vec<String> = models10
                .nodes
                .iter()
                .filter(|n| n.group_id == gid && n.kind < 5)
                .map(|n| n.title.to_string())
                .collect();
            let name = if members.is_empty() {
                row.title.to_string()
            } else {
                format!("{} ({})", row.title, members.join(", "))
            };
            ask_delete(&weak10, &[name], json!({"cmd": "group_delete", "id": group_key(gid)}));
        });
        let weak8 = weak.clone();
        app.on_group_color(move |x, y| {
            let Some(a) = weak8.upgrade() else { return };
            let gid = a.get_group_sel();
            let Some(row) = a.get_groups().iter().find(|g| g.id == gid) else { return };
            let own = row.color.alpha() > 0;
            let hex = format!("#{:02x}{:02x}{:02x}", row.color.red(), row.color.green(), row.color.blue());
            PALETTE_FOR.with(|p| *p.borrow_mut() = (format!("group:{}", group_key(gid)), String::new(), hex.clone()));
            a.set_palette_title(row.title.clone());
            a.set_palette_current(if own {
                PALETTE.iter().position(|(h, _)| *h == hex).map_or(-1, |i| i as i32)
            } else {
                -1
            });
            a.set_palette_auto_current(!own);
            a.set_t_palette_auto(tr("Default").into());
            a.set_palette_x(x);
            a.set_palette_y(y);
            a.set_palette_open(true);
        });
        app.on_rename_apply(move |text| {
            let key = RENAME_KEY.with(|k| k.borrow().clone());
            // (the box asked for a profile's name)
            if key == "profile:" {
                send(json!({"cmd": "profile_save", "name": text.as_str()}));
                return;
            }
            if !key.is_empty() {
                send(json!({"cmd": "rename", "key": key, "name": text.as_str()}));
            }
        });
    }
    {
        let (send, models, key_of) = (send.clone(), models.clone(), key_of.clone());
        app.on_test_latency(move || {
            // the selected outbound blocks, or (none selected) every one
            let keys: Vec<String> = models.nodes.iter().filter(|n| n.selected).map(|n| key_of(n.id)).collect();
            send(json!({"cmd": "latency", "keys": keys}));
        });
    }
    {
        let st = app.global::<Settings>();
        let send_l = send.clone();
        st.on_set_login(move |on| send_l(json!({"cmd": "startup", "on": on})));
        let send_h = send.clone();
        st.on_set_hidden(move |on| send_h(json!({"cmd": "startup_hidden", "on": on})));
        let send_f = send.clone();
        st.on_firewall(move |on| send_f(json!({"cmd": "firewall", "on": on})));
        let hk = app.global::<Hotkeys>();
        let send_k = send.clone();
        hk.on_record(move |which, text, ctrl, alt, shift, meta| {
            if let Some(key) = proxydock::controller::hotkey_name(&text, ctrl, alt, shift, meta) {
                send_k(json!({"cmd": "hotkey_set", "which": which.as_str(), "key": key}));
            }
        });
        let send_k = send.clone();
        hk.on_clear(move |which| send_k(json!({"cmd": "hotkey_set", "which": which.as_str(), "key": ""})));
        let send_k = send.clone();
        hk.on_pick(move |which, i| send_k(json!({"cmd": "hotkey_set", "which": which.as_str(), "index": i})));
        bypass_callbacks(&app, send.clone());
        ui_lock::callbacks(&app, send.clone());
        // the theme colour: shown at once (the apply bar saves it, Cancel puts the saved one back)
        let presets = proxydock_core::theme::PRESETS;
        st.set_presets(ModelRc::new(VecModel::from(presets.iter().map(|c| hex(c)).collect::<Vec<_>>())));
        st.set_preset_values(ModelRc::new(VecModel::from(
            presets.iter().map(|c| SharedString::from(*c)).collect::<Vec<_>>(),
        )));
        let weak = app.as_weak();
        st.on_preview_theme_color(move |v| {
            if let Some(a) = weak.upgrade() {
                apply_theme_color(&a, &v);
            }
        });
        let weak = app.as_weak();
        st.on_pick_theme_color(move || {
            let Some(a) = weak.upgrade() else { return };
            let st = a.global::<Settings>();
            let cur = match st.get_theme_color().as_str() {
                "" => proxydock_core::theme::APP_SEED.to_string(),
                "system" => system_accent().unwrap_or_else(|| proxydock_core::theme::APP_SEED.to_string()),
                c => c.to_string(),
            };
            let w = a.as_weak();
            let apply = move |c: String| {
                if let Some(a) = w.upgrade() {
                    a.global::<Settings>().set_theme_color(c.as_str().into());
                    apply_theme_color(&a, &c);
                }
            };
            open_color_picker(&a, &cur, &tr("Theme colour"), Rc::new(apply));
        });
        // Windows' accent changed: the colours follow it when the theme colour is "system"
        let weak = app.as_weak();
        ON_ACCENT.with(|c| {
            *c.borrow_mut() = Some(Rc::new(move || {
                if let Some(a) = weak.upgrade() {
                    let v = THEME_COLOR.with(|t| t.borrow().clone());
                    a.global::<Settings>().set_system_accent(hex(
                        &system_accent().unwrap_or_else(|| proxydock_core::theme::APP_SEED.to_string())
                    ));
                    if v == "system" {
                        apply_theme_color(&a, &v);
                    }
                }
            }))
        });
        // the settings backup: where to save it (the core writes it), and a backup to restore (asked first)
        {
            let (send_b, weak_b) = (send.clone(), app.as_weak());
            app.global::<UiText>().on_do_backup(move || {
                let Some(a) = weak_b.upgrade() else { return };
                let (owner, send) = (owner_hwnd(&a), send_b.clone());
                let start = dialog_start(&a.global::<Bk>().get_set_backup_dir(), &["backups", "settings"]);
                let day: String = proxydock_core::log::now_text().chars().take(10).collect();
                let name = format!("ProxyDock-backup-{day}.json");
                std::thread::spawn(move || {
                    let filter = format!("{} (*.json)", tr("Backup"));
                    let Some(path) =
                        proxydock::filedlg::save_in(owner, &tr("Back up the settings"), &filter, &name, &start)
                    else {
                        return;
                    };
                    send(json!({"cmd": "backup", "path": path.display().to_string()}));
                });
            });
            let (weak_r, send_r) = (app.as_weak(), send.clone());
            app.global::<UiText>().on_do_restore(move || {
                let Some(a) = weak_r.upgrade() else { return };
                let owner = owner_hwnd(&a);
                let start = dialog_start(&a.global::<Bk>().get_set_backup_dir(), &["backups", "settings"]);
                let (weak, _send) = (weak_r.clone(), send_r.clone());
                std::thread::spawn(move || {
                    let filter = format!("{} (*.json);;{} (*)", tr("Backup"), tr("All files"));
                    let Some(path) = proxydock::filedlg::open_in(owner, &tr("Restore from a backup"), &filter, &start)
                    else {
                        return;
                    };
                    let _ = weak.upgrade_in_event_loop(move |a| {
                        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        CONFIRM.with(|c| {
                            *c.borrow_mut() = Some(json!({"cmd": "restore", "path": path.display().to_string()}))
                        });
                        a.set_t_yes(tr("Restore").into());
                        a.set_confirm_text(
                            tr("Replace every block, card and setting with the backup \"{file}\"?")
                                .replace("{file}", &file)
                                .into(),
                        );
                    });
                });
            });
        }
        let send_n = send.clone();
        let (send, weak) = (send.clone(), app.as_weak());
        st.on_apply(move || {
            let Some(a) = weak.upgrade() else { return };
            let st = a.global::<Settings>();
            let bk = a.global::<Bk>();
            send(json!({"cmd": "settings_save", "values": {
                "allowed_domains": st.get_allowed().as_str(), "block_private": st.get_private(), "timeout": st.get_timeout(),
                "log_connections": st.get_logconn(), "log_close": st.get_logclose(), "dns_server": st.get_dns().as_str(),
                "dns_via_outbound": st.get_dnsvia(), "watch_exits": st.get_watch(), "watch_minutes": st.get_watchmin(), "sub_serve": st.get_subserve(), "sub_serve_port": st.get_subport(), "web_ui": st.get_webui(), "web_ui_port": st.get_webport(), "web_ui_host": st.get_webhost().as_str(), "web_ui_port_auto": st.get_webauto(),
                "web_ui_tls": st.get_webtls(), "web_ui_cert_names": st.get_certnames().as_str(), "web_ui_cert_days": st.get_certdays(),
                "web_ui_cert_file": st.get_certfile().as_str(), "web_ui_key_file": st.get_keyfile().as_str(),
                "web_ui_acme_domain": st.get_acmedomain().as_str(), "web_ui_acme_email": st.get_acmeemail().as_str(),
                "web_ui_acme_challenge": st.get_acmechal(), "web_ui_acme_cf_token": st.get_acmecf().as_str(),
                "web_ui_acme_staging": st.get_acmestaging(), "web_ui_acme_auto_renew": st.get_acmerenew(),
                "web_ui_acme_renew_days": st.get_acmedays(), "web_ui_acme_tos": st.get_acmetos(),
                "web_ui_login": st.get_weblogin(), "web_ui_password": st.get_webpass().as_str(), "web_ui_remember_days": st.get_remdays(),
                "log_to_file": st.get_logfile(), "log_mask": st.get_logmask(), "language": st.get_language(), "tech_terms": st.get_terms(),
                "theme": st.get_theme(), "ui_scale": st.get_scale(), "log_font_size": st.get_logsize(),
                "close_exits": st.get_close(), "flow_fins": st.get_fins(), "singbox_latest": st.get_latest(), "run_as_admin": st.get_admin(), "check_updates": st.get_check_updates(),
                "text_size": st.get_text_size(), "theme_color": st.get_theme_color().as_str(),
                "log_dir": bk.get_log_folder().as_str(), "log_backup": bk.get_log_backup(),
                "log_backup_dir": bk.get_log_backup_dir().as_str(), "log_backup_keep": bk.get_log_keep(),
                "log_backup_unit": bk.get_log_unit(), "log_backup_prune": bk.get_log_prune(),
                "settings_backup": bk.get_set_backup(), "settings_backup_dir": bk.get_set_backup_dir().as_str(),
                "settings_backup_every": bk.get_set_every(), "settings_backup_keep": bk.get_set_keep(),
                "settings_backup_unit": bk.get_set_unit(), "settings_backup_prune": bk.get_set_prune(),
                "settings_backup_plain": bk.get_set_plain(),
                "ui_font": FONTS.with(|f| f.borrow().ui.get((st.get_ui_font() - 1).max(-1) as usize).cloned().filter(|_| st.get_ui_font() > 0).unwrap_or_default()),
                "mono_font": FONTS.with(|f| f.borrow().mono.get((st.get_mono_font() - 1).max(-1) as usize).cloned().filter(|_| st.get_mono_font() > 0).unwrap_or_default()),
            }}));
        });
        // the dashboard's buttons: new addresses and "Sign out every device" ask first
        let (send_w, weak) = (send_n.clone(), app.as_weak());
        st.on_web_cmd(move |what| {
            let Some(a) = weak.upgrade() else { return };
            let ask = |cmd: Value, yes: String, text: String| {
                CONFIRM.with(|c| *c.borrow_mut() = Some(cmd));
                a.set_t_yes(yes.into());
                a.set_confirm_text(text.into());
            };
            match what.as_str() {
                "rotate" => ask(
                    json!({"cmd": "web_ui_rotate"}),
                    tr("New address"),
                    tr("Make a new dashboard address? The old one stops working at once and every device signs in again."),
                ),
                "sub-rotate" => ask(
                    json!({"cmd": "sub_serve_rotate"}),
                    tr("New address"),
                    tr("Make a new subscription address? The old one stops working at once; other devices need the new one."),
                ),
                "sign-out-all" => ask(
                    json!({"cmd": "web_ui_sign_out_all"}),
                    tr("Sign out every device"),
                    tr("Sign out every browser from the dashboard?"),
                ),
                "clear-password" => send_w(json!({"cmd": "web_ui_auth_clear", "what": "password"})),
                "clear-key" => send_w(json!({"cmd": "web_ui_auth_clear", "what": "key"})),
                "acme" => send_w(json!({"cmd": "web_ui_acme_issue"})),
                _ => {}
            }
        });
        let (send_w, weak) = (send_n.clone(), app.as_weak());
        st.on_web_key_make(move || {
            let Some(a) = weak.upgrade() else { return };
            let (owner, send) = (owner_hwnd(&a), send_w.clone());
            std::thread::spawn(move || {
                if let Some(path) = proxydock::filedlg::save(
                    owner,
                    &tr("Save the key file"),
                    &tr("Key file (*.key)"),
                    "proxydock-dashboard.key",
                ) {
                    send(json!({"cmd": "web_ui_key_make", "path": path.display().to_string()}));
                }
            });
        });
        let weak = app.as_weak();
        st.on_web_browse(move |which| {
            let Some(a) = weak.upgrade() else { return };
            let (owner, weak) = (owner_hwnd(&a), weak.clone());
            let filter = if which == "key" {
                tr("Private key (*.pem *.key);;All files (*)")
            } else {
                tr("Certificate (*.pem *.crt *.cer);;All files (*)")
            };
            std::thread::spawn(move || {
                let Some(path) = proxydock::filedlg::open(owner, &tr("Choose a file"), &filter) else { return };
                let path = SharedString::from(path.display().to_string());
                let _ = weak.upgrade_in_event_loop(move |a| {
                    let st = a.global::<Settings>();
                    if which == "key" { st.set_keyfile(path) } else { st.set_certfile(path) }
                });
            });
        });
        let send_w = send_n.clone();
        st.on_web_cert_read(move |path| send_w(json!({"cmd": "web_ui_cert_read", "path": path.as_str()})));
        // "Delete log files": the question box first
        let weak = app.as_weak();
        {
            let weak = app.as_weak();
            let weak_qr = weak.clone();
            st.on_show_qr(move |title, text| {
                if let Some(a) = weak_qr.upgrade() {
                    show_qr(&a, &title, &text);
                }
            });
            st.on_copy_text(move |t| {
                if set_clipboard_text(&t)
                    && let Some(a) = weak.upgrade()
                {
                    show_toast(&a, &tr("Copied"), true, 2.0);
                }
            });
        }
        st.on_delete_logs(move || {
            let Some(a) = weak.upgrade() else { return };
            CONFIRM.with(|c| *c.borrow_mut() = Some(json!({"cmd": "log_files_delete"})));
            a.set_t_yes(tr("Delete").into());
            a.set_confirm_text(tr("Delete all saved log files? This cannot be undone.").into());
        });
        st.on_find(|q, all| {
            let all: Vec<SettingHit> = all.iter().collect();
            ModelRc::new(VecModel::from(find_settings(&q, &all)))
        });
        let weak = app.as_weak();
        st.on_open_log_dir(move || {
            let Some(a) = weak.upgrade() else { return };
            let dir = a.global::<Settings>().get_log_dir().to_string();
            let _ = std::fs::create_dir_all(&dir);
            if let Err(e) = open_with_system(&dir) {
                show_toast(&a, &format!("{}: {e}", tr("Cannot open the folder")), false, 5.0);
            }
        });
        // a folder for the logs or a backup: the dialog starts in the folder now in use (ProxyDock's own by default)
        let weak = app.as_weak();
        app.global::<Bk>().on_choose_folder(move |which| {
            let Some(a) = weak.upgrade() else { return };
            let bk = a.global::<Bk>();
            let (chosen, sub): (String, &[&str]) = match which.as_str() {
                "log" => (bk.get_log_folder().into(), &["logs"]),
                "log-backup" => (bk.get_log_backup_dir().into(), &["backups", "logs"]),
                _ => (bk.get_set_backup_dir().into(), &["backups", "settings"]),
            };
            let start = dialog_start(&chosen, sub);
            let (owner, weak, which) = (owner_hwnd(&a), weak.clone(), which.to_string());
            std::thread::spawn(move || {
                let Some(path) = proxydock::filedlg::pick_folder(owner, &tr("Choose a folder"), &start) else {
                    return;
                };
                let path = SharedString::from(path.display().to_string());
                let _ = weak.upgrade_in_event_loop(move |a| {
                    let bk = a.global::<Bk>();
                    match which.as_str() {
                        "log" => bk.set_log_folder(path),
                        "log-backup" => bk.set_log_backup_dir(path),
                        _ => bk.set_set_backup_dir(path),
                    }
                });
            });
        });
        let weak = app.as_weak();
        app.global::<Bk>().on_open_folder(move |dir| {
            let Some(a) = weak.upgrade() else { return };
            let _ = std::fs::create_dir_all(dir.as_str());
            if let Err(e) = open_with_system(&dir) {
                show_toast(&a, &format!("{}: {e}", tr("Cannot open the folder")), false, 5.0);
            }
        });
        app.global::<Bk>().on_backup_now(move |what| send_n(json!({"cmd": "backup_now", "what": what.as_str()})));
    }
    {
        // "Quit with the X button": the whole app quits, else only this window closes (the tray keeps running)
        let send_q = send.clone();
        let weak = app.as_weak();
        app.window().on_close_requested(move || {
            if let Some(a) = weak.upgrade() {
                save_window_state(&a);
            }
            if CLOSE_EXITS.with(|c| c.get()) {
                send_q(json!({"cmd": "quit"}));
            }
            slint::CloseRequestResponse::HideWindow
        });
        // the history: pages as they change, back / forward from the hook
        app.on_page_changed(page_changed);
        HISTORY.with(|h| h.borrow_mut().current = app.get_page());
        let weak = app.as_weak();
        NAV_CB.with(|c| {
            *c.borrow_mut() = Some(Rc::new(move |forward: bool| {
                if let Some(a) = weak.upgrade() {
                    if forward { go_forward(&a) } else { go_back(&a) }
                }
            }))
        });
        let weak_d = app.as_weak();
        app.on_toast_dismiss(move || {
            if let Some(a) = weak_d.upgrade() {
                dismiss_toast(&a);
            }
        });
        // the toast's button: "Restart now" (the window opens again with the new app scale)
        let send_t = send.clone();
        let weak_t = app.as_weak();
        app.on_toast_clicked(move || {
            let action = TOAST_ACTION.with(|t| t.borrow().clone());
            if let Some(a) = weak_t.upgrade() {
                a.set_toast(SharedString::new());
                a.set_toast_action(SharedString::new());
            }
            if action == "restart" {
                send_t(json!({"cmd": "restart", "app": false}));
            }
        });
    }
    {
        // statistics: another card or graph picked
        let stat_models = models.clone();
        let (models, weak) = (models.clone(), app.as_weak());
        app.global::<Stats>().on_changed(move || {
            if let Some(a) = weak.upgrade() {
                usage_ask(&a, false);
                stats_title(&a);
                stats_render(&a, &running_cards(&models));
            }
        });
        // profiles: switch, save (a new one asks its name in the rename box), delete after asking
        {
            let (weak, send) = (app.as_weak(), send.clone());
            app.on_profile_op(move |op, name| {
                let Some(a) = weak.upgrade() else { return };
                match op.as_str() {
                    "load" => send(json!({"cmd": "profile_load", "name": name.as_str()})),
                    "save" => send(json!({"cmd": "profile_save", "name": name.as_str()})),
                    "save-as" => {
                        RENAME_KEY.with(|k| *k.borrow_mut() = "profile:".into());
                        a.set_rename_text(a.get_profile());
                        a.set_rename_title(tr("Profile name").into());
                        a.set_rename_open(true);
                    }
                    "delete" => {
                        CONFIRM
                            .with(|c| *c.borrow_mut() = Some(json!({"cmd": "profile_delete", "name": name.as_str()})));
                        a.set_t_yes(tr("Delete").into());
                        a.set_confirm_text(
                            tr("Delete the profile '{name}'? The board stays as it is.")
                                .replace("{name}", &name)
                                .into(),
                        );
                    }
                    _ => {}
                }
            });
        }
        // the first-run guide: a way to start, then the canvas to see it
        {
            let (weak, send) = (app.as_weak(), send.clone());
            app.global::<Welcome>().on_pick(move |key| {
                let Some(a) = weak.upgrade() else { return };
                send(json!({"cmd": "welcome_done"}));
                let (x, y) = (a.get_view_center_x() - 115.0, a.get_view_center_y() - 34.0);
                match key.as_str() {
                    "local" => send(json!({"cmd": "add", "what": "template", "index": 0})),
                    "link" => send(
                        json!({"cmd": "add", "what": "link", "type": "", "text": clipboard_text(), "x": x, "y": y}),
                    ),
                    "subscription" => {
                        send(json!({"cmd": "add", "what": "outbound", "type": "subscription", "x": x, "y": y}))
                    }
                    _ => {}
                }
                a.set_page(0);
            });
        }
        routines_wire(&app);
        // the live connections page: the filter, closing one or the shown ones
        {
            let weak = app.as_weak();
            app.global::<Conns>().on_filtered(move || {
                if let Some(a) = weak.upgrade() {
                    conns_render(&a);
                }
            });
            let weak = app.as_weak();
            let send = send.clone();
            app.global::<Conns>().on_close(move |key| {
                let Some(a) = weak.upgrade() else { return };
                let items: Vec<Value> = if key.is_empty() {
                    a.global::<Conns>()
                        .get_rows()
                        .iter()
                        .map(|r| r.key.split('\t').map(String::from).collect::<Vec<_>>())
                        .map(|p| json!(p))
                        .collect()
                } else {
                    vec![json!(key.split('\t').collect::<Vec<_>>())]
                };
                send(json!({"cmd": "close_connections", "items": items}));
            });
        }
        // the graph's right-click menu
        let (models, weak) = (stat_models, app.as_weak());
        app.global::<Stats>().on_menu(move |action| {
            let Some(a) = weak.upgrade() else { return };
            match action.as_str() {
                "copy" => {
                    if set_clipboard_text(&stats_table()) {
                        show_toast(&a, &tr("Copied the graph's values to the clipboard."), true, 2.5);
                    } else {
                        show_toast(&a, &tr("Cannot use the clipboard"), false, 5.0);
                    }
                }
                "clear" => {
                    STATS.with(|s| {
                        let mut s = s.borrow_mut();
                        s.hist.clear();
                        s.exits.values_mut().for_each(|h| h.clear());
                        s.point = Value::Null;
                    });
                    stats_render(&a, &running_cards(&models));
                }
                speed => {
                    let Some(n) = speed.strip_prefix("speed:").and_then(|n| n.parse::<u32>().ok()) else { return };
                    STATS.with(|s| {
                        let mut s = s.borrow_mut();
                        s.paused = n == 0;
                        if n > 0 {
                            s.every = n;
                        }
                        s.ticks = 0;
                    });
                    stats_title(&a);
                }
            }
        });
        // connection test: start after a short pause (against rapid clicks), sites added and removed
        let c = app.global::<Conn>();
        let (send1, weak) = (send.clone(), app.as_weak());
        c.on_start(move || {
            let Some(a) = weak.upgrade() else { return };
            let busy = CONN.with(|s| {
                let s = s.borrow();
                s.running || s.preparing || s.cooldown > 0
            });
            if busy || conn_selected(&a).is_none() {
                return;
            }
            CONN.with(|s| s.borrow_mut().preparing = true);
            conn_sync(&a);
            let (send, weak) = (send1.clone(), a.as_weak());
            slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                let Some(a) = weak.upgrade() else { return };
                match conn_selected(&a) {
                    Some((id, _)) => send(json!({"cmd": "conn_test", "id": id})),
                    None => {
                        CONN.with(|s| s.borrow_mut().preparing = false);
                        conn_sync(&a);
                    }
                }
            });
        });
        let (send2, weak) = (send.clone(), app.as_weak());
        c.on_add(move || {
            if let Some(a) = weak.upgrade() {
                send2(json!({"cmd": "test_site_add", "text": a.global::<Conn>().get_site().as_str()}));
            }
        });
        let send3 = send.clone();
        c.on_remove(move |host| send3(json!({"cmd": "test_site_remove", "host": host.as_str()})));
        let (send4, weak4) = (send.clone(), app.as_weak());
        c.on_method_changed(move || {
            let Some(a) = weak4.upgrade() else { return };
            let i = a.global::<Conn>().get_method().max(0) as usize;
            let method = proxydock_core::probe::TEST_METHODS.get(i).copied().unwrap_or("auto");
            send4(json!({"cmd": "conn_method", "method": method}));
        });
        // a column's header clicked: by it upwards, again downwards; the # column goes back to the sites' order
        let weak = app.as_weak();
        c.on_sort(move |col| {
            CONN.with(|s| {
                let mut s = s.borrow_mut();
                if col == 0 || s.sort_col != col {
                    s.sort_col = col;
                    s.sort_desc = false;
                } else {
                    s.sort_desc = !s.sort_desc;
                }
            });
            if let Some(a) = weak.upgrade() {
                conn_rows(&a);
            }
        });
        let weak = app.as_weak();
        c.on_proxy_changed(move || {
            if let Some(a) = weak.upgrade() {
                conn_sync(&a);
            }
        });
        let (send5, weak5) = (send.clone(), app.as_weak());
        c.on_pings_changed(move || {
            let Some(a) = weak5.upgrade() else { return };
            let i = a.global::<Conn>().get_pings().max(0) as usize;
            let n = proxydock_core::speedtest::TEST_PINGS.get(i).copied().unwrap_or(5);
            send5(json!({"cmd": "conn_pings", "pings": n}));
        });
        c.on_tab_changed(|| {});
        // the speed test: start (after a short pause, as the connection test), its choices, the user's servers
        let sp = app.global::<Speed>();
        let (send6, weak) = (send.clone(), app.as_weak());
        sp.on_start(move || {
            let Some(a) = weak.upgrade() else { return };
            let busy = SPEED.with(|s| {
                let s = s.borrow();
                s.busy || s.preparing || s.cooldown > 0
            });
            if busy || speed_selected(&a).is_none() {
                return;
            }
            // (the choices as typed: a size not yet confirmed counts)
            send6(speed_choices(&a));
            SPEED.with(|s| s.borrow_mut().preparing = true);
            speed_sync(&a);
            let (send, weak) = (send6.clone(), a.as_weak());
            slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                let Some(a) = weak.upgrade() else { return };
                match speed_selected(&a) {
                    Some((target, _)) => send(json!({"cmd": "speed_test", "target": target})),
                    None => {
                        SPEED.with(|s| s.borrow_mut().preparing = false);
                        speed_sync(&a);
                    }
                }
            });
        });
        let (send7, weak) = (send.clone(), app.as_weak());
        sp.on_settings_changed(move || {
            if let Some(a) = weak.upgrade() {
                send7(speed_choices(&a));
            }
        });
        let weak = app.as_weak();
        sp.on_target_changed(move || {
            if let Some(a) = weak.upgrade() {
                speed_sync(&a);
            }
        });
        let weak = app.as_weak();
        sp.on_chart_resized(move || {
            if let Some(a) = weak.upgrade() {
                speed_chart(&a, None);
            }
        });
        let (send8, weak) = (send.clone(), app.as_weak());
        sp.on_add_server(move || {
            let Some(a) = weak.upgrade() else { return };
            let sp = a.global::<Speed>();
            send8(json!({"cmd": "speed_server_add", "name": sp.get_add_name().as_str(),
                         "download": sp.get_add_down().as_str(), "upload": sp.get_add_up().as_str()}));
            sp.set_adding(false);
        });
        let (send9, weak) = (send.clone(), app.as_weak());
        sp.on_remove_server(move || {
            let Some(a) = weak.upgrade() else { return };
            let i = a.global::<Speed>().get_server().max(0) as usize;
            let id = SPEED.with(|s| s.borrow().servers.get(i).cloned().flatten());
            if let Some(id) = id {
                send9(json!({"cmd": "speed_server_remove", "id": id}));
            }
        });
        let weak = app.as_weak();
        sp.on_copy(move || {
            let Some(a) = weak.upgrade() else { return };
            let text = SPEED.with(|s| s.borrow().text.clone());
            if set_clipboard_text(&text) {
                show_toast(&a, &tr("Copied"), true, 2.5);
            } else {
                show_toast(&a, &tr("Cannot use the clipboard"), false, 5.0);
            }
        });
    }
    {
        // how to use, about, licenses
        let i = app.global::<Info>();
        let weak = app.as_weak();
        i.on_open_url(move |url| {
            // only web addresses (the how-to's links and the project's pages)
            if url.starts_with("https://")
                && let (Err(e), Some(a)) = (open_with_system(&url), weak.upgrade())
            {
                show_toast(&a, &e.to_string(), false, 5.0);
            }
        });
        let weak = app.as_weak();
        i.on_open_dir(move |dir| {
            let _ = std::fs::create_dir_all(dir.as_str());
            if let (Err(e), Some(a)) = (open_with_system(&dir), weak.upgrade()) {
                show_toast(&a, &format!("{}: {e}", tr("Cannot open the folder")), false, 5.0);
            }
        });
        let weak = app.as_weak();
        i.on_pick_help_tab(move |n| {
            let Some(a) = weak.upgrade() else { return };
            let blocks = HELP.with(|h| h.borrow().get(n.max(0) as usize).cloned());
            if let Some(blocks) = blocks {
                let i = a.global::<Info>();
                i.set_help_tab(n);
                i.set_help(ModelRc::new(VecModel::from(blocks)));
            }
        });
        let weak = app.as_weak();
        i.on_show_licenses(move || {
            if let Some(a) = weak.upgrade() {
                show_license(&a);
                a.set_page(9);
            }
        });
        let weak = app.as_weak();
        i.on_lic_picked(move || {
            if let Some(a) = weak.upgrade() {
                show_license(&a);
            }
        });
        let weak = app.as_weak();
        i.on_lic_open_folder(move || {
            if let (Err(e), Some(a)) = (open_with_system(&license_dir().display().to_string()), weak.upgrade()) {
                show_toast(&a, &format!("{}: {e}", tr("Cannot open the folder")), false, 5.0);
            }
        });
    }
    {
        // the QR dialog's Copy: its text to the clipboard
        let weak = app.as_weak();
        app.global::<Qr>().on_copy(move || {
            let Some(a) = weak.upgrade() else { return };
            if set_clipboard_text(a.global::<Qr>().get_text().as_str()) {
                show_toast(&a, &tr("Copied"), true, 2.5);
            } else {
                show_toast(&a, &tr("Cannot use the clipboard"), false, 5.0);
            }
        });
    }
    {
        // updates: check, then download (or the release page), then install
        let u = app.global::<Upd>();
        let send_c = send.clone();
        u.on_check(move || send_c(json!({"cmd": "update_check"})));
        let (send_a, weak) = (send.clone(), app.as_weak());
        u.on_act(move || match UPDATE_PAGE.with(|p| p.borrow().clone()) {
            Some(page) => {
                let _ = open_with_system(&page);
            }
            None => {
                if let Some(a) = weak.upgrade() {
                    let u = a.global::<Upd>();
                    u.set_progress(0.0);
                    u.set_progress_text(tr("Starting…").into());
                    u.set_downloading(true);
                }
                send_a(json!({"cmd": "update_download"}));
            }
        });
        let send_x = send.clone();
        u.on_cancel(move || send_x(json!({"cmd": "update_cancel"})));
        let send_i = send.clone();
        u.on_install(move || {
            let path = UPDATE_FILE.with(|f| f.borrow().clone());
            send_i(json!({"cmd": "update_install", "path": path}));
        });
        let send_f = send.clone();
        u.on_fallback(move || send_f(json!({"cmd": "update_fallback"})));
        let send_d = send.clone();
        u.on_dismiss_failure(move || send_d(json!({"cmd": "update_failure_seen"})));
    }
    {
        let w = writer.clone();
        app.on_stop_all(move || {
            let _ = ipc::send(&mut w.lock().unwrap(), &json!({"cmd": "stop_all"}));
        });
    }

    // the core's events, read on a thread and applied on the UI thread in batches: everything that arrived
    // since the last update is applied at once (a burst of log lines is one model change and one redraw)
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let queue: Arc<Mutex<Vec<Value>>> = Arc::default();
        for v in ipc::messages(stream) {
            let first = {
                let mut q = queue.lock().unwrap();
                q.push(v);
                q.len() == 1
            };
            if !first {
                // an update is already on its way and takes this one too
                continue;
            }
            let weak = weak.clone();
            let queue = queue.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = weak.upgrade() else { return };
                let batch = std::mem::take(&mut *queue.lock().unwrap());
                for v in batch {
                    MODELS.with(|m| {
                        let Some(m) = m.borrow().clone() else { return };
                        match v["ev"].as_str().unwrap_or("") {
                            "profiles" => show_profiles(&app, &v["profiles"]),
                            "lock" | "lock_confirm" | "lock_error" | "lock_phrase" | "lock_net" | "lock_otp"
                            | "lock_otp_new" => ui_lock::event(&app, &v),
                            "hello" => {
                                show_profiles(&app, &v["profiles"]);
                                ui_lock::show(&app, &v["lock"]);
                                // (a hello again after an unlock can take it away: it was asked before the settings opened)
                                app.global::<Welcome>().set_open(v["welcome"] == json!(true));
                                if v["add_menu"].is_object() {
                                    let t = app.global::<CanvasText>();
                                    t.set_inbounds(type_leaves(&v["add_menu"]["inbounds"]));
                                    t.set_outbounds(type_leaves(&v["add_menu"]["outbounds"]));
                                    let templates: Vec<MenuLeaf> = v["add_menu"]["templates"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .enumerate()
                                        .map(|(i, x)| MenuLeaf {
                                            checked: false,
                                            action: i.to_string().into(),
                                            title: format!(
                                                "{}  —  {}",
                                                x[0].as_str().unwrap_or(""),
                                                x[1].as_str().unwrap_or("")
                                            )
                                            .into(),
                                        })
                                        .collect();
                                    t.set_templates(ModelRc::new(VecModel::from(templates)));
                                    t.set_snippets(snippet_leaves(&v["add_menu"]["snippets"]));
                                }
                                proxydock_core::i18n::apply(&v);
                                apply_fonts(&app, v["language"].as_str().unwrap_or("en"));
                                labels(&app);
                                m.cards.set_vec(
                                    v["cards"].as_array().into_iter().flatten().map(card_row).collect::<Vec<_>>(),
                                );
                                log_sources(
                                    &app,
                                    &m.cards.iter().map(|c| (c.id.to_string(), c.name.to_string())).collect::<Vec<_>>(),
                                );
                                m.add_logs(v["logs"].as_array().map(Vec::as_slice).unwrap_or(&[]));
                                m.set_stats(&v["stats"]);
                                show_latency(&app, &m, &v["latency"]);
                                m.set_canvas(&v["canvas"]);
                                show_notes(&app, &v["canvas"]);
                                reproject(&app, &m);
                                apply_z(&m);
                                app.set_pc_state(v["canvas"]["pc_status"][0].as_str().unwrap_or("off").into());
                                app.set_pc_text(v["canvas"]["pc_status"][1].as_str().unwrap_or("").into());
                                show_settings(&app, &v["settings"]);
                                stats_history(&v["history"]);
                                stats_push(&v["stats"], &Value::Null);
                                conn_sites(&app, &v["conn"]);
                                conn_cards(&app, &m);
                                show_about(&app, &v["about"]);
                                show_update(&app, &v["update"]);
                                stats_render(&app, &running_cards(&m));
                                app.set_can_undo(v["undo"] == json!(true));
                                app.set_can_redo(v["redo"] == json!(true));
                                // debug builds: PROXYDOCK_EDIT=<block id>[,<button>] opens its editor (screenshots without clicking)
                                if cfg!(debug_assertions)
                                    && let Ok(id) = std::env::var("PROXYDOCK_EDIT")
                                {
                                    EDIT_REQUEST.with(|r| *r.borrow_mut() = Some(id));
                                }
                            }
                            "flow" => {
                                m.set_flow(&v);
                                start_flow_dots(&app);
                            }
                            "graph" => {
                                m.cards.set_vec(
                                    v["cards"].as_array().into_iter().flatten().map(card_row).collect::<Vec<_>>(),
                                );
                                m.set_canvas(&v["canvas"]);
                                show_notes(&app, &v["canvas"]);
                                reproject(&app, &m);
                                apply_z(&m);
                                app.set_pc_state(v["canvas"]["pc_status"][0].as_str().unwrap_or("off").into());
                                app.set_pc_text(v["canvas"]["pc_status"][1].as_str().unwrap_or("").into());
                                log_sources(
                                    &app,
                                    &m.cards.iter().map(|c| (c.id.to_string(), c.name.to_string())).collect::<Vec<_>>(),
                                );
                                stats_meta(&v["stat_meta"]);
                                conn_cards(&app, &m);
                            }
                            "form" => {
                                let id = v["id"].as_str().unwrap_or("").to_string();
                                EDITOR.with(|e| {
                                    let mut e = e.borrow_mut();
                                    let fresh = e.id != id || app.get_page() != 3;
                                    if fresh {
                                        // a fresh editor
                                        e.id = id;
                                        e.back_to = app.get_page();
                                    }
                                    // the core's draft has every value typed so far
                                    e.values.clear();
                                    e.core_dirty = v["dirty"] == json!(true);
                                });
                                let rows = field_rows(v["fields"].as_array().map(Vec::as_slice).unwrap_or(&[]));
                                app.set_form_dirty(EDITOR.with(|e| e.borrow().dirty()));
                                app.set_form_fields(ModelRc::new(VecModel::from(rows)));
                                app.set_form_title(v["title"].as_str().unwrap_or("").into());
                                app.set_form_errors(ModelRc::default());
                                app.set_page(3);
                            }
                            "notice" => {
                                let (title, text) =
                                    (v["title"].as_str().unwrap_or(""), v["text"].as_str().unwrap_or(""));
                                // a short result (port free, connection works...): a snackbar at the bottom; a
                                // success says just what it found, a failure also what failed
                                let ok = v["ok"] == json!(true);
                                let msg = match (text.is_empty(), ok) {
                                    (true, _) => title.to_string(),
                                    (false, true) => text.to_string(),
                                    (false, false) => format!("{title}\n{text}"),
                                };
                                show_toast(&app, &msg, ok, if ok { 4.0 } else { 7.0 });
                            }
                            // a file to save (a WireGuard device's .conf): Windows' save dialog, then written
                            "save_file" => {
                                let (name, text) = (
                                    v["name"].as_str().unwrap_or("").to_string(),
                                    v["text"].as_str().unwrap_or("").to_string(),
                                );
                                let (owner, weak) = (owner_hwnd(&app), app.as_weak());
                                std::thread::spawn(move || {
                                    let Some(path) = proxydock::filedlg::save(
                                        owner,
                                        &tr("Save .conf"),
                                        &tr("WireGuard config (*.conf)"),
                                        &name,
                                    ) else {
                                        return;
                                    };
                                    let result = std::fs::write(&path, text);
                                    let _ = weak.upgrade_in_event_loop(move |a| match result {
                                        Ok(()) => {
                                            show_toast(&a, &format!("{}\n{}", tr("Saved"), path.display()), true, 3.0)
                                        }
                                        Err(e) => show_toast(&a, &e.to_string(), false, 6.0),
                                    });
                                });
                            }
                            "pick_programs" => open_picker(&app, v["key"].as_str().unwrap_or("")),
                            "warn" => show_toast(&app, v["message"].as_str().unwrap_or(""), false, 6.0),
                            // the tray's status panel opened this window on a page (it is in front already)
                            "go" => {
                                let page = v["page"].as_i64().unwrap_or(0) as i32;
                                // (the editor keeps its unsaved changes: its bar shakes instead)
                                if app.get_page() == EDITOR_PAGE && app.get_form_dirty() {
                                    app.invoke_shake_bar();
                                } else {
                                    if app.get_page() == EDITOR_PAGE {
                                        app.invoke_form_leave();
                                    }
                                    jump(&app, if page == 0 { 10 } else { page });
                                }
                            }
                            // the tray's "Close window", or "Restart now": keep the place, end this process only
                            "close_window" => {
                                save_window_state(&app);
                                let _ = app.hide();
                                let _ = slint::quit_event_loop();
                            }
                            "restart_needed" => show_toast_action(
                                &app,
                                v["message"].as_str().unwrap_or(""),
                                &tr("Restart now"),
                                "restart",
                                15.0,
                            ),
                            // text to hand to another program (a WireGuard device's config): onto the clipboard
                            "show_text" => {
                                if set_clipboard_text(v["text"].as_str().unwrap_or("")) {
                                    show_toast(&app, &tr("Copied"), true, 2.5);
                                } else {
                                    show_toast(&app, &tr("Cannot use the clipboard"), false, 5.0);
                                }
                            }
                            "show_qr" => {
                                show_qr(&app, v["title"].as_str().unwrap_or(""), v["text"].as_str().unwrap_or(""))
                            }
                            "form_errors" => {
                                let errs: Vec<SharedString> = v["errors"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .map(SharedString::from)
                                    .collect();
                                app.set_form_errors(ModelRc::new(VecModel::from(errs)));
                            }
                            "form_saved" => {
                                app.set_form_errors(ModelRc::default());
                                app.set_page(EDITOR.with(|e| e.borrow().back_to));
                            }
                            "error" => show_toast(&app, v["message"].as_str().unwrap_or(""), false, 5.0),
                            // a settings change (Python `on_notify` while the window is open: an InfoBar for 2.5 s)
                            "info" => show_toast(&app, v["message"].as_str().unwrap_or(""), true, 2.5),
                            "snippets" => app.global::<CanvasText>().set_snippets(snippet_leaves(&v["list"])),
                            "latency" => show_latency(&app, &m, &v["latency"]),
                            "route" => show_route(&app, &m, &v),
                            "connections" => {
                                CONNS.with(|c| *c.borrow_mut() = v["list"].clone());
                                conns_render(&app);
                            }
                            "usage_series" => {
                                STATS.with(|s| s.borrow_mut().usage = v.clone());
                                stats_render(&app, &running_cards(&m));
                            }
                            "rule_test" => {
                                app.global::<RuleTest>().set_result(v["text"].as_str().unwrap_or("").into());
                                let ways: std::collections::HashSet<usize> = v["links"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|l| l.as_u64())
                                    .map(|l| l as usize)
                                    .collect();
                                ROUTE_SEQ.with(|n| n.set(n.get() + 1));
                                set_route(&m, (!ways.is_empty()).then_some(&ways));
                            }
                            "settings" => show_settings(&app, &v["settings"]),
                            "web_cert" => {
                                app.global::<Settings>().set_certread(v["text"].as_str().unwrap_or("").into())
                            }
                            "web_acme" => {
                                app.global::<Settings>().set_acmestatus(v["text"].as_str().unwrap_or("").into())
                            }
                            "bypass_consent" => open_bypass_consent(&app, &v),
                            "language" => {
                                proxydock_core::i18n::apply(&v);
                                apply_fonts(&app, v["language"].as_str().unwrap_or("en"));
                                labels(&app);
                            }
                            "undo" => {
                                app.set_can_undo(v["undo"] == json!(true));
                                app.set_can_redo(v["redo"] == json!(true));
                            }
                            "card" => {
                                m.set_card(&v["card"]);
                                conn_cards(&app, &m);
                                home_render(&app, &m);
                            }
                            "stats" => {
                                m.set_stats(&v["stats"]);
                                // (the update speed the graph's menu set: paused keeps nothing)
                                let draw = STATS.with(|s| {
                                    let mut s = s.borrow_mut();
                                    s.ticks += 1;
                                    !s.paused && s.ticks >= s.every.max(1)
                                });
                                if !STATS.with(|s| s.borrow().paused) {
                                    stats_push(&v["stats"], &v["point"]);
                                }
                                usage_ask(&app, false);
                                // (the live connections page asks once a second while it is shown)
                                if app.get_page() == 11 {
                                    CORE_SEND.with(|c| {
                                        if let Some(f) = c.borrow().as_ref() {
                                            f(json!({"cmd": "connections"}));
                                        }
                                    });
                                }
                                if draw {
                                    STATS.with(|s| s.borrow_mut().ticks = 0);
                                    stats_render(&app, &running_cards(&m));
                                }
                                home_render(&app, &m);
                            }
                            "conn_sites" => conn_sites(&app, &v["conn"]),
                            "about" => show_about(&app, &v["about"]),
                            "update" => show_update(&app, &v["update"]),
                            "update_dialog" => app.global::<Upd>().set_dialog(true),
                            "update_progress" => {
                                let (done, total) =
                                    (v["done"].as_f64().unwrap_or(0.0), v["total"].as_f64().unwrap_or(0.0));
                                let u = app.global::<Upd>();
                                u.set_progress(if total > 0.0 { (done / total) as f32 } else { 0.0 });
                                let mb = |n: f64| format!("{:.1} MB", n / (1024.0 * 1024.0));
                                u.set_progress_text(
                                    if total > 0.0 { format!("{} / {}", mb(done), mb(total)) } else { mb(done) }.into(),
                                );
                            }
                            "update_ready" => {
                                let u = app.global::<Upd>();
                                u.set_downloading(false);
                                let path = v["path"].as_str().unwrap_or("");
                                UPDATE_FILE.with(|f| *f.borrow_mut() = path.to_string());
                                // (Windows' program archive: only the changed files, the proxies keep running)
                                if path.ends_with(".zip") && cfg!(windows) {
                                    u.set_t_install_text(
                                        tr("ProxyDock restarts with the new version. Running proxies keep running.")
                                            .into(),
                                    );
                                } else {
                                    install_text(&u);
                                }
                                u.set_ask_install(!path.is_empty());
                            }
                            "conn_start" | "conn_result" | "conn_done" => conn_event(&app, &v),
                            "speed_info" | "speed_open" | "speed_start" | "speed_progress" | "speed_result" => {
                                speed_event(&app, &v)
                            }
                            "log" => m.add_logs(v["entries"].as_array().map(Vec::as_slice).unwrap_or(&[])),
                            _ => {}
                        }
                        app.set_log_count(m.logs.row_count() as i32);
                    });
                }
            });
        }
        // the core quit (or crashed): nothing left to show
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    });
    MODELS.with(|m| *m.borrow_mut() = Some(models.clone()));

    {
        // the arrows a control leaves (Keys.move): Tab / Shift+Tab, so they go where Tab goes and the focus ring
        // shows (after this key, not inside its handling)
        let weak = app.as_weak();
        app.global::<Keys>().on_move(move |d| {
            let weak = weak.clone();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                let Some(a) = weak.upgrade() else { return };
                let key: SharedString =
                    if d > 0 { slint::platform::Key::Tab } else { slint::platform::Key::Backtab }.into();
                a.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: key.clone() });
                a.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text: key });
            });
        });
    }
    if cfg!(debug_assertions) {
        let send = send.clone();
        let t = slint::Timer::default();
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(200), move || {
            if let Some(req) = EDIT_REQUEST.with(|r| r.borrow_mut().take()) {
                // "<id>" or "<id>,<button>": the button is pressed once the editor is open
                let (id, action) = req.split_once(',').unwrap_or((&req, ""));
                send(json!({"cmd": "edit_open", "id": id}));
                if !action.is_empty() {
                    send(json!({"cmd": "edit_action", "id": id, "action": action, "values": {}}));
                }
            }
        });
        std::mem::forget(t);
    }
    app.show()?;
    app.global::<NodeEditorComputations>().invoke_viewport_resized(app.get_width_(), app.get_height_());
    // the native window exists once the event loop runs: colour its title bar then, and again on theme changes
    {
        // (winit makes the native window a moment after the loop starts: try until it is there, for 2 s)
        let weak = app.as_weak();
        let tries = std::cell::Cell::new(0);
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(50), move || {
            tries.set(tries.get() + 1);
            let Some(a) = weak.upgrade() else { return };
            if has_native_window(&a) || tries.get() > 40 {
                apply_title_bar(&a);
                #[cfg(windows)]
                caption::install(&a);
                // macOS: the bar beside the window buttons (they stay the system's, on the left)
                if mac_merged_bar() {
                    a.set_caption_h(48.0); // (as Windows 11's bar)
                    a.set_merged_bar(true);
                    a.set_own_buttons(false);
                    a.set_caption_inset(72.0);
                }
                restore_window_state(&a);
                // (started from the tray or a second start: in front of the window in use, not behind it)
                proxydock::front::bring_to_front(owner_hwnd(&a), a.get_pinned());
                #[cfg(windows)]
                nav_hook::install(owner_hwnd(&a));
                FIRST_PAINT.with(|t| t.stop());
            }
        });
        FIRST_PAINT.with(|t| *t.borrow_mut() = Some(timer));
        let weak = app.as_weak();
        app.on_theme_changed(move || {
            if let Some(a) = weak.upgrade() {
                apply_title_bar(&a);
            }
        });
    }
    slint::run_event_loop()
}

thread_local! {
    static MODELS: std::cell::RefCell<Option<Rc<Models>>> = const { std::cell::RefCell::new(None) };
}

// --- statistics page (Python ui/stats.py): the last minute kept here, the graph drawn as SVG paths ---

const STAT_POINTS: usize = 60;
/// line colours for cards and blocks without a colour of their own (Python `stats.LINE_COLORS`)
const LINE_COLORS: [&str; 10] =
    ["#4f8ef7", "#e8912d", "#57ab5a", "#b76de0", "#e5534b", "#39c5bb", "#d9b92f", "#e26ba5", "#7c6cf2", "#9aa0a6"];

#[derive(Default)]
struct StatState {
    /// card id ("" = all) -> (up, down) per second
    hist: HashMap<String, std::collections::VecDeque<(f64, f64)>>,
    /// outbound block id -> up + down per second
    exits: HashMap<String, std::collections::VecDeque<f64>>,
    cards: Vec<(String, String, String)>,
    exit_meta: Vec<(String, String, String)>,
    /// the core's latest counters (stats_json) and this second's rates
    latest: Value,
    point: Value,
    /// the ids behind the choice box (0 = all)
    choice_ids: Vec<String>,
    /// how often the page is drawn (every `every` seconds; 0 = every second) and whether it is paused (the
    /// seconds paused are not kept), and the seconds since it was last drawn
    every: u32,
    paused: bool,
    ticks: u32,
    /// the graph's lines as last drawn (name, values), for copying them
    shown: Vec<(String, Vec<f64>)>,
    /// the last usage_series answer (a range past the live minute), what it was asked for, and the seconds since
    usage: Value,
    usage_asked: (i32, i32, String),
    usage_age: u32,
}

thread_local! {
    static STATS: std::cell::RefCell<StatState> = std::cell::RefCell::new(StatState::default());
    /// the core's last list of live connections
    static CONNS: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
    /// sends a command to the core (set once the connection is up), for asking for usage from the stats page
    static CORE_SEND: std::cell::RefCell<Option<CoreSend>> = const { std::cell::RefCell::new(None) };
}

type CoreSend = Rc<dyn Fn(Value)>;

// --- the Routines page ---

/// a hand-picked group a routine can pick a member of: (id, name, [(member id, name)])
type RoutineGroupPick = (String, String, Vec<(String, String)>);

#[derive(Default)]
struct RoutineState {
    /// the routines as shown (half-made ones too)
    list: Vec<proxydock_core::routines::Routine>,
    /// the routines last sent (the settings coming back with them do not reload the page)
    sent: Option<Value>,
    /// the networks now: a Wi-Fi name, a network name, an address, a gateway
    ssid: String,
    name: String,
    ip: String,
    gateway: String,
    /// the routines active now (by id)
    active: Vec<String>,
    /// what actions can pick: profiles and switches (names), cards (id, name), groups (id, name, members)
    profiles: Vec<String>,
    switches: Vec<String>,
    cards: Vec<(String, String)>,
    groups: Vec<RoutineGroupPick>,
}

thread_local! {
    static ROUTINES: std::cell::RefCell<RoutineState> = std::cell::RefCell::new(RoutineState::default());
    /// typing: sent after a pause (a half-typed name is not a routine to act on)
    static ROUTINE_TIMER: slint::Timer = slint::Timer::default();
}

/// "2.0" -> [2, 0] ("" -> [], the top group)
fn routine_path(p: &str) -> Vec<usize> {
    p.split('.').filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect()
}

/// the group at `path` (each step a group condition of the one before)
fn routine_group<'a>(
    g: &'a mut proxydock_core::routines::Group,
    path: &[usize],
) -> Option<&'a mut proxydock_core::routines::Group> {
    use proxydock_core::routines::CondKind;
    match path.split_first() {
        None => Some(g),
        Some((k, rest)) => match &mut g.items.get_mut(*k)?.kind {
            CondKind::Group { group } => routine_group(group, rest),
            _ => None,
        },
    }
}

/// the condition at `path`
fn routine_cond<'a>(
    g: &'a mut proxydock_core::routines::Group,
    path: &[usize],
) -> Option<&'a mut proxydock_core::routines::Cond> {
    let (last, parent) = path.split_last()?;
    routine_group(g, parent)?.items.get_mut(*last)
}

/// the routines a routine can look at or run: the others, not "any other network" (id, title)
fn routine_others(list: &[proxydock_core::routines::Routine], me: usize) -> Vec<(String, String)> {
    list.iter()
        .enumerate()
        .filter(|(j, r)| *j != me && !r.fallback)
        .map(|(_, r)| (r.id.clone(), proxydock_core::routines::title(r)))
        .collect()
}

/// a list to choose from, and where `cur` is in it (`cur` itself added when it is not one of them)
fn routine_choices(list: &[(String, String)], cur: &str) -> (ModelRc<SharedString>, i32) {
    let mut names: Vec<SharedString> = list.iter().map(|(_, n)| SharedString::from(n.as_str())).collect();
    let index = match list.iter().position(|(id, n)| id == cur || (!cur.is_empty() && n.eq_ignore_ascii_case(cur))) {
        Some(p) => p as i32,
        None if !cur.is_empty() => {
            names.push(cur.into());
            names.len() as i32 - 1
        }
        None => -1,
    };
    (ModelRc::new(VecModel::from(names)), index)
}

/// a routine's conditions as rows: each group's head, its conditions (groups a step in), its end
fn routine_cond_rows(
    g: &proxydock_core::routines::Group,
    path: &str,
    depth: i32,
    not: bool,
    fallback: bool,
    others: &[(String, String)],
    out: &mut Vec<RoutineCond>,
) {
    use proxydock_core::routines::CondKind;
    let empty = || ModelRc::new(VecModel::from(Vec::<SharedString>::new()));
    let row = |row: i32, path: &str, depth: i32| RoutineCond {
        row,
        path: path.into(),
        depth,
        kind: 0,
        not: false,
        text: "".into(),
        text2: "".into(),
        days: ModelRc::new(VecModel::from(vec![false; 7])),
        choices: empty(),
        index: -1,
        all_index: 0,
    };
    out.push(RoutineCond {
        not,
        all_index: if fallback {
            2
        } else if g.all {
            0
        } else {
            1
        },
        ..row(1, path, depth)
    });
    if fallback {
        return;
    }
    for (k, c) in g.items.iter().enumerate() {
        let p = if path.is_empty() { k.to_string() } else { format!("{path}.{k}") };
        let mut r = RoutineCond { not: c.not, ..row(0, &p, depth) };
        match &c.kind {
            CondKind::Group { group } => {
                routine_cond_rows(group, &p, depth + 1, c.not, false, others, out);
                continue;
            }
            CondKind::Wired => r.kind = 0,
            CondKind::Wifi { name } => (r.kind, r.text) = (1, name.as_str().into()),
            CondKind::Network { name } => (r.kind, r.text) = (2, name.as_str().into()),
            CondKind::Range { cidr } => (r.kind, r.text) = (3, cidr.as_str().into()),
            CondKind::Gateway { ip } => (r.kind, r.text) = (4, ip.as_str().into()),
            CondKind::Offline => r.kind = 5,
            CondKind::Time { from, to } => (r.kind, r.text, r.text2) = (6, from.as_str().into(), to.as_str().into()),
            CondKind::Days { days } => {
                r.kind = 7;
                r.days = ModelRc::new(VecModel::from((0..7).map(|d| days & (1 << d) != 0).collect::<Vec<_>>()));
            }
            CondKind::Routine { id } => {
                r.kind = 8;
                (r.choices, r.index) = routine_choices(others, id);
            }
        }
        out.push(r);
    }
    out.push(row(2, path, depth));
}

/// a routine's actions as rows
fn routine_action_rows(
    acts: &[proxydock_core::routines::Action],
    st: &RoutineState,
    me: usize,
) -> ModelRc<RoutineAction> {
    use proxydock_core::routines::Action;
    let named = |l: &[String]| l.iter().map(|n| (n.clone(), n.clone())).collect::<Vec<_>>();
    let empty = || ModelRc::new(VecModel::from(Vec::<SharedString>::new()));
    let rows: Vec<RoutineAction> = acts
        .iter()
        .map(|a| {
            let mut r =
                RoutineAction { kind: 0, choices: empty(), index: -1, choices2: empty(), index2: -1, text: "".into() };
            match a {
                Action::Profile { name } => (r.choices, r.index) = routine_choices(&named(&st.profiles), name),
                Action::Switch { name, on } => {
                    r.kind = if *on { 1 } else { 2 };
                    (r.choices, r.index) = routine_choices(&named(&st.switches), name);
                }
                Action::Power { on } => r.kind = if *on { 3 } else { 4 },
                Action::Card { id, start } => {
                    r.kind = if *start { 5 } else { 6 };
                    (r.choices, r.index) = routine_choices(&st.cards, id);
                }
                Action::Member { group, member } => {
                    r.kind = 7;
                    let groups: Vec<(String, String)> =
                        st.groups.iter().map(|(i, n, _)| (i.clone(), n.clone())).collect();
                    (r.choices, r.index) = routine_choices(&groups, group);
                    let members =
                        st.groups.iter().find(|(i, _, _)| i == group).map(|(_, _, m)| m.clone()).unwrap_or_default();
                    (r.choices2, r.index2) = routine_choices(&members, member);
                }
                Action::Notify { text } => (r.kind, r.text) = (8, text.as_str().into()),
                Action::Run { id } => {
                    r.kind = 9;
                    (r.choices, r.index) = routine_choices(&routine_others(&st.list, me), id);
                }
            }
            r
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

/// the cards from the routines (each change that adds, removes or re-kinds something)
fn routines_show(app: &App) {
    let rows: Vec<RoutineRow> = ROUTINES.with(|st| {
        let st = st.borrow();
        st.list
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let mut conds = vec![];
                routine_cond_rows(&x.when, "", 0, false, x.fallback, &routine_others(&st.list, i), &mut conds);
                RoutineRow {
                    title: proxydock_core::routines::title(x).into(),
                    name: x.name.as_str().into(),
                    on: x.on,
                    active: st.active.contains(&x.id),
                    fallback: x.fallback,
                    conds: ModelRc::new(VecModel::from(conds)),
                    then: routine_action_rows(&x.then, &st, i),
                    otherwise: routine_action_rows(&x.otherwise, &st, i),
                }
            })
            .collect()
    });
    app.global::<Routines>().set_rows(ModelRc::new(VecModel::from(rows)));
}

/// the routines, to the core
fn routines_send() {
    let v = ROUTINES.with(|st| {
        let mut st = st.borrow_mut();
        proxydock_core::routines::ensure_ids(&mut st.list);
        let v = serde_json::to_value(&st.list).unwrap_or_default();
        st.sent = Some(v.clone());
        v
    });
    CORE_SEND.with(|c| {
        if let Some(f) = c.borrow().as_ref() {
            f(json!({"cmd": "routines_save", "routines": v}));
        }
    });
}

/// the saved profiles: what "load profile" can pick
fn routines_profiles(app: &App, list: Vec<String>) {
    let changed = ROUTINES.with(|st| {
        let mut st = st.borrow_mut();
        let c = st.profiles != list;
        st.profiles = list;
        c
    });
    if changed {
        routines_show(app);
    }
}

/// the settings came: the networks, what actions can pick, which routines are active, and the routines unless
/// they are the ones this page just sent
fn routines_from_settings(app: &App, v: &Value) {
    let vals = &v["values"];
    let r = app.global::<Routines>();
    r.set_now(vals["network_now"].as_str().unwrap_or("").into());
    let problems: Vec<String> = vals["routines_problems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(String::from))
        .collect();
    r.set_error(problems.join("\n").into());
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    let pairs = |x: &Value| -> Vec<(String, String)> {
        x.as_array().into_iter().flatten().map(|c| (s(&c["id"]), s(&c["name"]))).collect()
    };
    let routines = vals["routines"].clone();
    let redraw = ROUTINES.with(|st| {
        let mut st = st.borrow_mut();
        let links = vals["network_links"].as_array().cloned().unwrap_or_default();
        st.ssid = links.iter().map(|l| s(&l["ssid"])).find(|x| !x.is_empty()).unwrap_or_default();
        st.name = s(&vals["network_name"]);
        st.ip = s(&vals["network_ip"]);
        st.gateway = s(&vals["network_gateway"]);
        let t = &vals["routine_targets"];
        let cards = pairs(&t["cards"]);
        let groups: Vec<RoutineGroupPick> = t["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|g| (s(&g["id"]), s(&g["name"]), pairs(&g["members"])))
            .collect();
        let switches = strings_of(&v["hotkeys"]["switches"]).iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let active: Vec<String> = vals["routines_active"].as_array().into_iter().flatten().map(s).collect();
        let mut redraw = st.cards != cards || st.groups != groups || st.switches != switches;
        let flags = st.active != active;
        (st.cards, st.groups, st.switches, st.active) = (cards, groups, switches, active);
        if routines.is_array() && st.sent.as_ref() != Some(&routines) {
            st.list = serde_json::from_value(routines.clone()).unwrap_or_default();
            st.sent = Some(routines);
            redraw = true;
        }
        let flags: Vec<bool> = if flags { st.list.iter().map(|x| st.active.contains(&x.id)).collect() } else { vec![] };
        (redraw, flags)
    });
    match redraw {
        (true, _) => routines_show(app),
        // (only which are active: the cards stay, so a field being typed in keeps its focus)
        (false, flags) if !flags.is_empty() => {
            let rows = r.get_rows();
            for (k, a) in flags.into_iter().enumerate() {
                if let Some(mut row) = rows.row_data(k)
                    && row.active != a
                {
                    row.active = a;
                    rows.set_row_data(k, row);
                }
            }
        }
        _ => {}
    }
}

/// what the Routines page's buttons and fields do
fn routines_wire(app: &App) {
    use proxydock_core::routines::{Action, Cond, CondKind, Group, Routine};
    let r = app.global::<Routines>();
    // change the routines, then (when `redraw`) the cards, and send them (typing: after a pause, no redraw)
    fn change(app: &slint::Weak<App>, redraw: bool, f: impl FnOnce(&mut RoutineState)) {
        ROUTINES.with(|st| f(&mut st.borrow_mut()));
        if redraw {
            if let Some(a) = app.upgrade() {
                routines_show(&a);
            }
            ROUTINE_TIMER.with(|t| t.stop());
            routines_send();
        } else {
            ROUTINE_TIMER
                .with(|t| t.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(800), routines_send));
        }
    }
    // a change to routine `i`
    fn on(app: &slint::Weak<App>, redraw: bool, i: i32, f: impl FnOnce(&mut Routine, &RoutineState)) {
        change(app, redraw, |st| {
            let mut list = std::mem::take(&mut st.list);
            if let Some(x) = list.get_mut(i as usize) {
                f(x, st);
            }
            st.list = list;
        });
    }
    // the condition at `path` of routine `i`
    fn cond(app: &slint::Weak<App>, redraw: bool, i: i32, path: &str, f: impl FnOnce(&mut Cond, &RoutineState)) {
        let p = routine_path(path);
        on(app, redraw, i, |x, st| {
            if let Some(c) = routine_cond(&mut x.when, &p) {
                f(c, st);
            }
        });
    }
    // action `j` of routine `i`'s "then" (list 0) or "otherwise" (1)
    fn action(
        app: &slint::Weak<App>,
        redraw: bool,
        i: i32,
        list: i32,
        j: i32,
        f: impl FnOnce(&mut Action, &RoutineState, &[Routine]),
    ) {
        change(app, redraw, |st| {
            let mut all = std::mem::take(&mut st.list);
            let others = all.clone();
            if let Some(x) = all.get_mut(i as usize) {
                let acts = if list == 0 { &mut x.then } else { &mut x.otherwise };
                if let Some(a) = acts.get_mut(j as usize) {
                    f(a, st, &others);
                }
            }
            st.list = all;
        });
    }
    let w = app.as_weak();
    r.on_add({
        let w = w.clone();
        move || {
            change(&w, true, |st| {
                st.list.push(Routine {
                    when: Group { all: true, items: vec![Cond::new(CondKind::Wifi { name: String::new() })] },
                    then: vec![Action::Profile { name: String::new() }],
                    ..Default::default()
                })
            })
        }
    });
    r.on_remove({
        let w = w.clone();
        move |i| {
            change(&w, true, |st| {
                if (i as usize) < st.list.len() {
                    st.list.remove(i as usize);
                }
            })
        }
    });
    r.on_toggle({
        let w = w.clone();
        move |i, v| on(&w, true, i, |x, _| x.on = v)
    });
    r.on_move({
        let w = w.clone();
        move |i, d| {
            change(&w, true, |st| {
                let j = i + d;
                if i >= 0 && j >= 0 && (i as usize) < st.list.len() && (j as usize) < st.list.len() {
                    st.list.swap(i as usize, j as usize);
                }
            })
        }
    });
    r.on_set_name({
        let w = w.clone();
        move |i, t| on(&w, false, i, |x, _| x.name = t.trim().to_string())
    });
    r.on_set_group({
        let w = w.clone();
        move |i, path, k| {
            let p = routine_path(&path);
            on(&w, true, i, |x, _| {
                if p.is_empty() {
                    x.fallback = k == 2;
                    x.when.all = k != 1;
                } else if let Some(g) = routine_group(&mut x.when, &p) {
                    g.all = k == 0;
                }
            })
        }
    });
    r.on_add_cond({
        let w = w.clone();
        move |i, path| {
            let p = routine_path(&path);
            on(&w, true, i, |x, _| {
                if let Some(g) = routine_group(&mut x.when, &p) {
                    g.items.push(Cond::new(CondKind::Wifi { name: String::new() }));
                }
            })
        }
    });
    r.on_add_group({
        let w = w.clone();
        move |i, path| {
            let p = routine_path(&path);
            on(&w, true, i, |x, _| {
                if let Some(g) = routine_group(&mut x.when, &p) {
                    g.items.push(Cond::new(CondKind::Group {
                        group: Group { all: false, items: vec![Cond::new(CondKind::Wifi { name: String::new() })] },
                    }));
                }
            })
        }
    });
    r.on_remove_cond({
        let w = w.clone();
        move |i, path| {
            let p = routine_path(&path);
            on(&w, true, i, |x, _| {
                if let Some((last, parent)) = p.split_last()
                    && let Some(g) = routine_group(&mut x.when, parent)
                    && *last < g.items.len()
                {
                    g.items.remove(*last);
                }
            })
        }
    });
    r.on_set_not({
        let w = w.clone();
        move |i, path, v| cond(&w, true, i, &path, |c, _| c.not = v)
    });
    r.on_set_cond_kind({
        let w = w.clone();
        move |i, path, k| {
            cond(&w, true, i, &path, |c, _| {
                // (a name, a range or an address: the text stays)
                let text = match &c.kind {
                    CondKind::Wifi { name } | CondKind::Network { name } => name.clone(),
                    CondKind::Range { cidr } => cidr.clone(),
                    CondKind::Gateway { ip } => ip.clone(),
                    _ => String::new(),
                };
                c.kind = match k {
                    0 => CondKind::Wired,
                    1 => CondKind::Wifi { name: text },
                    2 => CondKind::Network { name: text },
                    3 => CondKind::Range { cidr: text },
                    4 => CondKind::Gateway { ip: text },
                    5 => CondKind::Offline,
                    6 => CondKind::Time { from: "09:00".into(), to: "18:00".into() },
                    7 => CondKind::Days { days: 0b0011111 },
                    _ => CondKind::Routine { id: String::new() },
                };
            })
        }
    });
    r.on_set_cond_text({
        let w = w.clone();
        move |i, path, t| {
            let t = t.trim().to_string();
            cond(&w, false, i, &path, |c, _| match &mut c.kind {
                CondKind::Wifi { name } | CondKind::Network { name } => *name = t,
                CondKind::Range { cidr } => *cidr = t,
                CondKind::Gateway { ip } => *ip = t,
                CondKind::Time { from, .. } => *from = t,
                _ => {}
            })
        }
    });
    r.on_set_cond_text2({
        let w = w.clone();
        move |i, path, t| {
            cond(&w, false, i, &path, |c, _| {
                if let CondKind::Time { to, .. } = &mut c.kind {
                    *to = t.trim().to_string();
                }
            })
        }
    });
    r.on_set_day({
        let w = w.clone();
        move |i, path, d, v| {
            cond(&w, true, i, &path, |c, _| {
                if let CondKind::Days { days } = &mut c.kind {
                    if v { *days |= 1 << d } else { *days &= !(1 << d) }
                }
            })
        }
    });
    r.on_set_cond_choice({
        let w = w.clone();
        move |i, path, k| {
            let ids = ROUTINES.with(|st| routine_others(&st.borrow().list, i as usize));
            cond(&w, true, i, &path, |c, _| {
                if let (CondKind::Routine { id }, Some((pick, _))) = (&mut c.kind, ids.get(k as usize)) {
                    *id = pick.clone();
                }
            })
        }
    });
    r.on_use_now({
        let w = w.clone();
        move |i, path| {
            cond(&w, true, i, &path, |c, st| match &mut c.kind {
                CondKind::Wifi { name } if !st.ssid.is_empty() => *name = st.ssid.clone(),
                CondKind::Network { name } if !st.name.is_empty() => *name = st.name.clone(),
                // an address range: this PC's /24 (IPv4)
                CondKind::Range { cidr } => {
                    if let Ok(std::net::IpAddr::V4(v4)) = st.ip.parse::<std::net::IpAddr>() {
                        let o = v4.octets();
                        *cidr = format!("{}.{}.{}.0/24", o[0], o[1], o[2]);
                    }
                }
                CondKind::Gateway { ip } if !st.gateway.is_empty() => *ip = st.gateway.clone(),
                _ => {}
            })
        }
    });
    r.on_add_action({
        let w = w.clone();
        move |i, list| {
            on(&w, true, i, |x, _| {
                let acts = if list == 0 { &mut x.then } else { &mut x.otherwise };
                acts.push(Action::Profile { name: String::new() });
            })
        }
    });
    r.on_remove_action({
        let w = w.clone();
        move |i, list, j| {
            on(&w, true, i, |x, _| {
                let acts = if list == 0 { &mut x.then } else { &mut x.otherwise };
                if (j as usize) < acts.len() {
                    acts.remove(j as usize);
                }
            })
        }
    });
    r.on_set_action_kind({
        let w = w.clone();
        move |i, list, j, k| {
            action(&w, true, i, list, j, |a, _, _| {
                // (a switch stays a switch, a card a card, when only on / off changes)
                *a = match (k, &*a) {
                    (0, Action::Profile { name }) => Action::Profile { name: name.clone() },
                    (0, _) => Action::Profile { name: String::new() },
                    (1 | 2, Action::Switch { name, .. }) => Action::Switch { name: name.clone(), on: k == 1 },
                    (1 | 2, _) => Action::Switch { name: String::new(), on: k == 1 },
                    (3 | 4, _) => Action::Power { on: k == 3 },
                    (5 | 6, Action::Card { id, .. }) => Action::Card { id: id.clone(), start: k == 5 },
                    (5 | 6, _) => Action::Card { id: String::new(), start: k == 5 },
                    (7, Action::Member { group, member }) => {
                        Action::Member { group: group.clone(), member: member.clone() }
                    }
                    (7, _) => Action::Member { group: String::new(), member: String::new() },
                    (8, Action::Notify { text }) => Action::Notify { text: text.clone() },
                    (8, _) => Action::Notify { text: String::new() },
                    _ => Action::Run { id: String::new() },
                };
            })
        }
    });
    r.on_set_action_choice({
        let w = w.clone();
        move |i, list, j, k| {
            let k = k as usize;
            action(&w, true, i, list, j, |a, st, all| match a {
                Action::Profile { name } => *name = st.profiles.get(k).cloned().unwrap_or_default(),
                Action::Switch { name, .. } => *name = st.switches.get(k).cloned().unwrap_or_default(),
                Action::Card { id, .. } => *id = st.cards.get(k).map(|c| c.0.clone()).unwrap_or_default(),
                Action::Member { group, member } => {
                    if let Some((gid, _, ms)) = st.groups.get(k) {
                        *group = gid.clone();
                        *member = ms.first().map(|m| m.0.clone()).unwrap_or_default();
                    }
                }
                Action::Run { id } => {
                    *id = routine_others(all, i as usize).get(k).map(|r| r.0.clone()).unwrap_or_default()
                }
                _ => {}
            })
        }
    });
    r.on_set_action_choice2({
        let w = w.clone();
        move |i, list, j, k| {
            action(&w, true, i, list, j, |a, st, _| {
                if let Action::Member { group, member } = a
                    && let Some((_, _, ms)) = st.groups.iter().find(|(g, _, _)| g == group)
                    && let Some(m) = ms.get(k as usize)
                {
                    *member = m.0.clone();
                }
            })
        }
    });
    r.on_set_action_text({
        let w = w.clone();
        move |i, list, j, t| {
            action(&w, false, i, list, j, |a, _, _| {
                if let Action::Notify { text } = a {
                    *text = t.to_string();
                }
            })
        }
    });
}

/// the live connections page from the core's list and the filter (words that must all appear)
fn conns_render(app: &App) {
    let cs = app.global::<Conns>();
    let list = CONNS.with(|c| c.borrow().clone());
    let words: Vec<String> = cs.get_filter().to_lowercase().split_whitespace().map(String::from).collect();
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let (mut up, mut down) = (0.0, 0.0);
    let mut rows = vec![];
    let all = list.as_array().cloned().unwrap_or_default();
    for c in &all {
        let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
        let process = s("process");
        let program = process.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        let mut detail = vec![s("card_name"), s("who")];
        if !program.is_empty() {
            detail.push(program);
        }
        if !s("exit_name").is_empty() {
            detail.push(format!("→ {}", s("exit_name")));
        }
        if !s("rule").is_empty() && s("rule") != "final" {
            detail.push(s("rule"));
        }
        let secs = (now - c["start"].as_f64().unwrap_or(now)).max(0.0) as u64;
        let age = if secs < 60 {
            format!("{secs}s")
        } else if secs < 3600 {
            format!("{}m {}s", secs / 60, secs % 60)
        } else {
            format!("{}h {}m", secs / 3600, secs / 60 % 60)
        };
        detail.push(format!(
            "↑ {} ↓ {} · {age}",
            fmt_size(c["up"].as_f64().unwrap_or(0.0)),
            fmt_size(c["down"].as_f64().unwrap_or(0.0))
        ));
        let detail = detail.join(" · ");
        let target = s("target");
        let hay = format!("{target} {detail} {process}").to_lowercase();
        if !words.iter().all(|w| hay.contains(w.as_str())) {
            continue;
        }
        let (ru, rd) = (c["rate_up"].as_f64().unwrap_or(0.0), c["rate_down"].as_f64().unwrap_or(0.0));
        up += ru;
        down += rd;
        let rate = if ru + rd > 0.0 { format!("↓ {}/s ↑ {}/s", fmt_size(rd), fmt_size(ru)) } else { String::new() };
        rows.push(LiveConn {
            key: format!("{}\t{}", s("card"), s("id")).into(),
            target: target.into(),
            rate: rate.into(),
            detail: detail.into(),
            udp: c["udp"] == json!(true),
        });
    }
    let summary = tr("{n} of {total} open · ↓ {down}/s ↑ {up}/s")
        .replace("{n}", &rows.len().to_string())
        .replace("{total}", &all.len().to_string())
        .replace("{down}", &fmt_size(down))
        .replace("{up}", &fmt_size(up));
    cs.set_summary(summary.into());
    cs.set_empty(if all.is_empty() { tr("No open connections") } else { tr("Nothing matches the filter") }.into());
    cs.set_rows(ModelRc::new(VecModel::from(rows)));
}

/// Ask the core for the graph's range past the live minute when what is shown changed or a minute went by
fn usage_ask(app: &App, force: bool) {
    let st = app.global::<Stats>();
    let range = st.get_range();
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        s.usage_age += 1;
        let sel = s.choice_ids.get(st.get_choice().max(0) as usize).cloned().unwrap_or_default();
        let want = (range, st.get_mode(), sel.clone());
        if !force && want == s.usage_asked && s.usage_age < 30 {
            return;
        }
        s.usage_asked = want;
        s.usage_age = 0;
        let r = ["hour", "hour", "day", "month"][range.clamp(0, 3) as usize];
        CORE_SEND.with(|c| {
            if let Some(f) = c.borrow().as_ref() {
                f(json!({"cmd": "usage_series", "range": r, "mode": st.get_mode(), "key": sel}));
            }
        });
    });
}

fn push_hist<T: Default + Clone>(h: &mut std::collections::VecDeque<T>, v: T) {
    if h.is_empty() {
        h.extend(std::iter::repeat_n(T::default(), STAT_POINTS));
    }
    h.push_back(v);
    while h.len() > STAT_POINTS {
        h.pop_front();
    }
}

fn triples(v: &Value) -> Vec<(String, String, String)> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            (
                x[0].as_str().unwrap_or("").to_string(),
                x[1].as_str().unwrap_or("").to_string(),
                x[2].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn stats_meta(v: &Value) {
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        s.cards = triples(&v["cards"]);
        s.exit_meta = triples(&v["exits"]);
    });
}

/// a newly opened window: the last minute the core kept
fn stats_history(v: &Value) {
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        s.hist = v["cards"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, h)| {
                (
                    k.clone(),
                    h.as_array()
                        .into_iter()
                        .flatten()
                        .map(|p| (p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)))
                        .collect(),
                )
            })
            .collect();
        s.exits = v["exits"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, h)| (k.clone(), h.as_array().into_iter().flatten().map(|x| x.as_f64().unwrap_or(0.0)).collect()))
            .collect();
    });
    stats_meta(&v["meta"]);
}

/// one second from the core (Python `StatsInterface.push` / `push_exits`)
fn stats_push(stats: &Value, point: &Value) {
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        s.latest = stats.clone();
        if point.is_null() {
            return;
        }
        s.point = point.clone();
        let mut seen = std::collections::HashSet::new();
        for (id, r) in point["cards"].as_object().into_iter().flatten() {
            push_hist(
                s.hist.entry(id.clone()).or_default(),
                (r[0].as_f64().unwrap_or(0.0), r[1].as_f64().unwrap_or(0.0)),
            );
            seen.insert(id.clone());
        }
        s.hist.retain(|k, _| seen.contains(k));
        let rates: HashMap<String, f64> = point["exits"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, r)| (k.clone(), r.as_f64().unwrap_or(0.0)))
            .collect();
        for (oid, r) in &rates {
            if !s.exits.contains_key(oid) {
                s.exits.insert(oid.clone(), Default::default());
            }
            push_hist(s.exits.get_mut(oid).unwrap(), *r);
        }
        for (oid, h) in s.exits.iter_mut() {
            if !rates.contains_key(oid) {
                push_hist(h, 0.0);
            }
        }
    });
}

/// "1,234" (Python f"{n:,}")
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// SVG path of values across a w x h px graph (y down), and the area under it
fn chart_path(values: &[f64], top: f64, w: f64, h: f64) -> (String, String) {
    // (no values: no path; an area of only "L ..." would draw an edge before any "M")
    if values.is_empty() {
        return (String::new(), String::new());
    }
    let step = w / (values.len().max(2) - 1) as f64;
    let mut d = String::new();
    for (i, v) in values.iter().enumerate() {
        let y = h - h * (v / top).clamp(0.0, 1.0);
        d += &format!("{}{:.1} {:.1} ", if i == 0 { "M " } else { "L " }, i as f64 * step, y);
    }
    let area = format!("{d}L {:.1} {h:.1} L 0 {h:.1} Z", values.len().saturating_sub(1) as f64 * step);
    (d, area)
}

/// The graph's top: four grid steps of 1, 2, 2.5 or 5 × 10^k in the unit the values are shown in (B, KB, MB, GB
/// per second), so the lines read as round numbers
fn nice_top(top: f64) -> f64 {
    let mut unit = 1.0;
    while top / unit >= 1024.0 && unit < 1024f64.powi(4) {
        unit *= 1024.0;
    }
    let step = (top / unit / 4.0).max(1e-9);
    let mag = 10f64.powf(step.log10().floor());
    let m = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * mag >= step * (1.0 - 1e-9)).unwrap_or(10.0);
    4.0 * m * mag * unit
}

/// a rate on the graph ("250 KB/s", not "250.0 KB/s")
fn axis_rate(b: f64) -> String {
    format!("{}/s", fmt_size(b).replace(".0 ", " "))
}

fn hex(c: &str) -> Color {
    hex_color(c).unwrap_or(Color::from_rgb_u8(0x9a, 0xa0, 0xa6))
}

/// the statistics page from what is kept (Python `StatsInterface._show`)
fn stats_render(app: &App, running: &std::collections::HashSet<String>) {
    let st = app.global::<Stats>();
    STATS.with(|s| {
        let mut s = s.borrow_mut();
        // the choice box: all cards, then each card (kept on the same card when the list changes)
        let current = s.choice_ids.get(st.get_choice().max(0) as usize).cloned().unwrap_or_default();
        let mut ids = vec![String::new()];
        let mut names = vec![SharedString::from(tr("Total"))];
        for (id, name, _) in &s.cards {
            ids.push(id.clone());
            names.push(name.as_str().into());
        }
        let choice = ids.iter().position(|i| *i == current).unwrap_or(0);
        if ids != s.choice_ids {
            st.set_choices(ModelRc::new(VecModel::from(names)));
            s.choice_ids = ids;
        }
        if st.get_choice() != choice as i32 {
            st.set_choice(choice as i32);
        }
        let sel = s.choice_ids[choice].clone();
        let c = &s.latest[sel.as_str()];
        let n = |k: &str| c[k].as_f64().unwrap_or(0.0) as u64;
        let r = &s.point["cards"][sel.as_str()];
        let (up, down) = (r[0].as_f64().unwrap_or(0.0), r[1].as_f64().unwrap_or(0.0));
        let rate = |b: f64| format!("{}/s", fmt_size(b));
        let total = |b: u64| tr("total {fmt_size}").replace("{fmt_size}", &fmt_size(b as f64));
        let tile =
            |t: &str, v: String, sub: String| StatTileData { title: tr(t).into(), value: v.into(), sub: sub.into() };
        let tiles = vec![
            tile("Active TCP connections", n("tcp").to_string(), String::new()),
            tile("Active UDP sessions", n("udp").to_string(), String::new()),
            tile("Total connections", thousands(n("total")), String::new()),
            tile("Download", rate(down), total(n("down"))),
            tile("Upload", rate(up), total(n("up"))),
            tile(
                "Blocked / failed",
                format!("{} / {}", thousands(n("blocked")), thousands(n("failed"))),
                String::new(),
            ),
        ];
        st.set_tiles(ModelRc::new(VecModel::from(tiles)));
        // today's and this month's traffic (kept across restarts)
        let u = &s.usage;
        let ud = |k: &str| {
            let a = &u[k];
            format!("↓ {} ↑ {}", fmt_size(a[1].as_f64().unwrap_or(0.0)), fmt_size(a[0].as_f64().unwrap_or(0.0)))
        };
        let mine = u["key"].as_str() == Some(sel.as_str());
        st.set_usage_text(
            if mine {
                format!("{} {}  ·  {} {}", tr("Today"), ud("today"), tr("This month"), ud("month"))
            } else {
                String::new()
            }
            .into(),
        );
        // the graph
        let mut series: Vec<(String, Color, Vec<f64>, bool)> = vec![];
        let mut empty = String::new();
        let range = st.get_range();
        // (past the live minute: the core's buckets, when the answer is for what is shown)
        let stored = range > 0 && u["mode"].as_i64() == Some(st.get_mode() as i64) && mine;
        let nums =
            |x: &Value| x.as_array().into_iter().flatten().map(|v| v.as_f64().unwrap_or(0.0)).collect::<Vec<f64>>();
        let bucket = [1.0, 60.0, 3600.0, 86400.0][range.clamp(0, 3) as usize];
        let per_sec = |v: Vec<f64>| v.into_iter().map(|b| b / bucket).collect::<Vec<f64>>();
        if range > 0 {
            if stored {
                match st.get_mode() {
                    1 | 2 => {
                        let meta = if st.get_mode() == 1 { &s.cards } else { &s.exit_meta };
                        let mut k = 0;
                        for (id, name, color) in meta {
                            let Some(row) = u["series"].as_array().into_iter().flatten().find(|r| r[0] == json!(id))
                            else {
                                continue;
                            };
                            let vals = nums(&row[1]);
                            if vals.iter().all(|v| *v == 0.0) {
                                continue;
                            }
                            let col = if color.is_empty() {
                                k += 1;
                                LINE_COLORS[(k - 1) % LINE_COLORS.len()]
                            } else {
                                color.as_str()
                            };
                            series.push((name.clone(), hex(col), per_sec(vals), false));
                        }
                    }
                    _ => {
                        let dark = app.get_dark();
                        let (down_c, up_c) = if dark { ("#9ecaff", "#e3008c") } else { ("#0061a4", "#b4009e") };
                        series.push((tr("Download"), hex(down_c), per_sec(nums(&u["down"])), true));
                        series.push((tr("Upload"), hex(up_c), per_sec(nums(&u["up"])), false));
                    }
                }
            }
            if series.iter().all(|x| x.2.iter().all(|v| *v == 0.0)) && st.get_mode() != 0 {
                series.clear();
                empty = tr("No traffic in this time");
            }
        } else {
            match st.get_mode() {
                1 => {
                    let mut k = 0;
                    for (id, name, color) in &s.cards {
                        let Some(h) = s.hist.get(id) else { continue };
                        if !running.contains(id) && h.iter().all(|(u, d)| u + d == 0.0) {
                            continue;
                        }
                        let col = if color.is_empty() {
                            k += 1;
                            LINE_COLORS[(k - 1) % LINE_COLORS.len()]
                        } else {
                            color.as_str()
                        };
                        series.push((name.clone(), hex(col), h.iter().map(|(u, d)| u + d).collect(), false));
                    }
                    if series.is_empty() {
                        empty = tr("No proxy is running");
                    }
                }
                2 => {
                    let mut k = 0;
                    for (id, name, color) in &s.exit_meta {
                        let Some(h) = s.exits.get(id) else { continue };
                        if h.iter().all(|v| *v == 0.0) {
                            continue;
                        }
                        let col = if color.is_empty() {
                            k += 1;
                            LINE_COLORS[(k - 1) % LINE_COLORS.len()]
                        } else {
                            color.as_str()
                        };
                        series.push((name.clone(), hex(col), h.iter().copied().collect(), false));
                    }
                    if series.is_empty() {
                        empty = tr("No traffic in the last minute");
                    }
                }
                _ => {
                    let h = s.hist.get(&sel).cloned().unwrap_or_default();
                    let dark = app.get_dark();
                    let (down_c, up_c) = if dark { ("#9ecaff", "#e3008c") } else { ("#0061a4", "#b4009e") };
                    series.push((tr("Download"), hex(down_c), h.iter().map(|(_, d)| *d).collect(), true));
                    series.push((tr("Upload"), hex(up_c), h.iter().map(|(u, _)| *u).collect(), false));
                }
            }
        }
        let peak = series.iter().flat_map(|x| x.2.iter().copied()).fold(0.0f64, f64::max);
        let top = nice_top(peak.max(1024.0));
        let points = series.iter().map(|x| x.2.len()).max().unwrap_or(0);
        let lines: Vec<ChartLine> = series
            .iter()
            .map(|(name, color, values, fill)| {
                let (d, area) =
                    chart_path(values, top, st.get_chart_w().max(1.0) as f64, st.get_chart_h().max(1.0) as f64);
                ChartLine {
                    name: name.as_str().into(),
                    color: *color,
                    commands: d.into(),
                    area: if *fill { area.into() } else { SharedString::new() },
                    values: ModelRc::new(VecModel::from(
                        values.iter().map(|v| SharedString::from(axis_rate(*v))).collect::<Vec<_>>(),
                    )),
                }
            })
            .collect();
        st.set_lines(ModelRc::new(VecModel::from(lines)));
        s.shown = series.iter().map(|(name, _, values, _)| (name.clone(), values.clone())).collect();
        let axis: Vec<SharedString> = (0..5).map(|i| axis_rate(top * (4 - i) as f64 / 4.0).into()).collect();
        st.set_axis(ModelRc::new(VecModel::from(axis)));
        st.set_points(points as i32);
        let unit = ["{n} s ago", "{n} min ago", "{n} h ago", "{n} days ago"][range.clamp(0, 3) as usize];
        let ago: Vec<SharedString> = (0..points)
            .map(|i| match points - 1 - i {
                0 => tr("now").into(),
                n => tr(unit).replace("{n}", &n.to_string()).into(),
            })
            .collect();
        st.set_ago(ModelRc::new(VecModel::from(ago)));
        st.set_max_text(tr("max {fmt_rate}").replace("{fmt_rate}", &rate(peak)).into());
        st.set_empty(empty.into());
    });
}

fn stats_labels(app: &App) {
    let st = app.global::<Stats>();
    st.set_title(tr("Statistics").into());
    stats_title(app);
    st.set_t_copy(tr("Copy the values").into());
    st.set_t_speed(tr("Update speed").into());
    let speeds: Vec<SharedString> =
        ["Every second", "Every 2 seconds", "Every 5 seconds", "Paused"].iter().map(|m| tr(m).into()).collect();
    st.set_speeds(ModelRc::new(VecModel::from(speeds)));
    st.set_t_clear(tr("Clear the graph").into());
    let modes: Vec<SharedString> =
        ["Combined", "Per proxy", "Per exit"].iter().map(|m| SharedString::from(tr(m))).collect();
    st.set_modes(ModelRc::new(VecModel::from(modes)));
    let ranges: Vec<SharedString> =
        ["Live", "Hour", "Day", "Month"].iter().map(|m| SharedString::from(tr(m))).collect();
    st.set_ranges(ModelRc::new(VecModel::from(ranges)));
    STATS.with(|s| s.borrow_mut().choice_ids.clear());
    app.set_t_stats(tr("Statistics").into());
    app.set_t_home(tr("Home").into());
    home_labels(app);
    app.set_t_conn(tr("Network test").into());
    welcome_labels(app);
    app.set_t_profiles(tr("Profiles").into());
    app.set_t_profile_save_as(tr("Save the board as a profile…").into());
    app.set_t_profile_save(tr("Save to this profile").into());
    app.set_t_profile_delete(tr("Delete a profile").into());
    let cs = app.global::<Conns>();
    cs.set_title(tr("Connections").into());
    cs.set_placeholder(tr("Filter (site, program, card, exit…)").into());
    cs.set_close_shown(tr("Close shown").into());
    cs.set_close_tip(tr("Close the connection").into());
    cs.set_empty(tr("No open connections").into());
    let r = app.global::<Routines>();
    let list =
        |v: &[&str]| ModelRc::new(VecModel::from(v.iter().map(|t| SharedString::from(tr(t))).collect::<Vec<_>>()));
    r.set_title(tr("Routines").into());
    r.set_t_intro(
        tr("When the network, the time or another routine says so, do something; and something else when that stops. The networks are checked every 20 seconds.").into(),
    );
    r.set_t_now(tr("Network now:").into());
    r.set_t_add(tr("Add a routine").into());
    r.set_t_when(tr("When").into());
    r.set_t_then(tr("Then").into());
    r.set_t_otherwise(tr("Otherwise").into());
    r.set_t_add_otherwise(tr("When it stops, do…").into());
    r.set_t_name(tr("Routine name").into());
    r.set_t_active(tr("Active").into());
    r.set_t_top_kinds(list(&["All of these", "Any of these", "Any other network"]));
    r.set_t_group_kinds(list(&["All of these", "Any of these"]));
    r.set_t_cond_kinds(list(&[
        "Wired network",
        "Wi-Fi",
        "Network name",
        "Address is in",
        "Gateway is",
        "No network",
        "Time",
        "Days of the week",
        "Routine is active",
    ]));
    r.set_t_action_kinds(list(&[
        "Load profile",
        "Turn switch on",
        "Turn switch off",
        "Turn ProxyDock on",
        "Turn ProxyDock off",
        "Start card",
        "Stop card",
        "Pick group member",
        "Show notification",
        "Run routine",
    ]));
    r.set_t_days(list(&["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]));
    r.set_t_not(tr("Not (the condition turned round)").into());
    r.set_t_use_now(tr("This network").into());
    r.set_t_add_cond(tr("Add a condition").into());
    r.set_t_add_group(tr("Add a group").into());
    r.set_t_add_action(tr("Add an action").into());
    r.set_t_delete(tr("Delete").into());
    r.set_t_up(tr("Move up").into());
    r.set_t_down(tr("Move down").into());
    r.set_t_on(tr("On").into());
    r.set_t_empty(
        tr("No routines yet. Add one: for example, when a wired network with the office gateway is connected, load the Work profile; on any other network, turn the kill switch on.")
            .into(),
    );
    r.set_t_other_note(tr("Active while no other routine is.").into());
    r.set_t_any_wifi(tr("any Wi-Fi").into());
    r.set_t_name_hint(tr("Wi-Fi or network name").into());
    r.set_t_range_hint("192.168.0.0/24".into());
    r.set_t_gateway_hint("192.168.0.1".into());
    r.set_t_notify_hint(tr("Message").into());
    if let Some(a) = app.as_weak().upgrade() {
        routines_show(&a);
    }
}

/// the graph's title, with "paused" while it is
fn stats_title(app: &App) {
    let st = app.global::<Stats>();
    let (paused, every) = STATS.with(|s| (s.borrow().paused, s.borrow().every));
    let title = match st.get_range() {
        1 => tr("Average throughput (last hour, a minute each)"),
        2 => tr("Average throughput (last 24 hours, an hour each)"),
        3 => tr("Average throughput (last 30 days, a day each)"),
        _ => tr("Throughput (last 60 s)"),
    };
    st.set_chart_title(if paused { format!("{title} · {}", tr("Paused")) } else { title }.into());
    st.set_speed(if paused { 0 } else { every.max(1) as i32 });
}

/// the graph's values as a table (tab-separated, a line a second, the oldest first; bytes per second)
fn stats_table() -> String {
    STATS.with(|s| {
        let s = s.borrow();
        let points = s.shown.iter().map(|x| x.1.len()).max().unwrap_or(0);
        let mut out = std::iter::once(tr("Seconds ago"))
            .chain(s.shown.iter().map(|(name, _)| format!("{name} (B/s)")))
            .collect::<Vec<_>>()
            .join("\t");
        for i in 0..points {
            out.push('\n');
            out += &(points - 1 - i).to_string();
            for (_, values) in &s.shown {
                // (a shorter line: its values are the latest ones)
                let at = (i + values.len()).checked_sub(points);
                out += &format!("\t{}", at.and_then(|j| values.get(j)).map_or(String::new(), |v| format!("{v:.0}")));
            }
        }
        out
    })
}

/// the running cards (their ids), for the graph and the connection test
fn running_cards(m: &Models) -> std::collections::HashSet<String> {
    m.cards.iter().filter(|c| c.state == "running").map(|c| c.id.to_string()).collect()
}

// --- connection test page (Python ui/conntest.py) ---

#[derive(Default)]
struct ConnState {
    rows: Vec<ConnRow>,
    running: bool,
    preparing: bool,
    cooldown: u64,
    has_results: bool,
    /// the running cards in the choice box: (id, name)
    cards: Vec<(String, String)>,
    workers: u64,
    timeout: u64,
    cooldown_secs: u64,
    done: usize,
    /// the second pass: the sites pinged so far
    pinged: usize,
    /// the column the table is sorted by (0 = the sites' order, 7 = the waterfall: the default) and whether
    /// downwards
    sort_col: i32,
    sort_desc: bool,
}

/// the waterfall's column: the table's order until another is chosen
const SORT_WATERFALL: i32 = 7;

/// a waterfall-less row (not tested yet): every time unknown
fn conn_untimed(r: &mut ConnRow) {
    r.conn_ms = -1.0;
    r.total_ms = -1.0;
    r.w_start = -1.0;
    r.w_tcp = -1.0;
    r.w_connect = -1.0;
    r.w_tls = -1.0;
    r.w_first = -1.0;
    r.w_total = -1.0;
    r.w_sent = -1.0;
    r.w_tip = SharedString::new();
    r.lat = SharedString::new();
    r.ping = SharedString::new();
    r.jitter = SharedString::new();
    r.lat_ms = -1.0;
    r.ping_ms = -1.0;
    r.jitter_ms = -1.0;
}

thread_local! {
    static CONN: std::cell::RefCell<ConnState> =
        std::cell::RefCell::new(ConnState { sort_col: SORT_WATERFALL, ..ConnState::default() });
    static CONN_TIMER: slint::Timer = slint::Timer::default();
}

fn conn_labels(app: &App) {
    let c = app.global::<Conn>();
    c.set_title(tr("Network test").into());
    let tabs: Vec<SharedString> =
        [tr("Connection test"), tr("Speed test")].into_iter().map(SharedString::from).collect();
    c.set_tabs(ModelRc::new(VecModel::from(tabs)));
    // (in speedtest::TEST_PINGS' order: 0, 3, 5, 10)
    let pings: Vec<SharedString> = proxydock_core::speedtest::TEST_PINGS
        .iter()
        .map(|n| if *n == 0 { tr("No pings") } else { tr("{n} pings").replace("{n}", &n.to_string()) })
        .map(SharedString::from)
        .collect();
    c.set_ping_choices(ModelRc::new(VecModel::from(pings)));
    c.set_pings_label(tr("Pings per site").into());
    c.set_placeholder(tr("Add a site, e.g. example.com").into());
    c.set_add_text(tr("Add").into());
    let cols: Vec<SharedString> =
        ["Region", "Site", "Address", "Result", "Connect", "All", "Latency", "Ping", "Jitter"]
            .iter()
            .map(|x| SharedString::from(tr(x)))
            .collect();
    c.set_columns(ModelRc::new(VecModel::from(cols)));
    c.set_t_waterfall(tr("Waterfall").into());
    // (in probe.rs TEST_METHODS' order: auto, HEAD, GET, OPTIONS, all)
    let methods: Vec<SharedString> =
        [tr("Auto (HEAD, then GET)"), "HEAD".into(), "GET".into(), "OPTIONS".into(), tr("All methods")]
            .into_iter()
            .map(SharedString::from)
            .collect();
    c.set_methods(ModelRc::new(VecModel::from(methods)));
    c.set_method_label(tr("Request method").into());
    let phases: Vec<SharedString> =
        ["Proxy", "Connect", "TLS", "Waiting", "Response"].iter().map(|x| SharedString::from(tr(x))).collect();
    c.set_phases(ModelRc::new(VecModel::from(phases)));
    speed_labels(app);
}

/// the table: the rows in the chosen order (an unknown number last either way), and the waterfall's scale
fn conn_rows(app: &App) {
    CONN.with(|s| {
        let s = s.borrow();
        let mut rows = s.rows.clone();
        let (col, desc) = (s.sort_col, s.sort_desc);
        let num = |r: &ConnRow| -> f32 {
            match col {
                5 => r.conn_ms,
                6 => r.total_ms,
                7 => r.w_start,
                8 => r.lat_ms,
                9 => r.ping_ms,
                10 => r.jitter_ms,
                _ => 0.0,
            }
        };
        rows.sort_by(|a, b| {
            use std::cmp::Ordering;
            let ord = match col {
                1 => a.region.to_lowercase().cmp(&b.region.to_lowercase()),
                2 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                3 => a.host.cmp(&b.host),
                // answered first, then failed, then not tested; then by the text
                4 => {
                    let rank = |r: &ConnRow| match r.tone {
                        1 => 0,
                        2 => 1,
                        _ => 2,
                    };
                    rank(a).cmp(&rank(b)).then_with(|| a.result.cmp(&b.result))
                }
                5..=10 => {
                    let (x, y) = (num(a), num(b));
                    // unknown times stay at the bottom whichever way
                    match (x < 0.0, y < 0.0) {
                        (true, true) => Ordering::Equal,
                        (true, false) => return Ordering::Greater,
                        (false, true) => return Ordering::Less,
                        // (the waterfall: by the start, then by the end)
                        _ => x.partial_cmp(&y).unwrap_or(Ordering::Equal).then_with(|| {
                            if col == SORT_WATERFALL {
                                (a.w_start + a.w_total).partial_cmp(&(b.w_start + b.w_total)).unwrap_or(Ordering::Equal)
                            } else {
                                Ordering::Equal
                            }
                        }),
                    }
                }
                _ => Ordering::Equal,
            };
            let ord = if desc { ord.reverse() } else { ord };
            ord.then_with(|| a.index.cmp(&b.index))
        });
        let w_max = s.rows.iter().map(|r| r.w_start + r.w_total).fold(0.0f32, f32::max);
        let c = app.global::<Conn>();
        c.set_rows(ModelRc::new(VecModel::from(rows)));
        c.set_sort_col(col);
        c.set_sort_desc(desc);
        c.set_w_max(w_max.max(1.0));
        c.set_w_ticks(ModelRc::new(VecModel::from(waterfall_ticks(w_max))));
    });
}

/// the waterfall's time marks: a round step that gives at most 5 of them after 0 ("250 ms", "1 s", "2.5 s")
fn waterfall_ticks(w_max: f32) -> Vec<WTick> {
    if w_max <= 0.0 {
        return vec![];
    }
    const STEPS: [f32; 12] =
        [50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 2500.0, 5000.0, 10000.0, 20000.0, 30000.0];
    let step = STEPS.iter().copied().find(|s| w_max / s <= 5.0).unwrap_or(60000.0);
    (1..)
        .map(|i| i as f32 * step)
        .take_while(|at| *at <= w_max)
        .map(|at| WTick {
            at,
            label: if at < 1000.0 {
                format!("{at:.0} ms")
            } else {
                format!("{} s", ((at / 1000.0) * 10.0).round() / 10.0)
            }
            .into(),
        })
        .collect()
}

/// a time in the table: "41 ms", "3.2 ms"
fn ms_cell(v: f64) -> String {
    if v < 10.0 { format!("{v:.1} ms") } else { format!("{v:.0} ms") }
}

/// a site's waterfall bar, phase by phase (ms from its start); a failed one with where it stopped
fn waterfall_tip(t: &Value, failed: Option<&str>) -> String {
    let at = |k: &str| t[k].as_f64().filter(|v| *v >= 0.0);
    let Some(start) = at("start") else { return String::new() };
    let mut parts = vec![tr("Start +{ms}").replace("{ms}", &ms_cell(start))];
    let mut prev = 0.0;
    let phase =
        |name: &str, end: Option<f64>, from: f64| end.map(|e| (format!("{} {}", tr(name), ms_cell(e - from)), e));
    for (name, key) in [("Proxy", "tcp"), ("Connect", "connect"), ("TLS", "tls")] {
        if let Some((text, e)) = phase(name, at(key), prev) {
            parts.push(text);
            prev = e;
        }
    }
    if let Some(first) = at("first_byte") {
        parts.push(format!("{} {}", tr("Waiting"), ms_cell(first - at("sent").unwrap_or(prev))));
        prev = first;
    }
    if let Some(total) = at("total") {
        if failed.is_none() {
            parts.push(format!("{} {}", tr("Response"), ms_cell(total - prev)));
        }
        parts.push(tr("total {ms}").replace("{ms}", &ms_cell(total)));
    }
    let mut tip = parts.join(" · ");
    if let Some(e) = failed {
        tip += &format!("\n{e}");
    }
    tip
}

/// the sites (results cleared) from the core's "conn"
fn conn_sites(app: &App, v: &Value) {
    CONN.with(|s| {
        let mut s = s.borrow_mut();
        s.rows = v["sites"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, x)| {
                let mut r = ConnRow {
                    index: i as i32 + 1,
                    region: x[0].as_str().unwrap_or("").into(),
                    name: x[1].as_str().unwrap_or("").into(),
                    host: x[2].as_str().unwrap_or("").into(),
                    added: x[3] == json!(true),
                    result: "-".into(),
                    ..ConnRow::default()
                };
                conn_untimed(&mut r);
                r
            })
            .collect();
        s.running = v["running"] == json!(true);
        s.workers = v["workers"].as_u64().unwrap_or(6);
        s.timeout = v["timeout"].as_u64().unwrap_or(8);
        s.cooldown_secs = v["cooldown"].as_u64().unwrap_or(15);
        s.has_results = false;
    });
    let method = v["method"].as_str().unwrap_or("auto");
    let i = proxydock_core::probe::TEST_METHODS.iter().position(|m| *m == method).unwrap_or(0);
    app.global::<Conn>().set_method(i as i32);
    let pings = v["pings"].as_i64().unwrap_or(5);
    let p = proxydock_core::speedtest::TEST_PINGS.iter().position(|n| *n == pings).unwrap_or(2);
    app.global::<Conn>().set_pings(p as i32);
    app.global::<Conn>().set_site(SharedString::new());
    if v["speed"].is_object() {
        speed_info(app, &v["speed"]);
    }
    conn_rows(app);
    conn_sync(app);
}

/// the running cards in the choice box (kept on the same card)
fn conn_cards(app: &App, m: &Models) {
    // (the rule tester chooses among all the cards, in the list's order)
    let rt = app.global::<RuleTest>();
    let all: Vec<SharedString> = m.cards.iter().map(|r| r.name.clone()).collect();
    if rt.get_cards().iter().collect::<Vec<_>>() != all {
        rt.set_cards(ModelRc::new(VecModel::from(all)));
        rt.set_card(0);
    }
    let c = app.global::<Conn>();
    let running: Vec<(String, String)> =
        m.cards.iter().filter(|r| r.state == "running").map(|r| (r.id.to_string(), r.name.to_string())).collect();
    CONN.with(|s| {
        let mut s = s.borrow_mut();
        if s.cards == running {
            return;
        }
        let current = s.cards.get(c.get_proxy().max(0) as usize).map(|x| x.0.clone());
        let names: Vec<SharedString> = running.iter().map(|x| SharedString::from(x.1.as_str())).collect();
        c.set_proxies(ModelRc::new(VecModel::from(names)));
        let idx = current.and_then(|id| running.iter().position(|x| x.0 == id)).unwrap_or(0);
        c.set_proxy(idx as i32);
        s.cards = running;
    });
    conn_sync(app);
    speed_targets(app);
}

fn conn_selected(app: &App) -> Option<(String, String)> {
    let i = app.global::<Conn>().get_proxy().max(0) as usize;
    CONN.with(|s| s.borrow().cards.get(i).cloned())
}

/// the button and the summary while nothing runs (Python `_sync_button` / `_cool_tick`)
fn conn_sync(app: &App) {
    let c = app.global::<Conn>();
    let sel = conn_selected(app);
    CONN.with(|s| {
        let s = s.borrow();
        c.set_editable(!s.running);
        if s.running {
            c.set_button(tr("Testing…").into());
            c.set_button_enabled(false);
            return;
        }
        if s.preparing {
            c.set_button(tr("Preparing…").into());
            c.set_button_enabled(false);
            return;
        }
        if s.cooldown > 0 {
            c.set_button(tr("Test again ({cooldown}s)").replace("{cooldown}", &s.cooldown.to_string()).into());
            c.set_button_enabled(false);
            return;
        }
        c.set_button(tr(if s.has_results { "Test again" } else { "Start test" }).into());
        c.set_button_enabled(sel.is_some());
        let summary = match &sel {
            Some((_, name)) => tr("Connects to {len} sites over HTTPS through '{name}' ({PROBE_WORKERS} at a time, up to {PROBE_TIMEOUT}s per site).")
                .replace("{name}", name)
                .replace("{len}", &s.rows.len().to_string())
                .replace("{PROBE_WORKERS}", &s.workers.to_string())
                .replace("{PROBE_TIMEOUT}", &s.timeout.to_string()),
            None => tr("No proxy is running. Start one on the Proxies page first."),
        };
        c.set_summary(summary.into());
    });
}

fn conn_event(app: &App, v: &Value) {
    let c = app.global::<Conn>();
    match v["ev"].as_str().unwrap_or("") {
        "conn_start" => {
            let total = v["total"].as_u64().unwrap_or(0);
            CONN.with(|s| {
                let mut s = s.borrow_mut();
                s.running = true;
                s.preparing = false;
                s.done = 0;
                s.pinged = 0;
                for r in s.rows.iter_mut() {
                    r.result = tr("Waiting…").into();
                    r.tip = SharedString::new();
                    r.conn = SharedString::new();
                    r.total = SharedString::new();
                    r.tone = 0;
                    conn_untimed(r);
                }
            });
            c.set_summary(
                tr("Testing '{name}'… 0 / {len}")
                    .replace("{name}", v["name"].as_str().unwrap_or(""))
                    .replace("{len}", &total.to_string())
                    .into(),
            );
            conn_rows(app);
            conn_sync(app);
        }
        "conn_result" => {
            let row = v["row"].as_u64().unwrap_or(0) as usize;
            let r = &v["result"];
            // (again: a site's pings, after every site)
            let again = v["again"] == json!(true);
            let (done, total) = CONN.with(|s| {
                let mut s = s.borrow_mut();
                if again {
                    s.pinged += 1;
                } else {
                    s.done += 1;
                }
                s.has_results = true;
                if let Some(x) = s.rows.get_mut(row) {
                    x.result = r[0].as_str().unwrap_or("").into();
                    x.conn = r[1].as_str().unwrap_or("").into();
                    x.total = r[2].as_str().unwrap_or("").into();
                    x.tone = if r[3] == json!(true) { 1 } else { 2 };
                    x.tip = v["tip"].as_str().unwrap_or("").into();
                    let t = &v["timing"];
                    let ms = |k: &str| t[k].as_f64().map_or(-1.0, |v| v as f32);
                    // the phases' ends are from the site's own start; the start is from the test's
                    x.w_start = ms("start");
                    x.w_tcp = ms("tcp");
                    x.w_connect = ms("connect");
                    x.w_tls = ms("tls");
                    x.w_first = ms("first_byte");
                    x.w_total = ms("total");
                    x.w_sent = ms("sent");
                    x.conn_ms = x.w_connect;
                    x.total_ms = x.w_total;
                    let failed = (x.tone == 2).then(|| x.result.to_string());
                    x.w_tip = waterfall_tip(t, failed.as_deref()).into();
                    // latency: the first byte of the answer on a new connection
                    x.lat_ms = x.w_first;
                    x.lat = if x.w_first >= 0.0 { ms_cell(x.w_first as f64).into() } else { SharedString::new() };
                    let p = &v["pings"];
                    match (p["median"].as_f64(), p["jitter"].as_f64()) {
                        (Some(m), Some(j)) => {
                            (x.ping_ms, x.jitter_ms) = (m as f32, j as f32);
                            x.ping = ms_cell(m).into();
                            x.jitter = ms_cell(j).into();
                        }
                        // every ping lost
                        _ if p.is_object() => x.ping = "✕".into(),
                        _ => {}
                    }
                }
                if again { (s.pinged, s.rows.iter().filter(|x| x.tone == 1).count()) } else { (s.done, s.rows.len()) }
            });
            let text = if again { tr("Measuring ping… {len} / {len2}") } else { tr("Testing… {len} / {len2}") };
            c.set_summary(text.replace("{len}", &done.to_string()).replace("{len2}", &total.to_string()).into());
            conn_rows(app);
        }
        "conn_done" => {
            CONN.with(|s| {
                let mut s = s.borrow_mut();
                s.running = false;
                s.cooldown = s.cooldown_secs;
            });
            c.set_summary(v["summary"].as_str().unwrap_or("").into());
            conn_sync(app);
            // the cooldown: the button counts down, then the page goes back to its idle text
            let weak = app.as_weak();
            CONN_TIMER.with(|t| {
                t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
                    let Some(a) = weak.upgrade() else { return };
                    let left = CONN.with(|s| {
                        let mut s = s.borrow_mut();
                        s.cooldown = s.cooldown.saturating_sub(1);
                        s.cooldown
                    });
                    if left == 0 {
                        CONN_TIMER.with(|t| t.stop());
                        conn_sync(&a);
                    } else {
                        let c = a.global::<Conn>();
                        c.set_button(tr("Test again ({cooldown}s)").replace("{cooldown}", &left.to_string()).into());
                    }
                });
            });
        }
        _ => {}
    }
}

// --- the speed test (the network test page's second tab) ---

#[derive(Default)]
struct SpeedState {
    /// the choice box: (target, label) of the running cards, then the exits
    targets: Vec<(String, String)>,
    exits: Vec<(String, String)>,
    /// the server box: each entry's server id (None: a region's caption); the user's own servers' ids
    servers: Vec<Option<String>>,
    custom: Vec<String>,
    bytes: u64,
    streams: usize,
    busy: bool,
    preparing: bool,
    cooldown: u64,
    has_result: bool,
    /// a point every half second of each direction, and each one's line as drawn
    down: Vec<SpeedPoint>,
    up: Vec<SpeedPoint>,
    down_line: SpeedLine,
    up_line: SpeedLine,
    /// the size each way of the test under way (bytes)
    total: u64,
    /// the last result as text (Copy)
    text: String,
    history: Vec<SpeedHistRow>,
}

/// how far a transfer had got at a point of its curve
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SpeedPoint {
    secs: f64,
    bytes: u64,
    mbps: f64,
    ping: Option<f64>,
}

/// One chart's line as drawn: Mbps at evenly spaced places across the whole width and the chart's top, moving
/// from `from` to `to` over SPEED_MOVE once a point came (each new point squeezes the ones before to the left)
#[derive(Clone, Debug, Default)]
struct SpeedLine {
    from: Vec<f64>,
    from_top: f64,
    to: Vec<f64>,
    to_top: f64,
    since: Option<std::time::Instant>,
}

/// how long a chart takes to move to its new shape, and how often it is drawn meanwhile
const SPEED_MOVE: std::time::Duration = std::time::Duration::from_millis(250);
const SPEED_FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// `vals` at `k` evenly spaced places from the first to the last (one value: the same everywhere)
fn speed_resample(vals: &[f64], k: usize) -> Vec<f64> {
    match vals.len() {
        0 => vec![],
        1 => vec![vals[0]; k],
        n => (0..k)
            .map(|j| {
                let x = j as f64 / (k.max(2) - 1) as f64 * (n - 1) as f64;
                let i = (x.floor() as usize).min(n - 2);
                vals[i] + (vals[i + 1] - vals[i]) * (x - i as f64)
            })
            .collect(),
    }
}

/// a chart's top for its values: a tenth over the highest (at least 1 Mbps)
fn speed_top(vals: &[f64]) -> f64 {
    vals.iter().copied().fold(1.0, f64::max) * 1.1
}

impl SpeedLine {
    /// how far the move is (0..1, eased out)
    fn progress(&self) -> f64 {
        let t = self.since.map_or(1.0, |s| (s.elapsed().as_secs_f64() / SPEED_MOVE.as_secs_f64()).min(1.0));
        1.0 - (1.0 - t).powi(3)
    }

    fn moving(&self) -> bool {
        self.since.is_some_and(|s| s.elapsed() < SPEED_MOVE)
    }

    /// the values and the top as they stand now
    fn now(&self) -> (Vec<f64>, f64) {
        let e = self.progress();
        if e >= 1.0 || self.from.len() != self.to.len() {
            return (self.to.clone(), self.to_top);
        }
        let vals = self.from.iter().zip(&self.to).map(|(a, b)| a + (b - a) * e).collect();
        (vals, self.from_top + (self.to_top - self.from_top) * e)
    }

    /// Move to `vals` at `k` places; `smooth`: from where it stands (the first points and a new size: at once)
    fn aim(&mut self, vals: &[f64], k: usize, smooth: bool) {
        let to = speed_resample(vals, k);
        let top = speed_top(vals);
        let (now, now_top) = self.now();
        if smooth && now.len() == k && !to.is_empty() {
            (self.from, self.from_top, self.since) = (now, now_top, Some(std::time::Instant::now()));
        } else {
            (self.from, self.from_top, self.since) = (vec![], top, None);
        }
        (self.to, self.to_top) = (to, top);
    }

    /// the SVG path across a w x h box (y down), "" with nothing to draw
    fn path(&self, w: f64, h: f64) -> String {
        let (vals, top) = self.now();
        if vals.len() < 2 {
            return String::new();
        }
        let step = w / (vals.len() - 1) as f64;
        vals.iter()
            .enumerate()
            .map(|(i, v)| {
                let y = (h - v / top.max(0.001) * h).clamp(1.0, h - 1.0);
                format!("{} {:.1} {:.1}", if i == 0 { "M" } else { "L" }, i as f64 * step, y)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

thread_local! {
    static SPEED: std::cell::RefCell<SpeedState> = std::cell::RefCell::new(SpeedState::default());
    static SPEED_TIMER: slint::Timer = slint::Timer::default();
    /// draws the charts while one moves
    static SPEED_ANIM: slint::Timer = slint::Timer::default();
}

/// seconds before the speed test can run again
const SPEED_COOLDOWN: u64 = 10;

fn speed_labels(app: &App) {
    let sp = app.global::<Speed>();
    sp.set_target_label(tr("Measure through").into());
    sp.set_server_label(tr("Speed test server").into());
    sp.set_size_label(tr("Size each way").into());
    let streams: Vec<SharedString> = proxydock_core::speedtest::STREAMS
        .iter()
        .map(|n| tr(if *n == 1 { "1 connection" } else { "{n} connections" }).replace("{n}", &n.to_string()))
        .map(SharedString::from)
        .collect();
    sp.set_stream_choices(ModelRc::new(VecModel::from(streams)));
    sp.set_streams_label(tr("Connections at once").into());
    sp.set_t_add_server(tr("Add server").into());
    sp.set_t_remove_server(tr("Remove server").into());
    let stages: Vec<SharedString> = ["Finding the nearest server", "Ping", "Download", "Upload"]
        .iter()
        .map(|x| SharedString::from(tr(x)))
        .collect();
    sp.set_stages(ModelRc::new(VecModel::from(stages)));
    sp.set_t_down(tr("Download").into());
    sp.set_t_up(tr("Upload").into());
    sp.set_t_phases(tr("A new connection's latency, phase by phase").into());
    sp.set_t_copy(tr("Copy result").into());
    sp.set_t_history(tr("This session").into());
    let cols: Vec<SharedString> = ["Time", "Through", "Server", "Ping", "Jitter", "Download", "Upload"]
        .iter()
        .map(|x| SharedString::from(tr(x)))
        .collect();
    sp.set_hist_columns(ModelRc::new(VecModel::from(cols)));
    sp.set_t_add_title(tr("Add a speed test server").into());
    sp.set_t_add_hint(
        tr("The download address is read up to the size chosen ({bytes} in it becomes that size). The upload address, if any, gets a POST of that many bytes. http:// or https://.")
            .into(),
    );
    sp.set_t_name(tr("Name (optional)").into());
    sp.set_t_down_url(tr("Download address").into());
    sp.set_t_up_url(tr("Upload address (optional)").into());
    sp.set_t_cancel(tr("Cancel").into());
    sp.set_t_ok(tr("Add").into());
}

/// the speed test's choices from the core ("speed" in "conn", or "speed_info")
fn speed_info(app: &App, v: &Value) {
    let sp = app.global::<Speed>();
    let selected = v["server"].as_str().unwrap_or("auto").to_string();
    let mut names = vec![SharedString::from(tr("Auto (the nearest server)"))];
    let mut heads = vec![false];
    let mut ids = vec![Some("auto".to_string())];
    let mut custom = vec![];
    let mut group = String::new();
    for x in v["servers"].as_array().into_iter().flatten() {
        let g = x["group"].as_str().unwrap_or("").to_string();
        if g != group {
            names.push(g.clone().into());
            heads.push(true);
            ids.push(None);
            group = g;
        }
        let mut name = x["name"].as_str().unwrap_or("").to_string();
        if x["upload"] != json!(true) {
            name += &format!(" ({})", tr("download only"));
        }
        names.push(name.into());
        heads.push(false);
        let id = x["id"].as_str().unwrap_or("").to_string();
        if x["custom"] == json!(true) {
            custom.push(id.clone());
        }
        ids.push(Some(id));
    }
    let index = ids.iter().position(|i| i.as_deref() == Some(selected.as_str())).unwrap_or(0);
    sp.set_server_head_count(heads.iter().filter(|h| **h).count() as i32);
    sp.set_servers(ModelRc::new(VecModel::from(names)));
    sp.set_server_heads(ModelRc::new(VecModel::from(heads)));
    sp.set_server(index as i32);
    sp.set_custom_selected(custom.contains(&selected));
    let bytes = v["bytes"].as_u64().unwrap_or(20 << 20);
    let (num, unit) = if bytes >= 1 << 30 && bytes.is_multiple_of(1 << 30) {
        ((bytes >> 30).to_string(), 2)
    } else if bytes >= 1 << 20 && bytes.is_multiple_of(1 << 20) {
        ((bytes >> 20).to_string(), 1)
    } else if bytes >= 1 << 20 {
        (format!("{}", ((bytes as f64 / (1u64 << 20) as f64) * 100.0).round() / 100.0), 1)
    } else {
        ((bytes as f64 / 1024.0).round().to_string(), 0)
    };
    sp.set_size(num.into());
    sp.set_unit(unit);
    let streams = v["streams"].as_u64().unwrap_or(4) as usize;
    let si = proxydock_core::speedtest::STREAMS.iter().position(|n| *n as usize == streams).unwrap_or(1);
    sp.set_streams(si as i32);
    let exits: Vec<(String, String)> = v["exits"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| (format!("exit:{}", e[0].as_str().unwrap_or("")), e[1].as_str().unwrap_or("").to_string()))
        .collect();
    SPEED.with(|s| {
        let mut s = s.borrow_mut();
        s.servers = ids;
        s.custom = custom;
        s.bytes = bytes;
        s.streams = streams;
        s.exits = exits;
        s.busy = !v["busy"].is_null();
    });
    speed_targets(app);
}

/// the choice of what to measure through: the running cards (as the connection test), then the exits; kept on
/// the same one
fn speed_targets(app: &App) {
    let sp = app.global::<Speed>();
    let cards: Vec<(String, String)> = CONN.with(|c| {
        c.borrow().cards.iter().map(|(id, name)| (format!("card:{id}"), format!("{} · {name}", tr("Card")))).collect()
    });
    SPEED.with(|s| {
        let mut s = s.borrow_mut();
        let exits: Vec<(String, String)> =
            s.exits.iter().map(|(t, name)| (t.clone(), format!("{} · {name}", tr("Exit")))).collect();
        let all: Vec<(String, String)> = cards.into_iter().chain(exits).collect();
        if all == s.targets {
            return;
        }
        let current = s.targets.get(sp.get_target().max(0) as usize).map(|x| x.0.clone());
        let names: Vec<SharedString> = all.iter().map(|x| SharedString::from(x.1.as_str())).collect();
        sp.set_targets(ModelRc::new(VecModel::from(names)));
        let idx = current.and_then(|t| all.iter().position(|x| x.0 == t)).unwrap_or(0);
        sp.set_target(idx as i32);
        s.targets = all;
    });
    speed_sync(app);
}

fn speed_selected(app: &App) -> Option<(String, String)> {
    let i = app.global::<Speed>().get_target().max(0) as usize;
    SPEED.with(|s| s.borrow().targets.get(i).cloned())
}

/// the button and the line over the result while nothing runs
fn speed_sync(app: &App) {
    let sp = app.global::<Speed>();
    let sel = speed_selected(app);
    SPEED.with(|s| {
        let s = s.borrow();
        sp.set_busy(s.busy);
        let (text, enabled) = if s.busy {
            (tr("Testing…"), false)
        } else if s.preparing {
            (tr("Preparing…"), false)
        } else if s.cooldown > 0 {
            (tr("Test again ({cooldown}s)").replace("{cooldown}", &s.cooldown.to_string()), false)
        } else {
            (tr(if s.has_result { "Test again" } else { "Start test" }), sel.is_some())
        };
        sp.set_button(text.into());
        sp.set_button_enabled(enabled);
        if s.busy {
            return;
        }
        let summary = match &sel {
            Some((_, name)) => {
                let mut t = tr("Measures ping and latency, then downloads and uploads {size} each through '{name}' with {n} connections.")
                    .replace("{size}", &fmt_size(s.bytes as f64))
                    .replace("{name}", name)
                    .replace("{n}", &s.streams.to_string());
                if s.bytes < 1 << 20 {
                    t += " ";
                    t += &tr("A small size shows the latency more than the speed.");
                } else if s.bytes > 100 << 20 {
                    t += " ";
                    t += &tr("Up to {size} of data a run (both ways), less when a slow route stops it at {secs} seconds.")
                        .replace("{size}", &fmt_size(2.0 * s.bytes as f64))
                        .replace("{secs}", &format!("{}", proxydock_core::speedtest::SPEED_MAX_SECS));
                }
                t
            }
            None => tr("Nothing to measure through: start a card, or add an exit on the board."),
        };
        sp.set_summary(summary.into());
    });
}

/// "5.2" + "Mbps", "1.2" + "Gbps"
fn mbps_parts(m: f64) -> (String, String) {
    if m >= 1000.0 {
        (format!("{:.2}", m / 1000.0), "Gbps".into())
    } else if m >= 100.0 {
        (format!("{m:.0}"), "Mbps".into())
    } else if m >= 10.0 {
        (format!("{m:.1}"), "Mbps".into())
    } else {
        (format!("{m:.2}"), "Mbps".into())
    }
}

fn mbps_short(m: f64) -> String {
    let (v, u) = mbps_parts(m);
    format!("{v} {u}")
}

/// places across a chart for its line: one every 4 px
fn speed_places(w: f64) -> usize {
    ((w / 4.0).round() as usize).clamp(8, 400)
}

/// a point as the mouse over the chart shows it: when, how fast, how much went of `total`, the ping
fn speed_tip(p: &SpeedPoint, total: u64) -> SpeedTip {
    let mut done = fmt_size(p.bytes as f64);
    if total > 0 {
        done = tr("{done} of {total} ({pct}%)")
            .replace("{done}", &done)
            .replace("{total}", &fmt_size(total as f64))
            .replace("{pct}", &format!("{:.0}", (p.bytes as f64 / total as f64 * 100.0).min(100.0).floor()));
    }
    SpeedTip {
        time: tr("{secs} s").replace("{secs}", &format!("{:.1}", p.secs)).into(),
        done: done.into(),
        rate: mbps_short(p.mbps).into(),
        ping: p.ping.map(|ms| tr("ping under load {ms}").replace("{ms}", &ms_cell(ms))).unwrap_or_default().into(),
    }
}

/// a direction's points for the mouse
fn speed_tips(points: &[SpeedPoint], total: u64) -> ModelRc<SpeedTip> {
    ModelRc::new(VecModel::from(points.iter().map(|p| speed_tip(p, total)).collect::<Vec<_>>()))
}

/// The download's and the upload's speed over time, a chart each across its whole width: `moved` = the
/// direction that got a new point (it moves there over SPEED_MOVE), None = both at once (a new size, a new test)
fn speed_chart(app: &App, moved: Option<&str>) {
    let sp = app.global::<Speed>();
    // (drawn at the chart's size in pixels: a Path keeps its viewbox's shape)
    let (w, h) = (sp.get_chart_w().max(1.0) as f64, sp.get_chart_h().max(1.0) as f64);
    let k = speed_places(w);
    SPEED.with(|s| {
        let mut s = s.borrow_mut();
        let s = &mut *s;
        for (dir, points, line) in [("down", &s.down, &mut s.down_line), ("up", &s.up, &mut s.up_line)] {
            if moved.is_none_or(|m| m == dir) {
                let vals: Vec<f64> = points.iter().map(|p| p.mbps).collect();
                line.aim(&vals, k, moved.is_some());
            }
        }
        let max = |p: &[SpeedPoint], l: &SpeedLine| if p.is_empty() { String::new() } else { mbps_short(l.to_top) };
        sp.set_down_max(max(&s.down, &s.down_line).into());
        sp.set_up_max(max(&s.up, &s.up_line).into());
        match moved {
            Some("down") => sp.set_down_tips(speed_tips(&s.down, s.total)),
            Some(_) => sp.set_up_tips(speed_tips(&s.up, s.total)),
            None => {
                sp.set_down_tips(speed_tips(&s.down, s.total));
                sp.set_up_tips(speed_tips(&s.up, s.total));
            }
        }
    });
    speed_draw(app, w, h);
    // (while a line moves: drawn again every frame)
    if SPEED.with(|s| s.borrow().down_line.moving() || s.borrow().up_line.moving()) {
        let weak = app.as_weak();
        SPEED_ANIM.with(|t| {
            if t.running() {
                return;
            }
            t.start(slint::TimerMode::Repeated, SPEED_FRAME, move || {
                let Some(a) = weak.upgrade() else { return };
                let sp = a.global::<Speed>();
                speed_draw(&a, sp.get_chart_w().max(1.0) as f64, sp.get_chart_h().max(1.0) as f64);
                if !SPEED.with(|s| s.borrow().down_line.moving() || s.borrow().up_line.moving()) {
                    SPEED_ANIM.with(|t| t.stop());
                }
            });
        });
    }
}

/// both lines as they stand now
fn speed_draw(app: &App, w: f64, h: f64) {
    let sp = app.global::<Speed>();
    SPEED.with(|s| {
        let s = s.borrow();
        sp.set_down_path(s.down_line.path(w, h).into());
        sp.set_up_path(s.up_line.path(w, h).into());
    });
}

/// a ping summary in a result card's lines
fn speed_ping_lines(p: &Value) -> Option<(f64, String)> {
    let med = p["median"].as_f64()?;
    let line = tr("lowest {min} · jitter {jitter} · lost {lost}/{sent}")
        .replace("{min}", &ms_cell(p["min"].as_f64().unwrap_or(med)))
        .replace("{jitter}", &ms_cell(p["jitter"].as_f64().unwrap_or(0.0)))
        .replace("{lost}", &p["lost"].as_u64().unwrap_or(0).to_string())
        .replace("{sent}", &p["sent"].as_u64().unwrap_or(0).to_string());
    Some((med, line))
}

/// the speed test's result: the cards, the latency's phases, the server, this session's runs
fn speed_result(app: &App, v: &Value) {
    let sp = app.global::<Speed>();
    let name = v["name"].as_str().unwrap_or("");
    if v["ok"] != json!(true) {
        let err = v["error"].as_str().unwrap_or("");
        sp.set_cards(ModelRc::new(VecModel::from(vec![SpeedCard {
            title: tr("Speed test failed").into(),
            value: "✕".into(),
            unit: SharedString::new(),
            lines: ModelRc::new(VecModel::from(vec![SharedString::from(err)])),
            tone: 2,
        }])));
        sp.set_phases(ModelRc::new(VecModel::from(Vec::<f32>::new())));
        sp.set_server_text(SharedString::new());
        sp.set_now("✕".into());
        sp.set_now_unit(SharedString::new());
        sp.set_now_sub(err.into());
        return;
    }
    let r = &v["result"];
    let lines =
        |l: Vec<String>| ModelRc::new(VecModel::from(l.into_iter().map(SharedString::from).collect::<Vec<_>>()));
    let mut cards = vec![];
    // idle: ping, jitter, loss, latency
    let idle = speed_ping_lines(&r["idle"]);
    let mut l = vec![];
    if let Some((_, line)) = &idle {
        l.push(line.clone());
    }
    if let Some(f) = r["latency"]["first_byte"].as_f64() {
        l.push(tr("latency {ms} (a new connection)").replace("{ms}", &ms_cell(f)));
    }
    cards.push(SpeedCard {
        title: tr("Ping").into(),
        value: idle.as_ref().map(|(m, _)| format!("{:.0}", m.round())).unwrap_or("✕".into()).into(),
        unit: "ms".into(),
        lines: lines(l),
        tone: 0,
    });
    let transfer = |title: &str, t: &Value| -> SpeedCard {
        if let Some(e) = t["error"].as_str() {
            return SpeedCard {
                title: title.into(),
                value: "—".into(),
                unit: SharedString::new(),
                lines: lines(vec![e.to_string()]),
                tone: 2,
            };
        }
        let m = t["mbps"].as_f64().unwrap_or(0.0);
        let (val, unit) = mbps_parts(m);
        let mut l = vec![];
        let peak = t["peak_mbps"].as_f64().unwrap_or(0.0);
        if peak > 0.0 {
            l.push(
                tr("steady {steady} · peak {peak}")
                    .replace("{steady}", &mbps_short(t["steady_mbps"].as_f64().unwrap_or(m)))
                    .replace("{peak}", &mbps_short(peak)),
            );
        }
        l.push(
            tr("{size} in {secs} s · {n} connections")
                .replace("{size}", &fmt_size(t["bytes"].as_f64().unwrap_or(0.0)))
                .replace("{secs}", &format!("{:.1}", t["secs"].as_f64().unwrap_or(0.0)))
                .replace("{n}", &t["streams"].to_string()),
        );
        if let Some((med, line)) = speed_ping_lines(&t["loaded"]) {
            l.push(tr("ping under load {ms}").replace("{ms}", &ms_cell(med)) + " · " + &line);
        }
        if let Some(f) = t["phases"]["first_byte"].as_f64().filter(|f| *f > 0.0) {
            l.push(tr("latency {ms} (a new connection)").replace("{ms}", &ms_cell(f)));
        }
        SpeedCard { title: title.into(), value: val.into(), unit: unit.into(), lines: lines(l), tone: 0 }
    };
    cards.push(transfer(&tr("Download"), &r["down"]));
    cards.push(transfer(&tr("Upload"), &r["up"]));
    sp.set_cards(ModelRc::new(VecModel::from(cards)));
    // the latency's phases: proxy, connect, TLS, waiting (the request and the wait for its answer)
    let ph = &r["latency"];
    match (ph["proxy"].as_f64(), ph["connect"].as_f64(), ph["tls"].as_f64(), ph["first_byte"].as_f64()) {
        (Some(p), Some(c), Some(t), Some(f)) => {
            let parts = [p, c - p, t - c, f - t];
            sp.set_phases(ModelRc::new(VecModel::from(parts.iter().map(|x| x.max(0.0) as f32).collect::<Vec<_>>())));
            sp.set_phases_text(
                format!(
                    "{} {} · {} {} · TLS {} · {} {} · {}",
                    tr("Proxy"),
                    ms_cell(parts[0]),
                    tr("Connect"),
                    ms_cell(parts[1]),
                    ms_cell(parts[2]),
                    tr("Waiting"),
                    ms_cell(parts[3]),
                    tr("total {ms}").replace("{ms}", &ms_cell(f))
                )
                .into(),
            );
        }
        _ => sp.set_phases(ModelRc::new(VecModel::from(Vec::<f32>::new()))),
    }
    let server = r["server"].as_str().unwrap_or("");
    let mut text =
        tr("Server: {server} ({host})").replace("{server}", server).replace("{host}", r["host"].as_str().unwrap_or(""));
    if let Some(up) = r["up_server"].as_str() {
        text += "\n";
        text += &tr("Upload: {server} (this server takes no uploads)").replace("{server}", up);
    }
    sp.set_server_text(text.into());
    let bytes = r["bytes"].as_u64().unwrap_or(0);
    sp.set_note(
        if bytes < 1 << 20 { tr("A small size shows the latency more than the speed.") } else { String::new() }.into(),
    );
    let down = r["down"]["mbps"].as_f64().map(mbps_short).unwrap_or_default();
    let up = r["up"]["mbps"].as_f64().map(mbps_short).unwrap_or("—".into());
    sp.set_now(mbps_parts(r["down"]["mbps"].as_f64().unwrap_or(0.0)).0.into());
    sp.set_now_unit(mbps_parts(r["down"]["mbps"].as_f64().unwrap_or(0.0)).1.into());
    sp.set_now_sub(format!("↓ {down} · ↑ {up}").into());
    let clock = proxydock_core::log::now_text();
    let row = SpeedHistRow {
        time: clock.get(11..19).unwrap_or("").into(),
        target: name.into(),
        server: server.into(),
        ping: r["idle"]["median"].as_f64().map(ms_cell).unwrap_or_default().into(),
        jitter: r["idle"]["jitter"].as_f64().map(ms_cell).unwrap_or_default().into(),
        down: down.into(),
        up: up.into(),
    };
    SPEED.with(|s| {
        let mut s = s.borrow_mut();
        s.text = v["text"].as_str().unwrap_or("").to_string();
        s.history.insert(0, row);
        s.history.truncate(20);
        sp.set_history(ModelRc::new(VecModel::from(s.history.clone())));
    });
}

/// the speed test's events from the core
fn speed_event(app: &App, v: &Value) {
    let sp = app.global::<Speed>();
    match v["ev"].as_str().unwrap_or("") {
        "speed_info" => speed_info(app, &v["speed"]),
        // this window asked for it (an exit's menu): to the speed tab
        "speed_open" => {
            if app.get_page() != EDITOR_PAGE {
                jump(app, 6);
            }
            app.global::<Conn>().set_tab(1);
        }
        "speed_start" => {
            SPEED.with(|s| {
                let mut s = s.borrow_mut();
                s.busy = true;
                s.preparing = false;
                s.down.clear();
                s.up.clear();
                s.total = s.bytes;
            });
            sp.set_down_empty(SharedString::new());
            sp.set_up_empty(tr("After the download").into());
            sp.set_stage(-1);
            sp.set_cards(ModelRc::new(VecModel::from(Vec::<SpeedCard>::new())));
            sp.set_phases(ModelRc::new(VecModel::from(Vec::<f32>::new())));
            sp.set_server_text(SharedString::new());
            sp.set_note(SharedString::new());
            sp.set_now("…".into());
            sp.set_now_unit(SharedString::new());
            sp.set_now_sub(SharedString::new());
            sp.set_summary(tr("Testing '{name}'…").replace("{name}", v["name"].as_str().unwrap_or("")).into());
            speed_chart(app, None);
            speed_sync(app);
        }
        "speed_progress" => {
            let stage = v["stage"].as_str().unwrap_or("");
            sp.set_stage(match stage {
                "server" => 0,
                "idle" => 1,
                "down" => 2,
                _ => 3,
            });
            let server = v["server"].as_str().unwrap_or("");
            if !server.is_empty() {
                sp.set_summary(tr("Server: {server}").replace("{server}", server).into());
            }
            let ping = v["ping"].as_f64();
            match stage {
                "server" => {
                    sp.set_now("…".into());
                    sp.set_now_unit(SharedString::new());
                }
                "idle" => {
                    if let Some(p) = ping {
                        sp.set_now(format!("{p:.0}").into());
                        sp.set_now_unit("ms".into());
                        sp.set_now_sub(tr("Ping").into());
                    }
                }
                _ => {
                    let secs = v["secs"].as_f64().unwrap_or(0.0);
                    if secs <= 0.0 {
                        sp.set_now("…".into());
                        sp.set_now_unit(SharedString::new());
                        sp.set_now_sub(SharedString::new());
                        return;
                    }
                    let m = v["mbps"].as_f64().unwrap_or(0.0);
                    let point =
                        SpeedPoint { secs, bytes: v["bytes"].as_u64().unwrap_or(0), mbps: m, ping: v["ping"].as_f64() };
                    SPEED.with(|s| {
                        let mut s = s.borrow_mut();
                        if stage == "down" { s.down.push(point) } else { s.up.push(point) }
                    });
                    if stage == "up" {
                        sp.set_up_empty(SharedString::new());
                    }
                    let (val, unit) = mbps_parts(m);
                    sp.set_now(val.into());
                    sp.set_now_unit(unit.into());
                    let mut sub = fmt_size(v["bytes"].as_f64().unwrap_or(0.0));
                    if let Some(p) = ping {
                        sub += " · ";
                        sub += &tr("ping under load {ms}").replace("{ms}", &ms_cell(p));
                    }
                    sp.set_now_sub(sub.into());
                    speed_chart(app, Some(if stage == "down" { "down" } else { "up" }));
                }
            }
        }
        "speed_result" => {
            sp.set_stage(4);
            SPEED.with(|s| {
                let mut s = s.borrow_mut();
                s.busy = false;
                s.has_result = true;
                s.cooldown = SPEED_COOLDOWN;
            });
            speed_result(app, v);
            // a chart with no line: why (the upload's error), else nothing
            let no_up = SPEED.with(|s| s.borrow().up.is_empty());
            if no_up {
                let r = &v["result"];
                let why = r["up"]["error"].as_str().unwrap_or("");
                sp.set_up_empty(why.into());
            }
            speed_sync(app);
            let weak = app.as_weak();
            SPEED_TIMER.with(|t| {
                t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
                    let Some(a) = weak.upgrade() else { return };
                    let left = SPEED.with(|s| {
                        let mut s = s.borrow_mut();
                        s.cooldown = s.cooldown.saturating_sub(1);
                        s.cooldown
                    });
                    if left == 0 {
                        SPEED_TIMER.with(|t| t.stop());
                    }
                    let busy = SPEED.with(|s| s.borrow().busy);
                    if !busy {
                        let sp = a.global::<Speed>();
                        if left > 0 {
                            sp.set_button(
                                tr("Test again ({cooldown}s)").replace("{cooldown}", &left.to_string()).into(),
                            );
                        } else {
                            speed_sync(&a);
                        }
                    }
                });
            });
        }
        _ => {}
    }
}

/// the choices as the settings keep them: the server's id, the size in bytes (1 KB to 100 MB), the connections
fn speed_choices(app: &App) -> Value {
    use proxydock_core::speedtest::{MAX_BYTES, MIN_BYTES, STREAMS};
    let sp = app.global::<Speed>();
    let id = SPEED.with(|s| s.borrow().servers.get(sp.get_server().max(0) as usize).cloned().flatten());
    let unit = match sp.get_unit() {
        2 => (1u64 << 30) as f64,
        1 => (1u64 << 20) as f64,
        _ => 1024.0,
    };
    let bytes = sp
        .get_size()
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| ((v * unit).round() as i64).clamp(MIN_BYTES, MAX_BYTES));
    let streams = STREAMS.get(sp.get_streams().max(0) as usize).copied();
    json!({"cmd": "speed_settings", "speed_server": id, "speed_bytes": bytes, "speed_streams": streams})
}

// --- how to use, about, licenses (Python ui/help.py, about.py, license.py) ---

const REPO_URL: &str = "https://github.com/NenkaLab/proxy-dock";

/// the how-to text of a language (English when it has none)
fn help_markdown(code: &str) -> &'static str {
    match code {
        "ko" => include_str!("../../../../locales/help/ko.md"),
        "ja" => include_str!("../../../../locales/help/ja.md"),
        "zh_CN" => include_str!("../../../../locales/help/zh_CN.md"),
        "zh_TW" => include_str!("../../../../locales/help/zh_TW.md"),
        "de" => include_str!("../../../../locales/help/de.md"),
        "fr" => include_str!("../../../../locales/help/fr.md"),
        "es" => include_str!("../../../../locales/help/es.md"),
        _ => include_str!("../../../../locales/help/en.md"),
    }
}

fn styled(md: &str) -> slint::StyledText {
    slint::StyledText::from_markdown(md).unwrap_or_else(|_| slint::StyledText::from_plain_text(md))
}

/// The how-to as blocks the window draws: headings and table rows itself, the rest as styled text (Slint's
/// styled text has no headings or tables).
/// The help in tabs: each `# Title` starts one (`##` and below are headings inside it). Without one: one tab with
/// no name (no tab bar).
fn help_tabs(md: &str) -> Vec<(String, Vec<HelpBlock>)> {
    let mut tabs: Vec<(String, String)> = vec![];
    for line in md.lines() {
        let t = line.trim_start();
        if let Some(title) = t.strip_prefix("# ") {
            tabs.push((title.trim().to_string(), String::new()));
            continue;
        }
        if tabs.is_empty() {
            tabs.push((String::new(), String::new()));
        }
        let body = &mut tabs.last_mut().unwrap().1;
        body.push_str(line);
        body.push('\n');
    }
    tabs.into_iter()
        .map(|(title, body)| (title, help_blocks(&body)))
        .filter(|(title, blocks)| !title.is_empty() || !blocks.is_empty())
        .collect()
}

thread_local! {
    /// the help's tabs (the window shows the chosen one's blocks)
    static HELP: std::cell::RefCell<Vec<Vec<HelpBlock>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn help_blocks(md: &str) -> Vec<HelpBlock> {
    let mut out = vec![];
    let mut para: Vec<&str> = vec![];
    let mut table_row = 0;
    let flush = |para: &mut Vec<&str>, out: &mut Vec<HelpBlock>| {
        if !para.is_empty() {
            out.push(HelpBlock { kind: 1, text: styled(&para.join("\n")), ..Default::default() });
            para.clear();
        }
    };
    for line in md.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix('#') {
            flush(&mut para, &mut out);
            out.push(HelpBlock { kind: 0, title: h.trim_start_matches('#').trim().into(), ..Default::default() });
            table_row = 0;
        } else if t.starts_with('|') {
            flush(&mut para, &mut out);
            let cells: Vec<&str> = t.trim_matches('|').split('|').map(str::trim).collect();
            if cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| "-: ".contains(ch))) {
                continue; // |---|---|
            }
            let cell = |i: usize| styled(cells.get(i).copied().unwrap_or(""));
            out.push(HelpBlock { kind: 2, a: cell(0), b: cell(1), header: table_row == 0, ..Default::default() });
            table_row += 1;
        } else if t.is_empty() {
            flush(&mut para, &mut out);
            table_row = 0;
        } else {
            para.push(line);
        }
    }
    flush(&mut para, &mut out);
    out
}

/// the licences the window shows: (name, text) (Python `LICENSES`, for the Rust app's own parts)
fn licenses() -> Vec<(String, &'static str)> {
    vec![
        ("ProxyDock · GPL v3".into(), include_str!("../../../../LICENSE")),
        (tr("Rust crates (list)"), include_str!("../../../../licenses/rust-crates.txt")),
        ("sing-box · GPL v3".into(), include_str!("../../../../licenses/sing-box-GPL-3.0.txt")),
        ("Hysteria2 · MIT".into(), include_str!("../../../../licenses/Hysteria-MIT.txt")),
        ("Pretendard · OFL 1.1".into(), include_str!("../../../../licenses/Pretendard-OFL-1.1.txt")),
        ("JetBrains Mono · OFL 1.1".into(), include_str!("../../../../licenses/JetBrainsMono-OFL-1.1.txt")),
        ("Material Symbols · Apache 2.0".into(), include_str!("../../../../licenses/MaterialSymbols-Apache-2.0.txt")),
    ]
}

/// the licences folder: next to the program, else the repository's (a build from the source)
fn license_dir() -> std::path::PathBuf {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("licenses")));
    match beside {
        Some(d) if d.is_dir() => d,
        _ => std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("licenses"),
    }
}

/// Open a folder or a web address with the system (Explorer / Finder / the file manager, the default browser)
fn open_with_system(target: &str) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(target).spawn().map(|_| ())
}

fn info_labels(app: &App, code: &str) {
    let i = app.global::<Info>();
    let t = |s: &str| SharedString::from(tr(s));
    i.set_help_title(t("How to use"));
    let tabs = help_tabs(help_markdown(code));
    let names: Vec<SharedString> = tabs.iter().map(|(t, _)| SharedString::from(t.as_str())).collect();
    let pick = (i.get_help_tab().max(0) as usize).min(tabs.len().saturating_sub(1));
    i.set_help(ModelRc::new(VecModel::from(tabs.get(pick).map(|(_, b)| b.clone()).unwrap_or_default())));
    i.set_help_tab(pick as i32);
    i.set_help_tabs(ModelRc::new(VecModel::from(if names.len() > 1 { names } else { vec![] })));
    HELP.with(|h| *h.borrow_mut() = tabs.into_iter().map(|(_, b)| b).collect());
    i.set_about_title(t("About"));
    i.set_desc(t("Creates and runs proxies from inbound and outbound blocks."));
    i.set_s_version(t("Version"));
    i.set_s_engines(t("Engines"));
    i.set_s_folder(t("Settings folder"));
    i.set_folder_label(t("Settings and data"));
    i.set_open_folder(t("Open folder"));
    i.set_s_links(t("Links"));
    i.set_repo_label(t("Source code (GitHub)"));
    i.set_repo_url(REPO_URL.into());
    i.set_releases_label(t("Releases"));
    i.set_releases_url(format!("{REPO_URL}/releases").into());
    i.set_open(t("Open"));
    i.set_licenses(t("Licenses"));
    i.set_licenses_desc(t("Licenses of the fonts and open source components included in this program"));
    i.set_lic_desc(
        t("Fonts and open source components included in ProxyDock (also in the {LICENSE_DIR} folder).")
            .replace("{LICENSE_DIR}", "licenses")
            .into(),
    );
    let names: Vec<SharedString> = licenses().into_iter().map(|(n, _)| SharedString::from(n)).collect();
    i.set_lic_names(ModelRc::new(VecModel::from(names)));
    // (the page can be opened straight from the settings list: the first licence is there already)
    if i.get_lic_text().is_empty() {
        show_license(app);
    }
    app.set_t_help(t("How to use"));
    app.set_t_about(t("About"));
}

/// the About page from the core's "about"
fn show_about(app: &App, v: &Value) {
    let i = app.global::<Info>();
    let version = v["version"].as_str().unwrap_or("");
    i.set_app_version(version.into());
    i.set_version_text(tr("Version {version}").replace("{version}", version).into());
    i.set_app_dir(v["app_dir"].as_str().unwrap_or("").into());
    let rows: Vec<EngineRow> = match v["engines"].as_array() {
        None => vec![
            EngineRow { name: "sing-box".into(), text: tr("Checking…").into() },
            EngineRow { name: "Hysteria2".into(), text: tr("Checking…").into() },
        ],
        Some(list) => list
            .iter()
            .map(|e| {
                let text = match (e[1].as_str(), e[2].as_str()) {
                    (None, _) => tr("Not found"),
                    (Some(path), Some(ver)) => format!("{}\n{path}", tr("Version {version}").replace("{version}", ver)),
                    (Some(path), None) => format!("{}\n{path}", tr("Version unknown")),
                };
                EngineRow { name: e[0].as_str().unwrap_or("").into(), text: text.into() }
            })
            .collect(),
    };
    i.set_engines(ModelRc::new(VecModel::from(rows)));
}

fn show_license(app: &App) {
    let i = app.global::<Info>();
    let list = licenses();
    let k = (i.get_lic_index().max(0) as usize).min(list.len() - 1);
    i.set_lic_text(list[k].1.into());
}

// --- updates (Python ui/updater.py) ---

thread_local! {
    /// the update file downloaded and verified, waiting for "Install"
    static UPDATE_FILE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    /// the release page (when this copy cannot install the update itself)
    static UPDATE_PAGE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// what installing the update does here: Windows' installer, macOS' disk image, Linux' AppImage
fn install_text(u: &Upd) {
    u.set_t_install_text(tr(if cfg!(target_os = "macos") {
            "The disk image opens. Quit ProxyDock, then drag ProxyDock into Applications to replace the old version."
        } else if cfg!(target_os = "linux") {
            "The AppImage file is replaced with the new version and ProxyDock restarts. Running proxies stop until then."
        } else {
            "ProxyDock closes, the installer updates it and then starts it again. Running proxies stop until then."
        })
        .into(),
    );
}

/// an update that did not go through (the core keeps it until it is closed or acted on)
fn show_failure(u: &Upd, v: &Value) {
    let f = &v["failure"];
    if !f.is_object() {
        u.set_failed(false);
        return;
    }
    u.set_fail_text(f["message"].as_str().unwrap_or("").into());
    let action = match f["action"].as_str() {
        Some("setup") => tr("Install the usual way"),
        Some("restart") => tr("Restart now"),
        _ => String::new(),
    };
    u.set_fail_action(action.into());
    u.set_failed(true);
}

/// the About page's update line and the release dialog from the core's "update"
fn show_update(app: &App, v: &Value) {
    let u = app.global::<Upd>();
    u.set_status(v["status"].as_str().unwrap_or("").into());
    u.set_busy(v["busy"] == json!(true));
    let rel = &v["release"];
    u.set_has_release(rel.is_object());
    if !rel.is_object() {
        show_failure(&u, v);
        return;
    }
    let version = rel["version"].as_str().unwrap_or("");
    u.set_title(
        tr("{APP_NAME} {version} is available").replace("{APP_NAME}", "ProxyDock").replace("{version}", version).into(),
    );
    u.set_installed(
        tr("Installed version: {version}").replace("{version}", v["current"].as_str().unwrap_or("")).into(),
    );
    let notes =
        rel["notes"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| tr("No release notes."));
    // (Slint's styled text has no headings: they become bold lines)
    let notes: String = notes
        .lines()
        .map(|l| match l.trim_start().strip_prefix('#') {
            Some(h) => format!("**{}**", h.trim_start_matches('#').trim()),
            None => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    u.set_notes(styled(&notes));
    let installs = rel["asset"].is_string();
    let size = rel["size"].as_f64().unwrap_or(0.0);
    let action = if installs {
        tr("Download and install")
            + &if size > 0.0 { format!(" ({:.1} MB)", size / (1024.0 * 1024.0)) } else { String::new() }
    } else {
        tr("Open the release page")
    };
    u.set_action(action.into());
    u.set_file(rel["asset"].as_str().unwrap_or("").into());
    show_failure(&u, v);
    let page = rel["url"].as_str().filter(|x| !x.is_empty()).unwrap_or(proxydock_core::update::RELEASES_URL);
    UPDATE_PAGE.with(|p| *p.borrow_mut() = (!installs).then(|| page.to_string()));
}

// --- the window's own title bar (Windows 11): taller, in the app's M3 colours, with Windows' snapping kept ---
//
/// "App scale" alone, without the display's own scale: the tray process passes both together in
/// SLINT_SCALE_FACTOR on Windows (main.rs `open_ui`), and elsewhere only the app's (none: 1)
fn app_zoom() -> f32 {
    let Some(env) = std::env::var("SLINT_SCALE_FACTOR").ok().and_then(|v| v.parse::<f32>().ok()) else { return 1.0 };
    #[cfg(windows)]
    let display = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() } as f32 / 96.0;
    #[cfg(not(windows))]
    let display = 1.0;
    if env > 0.0 { env / display } else { 1.0 }
}

// Windows draws no caption (WM_NCCALCSIZE gives its height to the client area) but keeps the borders, the
// shadow and resizing. WM_NCHITTEST tells Windows where the bar and its buttons are: the bar moves the window
// (drag, double-click, Aero Snap), and HTMAXBUTTON over the maximise button brings Windows 11's snap layouts.
// Clicks on the buttons come as non-client messages, handled here; their hover and pressed looks go to the
// window (caption-hover / caption-pressed). Windows 10 keeps its own bar (resizing a frame drawn this way
// shakes there).
#[cfg(windows)]
mod caption {
    use super::App;
    use slint::ComponentHandle;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed,
        MINMAXINFO, NCCALCSIZE_PARAMS, PostMessageW, SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYFRAME, SW_MAXIMIZE,
        SW_MINIMIZE, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow,
        TITLEBARINFOEX, WM_ACTIVATE, WM_CLOSE, WM_GETMINMAXINFO, WM_GETTITLEBARINFOEX, WM_MOUSEMOVE, WM_NCCALCSIZE,
        WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSEMOVE, WM_SIZE,
    };

    /// the bar's height and each button's width (logical px, as in app.slint)
    pub const HEIGHT: f32 = 48.0;
    const BUTTON_W: f32 = 46.0;
    const WM_NCMOUSELEAVE: u32 = 0x02A2;
    const SIZE_MAXIMIZED: usize = 2;

    thread_local! {
        static APP: std::cell::RefCell<Option<slint::Weak<App>>> = const { std::cell::RefCell::new(None) };
        static PRESSED: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    }

    /// Windows 11 (build 22000 or later)
    fn windows_11() -> bool {
        use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        let key: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0".encode_utf16().collect();
        let name: Vec<u16> = "CurrentBuildNumber\0".encode_utf16().collect();
        let mut buf = [0u16; 32];
        let mut size = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        } == 0;
        let text = String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)]);
        ok && text.parse::<u32>().is_ok_and(|b| b >= 22000)
    }

    fn hwnd_of(app: &App) -> Option<HWND> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = app.window().window_handle();
        let raw = handle.window_handle().ok()?.as_raw();
        let RawWindowHandle::Win32(h) = raw else { return None };
        Some(h.hwnd.get() as HWND)
    }

    /// Take over the caption (once, after the window exists). False: Windows keeps its own bar.
    pub fn install(app: &App) -> bool {
        if std::env::var_os("PROXYDOCK_NATIVE_CAPTION").is_some() || !windows_11() {
            return false;
        }
        let Some(hwnd) = hwnd_of(app) else { return false };
        APP.with(|a| *a.borrow_mut() = Some(app.as_weak()));
        unsafe {
            if SetWindowSubclass(hwnd, Some(proc_), 1, 0) == 0 {
                return false;
            }
            // (no DwmExtendFrameIntoClientArea: Windows 11 keeps the shadow and the rounded corners without it,
            // and a frame extended into a restored window that has no non-client area left stops the Snap
            // Layouts flyout over the maximise button: it came only when maximised)
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
        app.set_caption_h(HEIGHT);
        // one bar for the app and the page
        app.set_merged_bar(true);
        app.set_win_maximized(unsafe { IsZoomed(hwnd) } != 0);
        true
    }

    fn with_app(f: impl FnOnce(&App)) {
        APP.with(|a| {
            if let Some(app) = a.borrow().as_ref().and_then(|w| w.upgrade()) {
                f(&app);
            }
        });
    }

    /// the resize border's thickness (physical px)
    fn frame(hwnd: HWND) -> i32 {
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
        }
    }

    /// 1 minimise, 2 maximise, 3 close, 0 another place
    fn button_of(hit: u32) -> i32 {
        match hit {
            HTMINBUTTON => 1,
            HTMAXBUTTON => 2,
            HTCLOSE => 3,
            _ => 0,
        }
    }

    fn set_hover(b: i32) {
        with_app(|a| {
            if a.get_caption_hover() != b {
                a.set_caption_hover(b);
            }
        });
    }

    fn set_pressed(b: i32) {
        PRESSED.with(|p| p.set(b));
        with_app(|a| {
            if a.get_caption_pressed() != b {
                a.set_caption_pressed(b);
            }
        });
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        unsafe {
            match msg {
                // no caption: the client area reaches the window's top (a maximised window's top border is off the
                // screen: keep the client below it)
                WM_NCCALCSIZE if wp != 0 => {
                    let params = lp as *mut NCCALCSIZE_PARAMS;
                    let top = (*params).rgrc[0].top;
                    let r = DefSubclassProc(hwnd, msg, wp, lp);
                    (*params).rgrc[0].top = top + if IsZoomed(hwnd) != 0 { frame(hwnd) } else { 0 };
                    r
                }
                // the smallest size counts Windows' caption and top border, which this window has not got
                WM_GETMINMAXINFO => {
                    let r = DefSubclassProc(hwnd, msg, wp, lp);
                    let info = lp as *mut MINMAXINFO;
                    let top = GetSystemMetricsForDpi(SM_CYCAPTION, GetDpiForWindow(hwnd)) + frame(hwnd);
                    (*info).ptMinTrackSize.y = ((*info).ptMinTrackSize.y - top).max(1);
                    r
                }
                WM_NCHITTEST => {
                    let r = DefSubclassProc(hwnd, msg, wp, lp);
                    if r != HTCLIENT as LRESULT {
                        return r;
                    }
                    let mut pt = POINT { x: (lp & 0xffff) as i16 as i32, y: ((lp >> 16) & 0xffff) as i16 as i32 };
                    ScreenToClient(hwnd, &mut pt);
                    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    GetClientRect(hwnd, &mut rc);
                    let mut scale = 1.0f32;
                    with_app(|a| scale = a.window().scale_factor());
                    let border = frame(hwnd);
                    if IsZoomed(hwnd) == 0 && pt.y < border {
                        return if pt.x < border * 2 {
                            HTTOPLEFT
                        } else if pt.x >= rc.right - border * 2 {
                            HTTOPRIGHT
                        } else {
                            HTTOP
                        } as LRESULT;
                    }
                    // the page title bar's empty part is a caption too (moving, double click, snapping)
                    let mut band = (0.0f32, 0.0f32, 0.0f32, false);
                    with_app(|a| band = (a.get_bar_h(), a.get_drag_left(), a.get_drag_right(), a.get_merged_bar()));
                    let (x, y) = (pt.x as f32 / scale, pt.y as f32 / scale);
                    if !band.3 && y >= HEIGHT && y < HEIGHT + band.0 && x >= band.1 && x < band.2 {
                        return HTCAPTION as LRESULT;
                    }
                    // merged: the page's buttons in the bar are the window's own
                    let buttons_left = rc.right as f32 / scale - BUTTON_W * 3.0;
                    if band.3 && y < HEIGHT && x >= band.2 && x < buttons_left {
                        return HTCLIENT as LRESULT;
                    }
                    if (pt.y as f32) < HEIGHT * scale {
                        let bw = BUTTON_W * scale;
                        let from_right = (rc.right - pt.x) as f32;
                        let hit = if from_right <= bw {
                            HTCLOSE
                        } else if from_right <= bw * 2.0 {
                            HTMAXBUTTON
                        } else if from_right <= bw * 3.0 {
                            HTMINBUTTON
                        } else {
                            HTCAPTION
                        };
                        return hit as LRESULT;
                    }
                    HTCLIENT as LRESULT
                }
                // where the bar and its buttons are, in screen pixels (asked by the shell, e.g. to place the Snap
                // Layouts flyout); the default answer, made for a caption this window has not got, is a 1px line
                // along the top of a restored window
                WM_GETTITLEBARINFOEX => {
                    let r = DefSubclassProc(hwnd, msg, wp, lp);
                    let info = lp as *mut TITLEBARINFOEX;
                    if info.is_null() {
                        return r;
                    }
                    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                    GetClientRect(hwnd, &mut rc);
                    let mut origin = POINT { x: 0, y: 0 };
                    ClientToScreen(hwnd, &mut origin);
                    let mut scale = 1.0f32;
                    with_app(|a| scale = a.window().scale_factor());
                    let (h, bw) = ((HEIGHT * scale).round() as i32, (BUTTON_W * scale).round() as i32);
                    let (top, right) = (origin.y, origin.x + rc.right);
                    let at = |n: i32| RECT { left: right - bw * n, top, right: right - bw * (n - 1), bottom: top + h };
                    (*info).rcTitleBar = RECT { left: origin.x, top, right, bottom: top + h };
                    // 2 minimise, 3 maximise, 5 close (1 is reserved, 4 is help, which this window has not got)
                    for (i, n) in [(2usize, 3), (3, 2), (5, 1)] {
                        (*info).rgrect[i] = at(n);
                        (*info).rgstate[i] = 0;
                    }
                    r
                }
                WM_NCMOUSEMOVE => {
                    let b = button_of(wp as u32);
                    set_hover(b);
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut t);
                    // (always to Windows: over HTMAXBUTTON it shows the Snap Layouts flyout)
                    DefSubclassProc(hwnd, msg, wp, lp)
                }
                WM_NCMOUSELEAVE => {
                    set_hover(0);
                    set_pressed(0);
                    DefSubclassProc(hwnd, msg, wp, lp)
                }
                WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if button_of(wp as u32) != 0 => {
                    set_pressed(button_of(wp as u32));
                    0
                }
                WM_NCLBUTTONUP if button_of(wp as u32) != 0 => {
                    let b = button_of(wp as u32);
                    let was = PRESSED.with(|p| p.get());
                    set_pressed(0);
                    if was == b {
                        match b {
                            1 => {
                                ShowWindow(hwnd, SW_MINIMIZE);
                            }
                            2 => {
                                ShowWindow(hwnd, if IsZoomed(hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE });
                            }
                            _ => {
                                PostMessageW(hwnd, WM_CLOSE, 0, 0);
                            }
                        }
                    }
                    0
                }
                WM_MOUSEMOVE => {
                    set_hover(0);
                    DefSubclassProc(hwnd, msg, wp, lp)
                }
                WM_SIZE => {
                    let max = wp == SIZE_MAXIMIZED;
                    with_app(|a| {
                        if a.get_win_maximized() != max {
                            a.set_win_maximized(max);
                        }
                    });
                    DefSubclassProc(hwnd, msg, wp, lp)
                }
                WM_ACTIVATE => {
                    let active = (wp & 0xffff) != 0;
                    with_app(|a| a.set_window_active(active));
                    DefSubclassProc(hwnd, msg, wp, lp)
                }
                _ => DefSubclassProc(hwnd, msg, wp, lp),
            }
        }
    }
}

thread_local! {
    /// Settings > VPN bypass as the core sent it last (the callbacks look up adapters and memory sizes)
    static BYPASS: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
}

/// Settings > VPN bypass from the core's settings
fn show_bypass(app: &App, v: &Value) {
    BYPASS.with(|b| *b.borrow_mut() = v.clone());
    let bp = app.global::<Bypass>();
    let strs = |k: &str| -> Vec<String> {
        v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
    };
    let adapters = strs("adapters");
    let memories: Vec<u64> = v["memories"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    let bandwidths: Vec<u64> = v["bandwidths"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    bp.set_bandwidths(ModelRc::new(VecModel::from(
        bandwidths
            .iter()
            .map(|b| SharedString::from(if *b == 0 { tr("No limit") } else { format!("{b} Mbps") }))
            .collect::<Vec<_>>(),
    )));
    bp.set_available(v["available"] == json!(true));
    bp.set_reason(v["reason"].as_str().unwrap_or("").into());
    bp.set_adapters(ModelRc::new(VecModel::from(
        adapters.iter().map(|a| SharedString::from(a.as_str())).collect::<Vec<_>>(),
    )));
    bp.set_memories(ModelRc::new(VecModel::from(
        memories.iter().map(|m| SharedString::from(format!("{m} MB"))).collect::<Vec<_>>(),
    )));
    bp.set_ip_modes(ModelRc::new(VecModel::from(vec![
        SharedString::from(tr("Automatic (DHCP)")),
        SharedString::from(tr("Fixed address")),
    ])));
    bp.set_keep(v["keep_running"] == json!(true));
    bp.set_working(v["working"] == json!(true));
    bp.set_progress(v["progress"].as_str().unwrap_or("").into());
    let items: Vec<BypassItem> = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            let s = |k: &str| SharedString::from(i[k].as_str().unwrap_or(""));
            let adapter = i["adapter"].as_str().unwrap_or("");
            let mem = i["memory_mb"].as_u64().unwrap_or(200);
            // (the nearest choice at or below)
            let mem_i = memories.iter().rposition(|m| *m <= mem).unwrap_or(0);
            let mbps = i["max_mbps"].as_u64().unwrap_or(0);
            // (no limit: the first; else the nearest choice at or below, never "no limit")
            let bw_i = if mbps == 0 {
                0
            } else {
                bandwidths.iter().rposition(|b| *b != 0 && *b <= mbps).unwrap_or(usize::from(bandwidths.len() > 1))
            };
            BypassItem {
                name: s("name"),
                label: s("label"),
                adapter: adapters.iter().position(|a| a == adapter).map_or(-1, |k| k as i32),
                adapter_name: s("adapter"),
                memory: mem_i as i32,
                static_ip: i["ip_mode"] == json!("static"),
                address: s("address"),
                gateway: s("gateway"),
                dns: s("dns"),
                ready: i["ready"] == json!(true),
                in_use: i["in_use"].as_i64().unwrap_or(0) as i32,
                enabled: i["enabled"] != json!(false),
                running: i["running"] == json!(true),
                state: SharedString::from(i["health"]["state"].as_str().unwrap_or("off")),
                state_text: SharedString::from(i["health"]["state_text"].as_str().unwrap_or("")),
                tone: SharedString::from(i["health"]["tone"].as_str().unwrap_or("off")),
                step: SharedString::from(i["health"]["step"].as_str().unwrap_or("")),
                details: SharedString::from(i["health"]["details"].as_str().unwrap_or("")),
                auto_recover: i["auto_recover"] != json!(false),
                bandwidth: bw_i as i32,
            }
        })
        .collect();
    bp.set_items(ModelRc::new(VecModel::from(items)));
}

/// the warning before a VM is made (the core asks when an instance has no consent for its network card)
fn open_bypass_consent(app: &App, v: &Value) {
    let bp = app.global::<Bypass>();
    let name = v["name"].as_str().unwrap_or("");
    let body = tr("ProxyDock will create a small virtual machine on this PC (memory: {memory} MB) and connect it directly to the network card {adapter}.\n\n• The traffic of the blocks that use this exit does not go through the VPN running on this PC: it leaves straight through your real internet line. The sites you reach and your internet provider see your real IP address, and the VPN's kill switch and DNS protection do not apply to it.\n• Your router sees it as a new device (its own MAC and IP address). If your provider gives only one address per line, it may not get one.\n• While it is being set up the network may drop for a moment, and Windows asks for administrator permission.\n• With a company or school VPN, getting around it like this may break their rules.\n\nYou are responsible for what follows from allowing this (your real IP address being seen, breaking a policy, network problems and the like). ProxyDock does not protect the traffic that leaves through this exit.")
        .replace("{memory}", &v["memory_mb"].as_u64().unwrap_or(200).to_string())
        .replace("{adapter}", v["adapter"].as_str().unwrap_or("?"));
    bp.set_consent_name(name.into());
    bp.set_consent_body(body.into());
    bp.set_consent_agreed(false);
    bp.set_consent_open(true);
}

fn bypass_labels(app: &App) {
    let t = |s: &str| SharedString::from(tr(s));
    app.global::<Bypass>().set_text(BypassText {
        title: t("Direct line"),
        intro: t("Sends chosen blocks straight out through a network card, past a VPN, a TUN or any other app that takes over the whole PC's network, without needing its split tunnelling: a small virtual machine (Hyper-V) connected directly to the card carries their traffic. Make a VM here (as many as you need), then choose it by name as a block's network interface."),
        adapter: t("Network card"),
        adapter_desc: t("The physical card the VM is connected to (wired or Wi-Fi)"),
        memory: t("Memory"),
        memory_desc: t("More memory keeps many connections at once steadier; it does not make it faster"),
        ip: t("Address"),
        ip_desc: t("From your router (DHCP), or a fixed one"),
        dhcp: t("Automatic (DHCP)"),
        r#static: t("Fixed address"),
        address: t("Address"),
        gateway: t("Gateway"),
        dns: t("DNS servers"),
        save_ip: t("Save"),
        prepare: t("Create"),
        reprepare: t("Apply again"),
        remove: t("Remove"),
        ready: t("ready"),
        not_ready: t("not set up"),
        in_use: t("in use"),
        keep: t("Keep the VMs running"),
        vm_on: t("VM on"),
        vm_on_desc: t("On: the VM starts now and cards can use it.\nOff: the VM stops, and so do the cards that use it"),
        running: t("running"),
        keep_desc: t("When off, a VM stops when the last card that uses it stops (it starts again in a few seconds)"),
        add_title: t("Add a VM"),
        add_desc: t("Give it a name, then choose its network card and memory below and press Create. Each VM gets its own address."),
        add: t("Add"),
        name_hint: t("VM name"),
        consent_title: t("An exit that does not go through the VPN"),
        consent_check: t("I understand the above and agree that I am responsible for what follows"),
        consent_create: t("Create"),
        auto_recover: t("Recover automatically"),
        auto_recover_desc: t("When the VM stops reaching the internet, ask the router for an address again, then restart the VM (at most 3 times an hour). Cards that use it keep running"),
        check_now: t("Check now"),
        bandwidth: t("Speed limit"),
        bandwidth_desc: t("The most the VM's network card may carry, for all the cards that use it together. Keeps big downloads through this line from filling your internet connection; applied at once"),
    });
}

fn bypass_callbacks(app: &App, send: impl Fn(Value) + Clone + 'static) {
    let bp = app.global::<Bypass>();
    let adapter_at = |i: i32| -> String {
        BYPASS.with(|b| b.borrow()["adapters"].get(i as usize).and_then(Value::as_str).unwrap_or("").to_string())
    };
    let memory_at = |i: i32| -> u64 {
        BYPASS.with(|b| b.borrow()["memories"].get(i as usize).and_then(Value::as_u64).unwrap_or(200))
    };
    let s = send.clone();
    bp.on_set_adapter(move |name, i| {
        s(json!({"cmd": "bypass_set", "name": name.as_str(), "adapter": adapter_at(i)}));
    });
    let s = send.clone();
    bp.on_set_memory(move |name, i| s(json!({"cmd": "bypass_set", "name": name.as_str(), "memory_mb": memory_at(i)})));
    let s = send.clone();
    bp.on_set_ip(move |name, fixed, address, gateway, dns| {
        s(json!({"cmd": "bypass_set", "name": name.as_str(), "ip_mode": if fixed { "static" } else { "dhcp" },
            "address": address.as_str(), "gateway": gateway.as_str(), "dns": dns.as_str()}))
    });
    let s = send.clone();
    bp.on_prepare(move |name| s(json!({"cmd": "bypass_prepare", "name": name.as_str()})));
    let s = send.clone();
    bp.on_consent_yes(move |name| s(json!({"cmd": "bypass_prepare", "name": name.as_str(), "consent": true})));
    let s = send.clone();
    bp.on_remove(move |name| s(json!({"cmd": "bypass_remove", "name": name.as_str()})));
    let s = send.clone();
    bp.on_add(move |name| s(json!({"cmd": "bypass_add", "name": name.trim()})));
    let s = send.clone();
    bp.on_set_keep(move |on| s(json!({"cmd": "bypass_keep", "on": on})));
    let s = send.clone();
    bp.on_set_enabled(move |name, on| s(json!({"cmd": "bypass_enable", "name": name.as_str(), "on": on})));
    let s = send.clone();
    bp.on_set_auto_recover(move |name, on| s(json!({"cmd": "bypass_auto", "name": name.as_str(), "on": on})));
    let s = send.clone();
    bp.on_check(move |name| s(json!({"cmd": "bypass_check", "name": name.as_str()})));
    let s = send.clone();
    bp.on_set_bandwidth(move |name, i| {
        let mbps = BYPASS.with(|b| b.borrow()["bandwidths"].get(i as usize).and_then(Value::as_u64).unwrap_or(0));
        s(json!({"cmd": "bypass_bandwidth", "name": name.as_str(), "mbps": mbps}))
    });
    let s = send.clone();
    app.global::<Home>().on_power(move |on| s(json!({"cmd": "home_power", "on": on})));
    let s = send.clone();
    app.global::<Home>().on_set_switch(move |key, on| s(json!({"cmd": "set_switch", "id": key.as_str(), "on": on})));
    bp.on_refresh(move || send(json!({"cmd": "bypass_refresh"})));
}

/// the home page: the big switch (any card running), the cards' state, total traffic and the Direct line VMs
fn home_render(app: &App, m: &Models) {
    let h = app.global::<Home>();
    let (mut running, mut errors, mut total) = (0, 0, 0);
    for c in m.cards.iter() {
        total += 1;
        match c.state.as_str() {
            "running" | "starting" => running += 1,
            "error" => errors += 1,
            _ => {}
        }
    }
    h.set_running(running);
    h.set_errors(errors);
    h.set_total(total);
    h.set_status_sub(
        if errors > 0 { tr("{n} with errors").replace("{n}", &errors.to_string()) } else { tr("running") }.into(),
    );
    STATS.with(|s| {
        let s = s.borrow();
        let r = &s.point["cards"][""];
        let (up, down) = (r[0].as_f64().unwrap_or(0.0), r[1].as_f64().unwrap_or(0.0));
        let all = &s.latest[""];
        let total = |k: &str| tr("total {fmt_size}").replace("{fmt_size}", &fmt_size(all[k].as_f64().unwrap_or(0.0)));
        h.set_down_rate(format!("{}/s", fmt_size(down)).into());
        h.set_up_rate(format!("{}/s", fmt_size(up)).into());
        h.set_down_total(total("down").into());
        h.set_up_total(total("up").into());
    });
}

fn home_labels(app: &App) {
    let t = |s: &str| SharedString::from(tr(s));
    app.global::<Home>().set_text(HomeText {
        title_on: t("ProxyDock is on"),
        title_off: t("ProxyDock is off"),
        sub_on: t("Each proxy runs as you set it"),
        sub_off: t("Every connection is refused (a kill switch). Each proxy keeps its own on / off"),
        status: t("Proxies"),
        running: t("running"),
        errors: t("errors"),
        cards: t("cards"),
        used_by: t("cards using it:"),
        traffic: t("Traffic"),
        down: t("Download"),
        up: t("Upload"),
        vms: t("Direct line VMs"),
        vms_none: t("No VM yet"),
        vms_open: t("Make one"),
        vm_running: t("running"),
        vm_idle: t("on · starts when a card needs it"),
        vm_off: t("off"),
        vm_not_ready: t("not set up"),
        switches: t("Switches"),
        switches_none: t("No switch yet: an IF block set as a switch shows up here"),
    });
}

#[cfg(test)]
mod chart_tests {
    use super::*;

    #[test]
    fn speed_lines_span_the_whole_width() {
        // one point: flat across; more: the first and the last at the ends, straight between
        assert_eq!(speed_resample(&[], 5), Vec::<f64>::new());
        assert_eq!(speed_resample(&[3.0], 4), vec![3.0; 4]);
        assert_eq!(speed_resample(&[0.0, 10.0], 5), vec![0.0, 2.5, 5.0, 7.5, 10.0]);
        assert_eq!(speed_resample(&[1.0, 5.0, 3.0], 3), vec![1.0, 5.0, 3.0]);
        // the first aim is at once; the next moves from where the line stood and ends at the new shape
        let mut l = SpeedLine::default();
        l.aim(&[10.0], 8, true);
        assert!(!l.moving() && l.now().0 == vec![10.0; 8]);
        l.aim(&[10.0, 20.0], 8, true);
        assert!(l.moving() && l.from == vec![10.0; 8]);
        assert_eq!(l.to.last().copied(), Some(20.0));
        assert!((l.to_top - 22.0).abs() < 1e-9);
        l.since = Some(std::time::Instant::now() - SPEED_MOVE);
        assert_eq!(l.now(), (l.to.clone(), l.to_top));
        assert!(l.path(100.0, 50.0).starts_with("M 0.0 "));
        // a new size: at once
        l.aim(&[10.0, 20.0], 12, true);
        assert!(!l.moving() && l.to.len() == 12);
    }

    #[test]
    fn graph_tops_are_round() {
        assert_eq!(nice_top(1024.0), 1024.0);
        assert_eq!(nice_top(900.0), 1000.0);
        assert_eq!(nice_top(3.1 * 1024.0 * 1024.0), 4.0 * 1024.0 * 1024.0);
        assert_eq!(nice_top(1100.0 * 1024.0), 2.0 * 1024.0 * 1024.0);
        assert_eq!(axis_rate(250.0 * 1024.0), "250 KB/s");
        assert_eq!(axis_rate(2.5 * 1024.0 * 1024.0), "2.5 MB/s");
    }
}

#[cfg(all(test, windows))]
mod max_size_tests {
    use super::nav_hook::{MAX_SIDE, cap_max_track, cap_size};

    #[test]
    fn window_never_outgrows_the_gpu_surface() {
        // Windows' own limit for a window moved by another program (it crashed the renderer at 65535)
        assert_eq!(cap_max_track((65535, 65535)), (MAX_SIDE, MAX_SIDE));
        // a smaller maximum (the screen, or the layout's) stays
        assert_eq!(cap_max_track((2576, 1456)), (2576, 1456));
        // none given: the cap
        assert_eq!(cap_max_track((0, -1)), (MAX_SIDE, MAX_SIDE));
        // a SetWindowPos height that was a window handle by mistake (4590222)
        assert_eq!(cap_size((1100, 4_590_222)), (1100, MAX_SIDE));
        assert_eq!(cap_size((1100, 1050)), (1100, 1050));
    }
}
