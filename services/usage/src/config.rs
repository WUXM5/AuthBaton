//! Derived from cc-switch `src-tauri/src/config.rs` (4.0.50, MIT): home and Claude paths and
//! atomic writes. AuthBaton reads the clients' default locations; cc-switch's per-app directory
//! overrides do not exist here.

use crate::error::AppError;
use std::path::{Path, PathBuf};

/// `CC_SWITCH_TEST_HOME` stays the test override so cc-switch's tests run unchanged.
fn test_home_override() -> Option<PathBuf> {
    let raw = std::env::var_os("CC_SWITCH_TEST_HOME")?;
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

pub fn get_home_dir() -> PathBuf {
    if let Some(home) = test_home_override() {
        return home;
    }
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 获取 Claude Code 配置目录路径
pub fn get_claude_config_dir() -> PathBuf {
    get_home_dir().join(".claude")
}

/// 原子写入：写入临时文件后 rename 替换，避免半写状态
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AppError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = parent.join(format!(".{name}.tmp.{}", std::process::id()));
    std::fs::write(&tmp, data).map_err(|e| AppError::io(&tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        AppError::io(path, e)
    })
}

/// SQLite fixtures on disk always work on macOS; cc-switch skips them only on WSL shares.
#[cfg(test)]
pub(crate) fn sqlite_unsupported_in_temp_dir() -> bool {
    false
}
