//! proxydock-update.exe: the in-place update of a Windows install, without stopping the running cards.
//!
//!   proxydock-update --swap --staging <dir> --app <dir> --record <file> --version <x.y.z>
//!       put the changed files of the unpacked release in place (the app runs it from the release, before it quits;
//!       elevated for an install in Program Files) and write what it did into the record
//!   proxydock-update --rollback --app <dir> --record <file>
//!       put back what the record says was swapped
//!   proxydock-update --restart-app --protocol <n> --app <dir> --config <file> --record <file> --pid <pid>
//!                    [--package <file>] [--admin] -- <ProxyDock's arguments>
//!       (the new version's updater, from the program folder) take the cards' engines over from the quitting app,
//!       wait until it has ended, start the new version with them and check that it comes up; if it does not, put
//!       the old files back and start the old version with the engines instead. The report goes into
//!       update-result.json for the version that runs next. A small window shows how far it is (none when no
//!       window can be made).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use proxydock::update_window::{self, Shown, Updates};
use proxydock_core::i18n::tr;
use proxydock_core::{handoff, selfupdate};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Run the restart with its window (the update's steps on a thread, the window on this one); without a window
/// when none can be made.
fn restart_with_window(args: Vec<String>, app_args: Vec<String>) -> i32 {
    // the app's language (from its settings: an older app does not say it)
    if let Some(config) = arg(&args, "--config")
        && let Ok(l) = proxydock_core::config::load_from(Path::new(&config))
    {
        proxydock_core::i18n::apply(&serde_json::Value::Object(l.global));
    }
    let (a, b) = (args.clone(), app_args.clone());
    let done = update_window::run(&tr("ProxyDock update"), &tr("Updating ProxyDock…"), 0.15, move |ui| {
        let code = restart_app(&a, b, &ui);
        // (the last step stays a moment: done, or put back)
        if cfg!(windows) {
            std::thread::sleep(Duration::from_millis(if code == 0 { 1500 } else { 3000 }));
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
    // (ProxyDock's own arguments come after "--")
    let split = all.iter().position(|a| a == "--").unwrap_or(all.len());
    let (args, app_args) = (&all[..split], all.get(split + 1..).unwrap_or(&[]).to_vec());
    let path = |name: &str| arg(args, name).map(PathBuf::from);
    let code = if args.iter().any(|a| a == "--swap") {
        match (path("--staging"), path("--app"), path("--record"), arg(args, "--version")) {
            (Some(s), Some(a), Some(r), Some(v)) => selfupdate::swap_and_record(&s, &a, &v, &r).map_or(1, |_| 0),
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
        eprintln!("proxydock-update: run by ProxyDock to update it in place");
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

/// ProxyDock started with the engines (the package) as the user's own program
fn start_app(app: &Path, app_args: &[String], package: Option<&Path>) -> std::io::Result<std::process::Child> {
    let exe = app.join(if cfg!(windows) { "ProxyDock.exe" } else { "proxydock" });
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
    let replaced = tr("{n} files replaced").replace("{n}", &rec.files.len().to_string());
    ui.heading(tr("Updating ProxyDock to {version}…").replace("{version}", &rec.version), String::new());
    ui.step(0.3, tr("Waiting for the previous version to close…"));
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
    let detail = if running == 0 {
        String::new()
    } else if kept >= running {
        tr("{n} running proxies keep running").replace("{n}", &running.to_string())
    } else {
        tr("{k} of {n} running proxies keep running; the others restart briefly")
            .replace("{k}", &kept.to_string())
            .replace("{n}", &running.to_string())
    };
    ui.heading(tr("Updating ProxyDock to {version}…").replace("{version}", &rec.version), detail);
    ui.step(0.55, tr("Starting the new version…"));
    // 3. the new version, with the engines
    let package_path = handoff::package_path(&config);
    #[cfg(windows)]
    let package = handoff::export(&package_path).ok();
    #[cfg(not(windows))]
    let package: Option<handoff::Package> = None;
    let started = start_app(&app, &app_args, package.as_ref().map(|_| package_path.as_path()));
    let ok = match started {
        Ok(mut child) => {
            ui.step(0.75, tr("Waiting for the new version to be ready…"));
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
        ui.heading(tr("Updated ProxyDock to {version}").replace("{version}", &rec.version), String::new());
        ui.step(1.0, replaced);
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
            proxydock_core::singbox::helper::runas_wait(&me, &a.map(String::from)).is_ok_and(|c| c == 0)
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
