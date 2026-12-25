// The tray on Linux and macOS, with the system's own menu made from the same entries as the Windows menu and made
// again as things change, and one copy per user (a lock file; a second start asks the first through a local socket
// to show its window).
// - macOS: tao's event loop (Cocoa underneath, which the tray icon needs) and tray-icon's menu (muda).
// - Linux: a StatusNotifierItem over D-Bus (ksni, pure Rust: no GTK, so no glib) and a plain loop on this thread.
//   Left click opens the window. GNOME shows it only with the AppIndicator extension (as it did with GTK).

use super::{CORE, Entry, menu_entries, open_ui, quit, restart};
use routedock::controller;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
#[cfg(target_os = "macos")]
use tao::event::{Event, StartCause};
#[cfg(target_os = "macos")]
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
#[cfg(target_os = "macos")]
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
#[cfg(target_os = "macos")]
use tray_icon::{Icon, TrayIconBuilder};

/// what other threads ask the tray's (main) thread to do
#[derive(Debug, Clone)]
pub enum Ask {
    Quit,
    Exit,
    Show(u32),
    Restart(bool),
    Tooltip(String),
    /// the icon's look ("ok", "updating", "off", "error": `routedock::icon::rgba_look`)
    Look(String),
    Menu(u32),
    Hotkeys,
}

/// what a menu entry does (by its id)
type Pick = Box<dyn Fn(u32)>;

#[cfg(target_os = "macos")]
static PROXY: OnceLock<Mutex<EventLoopProxy<Ask>>> = OnceLock::new();
#[cfg(not(target_os = "macos"))]
static PROXY: OnceLock<Mutex<std::sync::mpsc::Sender<Ask>>> = OnceLock::new();

pub fn ask(a: Ask) {
    if let Some(p) = PROXY.get() {
        #[cfg(target_os = "macos")]
        let _ = p.lock().unwrap().send_event(a);
        #[cfg(not(target_os = "macos"))]
        let _ = p.lock().unwrap().send(a);
    }
}

thread_local! {
    /// what the menu's entries do (made with the menu)
    static PICK: RefCell<Option<Pick>> = const { RefCell::new(None) };
    /// the entries the menu shows now (it is made again only when they change)
    static SHOWN: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

/// where the lock file and the socket live: per user, and per settings folder (ROUTEDOCK_HOME)
fn instance_path(ext: &str) -> std::path::PathBuf {
    let home = std::env::var("ROUTEDOCK_HOME").unwrap_or_default();
    let h = home.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let user = std::env::var("USER").unwrap_or_default();
    dir.join(format!("routedock-{user}-{h:016x}.{ext}"))
}

/// One core process per user: the lock that says so, or None when another one has it
pub fn first_instance() -> Option<std::fs::File> {
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(instance_path("lock")).ok()?;
    f.try_lock().ok()?;
    Some(f)
}

/// A second start: ask the running copy to show its window (the log page with --logs)
pub fn wake_first_instance(logs: bool) {
    if let Ok(mut s) = UnixStream::connect(instance_path("sock")) {
        let _ = s.write_all(if logs { b"2" } else { b"0" });
    }
}

fn listen_for_second_start() {
    let path = instance_path("sock");
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else { return };
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut b = [0u8; 1];
            if s.read_exact(&mut b).is_ok() {
                let page = if b[0] == b'2' { 2 } else { 0 };
                // (through the core: a window that is open already turns to the page)
                match CORE.get() {
                    Some(core) => core.open_window(page),
                    None => ask(Ask::Show(page)),
                }
            }
        }
    });
}

/// A system notification (Python's tray message): macOS through AppleScript, Linux through notify-send (libnotify;
/// nothing when it is not installed)
pub fn notify(text: &str) {
    let text = text.to_string();
    std::thread::spawn(move || {
        if cfg!(target_os = "macos") {
            let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let script = format!("display notification \"{}\" with title \"RouteDock\"", q(&text));
            let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
        } else {
            let _ = std::process::Command::new("notify-send").args(["-a", "RouteDock", "RouteDock", &text]).status();
        }
    });
}

/// the system menu from the entries: items, check items for choices, headers as disabled items
#[cfg(target_os = "macos")]
fn build_menu(entries: &[Entry]) -> Menu {
    let menu = Menu::new();
    for e in entries {
        let _ = match e {
            Entry::Item { label, id } => menu.append(&MenuItem::with_id(id.to_string(), label, true, None)),
            Entry::Choice { label, id, on } => {
                menu.append(&CheckMenuItem::with_id(id.to_string(), label, true, *on, None))
            }
            Entry::Header { label } => menu.append(&MenuItem::new(label, false, None)),
            Entry::Divider => menu.append(&PredefinedMenuItem::separator()),
        };
    }
    menu
}

