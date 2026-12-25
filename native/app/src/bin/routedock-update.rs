//! routedock-update.exe: the in-place update of a Windows install, without stopping the running cards.
//!
//!   routedock-update --swap --staging <dir> --app <dir> --record <file> --version <x.y.z>
//!                    [--window] [--lang <code>] [--running <n>]
//!       put the changed files of the unpacked release in place (the app runs it from the release, before it quits;
//!       elevated for an install in Program Files) and write what it did into the record. --window: shown in a
//!       window, where it can be cancelled; it stays until --restart-app shows its own (the app goes on as soon as
//!       the record is there)
//!   routedock-update --rollback --app <dir> --record <file>
//!       put back what the record says was swapped
//!   routedock-update --restart-app --protocol <n> --app <dir> --config <file> --record <file> --pid <pid>
//!                    [--package <file>] [--admin] [--lang <code>] [--running <n>] -- <RouteDock's arguments>
//!       (the new version's updater, from the program folder) take the cards' engines over from the quitting app,
//!       wait until it has ended, start the new version with them and check that it comes up; if it does not, put
//!       the old files back and start the old version with the engines instead. The report goes into
//!       update-result.json for the version that runs next. A small window shows how far it is (none when no
//!       window can be made).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use routedock::update_window::{self, Button, Shown, Updates};
use routedock_core::i18n::tr;
use routedock_core::{cli, handoff, selfupdate};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// the bar's part for the files; the rest is the restart
const FILES: f32 = 0.7;

/// The app's language: as it says, else from its settings (an older app does not say it).
fn language(args: &[String]) {
    if let Some(code) = arg(args, "--lang") {
        routedock_core::i18n::apply(&json!({"language": code}));
    } else if let Some(config) = arg(args, "--config")
        && let Ok(l) = routedock_core::config::load_from(Path::new(&config))
    {
        routedock_core::i18n::apply(&serde_json::Value::Object(l.global));
    }
}

/// "{n} running cards keep running" (as many as the app says; empty: none)
fn running_text(args: &[String]) -> String {
    match arg(args, "--running").and_then(|n| n.parse::<usize>().ok()) {
        None | Some(0) => String::new(),
        Some(n) => tr("{n} running cards keep running").replace("{n}", &n.to_string()),
    }
}

/// `--swap`, in a window when it is asked for and one can be made.
fn swap(args: &[String], staging: PathBuf, app: PathBuf, record: PathBuf, version: String) -> i32 {
    let quiet = |staging: &Path, app: &Path, record: &Path, version: &str| {
        selfupdate::swap_and_record(staging, app, version, record, &mut |_| true).map_or(1, |_| 0)
    };
    if !args.iter().any(|a| a == "--window") {
        return quiet(&staging, &app, &record, &version);
    }
    language(args);
    let info = running_text(args);
    let (s, a, r, v) = (staging.clone(), app.clone(), record.clone(), version.clone());
    let done = update_window::run(&tr("RouteDock update"), 0.0, move |ui| {
        ui.step(0.0, tr("Checking the files…"));
        ui.info(info);
        ui.button(Button::Cancel);
        let result = selfupdate::swap_and_record(&s, &a, &v, &r, &mut |at| {
            ui.files(at.done, at.all);
            // (once all are in place it is too late: the app goes on)
            let cancelled = if at.file.is_some() { ui.cancelled() } else { ui.past_cancelling() };
            let step = match at.file {
                _ if cancelled => tr("Putting the previous version back…"),
                Some(f) => {
                    let text = |path: &str| tr("Copying {file}…").replace("{file}", path);
                    // (about as many letters as there is room for)
                    text(&update_window::short_path(f, |p| text(p).chars().count() <= 46))
                }
                None => tr("Waiting for the previous version to close…"),
            };
            ui.step(FILES * at.part, step);
            !cancelled
        });
        if result.is_err() {
            return 1;
        }
        ui.wait_for_next(Duration::from_secs(20));
        0
    });
    match done {
        Shown::Done(code) => code,
        Shown::Panicked => 1,
        Shown::NoWindow => quiet(&staging, &app, &record, &version),
    }
}

