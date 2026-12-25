// routedock.exe: the tray + core process. Runs the cards (routedock_core's manager through the controller) and
// links no GUI toolkit, so it stays small; the window is routedock-ui.exe, started while it is wanted and exiting
// when it closes.
//   routedock.exe [--foreground | --background] [--hidden] [--logs]
//                                       tray and the window (--logs: on the log page), --background: the tray
//                                       only, --hidden: that without the start notice (`platform::start_shows`)
//   routedock.exe <file>.rdconf         show a file of RouteDock's in the window (a double click on one; also
//                                       .rdprofile, .rdsnippet, .rdprefab)
//   routedock.exe --do <kind> <id> <name> [--key <key file>]
//                                       a desktop shortcut: switch, card or routine (`routedock_core::shortcut`)
//   routedock.exe --home <folder>       as ROUTEDOCK_HOME (a shortcut of a RouteDock that has it)
//   routedock.exe --version | --help    print the version, how it is used (`routedock_core::cli`)
//   routedock.exe --restart             (internal) wait for the old copy to end, then start
//   routedock.exe --tun-helper ...      the elevated TUN helper (started by the app itself through UAC)
//   routedock.exe --bypass-helper ...   the elevated VPN bypass helper (Hyper-V VMs; also through UAC)
//   ROUTEDOCK_HOME=<folder>             settings folder instead of %APPDATA%\RouteDock (tests, portable)
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hotkeys;
#[cfg(windows)]
mod menu;
#[cfg(not(windows))]
mod tray_unix;

/// a tray menu entry (drawn by menu.rs on Windows, the system's menu elsewhere)
#[derive(Clone, PartialEq)]
pub enum Entry {
    Item {
        label: String,
        id: u32,
    },
    /// a small caption over the choices that follow (not clickable)
    Header {
        label: String,
    },
    /// one of several choices; `on` gets a check mark
    Choice {
        label: String,
        id: u32,
        on: bool,
    },
    Divider,
}

impl Entry {
    #[cfg_attr(not(windows), allow(dead_code))]
    fn id(&self) -> Option<u32> {
        match self {
            Entry::Item { id, .. } | Entry::Choice { id, .. } => Some(*id),
            _ => None,
        }
    }
}

#[cfg_attr(not(windows), allow(unused_imports))]
use routedock::controller::{self, Handle};
use routedock_core::cli;
use routedock_core::i18n::tr;
use routedock_core::manager::State;
use routedock_core::platform::start_shows;
use routedock_core::shortcut::{self, Shortcut};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static CORE: OnceLock<Handle> = OnceLock::new();
/// the settings file this copy was started with
static STARTED_WITH: OnceLock<String> = OnceLock::new();
/// the desktop shortcut this copy was started with
static STARTED_FOR: Mutex<Option<Shortcut>> = Mutex::new(None);
static UI_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);
#[cfg(windows)]
/// the tray icon's window (its notifications go through it)
static TRAY_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(windows)]
/// A notification from the tray icon (Python `tray.showMessage(APP_NAME, text, Information)`).
fn tray_message(text: &str) {
    use windows_sys::Win32::UI::Shell::{NIF_INFO, NIIF_INFO, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
    let hwnd = TRAY_HWND.load(std::sync::atomic::Ordering::Relaxed);
    if hwnd == 0 {
        return;
    }
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd as _;
    // tray-icon numbers its icons from 1; this process has one
    nid.uID = 1;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    let copy = |dst: &mut [u16], text: &str| {
        let w: Vec<u16> = text.encode_utf16().take(dst.len() - 1).collect();
        dst[..w.len()].copy_from_slice(&w);
    };
    copy(&mut nid.szInfoTitle, "RouteDock");
    copy(&mut nid.szInfo, text);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

#[cfg(windows)]
/// Bring the first visible top-level window of process `pid` to the front. True if one was found.
fn focus_process_window(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
    struct Find {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        let find = unsafe { &mut *(lparam as *mut Find) };
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if owner == find.pid && unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
        {
            find.hwnd = hwnd;
            return 0;
        }
        1
    }
    let mut find = Find { pid, hwnd: std::ptr::null_mut() };
    unsafe {
        EnumWindows(Some(each), &mut find as *mut Find as LPARAM);
        if find.hwnd.is_null() {
            return false;
        }
    }
    // (a pinned window stays topmost: its own process knows; here it is only lifted)
    let topmost = unsafe { GetWindowLongW(find.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0;
    routedock::front::allow(pid);
    routedock::front::bring_to_front(find.hwnd as usize, topmost);
    true
}

/// The settings file among the arguments, its whole path (the running copy has another folder).
fn file_argument(args: &[String]) -> Option<String> {
    let path = std::path::absolute(args.iter().find(|a| routedock_core::setfile::is_path(a))?).ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// A second start with a file or a desktop shortcut: the running copy does it. False: it could not be asked.
fn hand_over(args: &[String]) -> bool {
    // (this start is the user's: the running RouteDock's window may come to the front)
    routedock::front::allow_any();
    // (it may be starting itself: a few seconds until it answers)
    (0..20).any(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(250));
        }
        routedock::ctl::send(&routedock_core::paths::config_path(), args).0 == 0
    })
}

/// The file this copy was started with, once the core runs.
fn show_started_with() {
    if let (Some(core), Some(path)) = (CORE.get(), STARTED_WITH.get()) {
        core.open_file(path.clone());
    }
}

/// The desktop shortcut this copy was started with, once the core and the tray (its notice) are there.
fn do_started_for() {
    if let (Some(core), Some(what)) = (CORE.get(), STARTED_FOR.lock().unwrap().take()) {
        core.shortcut(what);
    }
}

/// the window that asks for the lock before a shortcut's action
static ASK_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);

fn open_ask() {
    let Some(core) = CORE.get() else { return };
    let mut child = ASK_CHILD.lock().unwrap();
    // (still starting: it is told what to ask when it says hello)
    if child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
        return;
    }
    *child = ui_command(core).env("ROUTEDOCK_ASK", "1").spawn().ok();
    if let Some(c) = child.as_ref() {
        routedock::front::allow(c.id());
    }
}

