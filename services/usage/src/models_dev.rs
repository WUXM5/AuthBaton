//! Prices from models.dev, kept current the way cc-switch 4.0.50 does it (MIT, Jason Young):
//! `src/lib/modelsDevPricing.ts` (which models, at what price), `src/lib/modelsDev.ts`
//! (`normalizeModelsDevModelId`) and `src/lib/modelsDevAutoSync.ts` (every six hours, written over
//! the price table with `update_model_pricing_batch`, which then prices the rows that had none).
//!
//! cc-switch runs this in its web view. Here AuthBaton's service downloads `api.json` through its
//! own proxy handling and runs `usage-service <database> pricing-sync` on the file. Not ported:
//! picking extra models or leaving common ones out (cc-switch's settings panel); AuthBaton always
//! takes the common set.

use crate::database::Database;
use crate::error::AppError;
use crate::services::model_pricing::{self, ModelPricingInfo};
use serde_json::{Map, Value};
use std::collections::HashSet;

const NON_TEXT_MODEL_MARKERS: [&str; 9] = [
    "audio",
    "deprecated",
    "embedding",
    "image",
    "moderation",
    "realtime",
    "transcribe",
    "tts",
    "video",
];
const NON_TEXT_OUTPUT_MODALITIES: [&str; 3] = ["audio", "image", "video"];
const COMMON_MODEL_LIMIT_PER_FAMILY: usize = 6;

/// One family of common chat models: the models.dev providers that list it and its ID prefix.
struct Family {
    providers: &'static [&'static str],
    prefixes: &'static [&'static str],
}

const COMMON_FAMILIES: [Family; 11] = [
    Family { providers: &["anthropic"], prefixes: &["claude-"] },
    Family { providers: &["openai"], prefixes: &["gpt-", "o1-", "o3-", "o4-"] },
    Family { providers: &["google"], prefixes: &["gemini-"] },
    Family { providers: &["xai"], prefixes: &["grok-"] },
    Family { providers: &["deepseek"], prefixes: &["deepseek-"] },
    Family { providers: &["alibaba"], prefixes: &["qwen"] },
    Family { providers: &["xiaomi"], prefixes: &["mimo-"] },
    Family { providers: &["longcat"], prefixes: &["longcat-"] },
    Family { providers: &["moonshotai"], prefixes: &["kimi-"] },
    Family { providers: &["minimax-cn"], prefixes: &["minimax-m"] },
    Family { providers: &["zai"], prefixes: &["glm-"] },
];

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    key: String,
    provider_id: String,
    model_id: String,
    normalized_id: String,
    model_name: String,
    release_date: String,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

/// `normalizeModelsDevModelId`.
pub fn normalize_model_id(model_id: &str) -> String {
    let after_slash = model_id.rsplit('/').next().unwrap_or("");
    let before_colon = after_slash.split(':').next().unwrap_or("");
    let mut normalized = before_colon.trim().replace('@', "-").to_lowercase();
    if let Some(stripped) = normalized.strip_suffix("[1m]") {
        normalized = stripped.trim().to_string();
    }
    normalized
}

fn is_text_pricing_model(model_id: &str, model: &Value) -> bool {
    if model["status"].as_str().is_some_and(|status| status.eq_ignore_ascii_case("deprecated")) {
        return false;
    }
    let outputs: Vec<String> = model["modalities"]["output"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).map(str::to_lowercase).collect())
        .unwrap_or_default();
    if !outputs.is_empty()
        && (!outputs.iter().any(|modality| modality == "text")
            || outputs.iter().any(|modality| NON_TEXT_OUTPUT_MODALITIES.contains(&modality.as_str())))
    {
        return false;
    }
    let searchable = format!("{model_id} {}", model["name"].as_str().unwrap_or("")).to_lowercase();
    !NON_TEXT_MODEL_MARKERS.iter().any(|marker| searchable.contains(marker))
}

