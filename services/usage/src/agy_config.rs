//! Derived from cc-switch `src-tauri/src/agy_config.rs` (4.0.50, MIT): where Antigravity keeps
//! its sessions. Every root shares the one Google sign-in AuthBaton switches.

use std::path::PathBuf;

/// `~/.gemini`
pub fn agy_root_dir() -> PathBuf {
    crate::config::get_home_dir().join(".gemini")
}

/// `~/.gemini/antigravity-cli`
pub fn agy_dir() -> PathBuf {
    agy_root_dir().join("antigravity-cli")
}