/// start (or bring up) the window process; `page`: 0 canvas, 1 proxy cards, 2 log
fn open_ui(page: u32) {
    let Some(core) = CORE.get() else { return };
    let mut child = UI_CHILD.lock().unwrap();
    if let Some(c) = child.as_mut()
        && matches!(c.try_wait(), Ok(None))
    {
        #[cfg(windows)]
        focus_process_window(c.id());
        return;
    }
    let mut cmd = ui_command(core);
    // (debug builds: a ROUTEDOCK_PAGE already set, as for screenshots, is kept)
    if !cfg!(debug_assertions) || std::env::var_os("ROUTEDOCK_PAGE").is_none() {
        cmd.env("ROUTEDOCK_PAGE", page.to_string());
    }
    *child = cmd.spawn().ok();
    // (the tray was clicked: the new window may take the foreground when it shows)
    if let Some(c) = child.as_ref() {
        routedock::front::allow(c.id());
    }
}

/// routedock-ui with the way back to the core
fn ui_command(core: &Handle) -> std::process::Command {
    let name = format!("routedock-ui{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap().with_file_name(&name);
    // (developing: the window built in ../ui, or another one that speaks the same protocol)
    #[cfg(debug_assertions)]
    let exe = std::env::var_os("ROUTEDOCK_UI_EXE").map(std::path::PathBuf::from).unwrap_or_else(|| {
        let built = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/target/debug").join(&name);
        if built.exists() { built } else { exe }
    });
    let mut cmd = std::process::Command::new(exe);
    cmd.env(routedock::ipc::ENV, core.ipc_env());
    cmd
}

#[cfg(windows)]
/// the status panel's process (0: none), and when the last one ended
static PANEL_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
static PANEL_ENDED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

#[cfg(windows)]
/// A left click on the icon: the status panel (a small window by the icon: RouteDock's switch, the rates, the
/// switch blocks and groups), or away with it when it is open. It closes itself when it loses the focus, which a
/// click on the icon does first: that click does not open it again.
fn toggle_panel(x: i32, y: i32) {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    let Some(core) = CORE.get() else { return };
    let pid = PANEL_PID.load(Ordering::SeqCst);
    if pid != 0 {
        close_panel(pid);
        return;
    }
    if PANEL_ENDED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_millis(400)) {
        return;
    }
    let mut cmd = ui_command(core);
    // (developing: another panel program that speaks the same protocol)
    #[cfg(debug_assertions)]
    if let Some(exe) = std::env::var_os("ROUTEDOCK_PANEL_EXE") {
        let mut alt = std::process::Command::new(exe);
        alt.envs(cmd.get_envs().filter_map(|(k, v)| Some((k, v?))));
        cmd = alt;
    }
    cmd.env("ROUTEDOCK_PANEL", format!("{x} {y}"));
    let Ok(mut child) = cmd.spawn() else { return };
    let pid = child.id();
    PANEL_PID.store(pid, Ordering::SeqCst);
    // (the click was this process's: the panel may take the focus, which it needs to close when it loses it)
    unsafe { AllowSetForegroundWindow(pid) };
    std::thread::spawn(move || {
        let _ = child.wait();
        let _ = PANEL_PID.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst);
        *PANEL_ENDED.lock().unwrap() = Some(std::time::Instant::now());
    });
}

