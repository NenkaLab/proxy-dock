//! The update's window with made-up steps, to look at: `cargo run --example update_window -- [ko|de|…] [--fail]`.
use proxydock::update_window::run;
use proxydock_core::i18n::{self, tr};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = args.iter().any(|a| a == "--fail");
    let lang = args.iter().find(|a| !a.starts_with("--")).map_or("en", |a| a);
    i18n::apply(&serde_json::json!({"language": lang}));
    let done = run(&tr("ProxyDock update"), &tr("Updating ProxyDock…"), 0.15, move |ui| {
        let wait = || std::thread::sleep(Duration::from_secs(6));
        let to = |s: &str| tr(s).replace("{version}", "4.0.0");
        ui.heading(to("Updating ProxyDock to {version}…"), String::new());
        ui.step(0.3, tr("Waiting for the previous version to close…"));
        wait();
        let kept = tr("{k} of {n} running proxies keep running; the others restart briefly");
        ui.heading(to("Updating ProxyDock to {version}…"), kept.replace("{k}", "3").replace("{n}", "4"));
        ui.step(0.55, tr("Starting the new version…"));
        wait();
        ui.step(0.75, tr("Waiting for the new version to be ready…"));
        wait();
        if fail {
            ui.failed(tr("The update did not go through"), tr("Putting the previous version back…"));
            wait();
            ui.step(1.0, tr("The previous version was put back"));
        } else {
            ui.heading(to("Updated ProxyDock to {version}"), String::new());
            ui.step(1.0, tr("{n} files replaced").replace("{n}", "12"));
        }
        wait();
    });
    eprintln!("{done:?}");
}
