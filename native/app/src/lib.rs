//! What routedock.exe (tray + core), its command line and its updater share: the controller that runs in the core
//! process, and the line-JSON connection to it (the window, ../ui, has its own end of that).

// (the settings message is one large json! literal)
#![recursion_limit = "256"]

pub use routedock_core::canvas;
pub mod controller;
pub mod ctl;
pub mod front;
pub mod icon;
pub mod ipc;
#[cfg(windows)]
pub mod layered;
pub mod previous;
pub mod update_window;