#[cfg(windows)]
fn close_panel(pid: u32) {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 0);
            CloseHandle(h);
        }
    }
}

#[cfg(windows)]
/// the window process's top-level window, if it is open
fn ui_window() -> Option<usize> {
    use windows_sys::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
    let pid = {
        let mut child = UI_CHILD.lock().unwrap();
        let c = child.as_mut()?;
        if !matches!(c.try_wait(), Ok(None)) {
            return None;
        }
        c.id()
    };
    struct Find {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        let find = unsafe { &mut *(lparam as *mut Find) };
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if owner == find.pid && unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null()
        {
            find.hwnd = hwnd;
            return 0;
        }
        1
    }
    let mut find = Find { pid, hwnd: std::ptr::null_mut() };
    unsafe { EnumWindows(Some(each), &mut find as *mut Find as LPARAM) };
    (!find.hwnd.is_null()).then_some(find.hwnd as usize)
}

/// whether the window is open (Linux / macOS: its process runs)
#[cfg(not(windows))]
fn ui_window() -> Option<usize> {
    let mut child = UI_CHILD.lock().unwrap();
    let c = child.as_mut()?;
    matches!(c.try_wait(), Ok(None)).then_some(0)
}

/// close the window (it saves its place and ends; the tray and the cards go on, whatever "Quit with the X button")
fn close_ui() {
    if let Some(core) = CORE.get() {
        core.close_window();
    }
}

/// Python `restart`: a new copy (told to wait for this one) and this one quits; `ui_only`: only the window opens
/// again (a new app scale takes effect when it starts)
fn restart(ui_only: bool) {
    if ui_only {
        // (the controller already told the window to close)
        std::thread::spawn(|| {
            // (the old window ends first: one window at a time)
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                let alive = UI_CHILD.lock().unwrap().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
                if !alive {
                    break;
                }
            }
            open_ui(0);
        });
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let window = UI_CHILD.lock().unwrap().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
    let mut args = restart_args(std::env::args().skip(1).collect(), window);
    // the running cards' engines handed over to the new copy (they keep running through the restart)
    let package = CORE.get().and_then(|c| c.handoff(Duration::from_secs(15)));
    if let Some(p) = &package {
        args.push("--adopt".into());
        args.push(p.display().to_string());
    }
    // Linux / macOS: this process becomes the new copy once it has shut down (`quit`): the engines stay its
    // children, their pipes open (`routedock_core::handoff`)
    #[cfg(unix)]
    {
        let _ = EXEC_AFTER_QUIT.set((exe, args));
        quit();
    }
    #[cfg(not(unix))]
    {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(&args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0000_0008 | 0x0000_0200); // detached, its own group
        }
        match cmd.spawn() {
            Ok(_) => {
                // (the new copy deletes the package once it holds the engines; if it does not, they end with this one)
                if let Some(p) = &package
                    && !routedock_core::handoff::wait_taken(p, Duration::from_secs(15))
                    && let Some(core) = CORE.get()
                {
                    core.warn(&tr("The new copy did not take over the running cards"));
                }
                quit()
            }
            Err(e) => {
                if let Some(p) = &package {
                    let _ = std::fs::remove_file(p);
                }
                if let Some(core) = CORE.get() {
                    core.warn(&tr("Restart failed: {e}").replace("{e}", &e.to_string()));
                }
            }
        }
    }
}

/// The arguments of the new copy: this one's, without what only this start was told, then `--restart`
fn restart_args(args: Vec<String>, window: bool) -> Vec<String> {
    let mut out = controller::app_args(args, window);
    out.push("--restart".into());
    out
}

/// Linux / macOS: the program and arguments this process becomes once it has shut down (a restart)
#[cfg(unix)]
static EXEC_AFTER_QUIT: std::sync::OnceLock<(std::path::PathBuf, Vec<String>)> = std::sync::OnceLock::new();

fn quit() {
    for child in [&UI_CHILD, &ASK_CHILD] {
        if let Some(mut c) = child.lock().unwrap().take() {
            let _ = c.kill();
        }
    }
    #[cfg(windows)]
    match PANEL_PID.load(std::sync::atomic::Ordering::SeqCst) {
        0 => {}
        pid => close_panel(pid),
    }
    if let Some(core) = CORE.get() {
        core.quit(Duration::from_secs(10));
    }
    #[cfg(unix)]
    if let Some((exe, args)) = EXEC_AFTER_QUIT.get() {
        use std::os::unix::process::CommandExt;
        // (only returns when it failed: the handed-over engines are then ended at the next start)
        let e = std::process::Command::new(exe).args(args).exec();
        eprintln!("RouteDock: restart failed ({e})");
    }
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::PostQuitMessage(0)
    };
    #[cfg(not(windows))]
    tray_unix::ask(tray_unix::Ask::Exit);
}

