//! From cc-switch `src-tauri/src/sync_utils.rs` (4.0.50, MIT).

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

/// Serialize file operations without making one panicking caller disable the file.
pub(crate) fn lock_file_operation(lock: &Mutex<()>) -> MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        lock.clear_poison();
        log::warn!("Recovered file operation lock after a panic");
        guard
    })
}
