//! Derived from cc-switch `src-tauri/src/app_config.rs` (4.0.50, MIT): the apps the usage code names.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppType {
    Claude,
    Codex,
    Agy,
}

impl AppType {
    pub fn as_str(&self) -> &'static str {
        match self {
            AppType::Claude => "claude",
            AppType::Codex => "codex",
            AppType::Agy => "agy",
        }
    }
}