#[cfg(windows)]
/// a thread message: quit the app (sent by the controller)
const WM_QUIT_APP: u32 = 0x8000 + 1;
#[cfg(windows)]
/// a thread message: open the window (wparam: the page), from a second start
const WM_SHOW_UI: u32 = 0x8000 + 2;
#[cfg(windows)]
/// a thread message: restart (wparam 1: the whole app, 0: the window)
const WM_RESTART: u32 = 0x8000 + 3;
#[cfg(windows)]
/// a thread message: the tray tooltip changed (in TOOLTIP)
const WM_TOOLTIP: u32 = 0x8000 + 4;
#[cfg(windows)]
/// a thread message: register the global hotkeys again
const WM_HOTKEYS: u32 = 0x8000 + 5;
#[cfg(windows)]
/// a thread message: the tray icon's look changed (in TRAY_LOOK)
const WM_TRAY_LOOK: u32 = 0x8000 + 6;
#[cfg(windows)]
static TRAY_LOOK: Mutex<String> = Mutex::new(String::new());
#[cfg(windows)]
static TOOLTIP: Mutex<String> = Mutex::new(String::new());
#[cfg(windows)]
/// named events a second start sets (the window / the log page)
const SHOW_EVENTS: [&str; 2] = ["Local\\RouteDockRustShow", "Local\\RouteDockRustShowLogs"];

#[cfg(windows)]
/// A single-instance object's name: with ROUTEDOCK_HOME (another settings folder, as for trying things out) one
/// of its own per folder, so such a copy neither wakes nor blocks the RouteDock in use.
fn instance_name(base: &str) -> Vec<u16> {
    let name = match std::env::var("ROUTEDOCK_HOME") {
        Ok(home) if !home.is_empty() => {
            // (FNV-1a of the folder, case-insensitive like Windows paths)
            let h = home
                .to_lowercase()
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
            format!("{base}.{h:016x}")
        }
        _ => base.to_string(),
    };
    name.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
/// A second start: ask the running RouteDock to show its window (the log page with --logs), then end
fn wake_first_instance(logs: bool) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    let name = instance_name(SHOW_EVENTS[logs as usize]);
    // (this start is the user's: the running RouteDock's window may come to the front)
    routedock::front::allow_any();
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !h.is_null() {
            SetEvent(h);
            CloseHandle(h);
        }
    }
}

#[cfg(windows)]
/// The first start: a thread waits for a second start's request and passes it on
fn listen_for_second_start() {
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForMultipleObjects};
    let handles: Vec<_> = SHOW_EVENTS
        .iter()
        .map(|n| {
            let name = instance_name(n);
            unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) }
        })
        .collect();
    if handles.iter().any(|h| h.is_null()) {
        return;
    }
    let handles: Vec<usize> = handles.into_iter().map(|h| h as usize).collect();
    std::thread::spawn(move || {
        let hs: Vec<windows_sys::Win32::Foundation::HANDLE> = handles.iter().map(|h| *h as _).collect();
        loop {
            let r = unsafe { WaitForMultipleObjects(hs.len() as u32, hs.as_ptr(), 0, INFINITE) };
            if (r as usize) >= hs.len() {
                return;
            }
            // the window, or the log page (page 2)
            let page = if r == 1 { 2 } else { 0 };
            // (through the core: a window that is open already turns to the page)
            if let Some(core) = CORE.get() {
                core.open_window(page);
            }
        }
    });
}

#[cfg(windows)]
/// The installer's request to quit, by folder: `Local\RouteDockQuit:<folder of RouteDock.exe, lowercase, / for \>`
/// (tools/RouteDock.iss builds the same name from {app}), so setup closes the RouteDock it is about to replace,
/// cleanly (the cards and the elevated helpers stop) — also one running as administrator: the event is open to
/// the user's normal (medium) programs.
fn quit_event_name() -> Option<Vec<u16>> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.display().to_string().to_lowercase().replace('\\', "/");
    Some(format!("Local\\RouteDockQuit:{}", dir.trim_end_matches('/')).encode_utf16().chain(Some(0)).collect())
}