/// the hooks the controller calls (from any thread): all go through `ask`
fn hooks() -> controller::Hooks {
    controller::Hooks {
        notify: std::sync::Arc::new(|text: &str| notify(text)),
        quit: std::sync::Arc::new(|| ask(Ask::Quit)),
        restart: std::sync::Arc::new(|app: bool| ask(Ask::Restart(!app))),
        tooltip: std::sync::Arc::new(|text: &str| ask(Ask::Tooltip(text.to_string()))),
        look: std::sync::Arc::new(|look: &str| ask(Ask::Look(look.to_string()))),
        open: std::sync::Arc::new(|page: u32| ask(Ask::Show(page))),
        hotkeys: std::sync::Arc::new(|| ask(Ask::Hotkeys)),
        ask: std::sync::Arc::new(crate::open_ask),
        desktop: None,
    }
}

/// start the controller (the cards) and listen for a second start; false when the settings could not be read
fn start_core(note: Option<String>) -> bool {
    let core = match controller::spawn_with(routedock_core::paths::config_path(), hooks()) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("RouteDock: {e}");
            return false;
        }
    };
    if let Some(n) = note {
        core.warn(&n);
    }
    let _ = CORE.set(core);
    listen_for_second_start();
    true
}

/// the window at start, and the notice that says what runs (not with --hidden: Python `show_start_notice`)
fn show_at_start(page: Option<u32>, notice: bool) {
    crate::do_started_for();
    if let Some(page) = page {
        open_ui(page);
        crate::show_started_with();
    }
    if notice {
        let auto = CORE.get().map_or(0, |c| c.cards().iter().filter(|c| c.autostart).count());
        notify(&routedock_core::i18n::tr("Running · {len} autostart cards").replace("{len}", &auto.to_string()));
    }
}

#[cfg(target_os = "macos")]
pub fn run_tray(show_at_start_page: Option<u32>, notice: bool, note: Option<String>) {
    let event_loop = EventLoopBuilder::<Ask>::with_user_event().build();
    let _ = PROXY.set(Mutex::new(event_loop.create_proxy()));
    if !start_core(note) {
        return;
    }
    MenuEvent::set_event_handler(Some(|e: MenuEvent| {
        if let Ok(id) = e.id.0.parse::<u32>() {
            ask(Ask::Menu(id));
        }
    }));

    let mut tray = None;
    let mut next_menu = Instant::now();
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::WaitUntil(next_menu);
        // the menu follows the cards (a second at most behind them)
        let mut remake = false;
        match event {
            // (macOS: the tray icon can only be made once the application runs)
            Event::NewEvents(StartCause::Init) => {
                let (entries, pick) = menu_entries();
                PICK.with(|p| *p.borrow_mut() = Some(pick));
                let t = TrayIconBuilder::new()
                    .with_tooltip("RouteDock")
                    .with_icon(Icon::from_rgba(routedock::icon::rgba(32), 32, 32).unwrap())
                    .with_menu(Box::new(build_menu(&entries)))
                    .build();
                SHOWN.with(|s| *s.borrow_mut() = entries);
                super::hotkeys::apply();
                match t {
                    Ok(t) => tray = Some(t),
                    Err(e) => eprintln!("RouteDock: no tray icon ({e})"),
                }
                show_at_start(show_at_start_page, notice);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => remake = true,
            Event::UserEvent(Ask::Quit) => quit(),
            Event::UserEvent(Ask::Exit) => *flow = ControlFlow::Exit,
            Event::UserEvent(Ask::Show(page)) => open_ui(page),
            Event::UserEvent(Ask::Restart(ui_only)) => restart(ui_only),
            Event::UserEvent(Ask::Hotkeys) => super::hotkeys::apply(),
            Event::UserEvent(Ask::Tooltip(text)) => {
                if let Some(t) = tray.as_ref() {
                    let _ = t.set_tooltip(Some(text));
                }
                remake = true;
            }
            Event::UserEvent(Ask::Look(look)) => {
                if let Some(t) = tray.as_ref() {
                    let _ = t.set_icon(Icon::from_rgba(routedock::icon::rgba_look(32, &look), 32, 32).ok());
                }
            }
            Event::UserEvent(Ask::Menu(id)) => {
                PICK.with(|p| {
                    if let Some(pick) = p.borrow().as_ref() {
                        pick(id);
                    }
                });
                remake = true;
            }
            _ => {}
        }
        if remake && let Some(t) = tray.as_ref() {
            let (entries, pick) = menu_entries();
            PICK.with(|p| *p.borrow_mut() = Some(pick));
            if SHOWN.with(|s| *s.borrow() != entries) {
                t.set_menu(Some(Box::new(build_menu(&entries))));
                SHOWN.with(|s| *s.borrow_mut() = entries);
            }
            next_menu = Instant::now() + Duration::from_secs(1);
            *flow = ControlFlow::WaitUntil(next_menu);
        }
    });
}

