//! Derived from cc-switch `src-tauri/src/proxy/usage/parser.rs` (4.0.50, MIT): the token counts
//! session logs fill in. The proxy-response parsers that follow upstream are left out.
//! Response Parser - 从 API 响应中提取 token 使用量
//!
//! 支持多种 API 格式：
//! - Claude API (非流式和流式)
//! - OpenRouter (OpenAI 格式)
//! - Codex API (非流式和流式)
//! - Gemini API (非流式和流式)

use serde::{Deserialize, Serialize};
use serde_json::Value;

fn openai_cache_read_tokens(usage: &Value) -> u32 {
    // 每环要求「存在且非 0」：显式 0 按未上报处理，链继续向后找（#8041：
    // 部分中转把靠前字段硬编码为桩 0，真值只在低顺位字段）。官方端点同值
    // 非 0 不受影响；真 0 命中时各候选同为 0/缺失，结果不变。
    fn provided_nonzero(value: Option<&Value>) -> Option<&Value> {
        value.filter(|value| value.as_u64().is_some_and(|tokens| tokens > 0))
    }
    provided_nonzero(usage.get("cache_read_input_tokens"))
        .or_else(|| provided_nonzero(usage.pointer("/input_tokens_details/cached_tokens")))
        .or_else(|| provided_nonzero(usage.pointer("/prompt_tokens_details/cached_tokens")))
        // DeepSeek Chat 的文档化缓存命中字段，末位兜底：官方端点目前把同值
        // 镜像进未文档化的 prompt_tokens_details.cached_tokens（上面标准字段
        // 非 0 时已命中），仅当上游只发文档字段、不发镜像时本兜底生效（如部分
        // 中转），并防御未文档化镜像将来消失。prompt_tokens 本身已含命中+未命中
        // （miss 见 prompt_cache_miss_tokens，仅作参考、无需在此扣减），
        // 故命中数直接作 cache_read 即可。
        .or_else(|| provided_nonzero(usage.get("prompt_cache_hit_tokens")))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32
}

fn openai_cache_write_tokens(usage: &Value) -> u32 {
    usage
        .get("cache_creation_input_tokens")
        .or_else(|| usage.pointer("/input_tokens_details/cache_write_tokens"))
        .or_else(|| usage.pointer("/prompt_tokens_details/cache_write_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32
}

/// Claude usage 中按 1 小时 TTL 写入的缓存 token（`cache_creation_input_tokens` 的子集）
pub(crate) fn claude_cache_creation_1h_tokens(usage: &Value) -> u32 {
    usage
        .pointer("/cache_creation/ephemeral_1h_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32
}

/// Session 日志 request_id 前缀，与 `session_usage.rs` 中的格式保持一致
pub const SESSION_REQUEST_ID_PREFIX: &str = "session:";

/// Claude Code and Claude Desktop share Claude message ids with the session
/// importer, so both use the bare `session:{message_id}` namespace. Other
/// apps retain app/provider scoping to avoid collisions between upstreams.
pub fn dedup_scope_for_app<'a>(
    app_type: &'a str,
    provider_id: &'a str,
) -> Option<(&'a str, &'a str)> {
    (!matches!(app_type, "claude" | "claude-desktop")).then_some((app_type, provider_id))
}

fn response_id(body: &Value, field: &str) -> Option<String> {
    body.get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// 读取 Gemini usageMetadata 的 token 计数字段。
///
/// Generative Language API 序列化为 JSON 数字，而 Vertex AI 遵循 protobuf 的
/// int64→JSON string 映射返回字符串；两种形状都要认，否则 Vertex 形状的
/// usage 会被整体丢弃。
fn gemini_token_count(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        .map(|n| n as u32)
}

/// Token 使用量统计
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    /// `cache_creation_tokens` 中按 1 小时 TTL 写入的部分（Claude 单独计价）
    pub cache_creation_1h_tokens: u32,
    /// 从响应中提取的实际模型名称（如果可用）
    pub model: Option<String>,
    /// 从响应中提取的消息 ID（用于跨源去重）
    ///
    /// Claude API: `msg_xxx`，与 session JSONL 中的 `message.id` 一致
    #[serde(skip)]
    pub message_id: Option<String>,
}

impl TokenUsage {
    /// 生成稳定 request_id。Claude 不加作用域，以便继续与 session JSONL 的
    /// `session:{message_id}` 主键收敛；其他协议加入 app/provider 作用域，避免
    /// 不同上游复用 envelope id 时互相覆盖。
    pub fn dedup_request_id(&self, scope: Option<(&str, &str)>) -> String {
        self.message_id
            .as_ref()
            .map(|message_id| match scope {
                Some((app_type, provider_id)) => {
                    format!("{SESSION_REQUEST_ID_PREFIX}{app_type}:{provider_id}:{message_id}")
                }
                None => format!("{SESSION_REQUEST_ID_PREFIX}{message_id}"),
            })
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    }

    /// 是否产生了任一计费维度的 token。
    ///
    /// 用于在写入前过滤全 0 的空 usage：当 OpenAI 兼容上游在流式下省略 usage 时，
    /// 转换器会合成一个全 0 的终止事件，若无 message_id 则 `dedup_request_id`
    /// 退化为随机 UUID，导致每笔请求插入一条无意义的空行、虚增请求数。
    pub fn has_billable_tokens(&self) -> bool {
        self.input_tokens > 0
            || self.output_tokens > 0
            || self.cache_read_tokens > 0
            || self.cache_creation_tokens > 0
    }
}