#[cfg(windows)]
fn listen_for_installer(main_thread: u32) {
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    let Some(name) = quit_event_name() else { return };
    // SYSTEM, administrators and the signed-in user may set it; medium integrity may write to it even when this
    // process is elevated
    let sddl: Vec<u16> =
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;IU)S:(ML;;NW;;;ME)".encode_utf16().chain(Some(0)).collect();
    let mut sd = std::ptr::null_mut();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sd, std::ptr::null_mut()) }
        == 0
    {
        return;
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    // auto-reset: two copies from one folder (another settings folder) each take one signal; setup keeps signalling
    let h = unsafe { CreateEventW(&sa, 0, 0, name.as_ptr()) };
    if h.is_null() {
        return;
    }
    let h = h as usize;
    std::thread::spawn(move || {
        if unsafe { WaitForSingleObject(h as _, INFINITE) } == 0 {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(main_thread, WM_QUIT_APP, 0, 0) };
        }
    });
}

const ID_OPEN: u32 = 1;
const ID_LOG: u32 = 2;
const ID_STOP_ALL: u32 = 3;
const ID_QUIT: u32 = 4;
const ID_PC_OFF: u32 = 5;
const ID_STARTUP: u32 = 6;
const ID_STARTUP_HIDDEN: u32 = 7;
const ID_STARTUP_WINDOW: u32 = 11;
const ID_RESTART: u32 = 8;
const ID_CLOSE: u32 = 9;
const ID_APP_POWER: u32 = 10;
const ID_CARD: u32 = 100;
/// the IF switches' and groups' choices
const ID_QUICK: u32 = 1000;
/// as many cards as the Python tray lists
const MENU_CARDS: usize = 15;

fn state_text(s: &State) -> String {
    match s {
        State::Running => tr("Running"),
        State::Starting => tr("Starting…"),
        State::Stopped => tr("Stopped"),
        State::Error(_) => tr("error"),
    }
}

#[cfg(windows)]
fn show_menu(x: i32, y: i32) {
    if CORE.get().is_none() {
        return;
    }
    menu::show_live(x, y, Box::new(menu_entries));
}

/// the tray menu as things are now, and what each entry does
fn menu_entries() -> (Vec<Entry>, Box<dyn Fn(u32)>) {
    let core = CORE.get().unwrap();
    let cards = core.cards();
    // (Python: the first item opens or closes the window)
    let open = ui_window().is_some();
    let mut entries = vec![
        if open {
            Entry::Item { label: tr("Close window"), id: ID_CLOSE }
        } else {
            Entry::Item { label: tr("Open window"), id: ID_OPEN }
        },
        Entry::Item { label: tr("Logs"), id: ID_LOG },
    ];
    // RouteDock's own switch (the home page's): off refuses every connection
    let app_on = core.quick().app_on;
    entries.push(Entry::Divider);
    entries.push(Entry::Item {
        label: tr(if app_on { "RouteDock is on - turn off" } else { "RouteDock is off - turn on" }),
        id: ID_APP_POWER,
    });
    if !cards.is_empty() {
        entries.push(Entry::Divider);
        for (i, c) in cards.iter().take(MENU_CARDS).enumerate() {
            entries.push(Entry::Item {
                label: format!("{}  ·  {}", c.name, state_text(&c.state)),
                id: ID_CARD + i as u32,
            });
        }
        entries.push(Entry::Item { label: tr("Stop all cards"), id: ID_STOP_ALL });
    }
    // quick controls without the window (Python `_tray_quick_actions`, the startup items)
    let quick = core.quick();
    let mut actions: Vec<serde_json::Value> = vec![];
    for (id, name, on) in &quick.switches {
        entries.push(Entry::Divider);
        entries.push(Entry::Header {
            label: tr("{name}: switch {state}")
                .replace("{name}", name)
                .replace("{state}", &tr(if *on { "Switched on" } else { "Switched off" })),
        });
        for state in [true, false] {
            entries.push(Entry::Choice {
                label: tr(if state { "On" } else { "Off" }),
                id: ID_QUICK + actions.len() as u32,
                on: *on == state,
            });
            actions.push(serde_json::json!({"cmd": "set_switch", "id": id, "on": state}));
        }
    }
    for (gid, name, members, cur) in &quick.groups {
        entries.push(Entry::Divider);
        entries.push(Entry::Header { label: tr("{name}: use member").replace("{name}", name) });
        for (mid, mname) in members {
            entries.push(Entry::Choice { label: mname.clone(), id: ID_QUICK + actions.len() as u32, on: mid == cur });
            actions.push(serde_json::json!({"cmd": "select_member", "group": gid, "member": mid}));
        }
    }
    if let Some(name) = core.pc_card() {
        entries.push(Entry::Divider);
        entries.push(Entry::Item { label: tr("PC proxy: {name} - turn off").replace("{name}", &name), id: ID_PC_OFF });
    }
    let routedock_core::platform::Startup { registered, window, hidden } = routedock_core::platform::startup_state();
    let on_off = |b: bool| tr(if b { "On" } else { "Off" });
    entries.push(Entry::Divider);
    entries.push(Entry::Item {
        label: tr("Start at login  ·  {value}").replace("{value}", &on_off(registered)),
        id: ID_STARTUP,
    });
    if registered {
        entries.push(Entry::Item {
            label: tr("Open the window at login  ·  {value}").replace("{value}", &on_off(window)),
            id: ID_STARTUP_WINDOW,
        });
        entries.push(Entry::Item {
            label: tr("Hide startup notification  ·  {value}").replace("{value}", &on_off(hidden)),
            id: ID_STARTUP_HIDDEN,
        });
    }
    entries.push(Entry::Divider);
    entries.push(Entry::Item { label: tr("Restart"), id: ID_RESTART });
    entries.push(Entry::Item { label: tr("Quit"), id: ID_QUIT });
    let pick = move |id: u32| match id {
        ID_OPEN => open_ui(0),
        ID_CLOSE => close_ui(),
        ID_RESTART => restart(false),
        // (through the core: a window that is open already turns to the page)
        ID_LOG => core.open_window(2),
        ID_STOP_ALL => core.stop_all(),
        ID_QUIT => quit(),
        ID_PC_OFF => core.tray(serde_json::json!({"cmd": "pc_off"})),
        ID_APP_POWER => core.tray(serde_json::json!({"cmd": "home_power", "on": !app_on})),
        ID_STARTUP => core.tray(serde_json::json!({"cmd": "startup", "on": !registered})),
        ID_STARTUP_WINDOW => core.tray(serde_json::json!({"cmd": "startup_window", "on": !window})),
        ID_STARTUP_HIDDEN => core.tray(serde_json::json!({"cmd": "startup_hidden", "on": !hidden})),
        id if id >= ID_QUICK => {
            if let Some(a) = actions.get((id - ID_QUICK) as usize) {
                core.tray(a.clone());
            }
        }
        id if id >= ID_CARD => {
            if let Some(c) = cards.get((id - ID_CARD) as usize) {
                core.toggle(&c.id);
            }
        }
        _ => {}
    };
    (entries, Box::new(pick))
}

