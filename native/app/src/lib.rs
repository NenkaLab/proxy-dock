//! Shared by proxydock.exe (tray + core) and proxydock-ui.exe (window): the line-JSON connection between them,
//! and the controller that runs in the core process.

// (the settings message is one large json! literal)
#![recursion_limit = "256"]

pub use proxydock_core::canvas;
pub mod colorpick;
pub mod controller;
pub mod ctl;
pub mod filedlg;
pub mod front;
pub mod gamut;
pub mod icon;
pub mod ipc;
#[cfg(windows)]
pub mod layered;
// (in the core now, shared with the GPUI window)
pub use proxydock_core::progicon;
pub mod ui_math;
pub mod update_window;