/// `flattenModels`: every priced text model, newest first.
fn flatten(data: &Map<String, Value>) -> Vec<Entry> {
    let mut entries = Vec::new();
    for (provider_id, provider) in data {
        let Some(models) = provider["models"].as_object() else { continue };
        for (model_id, model) in models {
            if !is_text_pricing_model(model_id, model) {
                continue;
            }
            let cost = &model["cost"];
            let (input, output) = (cost["input"].as_f64(), cost["output"].as_f64());
            if input.is_none() && output.is_none() {
                continue;
            }
            let normalized_id = normalize_model_id(model_id);
            if normalized_id.is_empty() {
                continue;
            }
            entries.push(Entry {
                key: format!("{provider_id}/{model_id}"),
                provider_id: provider_id.clone(),
                model_id: model_id.clone(),
                normalized_id,
                model_name: model["name"].as_str().filter(|name| !name.is_empty()).unwrap_or(model_id).to_string(),
                release_date: model["release_date"].as_str().unwrap_or("").to_string(),
                input: input.unwrap_or(0.0),
                output: output.unwrap_or(0.0),
                cache_read: cost["cache_read"].as_f64().unwrap_or(0.0),
                cache_write: cost["cache_write"].as_f64().unwrap_or(0.0),
            });
        }
    }
    entries.sort_by(|a, b| b.release_date.cmp(&a.release_date).then_with(|| a.model_name.cmp(&b.model_name)));
    entries
}

/// `getCommonModelKeys` + `resolveModelsDevSelection` with cc-switch's defaults: the newest six
/// of each family.
fn common(entries: Vec<Entry>) -> Vec<Entry> {
    let mut keys = HashSet::new();
    for family in &COMMON_FAMILIES {
        let mut count = 0;
        for entry in &entries {
            let id = entry.model_id.to_lowercase();
            if family.providers.contains(&entry.provider_id.as_str())
                && family.prefixes.iter().any(|prefix| id.starts_with(prefix))
            {
                keys.insert(entry.key.clone());
                count += 1;
                if count >= COMMON_MODEL_LIMIT_PER_FAMILY {
                    break;
                }
            }
        }
    }
    entries.into_iter().filter(|entry| keys.contains(&entry.key)).collect()
}

/// `formatPrice`.
fn format_price(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 || value >= 1e12 {
        return "0".into();
    }
    let text = format!("{value:.6}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() { "0".into() } else { trimmed.to_string() }
}

/// `toModelPricing`: one price per model ID, the newest listing's.
fn to_pricing(entries: &[Entry]) -> Vec<ModelPricingInfo> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .filter(|entry| seen.insert(entry.normalized_id.clone()))
        .map(|entry| ModelPricingInfo {
            model_id: entry.normalized_id.clone(),
            display_name: entry.model_name.clone(),
            input_cost_per_million: format_price(entry.input),
            output_cost_per_million: format_price(entry.output),
            cache_read_cost_per_million: format_price(entry.cache_read),
            cache_creation_cost_per_million: format_price(entry.cache_write),
        })
        .collect()
}

