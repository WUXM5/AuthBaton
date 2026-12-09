//! From cc-switch `src-tauri/src/live/project/agy.rs` (4.0.50, MIT): the effort suffix agy writes
//! on model IDs.

pub mod project {
    pub mod agy {
        pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

        /// 变体模型 ID 里档位前的标记：`<模型>@effort-<档位>`。
        const EFFORT_MARKER: &str = "@effort-";

        pub fn split_effort_marker(model: &str) -> Option<(&str, &'static str)> {
            let (base, level) = model
                .rsplit_once(EFFORT_MARKER)
                .or_else(|| model.rsplit_once('@'))?;
            let level = EFFORT_LEVELS.into_iter().find(|known| *known == level)?;
            (!base.is_empty()).then_some((base, level))
        }
    }
}
