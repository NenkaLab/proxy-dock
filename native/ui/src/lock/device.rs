//! Ways that ask for themselves: Windows Hello and the security keys. They block while they wait for the user, so
//! each runs on a thread of its own and its answer (the text for the core, or a refusal's code) comes back.

use std::sync::mpsc::{Receiver, channel};

use gpui::Window;
use routedock_core::{
    i18n::tr,
    seckey::{Zeroizing, fido, yubikey},
};

use super::state::{LockState, with_hello};

pub type Answer = Result<Zeroizing<String>, &'static str>;

/// What the form says while `kind` waits for the user.
pub fn waiting(kind: &str) -> String {
    match kind {
        "hello" => with_hello("Waiting for {name}..."),
        "passkey" => tr("Approve on the phone"),
        _ => tr("Touch the key when it blinks"),
    }
}

/// What the settings say while a new `kind` waits for the user.
pub fn adding(kind: &str) -> String {
    match kind {
        "fido2" => tr("Touch the key twice: once to register it, once to check it"),
        "passkey" => tr("Approve on the phone (choose \"iPhone, iPad or Android device\" in the Windows window)"),
        _ => waiting(kind),
    }
}

/// Registers a new key, or a phone's passkey (Windows Hello and a YubiKey answer as when they unlock).
pub fn register(kind: &str, state: &LockState, window: &Window) -> Receiver<Answer> {
    let hwnd = owner(window);
    // (one that holds any credential of the lock's is refused)
    let known = fido::creds_of(state.fido_creds.iter().chain(&state.passkey_creds).map(String::as_str));
    match kind {
        "fido2" => on_thread(move || fido::add_text(hwnd, &known).map_err(|e| e.code())),
        "passkey" => on_thread(move || fido::passkey_add_text(hwnd, &known).map_err(|e| e.code())),
        _ => ask(kind, state, window),
    }
}

fn on_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

pub fn ask(kind: &str, state: &LockState, window: &Window) -> Receiver<Answer> {
    let hwnd = owner(window);
    let creds = |ids: &[String]| fido::creds_of(ids.iter().map(String::as_str));
    let (fido_creds, phone_creds) = (creds(&state.fido_creds), creds(&state.passkey_creds));
    let challenge = creds(std::slice::from_ref(&state.challenge)).pop().unwrap_or_default();
    let kind = kind.to_string();
    on_thread(move || match kind.as_str() {
        "hello" => routedock_core::hello::sign_text().map_err(|e| e.code()),
        "fido2" => fido::unlock_text(hwnd, &fido_creds).map_err(|e| e.code()),
        "passkey" => fido::passkey_unlock_text(hwnd, &phone_creds, &challenge).map_err(|e| e.code()),
        _ => yubikey::respond_text().map_err(|e| e.code()),
    })
}

/// the window the system's own dialog belongs to (0: none)
pub fn owner(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}