/// Writes the common models' prices from a models.dev `api.json` over the price table.
pub fn sync(db: &Database, data: &Value) -> Result<Value, AppError> {
    let data = data
        .as_object()
        .ok_or_else(|| AppError::InvalidInput("models.dev: not an object".into()))?;
    let selected = common(flatten(data));
    let pricing = to_pricing(&selected);
    if pricing.is_empty() {
        // A page that parses but lists nothing (an error page, a format change) must not count as a sync.
        return Err(AppError::InvalidInput("models.dev: no prices".into()));
    }
    let imported = pricing.len();
    let changed = model_pricing::update_model_pricing_batch(db, pricing)?;
    Ok(serde_json::json!({ "selected": selected.len(), "imported": imported, "changed": changed }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listing() -> Value {
        // Synthetic: the shape of models.dev's api.json, not its contents.
        json!({
            "anthropic": {"name": "Anthropic", "models": {
                "claude-new-2": {"name": "Claude New 2", "release_date": "2026-11-01",
                    "cost": {"input": 4, "output": 20, "cache_read": 0.2, "cache_write": 5}, "modalities": {"output": ["text"]}},
                "claude-old-1": {"name": "Claude Old 1", "release_date": "2026-01-01", "status": "deprecated",
                    "cost": {"input": 9, "output": 9}},
                "claude-voice": {"name": "Claude Voice", "release_date": "2026-10-01",
                    "cost": {"input": 1, "output": 1}, "modalities": {"output": ["text", "audio"]}},
                "claude-free": {"name": "Claude Free", "release_date": "2026-10-02", "cost": {}}
            }},
            "openai": {"name": "OpenAI", "models": {
                "gpt-x-7": {"name": "GPT X7", "release_date": "2026-07-01", "cost": {"input": 7, "output": 7}},
                "gpt-x-6": {"name": "GPT X6", "release_date": "2026-06-01", "cost": {"input": 6, "output": 6}},
                "gpt-x-5": {"name": "GPT X5", "release_date": "2026-05-01", "cost": {"input": 5, "output": 5}},
                "gpt-x-4": {"name": "GPT X4", "release_date": "2026-04-01", "cost": {"input": 4, "output": 4}},
                "gpt-x-3": {"name": "GPT X3", "release_date": "2026-03-01", "cost": {"input": 3, "output": 3}},
                "gpt-x-2": {"name": "GPT X2", "release_date": "2026-02-01", "cost": {"input": 2, "output": 2}},
                "gpt-x-1": {"name": "GPT X1", "release_date": "2026-01-01", "cost": {"input": 1, "output": 1}},
                "gpt-image-x": {"name": "GPT Image", "release_date": "2026-08-01", "cost": {"input": 1, "output": 1}}
            }},
            "reseller": {"name": "Reseller", "models": {
                "anthropic/claude-new-2": {"name": "Claude New 2 (resold)", "release_date": "2026-11-02", "cost": {"input": 99, "output": 99}}
            }}
        })
    }

    #[test]
    fn model_ids_are_normalized_like_cc_switch() {
        assert_eq!(normalize_model_id("anthropic/Claude-Opus@5:beta"), "claude-opus-5");
        assert_eq!(normalize_model_id("claude-x[1m]"), "claude-x");
        assert_eq!(normalize_model_id("/"), "");
    }

    #[test]
    fn prices_are_written_like_cc_switch_formats_them() {
        assert_eq!(format_price(0.2), "0.2");
        assert_eq!(format_price(0.1234567), "0.123457");
        assert_eq!(format_price(0.0000004), "0");
        assert_eq!(format_price(3.0), "3");
        assert_eq!(format_price(-1.0), "0");
        assert_eq!(format_price(1e13), "0");
    }

    #[test]
    fn takes_the_newest_six_text_models_of_each_common_family() {
        let data = listing();
        let selected = common(flatten(data.as_object().unwrap()));
        let keys: Vec<&str> = selected.iter().map(|entry| entry.key.as_str()).collect();
        // Deprecated, audio output, unpriced and image models are left out; GPT X1 is the seventh.
        // The reseller is not a family's provider even though its model ID normalizes the same.
        assert_eq!(
            keys,
            ["anthropic/claude-new-2", "openai/gpt-x-7", "openai/gpt-x-6", "openai/gpt-x-5",
             "openai/gpt-x-4", "openai/gpt-x-3", "openai/gpt-x-2"]
        );
        let pricing = to_pricing(&selected);
        assert_eq!(pricing[0].model_id, "claude-new-2");
        assert_eq!(pricing[0].display_name, "Claude New 2");
        assert_eq!(
            (pricing[0].input_cost_per_million.as_str(), pricing[0].cache_read_cost_per_million.as_str(),
             pricing[0].cache_creation_cost_per_million.as_str()),
            ("4", "0.2", "5")
        );
    }

    #[test]
    fn sync_writes_over_the_table_and_refuses_a_page_without_prices() -> Result<(), AppError> {
        let db = Database::memory()?;
        model_pricing::update_model_pricing(&db, ModelPricingInfo {
            model_id: "claude-new-2".into(),
            display_name: "edited".into(),
            input_cost_per_million: "1".into(),
            output_cost_per_million: "1".into(),
            cache_read_cost_per_million: "1".into(),
            cache_creation_cost_per_million: "1".into(),
        })?;
        let result = sync(&db, &listing())?;
        assert_eq!(result["imported"], 7);
        let row = model_pricing::list_model_pricing(&db)?
            .into_iter()
            .find(|entry| entry.model_id == "claude-new-2")
            .unwrap();
        // As in cc-switch, a models.dev price replaces one edited by hand.
        assert_eq!(row.input_cost_per_million, "4");
        assert!(sync(&db, &json!({"anthropic": {"models": {}}})).is_err());
        assert!(sync(&db, &json!([])).is_err());
        Ok(())
    }
}
