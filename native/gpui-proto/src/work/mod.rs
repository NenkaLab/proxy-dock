//! Work off the UI thread. Each job runs on GPUI's background executor or its own OS thread and hands results
//! back to an entity on the main thread; nothing here touches GPUI views directly.

pub mod hotkeys;
pub mod log_feed;
pub mod metrics;
pub mod probe;
pub mod settings;
pub mod speed;
pub mod updates;
pub mod window_state;
