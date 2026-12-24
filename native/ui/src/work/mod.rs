//! Work off the UI thread. Each job runs on GPUI's background executor or its own OS thread and hands results
//! back to an entity on the main thread; nothing here touches GPUI views directly.

pub mod about;
pub mod conn;
pub mod conns;
pub mod home;
pub mod hotkeys;
pub mod logs;
pub mod profiles;
pub mod routines;
pub mod settings;
pub mod speed;
pub mod stats;
pub mod text_select;
pub mod updates;
pub mod window_state;
pub mod wizard;
