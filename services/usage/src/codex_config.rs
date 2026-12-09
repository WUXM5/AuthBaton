//! Derived from cc-switch `src-tauri/src/codex_config.rs` (4.0.50, MIT).

use std::path::PathBuf;

/// 获取 Codex 配置目录路径
pub fn get_codex_config_dir() -> PathBuf {
    crate::config::get_home_dir().join(".codex")
}