#[cfg(windows)]
/// Only one core process per user (a second one would start the autostart cards again): the mutex that says so,
/// or None when another one has it.
fn first_instance() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = instance_name("Local\\RouteDockRustCore");
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if h.is_null() {
        return None;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(h) };
        return None;
    }
    Some(h)
}

#[cfg(windows)]
/// "Run as administrator" (Python `relaunch_elevated`): an elevated copy through UAC takes over. Ok(true): it
/// started, this one ends; Err: the prompt was cancelled (this one goes on without the rights).
fn relaunch_elevated(args: &[String], mutex: windows_sys::Win32::Foundation::HANDLE) -> Result<bool, String> {
    let glob =
        routedock_core::config::load_from(&routedock_core::paths::config_path()).map(|l| l.global).unwrap_or_default();
    let elevated = args.iter().any(|a| a == "--elevated");
    if glob.get("run_as_admin") != Some(&serde_json::json!(true)) || elevated || routedock_core::manager::is_admin() {
        return Ok(false);
    }
    // (the copy must get the single-instance mutex; on an error this one takes it again)
    unsafe { windows_sys::Win32::Foundation::CloseHandle(mutex) };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    use routedock_core::platform::{BACKGROUND, FOREGROUND, HIDDEN};
    let mut extra = vec!["--elevated".to_string()];
    extra.extend(args.iter().filter(|a| [BACKGROUND, FOREGROUND, HIDDEN, "--logs"].contains(&a.as_str())).cloned());
    extra.extend(file_argument(args));
    // (Windows starts it with an environment of its own)
    if let Some(home) = std::env::var("ROUTEDOCK_HOME").ok().filter(|h| !h.is_empty()) {
        extra.extend([shortcut::HOME_ARG.to_string(), home]);
    }
    if let Some(what) = STARTED_FOR.lock().unwrap().as_ref() {
        extra.extend(what.args());
    }
    routedock_core::singbox::helper::runas(&exe, &extra).map(|()| true)
}

