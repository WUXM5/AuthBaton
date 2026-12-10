//! From cc-switch `src-tauri/src/sync_utils.rs` (4.0.50, MIT): only what the copied code uses.

use std::sync::{Mutex, MutexGuard};

/// Lock a std `Mutex`, taking the guard even if a panic poisoned it.
pub(crate) trait MutexExt<T: ?Sized> {
    fn lock_recover(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> MutexExt<T> for Mutex<T> {
    fn lock_recover(&self) -> MutexGuard<'_, T> {
        self.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
