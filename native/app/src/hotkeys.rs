//! Global hotkeys (Settings > System > Hotkeys), held by the tray's thread: the one that runs the event loop
//! (Windows: its message loop; macOS: the main thread). A key pressed tells the controller what to do.

use super::CORE;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use proxydock_core::i18n::tr;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

/// (what it does, the setting with its key)
const KEYS: [(&str, &str); 3] = [("app", "hotkey_app"), ("switch", "hotkey_switch"), ("group", "hotkey_group")];

/// hotkey id -> what it does
static ACTIONS: Mutex<Option<HashMap<u32, &'static str>>> = Mutex::new(None);

thread_local! {
    /// the manager (made once, on this thread) and the keys it holds now
    static HELD: RefCell<Option<(GlobalHotKeyManager, Vec<HotKey>)>> = const { RefCell::new(None) };
}

/// Register the keys the settings name (again: the old ones go first). Problems go to Settings and the log.
pub fn apply() {
    let Some(core) = CORE.get() else { return };
    let wanted: Vec<(&'static str, String)> = KEYS
        .iter()
        .map(|(w, k)| (*w, core.setting(k).as_str().unwrap_or("").trim().to_string()))
        .filter(|(_, k)| !k.is_empty())
        .collect();
    HELD.with(|held| {
        let mut held = held.borrow_mut();
        if held.is_none() {
            if wanted.is_empty() {
                return; // nothing asked yet: no manager (nor its hidden window)
            }
            match GlobalHotKeyManager::new() {
                Ok(m) => {
                    GlobalHotKeyEvent::set_event_handler(Some(pressed));
                    *held = Some((m, vec![]));
                }
                Err(e) => {
                    core.hotkey_status(format!("{}: {e}", tr("Hotkeys are not available here")));
                    return;
                }
            }
        }
        let (mgr, keys) = held.as_mut().unwrap();
        let _ = mgr.unregister_all(keys);
        keys.clear();
        let mut map = HashMap::new();
        let mut problems = vec![];
        for (what, text) in wanted {
            // (Windows' key is "Super" to the library)
            let r = text
                .replace("Win+", "Super+")
                .parse::<HotKey>()
                .map_err(|e| e.to_string())
                .and_then(|h| mgr.register(h).map(|()| h).map_err(|_| tr("used by another program or by Windows")));
            match r {
                Ok(h) => {
                    map.insert(h.id(), what);
                    keys.push(h);
                }
                Err(e) => problems.push(format!("{text}: {e}")),
            }
        }
        *ACTIONS.lock().unwrap() = Some(map);
        core.hotkey_status(problems.join("\n"));
    });
}

fn pressed(e: GlobalHotKeyEvent) {
    if e.state() != HotKeyState::Pressed {
        return;
    }
    let what = ACTIONS.lock().unwrap().as_ref().and_then(|m| m.get(&e.id()).copied());
    if let (Some(what), Some(core)) = (what, CORE.get()) {
        core.tray(serde_json::json!({"cmd": "hotkey", "action": what}));
    }
}

#[cfg(test)]
mod tests {
    use super::HotKey;

    #[test]
    fn the_library_reads_every_name_settings_gives_a_key() {
        // (../ui/src/work/hotkeys.rs `key_name`)
        let named = "Space Tab Enter Minus Equal Comma Period Slash Semicolon Quote BracketLeft BracketRight Backslash \
                     Backquote Up Down Left Right Insert Delete Home End PageUp PageDown";
        let keys = named.split_whitespace().map(String::from);
        let keys = keys.chain(('A'..='Z').chain('0'..='9').map(String::from)).chain((1..=24).map(|n| format!("F{n}")));
        for key in keys {
            let n = format!("Ctrl+Alt+Shift+Super+{key}");
            assert!(n.parse::<HotKey>().is_ok(), "{n}");
        }
    }
}
