//! The update's window with made-up steps, to look at: `cargo run --example update_window -- [ko|de|…] [--fail]`.
//! It is shown as an update does it: by two processes, one after the other.
use routedock::update_window::{Button, run};
use routedock_core::i18n::{self, tr};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|a| a == name);
    let (fail, second) = (has("--fail"), has("--second"));
    let lang = args.iter().find(|a| !a.starts_with("--")).map_or("en", |a| a);
    i18n::apply(&serde_json::json!({"language": lang}));
    let wait = |s: u64| std::thread::sleep(Duration::from_secs(s));
    let title = tr("RouteDock update");
    let kept = tr("{n} running proxies keep running").replace("{n}", "4");
    if !second {
        let files = ["RouteDock.exe", "bin/windows-amd64/libcronet.dll", "bin/…/sing-box.exe", "licenses/README.txt"];
        let next = args.clone();
        let done = run(&title, 0.0, move |ui| {
            ui.step(0.0, tr("Checking the files…"));
            ui.info(kept);
            ui.button(Button::Cancel);
            wait(2);
            for (i, file) in files.iter().enumerate() {
                if ui.cancelled() {
                    ui.step(0.0, tr("Putting the previous version back…"));
                    return wait(1);
                }
                ui.files(i, files.len());
                ui.step(0.7 * i as f32 / files.len() as f32, tr("Copying {file}…").replace("{file}", file));
                wait(2);
            }
            ui.files(files.len(), files.len());
            ui.past_cancelling();
            ui.step(0.7, tr("Waiting for the previous version to close…"));
            wait(1);
            let _ = std::process::Command::new(std::env::current_exe().unwrap()).args(next).arg("--second").spawn();
            ui.wait_for_next(Duration::from_secs(20));
        });
        eprintln!("{done:?}");
        return;
    }
    run(&title, 0.7, move |ui| {
        ui.info(kept);
        ui.files(4, 4);
        ui.step(0.7, tr("Waiting for the previous version to close…"));
        wait(2);
        let kept = tr("{k} of {n} running proxies keep running; the others restart briefly");
        ui.info(kept.replace("{k}", "3").replace("{n}", "4"));
        ui.step(0.9, tr("Waiting for the new version to be ready…"));
        wait(3);
        if fail {
            ui.failed(tr("The update did not go through"), tr("Putting the previous version back…"));
            wait(2);
            ui.step(1.0, tr("The previous version was put back"));
        } else {
            ui.step(1.0, tr("Updated RouteDock to {version}").replace("{version}", "4.0.0"));
        }
        ui.button(Button::Close);
        wait(3);
    });
}