#[cfg(windows)]
fn run_tray(show_at_start: Option<u32>, notice: bool, note: Option<String>) {
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::UI::{HiDpi::*, WindowsAndMessaging::*};

    // physical pixels everywhere (tray click positions, the menu's own drawing)
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // the controller's thread asks this one to quit (it cannot wait for itself)
    let main_thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let hooks = controller::Hooks {
        notify: std::sync::Arc::new(|text: &str| tray_message(text)),
        quit: std::sync::Arc::new(move || unsafe {
            PostThreadMessageW(main_thread, WM_QUIT_APP, 0, 0);
        }),
        restart: std::sync::Arc::new(move |app: bool| unsafe {
            PostThreadMessageW(main_thread, WM_RESTART, app as usize, 0);
        }),
        tooltip: std::sync::Arc::new(move |text: &str| {
            *TOOLTIP.lock().unwrap() = text.to_string();
            unsafe { PostThreadMessageW(main_thread, WM_TOOLTIP, 0, 0) };
        }),
        look: std::sync::Arc::new(move |look: &str| {
            *TRAY_LOOK.lock().unwrap() = look.to_string();
            unsafe { PostThreadMessageW(main_thread, WM_TRAY_LOOK, 0, 0) };
        }),
        open: std::sync::Arc::new(move |page: u32| unsafe {
            PostThreadMessageW(main_thread, WM_SHOW_UI, page as usize, 0);
        }),
        hotkeys: std::sync::Arc::new(move || unsafe {
            PostThreadMessageW(main_thread, WM_HOTKEYS, 0, 0);
        }),
        ask: std::sync::Arc::new(open_ask),
        desktop: None,
    };
    let core = match controller::spawn_with(routedock_core::paths::config_path(), hooks) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("RouteDock: {e}");
            return;
        }
    };
    if let Some(n) = note {
        core.warn(&n);
    }
    let _ = CORE.set(core);
    listen_for_second_start();
    listen_for_installer(main_thread);

    let _tray = TrayIconBuilder::new()
        .with_tooltip("RouteDock")
        .with_icon(Icon::from_rgba(routedock::icon::rgba(32), 32, 32).unwrap())
        .build()
        .unwrap();
    TRAY_HWND.store(_tray.window_handle() as usize, std::sync::atomic::Ordering::Relaxed);
    TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| match e {
        TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, position, .. } => {
            toggle_panel(position.x as i32, position.y as i32)
        }
        TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => open_ui(0),
        TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, position, .. } => {
            show_menu(position.x as i32, position.y as i32)
        }
        _ => {}
    }));
    hotkeys::apply();
    do_started_for();
    if let Some(page) = show_at_start {
        open_ui(page);
        show_started_with();
    }
    // (not with --hidden) say what runs (Python `show_start_notice`)
    if notice {
        let auto = CORE.get().map_or(0, |c| c.cards().iter().filter(|c| c.autostart).count());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(800));
            tray_message(&tr("Running · {len} autostart cards").replace("{len}", &auto.to_string()));
        });
    }
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.hwnd.is_null() && msg.message == WM_QUIT_APP {
                quit();
                continue;
            }
            if msg.hwnd.is_null() && msg.message == WM_SHOW_UI {
                open_ui(msg.wParam as u32);
                continue;
            }
            if msg.hwnd.is_null() && msg.message == WM_RESTART {
                restart(msg.wParam == 0);
                continue;
            }
            if msg.hwnd.is_null() && msg.message == WM_HOTKEYS {
                hotkeys::apply();
                continue;
            }
            if msg.hwnd.is_null() && msg.message == WM_TRAY_LOOK {
                let look = TRAY_LOOK.lock().unwrap().clone();
                let _ = _tray.set_icon(Some(Icon::from_rgba(routedock::icon::rgba_look(32, &look), 32, 32).unwrap()));
                continue;
            }
            if msg.hwnd.is_null() && msg.message == WM_TOOLTIP {
                let tip = TOOLTIP.lock().unwrap().clone();
                let _ = _tray.set_tooltip(Some(tip));
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(routedock_core::singbox::helper::ARG) {
        std::process::exit(routedock_core::singbox::helper::main(&args[1..]));
    }
    if args.first().map(String::as_str) == Some(routedock_core::bypass::helper::ARG) {
        std::process::exit(routedock_core::bypass::helper::main(&args[1..]));
    }
    // the guard that puts the system proxy back if the copy that set it ends without doing it
    if args.first().map(String::as_str) == Some(routedock_core::pcguard::ARG) {
        std::process::exit(routedock_core::pcguard::main(&args[1..]));
    }
    let mut started_for = Shortcut::take(&mut args);
    // (the running copy has another folder)
    if let Some(key) = started_for.as_mut().and_then(|s| s.key.as_mut())
        && let Ok(whole) = std::path::absolute(&*key)
    {
        *key = whole.display().to_string();
    }
    if let Some(at) = args.iter().position(|a| a == shortcut::HOME_ARG) {
        let end = (at + 2).min(args.len());
        if let Some(home) = args.drain(at..end).nth(1) {
            // SAFETY: nothing else runs in this process yet
            unsafe { std::env::set_var("ROUTEDOCK_HOME", home) };
        }
    }
    if args.iter().any(|a| a == "--version") {
        return cli::show(&format!("RouteDock {}", routedock_core::update::current_version()));
    }
    if args.iter().any(|a| cli::is_help(a)) {
        return cli::show_help(&cli::APP);
    }
    #[cfg(not(windows))]
    use tray_unix::{first_instance, run_tray, wake_first_instance};
    // a restart that keeps the cards running: their engines are taken over before the old copy quits (it waits for
    // this, holding the single-instance mutex)
    let adopt_note = args.iter().position(|a| a == "--adopt").and_then(|i| args.get(i + 1)).and_then(|p| {
        routedock_core::handoff::receive(std::path::Path::new(p))
            .err()
            .map(|e| tr("Could not take over the running cards: {e}").replace("{e}", &e))
    });
    // a restart: the old copy is still quitting (Python `become_primary(wait=True)`): wait up to 15 s
    let mut mutex = first_instance();
    if mutex.is_none() && args.iter().any(|a| a == "--restart") {
        for _ in 0..150 {
            std::thread::sleep(Duration::from_millis(100));
            mutex = first_instance();
            if mutex.is_some() {
                break;
            }
        }
    }
    let (window, notice) = start_shows(&args);
    let Some(mutex) = mutex else {
        // already running: show its window instead (Python `_on_second_instance`)
        let what = started_for.map(|s| s.args());
        if what
            .or_else(|| Some(vec![routedock::ctl::OPEN_FILE.to_string(), file_argument(&args)?]))
            .is_some_and(|a| hand_over(&a))
        {
            return;
        }
        // (a start in the background has nothing to show)
        if !window {
            return;
        }
        wake_first_instance(args.iter().any(|a| a == "--logs"));
        return;
    };
    let for_shortcut = started_for.is_some();
    *STARTED_FOR.lock().unwrap() = started_for;
    // the first start since the app was called ProxyDock: its settings
    let taken_over = match routedock::previous::take_over() {
        Ok(note) => note,
        Err(e) => return routedock::previous::say(&e),
    };
    // the previous version's start-at-login entry becomes ours (Python `migrate_autostart`); not for a run on
    // another settings folder (ROUTEDOCK_HOME: tests, portable), which must leave the user's login items alone
    let migrated = std::env::var_os("ROUTEDOCK_HOME").is_none()
        && std::env::current_exe().is_ok_and(|exe| {
            routedock_core::platform::renew_startup(&exe);
            routedock_core::platform::migrate_autostart(&exe)
        });
    #[cfg(windows)]
    let note = match relaunch_elevated(&args, mutex) {
        Ok(true) => return,
        Ok(false) => None,
        Err(e) => {
            // the prompt was cancelled: carry on without the rights (the mutex again)
            if first_instance().is_none() {
                return;
            }
            Some(tr("Not running as administrator: {e}").replace("{e}", &e))
        }
    };
    // (Linux / macOS: the lock is held for as long as this runs)
    #[cfg(not(windows))]
    let (note, _lock): (Option<String>, _) = (None, mutex);
    let has = |f: &str| args.iter().any(|a| a == f);
    let note = match (note, migrated) {
        (Some(n), _) => Some(n),
        (None, _) if adopt_note.is_some() => adopt_note,
        (None, _) if taken_over.is_some() => taken_over,
        (None, true) => Some(tr("Moved the previous version's startup entry to RouteDock")),
        (None, false) => None,
    };
    if let Ok(exe) = std::env::current_exe() {
        // (setup does this too; an update in place does not run it)
        #[cfg(windows)]
        if std::env::var_os("ROUTEDOCK_HOME").is_none() && exe.with_file_name("unins000.exe").exists() {
            routedock_core::platform::register_file_type(&exe);
        }
        routedock_core::pcguard::set_exe(exe);
    }
    if let Some(path) = file_argument(&args) {
        let _ = STARTED_WITH.set(path);
    }
    // (a restart opens the window again: `controller::app_args`)
    run_tray(
        if !window || for_shortcut {
            None
        } else if has("--logs") {
            Some(2)
        } else {
            Some(0)
        },
        notice && !for_shortcut,
        note,
    );
}