/// Run the restart with its window (the update's steps on a thread, the window on this one); without a window
/// when none can be made.
fn restart_with_window(args: Vec<String>, app_args: Vec<String>) -> i32 {
    language(&args);
    let (a, b) = (args.clone(), app_args.clone());
    let done = update_window::run(&tr("RouteDock update"), FILES, move |ui| {
        ui.info(running_text(&a));
        let code = restart_app(&a, b, &ui);
        // (the last step stays a moment: done, or put back)
        if cfg!(windows) {
            ui.button(Button::Close);
            std::thread::sleep(Duration::from_millis(if code == 0 { 1500 } else { 4000 }));
        }
        code
    });
    match done {
        Shown::Done(code) => code,
        Shown::Panicked => 1,
        Shown::NoWindow => restart_app(&args, app_args, &Updates::default()),
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.first().is_some_and(|a| cli::is_help(a)) {
        return cli::show_help(&cli::UPDATER);
    }
    // (RouteDock's own arguments come after "--")
    let split = all.iter().position(|a| a == "--").unwrap_or(all.len());
    let (args, app_args) = (&all[..split], all.get(split + 1..).unwrap_or(&[]).to_vec());
    let path = |name: &str| arg(args, name).map(PathBuf::from);
    let code = if args.iter().any(|a| a == "--swap") {
        match (path("--staging"), path("--app"), path("--record"), arg(args, "--version")) {
            (Some(s), Some(a), Some(r), Some(v)) => swap(args, s, a, r, v),
            _ => 2,
        }
    } else if args.iter().any(|a| a == "--rollback") {
        match (path("--app"), path("--record").and_then(|r| selfupdate::Record::load(&r))) {
            (Some(a), Some(rec)) => {
                selfupdate::undo(&a, &rec);
                0
            }
            _ => 2,
        }
    } else if args.iter().any(|a| a == "--restart-app") {
        restart_with_window(args.to_vec(), app_args)
    } else {
        eprintln!("routedock-update: run by RouteDock to update it in place");
        2
    };
    std::process::exit(code);
}

/// wait until process `pid` has ended (it is ended after `timeout`)
fn wait_for_exit(pid: u32, timeout: Duration) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::*;
        let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return;
        }
        if WaitForSingleObject(h, timeout.as_millis() as u32) != 0 {
            TerminateProcess(h, 1);
            WaitForSingleObject(h, 5000);
        }
        CloseHandle(h);
    }
    #[cfg(not(windows))]
    let _ = (pid, timeout);
}

/// the new copy published its control port (`ctl.json` with its pid): its controller is up
fn came_up(config: &Path, child: &mut std::process::Child, timeout: Duration) -> bool {
    let ctl = config.with_file_name("ctl.json");
    let until = Instant::now() + timeout;
    while Instant::now() < until {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return false;
        }
        let pid = std::fs::read_to_string(&ctl)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["pid"].as_u64());
        if pid == Some(child.id() as u64) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// RouteDock started with the engines (the package) as the user's own program
fn start_app(app: &Path, app_args: &[String], package: Option<&Path>) -> std::io::Result<std::process::Child> {
    let exe = app.join(if cfg!(windows) { "RouteDock.exe" } else { "routedock" });
    let mut cmd = std::process::Command::new(exe);
    cmd.args(app_args).arg("--restart");
    if let Some(p) = package {
        cmd.arg("--adopt").arg(p);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0008 | 0x0000_0200); // detached, its own group
    }
    cmd.spawn()
}

