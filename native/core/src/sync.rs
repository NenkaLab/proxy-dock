//! Locks that outlive a panic: the tray runs for days, and one thread that panicked while holding a lock must not
//! take every later caller (and so the whole app) down with it. The data behind such a lock is used as it was left;
//! every structure locked here stays usable after any single update stops halfway.

use std::sync::{Mutex, MutexGuard};

pub trait Locked<T> {
    /// the lock, also when a thread panicked while holding it
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_outlives_a_panic() {
        let m = std::sync::Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("while holding the lock");
        })
        .join();
        assert!(m.lock().is_err(), "poisoned");
        *m.locked() += 1;
        assert_eq!(*m.locked(), 2);
    }
}
