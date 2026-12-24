//! The first start after the app's name changed (ProxyDock up to 4.1.0): the copy running under the old name is
//! asked to quit, its settings are copied (`routedock_core::previous`) and it is said what has to be done by hand.

use routedock_core::i18n::tr;
use routedock_core::{paths, platform, previous};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

/// What to say in the log (None: nothing was taken over). An error: this start must not go on, as it would begin
/// with empty settings and never look at the old ones again.
pub fn take_over() -> Result<Option<String>, String> {
    let (Some(old), new) = (paths::previous_app_dir(), paths::app_dir()) else { return Ok(None) };
    if new.join("config.json").exists() || !old.join("config.json").is_file() {
        return Ok(None);
    }
    if !quit_old(&old) {
        return Err(tr("ProxyDock is still running. Quit it from its tray icon, then start RouteDock again"));
    }
    previous::copy_settings(&old, &new)
        .map_err(|e| tr("Could not copy the settings of ProxyDock: {e}").replace("{e}", &e.to_string()))?;
    let mut note = tr("ProxyDock is called RouteDock now. Its settings were copied; the old folder stays: {dir}")
        .replace("{dir}", &old.display().to_string());
    // (the rule names the old programs: these ones are not blocked by it)
    if std::env::var_os("ROUTEDOCK_HOME").is_none() && platform::rule_exists("ProxyDock - Block External") {
        note += "\n";
        note += &tr("Turn \"Block external access\" on again: the firewall rule was for the old program");
    }
    Ok(Some(note))
}

/// The copy under the old name ends (its cards' ports and the system proxy are free then). False: it still runs.
fn quit_old(old: &Path) -> bool {
    // (it leaves its port and process id in ctl.json while it runs)
    let ctl = old.join("ctl.json");
    let running = || {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&ctl).ok()?).ok()?;
        let to = std::net::SocketAddr::from(([127, 0, 0, 1], u16::try_from(v["port"].as_u64()?).ok()?));
        std::net::TcpStream::connect_timeout(&to, Duration::from_millis(500)).ok()?;
        v["pid"].as_u64().map(|p| p as u32)
    };
    let until = Instant::now() + Duration::from_secs(20);
    while let Some(pid) = running() {
        if !ask_to_quit(pid) || Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    true
}

/// Set the event the installer uses for the same (`main.rs` `quit_event_name`, under the old name)
#[cfg(windows)]
fn ask_to_quit(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::*;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return true; // (just ended)
        }
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(p);
        if ok == 0 {
            return false;
        }
    }
    let exe = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    let Some(dir) = exe.parent() else { return false };
    let dir = dir.display().to_string().to_lowercase().replace('\\', "/");
    let name: Vec<u16> =
        format!("Local\\ProxyDockQuit:{}", dir.trim_end_matches('/')).encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !h.is_null() {
            SetEvent(h);
            CloseHandle(h);
        }
    }
    true // (no event: it is quitting already, or the wait runs out)
}

#[cfg(not(windows))]
fn ask_to_quit(_pid: u32) -> bool {
    false
}

/// Say why this start ends: there is no tray or window yet.
pub fn say(text: &str) {
    eprintln!("RouteDock: {text}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_SETFOREGROUND, MessageBoxW};
        let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                w(text).as_ptr(),
                w("RouteDock").as_ptr(),
                MB_ICONWARNING | MB_SETFOREGROUND,
            )
        };
    }
}