fn restart_app(args: &[String], app_args: Vec<String>, ui: &Updates) -> i32 {
    let path = |name: &str| arg(args, name).map(PathBuf::from);
    let (Some(app), Some(config), Some(record)) = (path("--app"), path("--config"), path("--record")) else {
        return 2;
    };
    // (an app newer than this updater: not one it knows how to follow)
    if arg(args, "--protocol").and_then(|p| p.parse::<u32>().ok()).is_none_or(|p| p > selfupdate::PROTOCOL) {
        return 2;
    }
    let report = |v: serde_json::Value| {
        let _ = std::fs::write(selfupdate::result_path(&config), v.to_string());
    };
    let rec = selfupdate::Record::load(&record).unwrap_or_default();
    ui.files(rec.files.len(), rec.files.len());
    ui.step(FILES, tr("Waiting for the previous version to close…"));
    // 1. the engines, from the app that is quitting (it waits for this, then ends)
    if let Some(p) = path("--package") {
        let _ = handoff::receive(&p);
    }
    if let Some(pid) = arg(args, "--pid").and_then(|p| p.parse().ok()) {
        wait_for_exit(pid, Duration::from_secs(30));
    }
    // 2. the engines whose program was replaced cannot go on: the new version starts them again
    let engines: Vec<PathBuf> = selfupdate::engine_files(&rec.files).iter().map(|f| app.join(f)).collect();
    handoff::discard_using(&engines);
    let (running, kept) = (handoff::running().len(), handoff::held());
    let info = if running == 0 {
        String::new()
    } else if kept >= running {
        tr("{n} running cards keep running").replace("{n}", &running.to_string())
    } else {
        tr("{k} of {n} running cards keep running; the others restart briefly")
            .replace("{k}", &kept.to_string())
            .replace("{n}", &running.to_string())
    };
    ui.info(info);
    ui.step(0.8, tr("Starting the new version…"));
    // 3. the new version, with the engines
    let package_path = handoff::package_path(&config);
    #[cfg(windows)]
    let package = handoff::export(&package_path).ok();
    #[cfg(not(windows))]
    let package: Option<handoff::Package> = None;
    let started = start_app(&app, &app_args, package.as_ref().map(|_| package_path.as_path()));
    let ok = match started {
        Ok(mut child) => {
            ui.step(0.9, tr("Waiting for the new version to be ready…"));
            let taken = package.is_none() || handoff::wait_taken(&package_path, Duration::from_secs(20));
            if taken && came_up(&config, &mut child, Duration::from_secs(60)) {
                true
            } else {
                let _ = child.kill();
                let _ = child.wait();
                false
            }
        }
        Err(_) => false,
    };
    if ok {
        ui.step(1.0, tr("Updated RouteDock to {version}").replace("{version}", &rec.version));
        report(json!({"ok": true, "version": rec.version, "files": rec.files.len()}));
        let _ = std::fs::remove_dir_all(selfupdate::staging_dir(&config));
        let _ = std::fs::remove_file(&record);
        return 0;
    }
    // 4. it did not come up: the old files back, the old version started with the engines
    ui.failed(tr("The update did not go through"), tr("Putting the previous version back…"));
    let undone = if args.iter().any(|a| a == "--admin") {
        #[cfg(windows)]
        {
            let me = std::env::current_exe().unwrap_or_default();
            let a = ["--rollback", "--app", &app.display().to_string(), "--record", &record.display().to_string()];
            routedock_core::singbox::helper::runas_wait(&me, &a.map(String::from)).is_ok_and(|c| c == 0)
        }
        #[cfg(not(windows))]
        false
    } else {
        selfupdate::undo(&app, &rec);
        true
    };
    if let Some(p) = &package {
        let _ = handoff::write_again(&package_path, p);
    }
    report(json!({"ok": false, "version": rec.version, "rolled_back": undone,
        "error": "the new version did not start"}));
    if undone {
        let _ = std::fs::remove_file(&record);
        ui.step(1.0, tr("The previous version was put back"));
    }
    if start_app(&app, &app_args, package.as_ref().map(|_| package_path.as_path())).is_ok() && package.is_some() {
        handoff::wait_taken(&package_path, Duration::from_secs(20));
    }
    1
}
