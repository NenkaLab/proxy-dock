//! The window's side of the app lock: what the core says of it (`state`, pure), a way to unlock being given
//! (`form`), what only the system or a key can give (`device`), and the layer over the window that asks: the lock
//! screen and the confirmation of a change (`gate`). The core decides; the window only asks and shows.

mod device;
pub mod form;
pub mod gate;
pub mod state;