/// The Linux tray: what the StatusNotifierItem shows (its own D-Bus thread reads it; clicks come back through `ask`)
#[cfg(target_os = "linux")]
struct SniTray {
    entries: Vec<Entry>,
    tooltip: String,
    icon: Vec<ksni::Icon>,
}

#[cfg(target_os = "linux")]
impl ksni::Tray for SniTray {
    fn id(&self) -> String {
        "routedock".into()
    }
    fn title(&self) -> String {
        "RouteDock".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icon.clone()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.tooltip.clone(), ..Default::default() }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        ask(Ask::Show(0));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{CheckmarkItem, StandardItem};
        // (a lone "_" marks the next letter as the access key: card names keep theirs)
        let text = |s: &str| s.replace('_', "__");
        self.entries
            .iter()
            .map(|e| match e {
                Entry::Item { label, id } => {
                    let id = *id;
                    StandardItem {
                        label: text(label),
                        activate: Box::new(move |_: &mut Self| ask(Ask::Menu(id))),
                        ..Default::default()
                    }
                    .into()
                }
                Entry::Choice { label, id, on } => {
                    let id = *id;
                    CheckmarkItem {
                        label: text(label),
                        checked: *on,
                        activate: Box::new(move |_: &mut Self| ask(Ask::Menu(id))),
                        ..Default::default()
                    }
                    .into()
                }
                Entry::Header { label } => {
                    StandardItem { label: text(label), enabled: false, ..Default::default() }.into()
                }
                Entry::Divider => ksni::MenuItem::Separator,
            })
            .collect()
    }
}

/// the app icon for the tray: ARGB32, big-endian (the icon is RGBA)
#[cfg(target_os = "linux")]
fn sni_icon(size: u32, look: &str) -> ksni::Icon {
    let rgba = routedock::icon::rgba_look(size, look);
    let data = rgba.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [a, r, g, b]).collect();
    ksni::Icon { width: size as i32, height: size as i32, data }
}

#[cfg(target_os = "linux")]
pub fn run_tray(show_at_start_page: Option<u32>, notice: bool, note: Option<String>) {
    use ksni::blocking::TrayMethods;
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = PROXY.set(Mutex::new(tx));
    if !start_core(note) {
        return;
    }
    let (entries, pick) = menu_entries();
    PICK.with(|p| *p.borrow_mut() = Some(pick));
    SHOWN.with(|s| *s.borrow_mut() = entries.clone());
    let tray = SniTray { entries, tooltip: "RouteDock".into(), icon: vec![sni_icon(32, "ok"), sni_icon(64, "ok")] };
    // (at login the panel may come up after RouteDock: the icon then shows when it does)
    let handle = match tray.assume_sni_available(true).spawn() {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("RouteDock: no tray icon ({e})");
            None
        }
    };
    super::hotkeys::apply();
    show_at_start(show_at_start_page, notice);

    let mut next_menu = Instant::now() + Duration::from_secs(1);
    loop {
        // the menu follows the cards (a second at most behind them)
        let mut remake = false;
        match rx.recv_timeout(next_menu.saturating_duration_since(Instant::now())) {
            Ok(Ask::Quit) => quit(),
            Ok(Ask::Exit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Ask::Show(page)) => open_ui(page),
            Ok(Ask::Restart(ui_only)) => restart(ui_only),
            Ok(Ask::Hotkeys) => super::hotkeys::apply(),
            Ok(Ask::Tooltip(text)) => {
                if let Some(h) = handle.as_ref() {
                    h.update(|t: &mut SniTray| t.tooltip = text);
                }
                remake = true;
            }
            Ok(Ask::Look(look)) => {
                if let Some(h) = handle.as_ref() {
                    h.update(|t: &mut SniTray| t.icon = vec![sni_icon(32, &look), sni_icon(64, &look)]);
                }
            }
            Ok(Ask::Menu(id)) => {
                PICK.with(|p| {
                    if let Some(pick) = p.borrow().as_ref() {
                        pick(id);
                    }
                });
                remake = true;
            }
            Err(RecvTimeoutError::Timeout) => remake = true,
        }
        if remake {
            let (entries, pick) = menu_entries();
            PICK.with(|p| *p.borrow_mut() = Some(pick));
            if SHOWN.with(|s| *s.borrow() != entries) {
                if let Some(h) = handle.as_ref() {
                    let e = entries.clone();
                    h.update(move |t: &mut SniTray| t.entries = e);
                }
                SHOWN.with(|s| *s.borrow_mut() = entries);
            }
            next_menu = Instant::now() + Duration::from_secs(1);
        }
    }
}
