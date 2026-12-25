//! Control from the command line (`routedock-ctl`): the core leaves its IPC port and token in `ctl.json` beside
//! the settings while it runs (readable by this user only); `routedock-ctl` reads it, says hello as a control
//! client and sends one {"cmd": "ctl", "args": [...]}, printing the answer.

use crate::ipc;
use serde_json::{Value, json};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const USAGE: &str = "usage: routedock-ctl <command>
  status                      cards, switches and hand-picked groups
  start|stop|restart <card>   a card by name (or \"all\")
  switch <name> on|off|toggle an IF switch
  group <name> <member>       the member a hand-picked group uses
  on|off                      RouteDock's own switch
  profile [<name>]            the saved profiles, or switch to one
  profile-save <name>         save the board as a profile
  test <card>                 a connection test through a running card
  speed <card|exit>           a speed test through a running card or an exit block
  exit-ip <exit>              the address and DNS servers sites see through an exit block
  close-connections           close every card's connections
  routine <name> on|off|run   turn a routine on or off, or do its steps now
  set watch-exits|sub-serve on|off
  card <card> name <new name> | port <port> | autostart on|off
  import <file>               a Clash / sing-box config as blocks";

/// what a second start of RouteDock sends for a settings file it was started with (its whole path)
pub const OPEN_FILE: &str = "open-settings-file";

fn file(config_path: &Path) -> PathBuf {
    config_path.with_file_name("ctl.json")
}

/// the port and token for `routedock-ctl` (failing quietly: the window works without it)
pub fn publish(config_path: &Path, port: u16, token: &str) {
    let path = file(config_path);
    let text = json!({"port": port, "token": token, "pid": std::process::id()}).to_string();
    let _ = std::fs::write(&path, text);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

/// gone when quitting (only if it is still this run's)
pub fn unpublish(config_path: &Path, token: &str) {
    let path = file(config_path);
    let ours = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["token"] == json!(token));
    if ours {
        let _ = std::fs::remove_file(path);
    }
}

/// Sends `args` to the running RouteDock whose settings are at `config_path`: (exit code, text to print)
pub fn send(config_path: &Path, args: &[String]) -> (i32, String) {
    if args.first().is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help")) {
        return (0, USAGE.into());
    }
    // (the file is read here: the running RouteDock may not see this folder)
    let read;
    let args: &[String] = match args {
        [cmd, path] if cmd == "import" => {
            let p = Path::new(path);
            let Ok(text) = std::fs::read_to_string(p) else { return (2, format!("cannot read {path}")) };
            let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            read = [cmd.clone(), name, text];
            &read
        }
        _ => args,
    };
    let not_running = || (3, "RouteDock is not running".to_string());
    let Some(v) = std::fs::read_to_string(file(config_path)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return not_running();
    };
    let (Some(port), Some(token)) = (v["port"].as_u64(), v["token"].as_str()) else { return not_running() };
    let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], port as u16).into(), Duration::from_secs(3)) else {
        return not_running();
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(reader) = routedock_core::net::clone_stream(&s) else { return not_running() };
    if ipc::send(&mut s, &json!({"cmd": "hello", "token": token, "ctl": true})).is_err()
        || ipc::send(&mut s, &json!({"cmd": "ctl", "args": args})).is_err()
    {
        return not_running();
    }
    for m in ipc::messages(reader) {
        if m["ev"] == json!("ctl") {
            let code = if m["ok"] == json!(true) { 0 } else { 1 };
            return (code, m["text"].as_str().unwrap_or("").to_string());
        }
    }
    not_running()
}
