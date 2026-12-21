use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RuntimeConfig {
    pub catalog_directory: std::path::PathBuf,
    pub max_decisions: usize,
    pub max_tools: usize,
    pub max_replans: u64,
    pub max_stagnant_calls: usize,
    pub memory_enabled: bool,
    pub duration_sec: i64,
    /// 上下文预算（字符）。留空则按当前模型的窗口推导。
    #[serde(default)]
    pub context_chars: Option<usize>,
    /// 单次请求的总窗口上限（输入与输出）。留空则用模型窗口。
    #[serde(default)]
    pub max_tokens: Option<u64>,
    /// 可选的通道交付检查；在同一运行内复核草稿，不创建第二个 Agent。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_review_contextual: Option<bool>,
    /// 嵌入通道的默认最终交付入口；纯文本草稿进入复核后仍可提交到此入口。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_tool: Option<String>,
    /// 用户设定的回复要求，随真实任务焦点保留；不增加任务或权限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_preference: Option<String>,
    /// 嵌入方提供完整通道指令；默认仍沿用桌面 Agent 的基础指令。
    #[serde(default)]
    pub standalone_instructions: bool,
    /// 嵌入方提供的搜索服务，只向该服务发送公开查询和筛选参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<WebSearchConfig>,
    /// 通道明确允许的逐轮推理档位；空列表保持模型配置，不开放切换工具。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
    pub grants: Vec<Grant>,
    pub permission_mode: crate::runtime::operation::permissions::PermissionMode,
    pub trust_grants: Vec<crate::runtime::operation::permissions::TrustGrant>,
}
impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            catalog_directory: ".".into(),
            // 人为轮次/工具上限默认不限制（0）：防失控靠时限、停止按钮与急停热键。
            max_decisions: 0,
            max_tools: 0,
            max_replans: 2,
            max_stagnant_calls: 6,
            memory_enabled: true,
            duration_sec: 1800,
            // 留空：按当前模型的窗口推导，见 `budget`。
            context_chars: None,
            max_tokens: None,
            delivery_review: None,
            delivery_review_contextual: None,
            delivery_tool: None,
            response_preference: None,
            standalone_instructions: false,
            web_search: None,
            reasoning_efforts: Vec::new(),
            grants: vec![],
            // 默认每次写入都问一次。
            permission_mode: crate::runtime::operation::permissions::PermissionMode::AskEach,
            trust_grants: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebSearchConfig {
    pub provider: String,
    pub endpoint: String,
    pub api_key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub capability_id: String,
    pub instance_id: String,
    pub catalog_version: String,
    pub arguments: Value,
    #[serde(default)]
    pub resource_binding_hash: String,
    pub expires_at: i64,
}
/// 触发修剪前留的缓冲。
const THRESHOLD_BUFFER: u64 = 13_000;

/// 只有服务端默认上限可以自适应。用户保存的上限即使等于预设值也不能改写。
pub(super) fn expanded_output(
    policy: &RuntimeConfig,
    model: &crate::config::ModelConfig,
    estimated: u64,
    input: u64,
    output: u64,
) -> Option<u64> {
    let previous = if output > 0 && model.requested_output_tokens().is_none() {
        output
    } else {
        output_reserve(model)
    };
    // 服务端已经在请求上限之前停止，继续提高请求值不会增加可用输出。
    if output != 0 && output < previous {
        return None;
    }
    let window = window(policy, model);
    let available = window
        .saturating_sub(THRESHOLD_BUFFER.min(window / 8))
        .saturating_sub(input.max(estimated));
    let next = previous
        .saturating_mul(2)
        .min(available)
        .min(model.output_capacity().unwrap_or(u64::MAX))
        .min(super::output::learned_limit(model).unwrap_or(u64::MAX));
    (next > previous).then_some(next)
}

pub fn output_reserve(model: &crate::config::ModelConfig) -> u64 {
    let window = model.options.context_window.max(1);
    model
        .requested_output_tokens()
        .unwrap_or_else(|| model.automatic_output_tokens())
        .min(super::output::learned_limit(model).unwrap_or(u64::MAX))
        .min(window.saturating_sub(512).max(1))
}

/// 请求发送前按这一次的实际输入估算收紧上限，不回写模型设置。
pub(super) fn fit_output(model: &mut crate::config::ModelConfig, window: u64, input: u64) -> u64 {
    let desired = output_reserve(model);
    let available = window
        .saturating_sub(input)
        .saturating_sub(THRESHOLD_BUFFER.min(window / 8));
    let limit = desired.min(available);
    if limit < desired && model.requested_output_tokens().is_some() {
        model.options.max_output_tokens = Some(limit);
    }
    limit
}

/// Auxiliary reasoning shares the user's output cap, not the whole main window.
pub fn auxiliary_output_reserve(model: &crate::config::ModelConfig) -> u64 {
    output_reserve(model)
}

pub fn auxiliary_timeout(purpose: &str, remaining: i64, model_timeout_ms: u64) -> u64 {
    let maximum = model_timeout_ms.div_ceil(1000).max(1);
    if purpose == "memory" {
        maximum
    } else {
        (remaining.max(1) as u64).min(maximum)
    }
}

/// Observations correct an estimator bias once; repeated observations must not
/// compound the same ratio and shrink a usable window on every turn.
pub fn calibrated_scale(previous: usize, estimated: u64, observed: u64) -> usize {
    if estimated == 0 || observed <= estimated {
        return previous;
    }
    let correction = estimated
        .saturating_mul(90)
        .checked_div(observed)
        .unwrap_or(1)
        .clamp(1, 100) as usize;
    previous.min(correction)
}

fn window(policy: &RuntimeConfig, model: &crate::config::ModelConfig) -> u64 {
    let model_window = model.options.context_window.max(1);
    policy.max_tokens.unwrap_or(model_window).min(model_window)
}

/// 上下文预算：字符预算与 token 上限。
///
/// 按当前模型自己的窗口推导：窗口减去给输出留的余量，再留一段缓冲。显式配置了
/// `contextChars` / `maxTokens` 时以配置为准。
pub fn budget(policy: &RuntimeConfig, model: &crate::config::ModelConfig) -> (usize, u64) {
    let window = window(policy, model);
    let derived = input_token_budget(policy, model);
    (policy.context_chars.unwrap_or(derived as usize), window)
}

pub fn input_token_budget(policy: &RuntimeConfig, model: &crate::config::ModelConfig) -> u64 {
    let window = window(policy, model);
    // 上限是允许生成的最大值。长输入可以借用输出空间，不让大上限挤掉用户原文。
    let reserve = output_reserve(model).min(window / 4);
    window
        .saturating_sub(reserve)
        .saturating_sub(THRESHOLD_BUFFER.min(window / 8))
}

/// 历史压完后，当前指令仍放不下时允许临时借用输出预留。保留安全缓冲和最小生成空间。
pub(super) fn maximum_input(policy: &RuntimeConfig, model: &crate::config::ModelConfig) -> u64 {
    let window = window(policy, model);
    window
        .saturating_sub(THRESHOLD_BUFFER.min(window / 8))
        .saturating_sub(output_reserve(model).min(1024).min(window / 4))
}

impl RuntimeConfig {
    pub fn validate(&self) -> Result<()> {
        if self.duration_sec < 1
            || self.duration_sec > 86400
            || self.context_chars.is_some_and(|chars| chars < 4096)
            || self.max_tokens.is_some_and(|tokens| tokens < 1024)
        {
            return Err(Error::Config("invalid runtime budget".into()));
        }
        for g in &self.grants {
            if !g.arguments.is_object()
                || g.capability_id.is_empty()
                || g.instance_id.is_empty()
                || g.catalog_version.is_empty()
            {
                return Err(Error::Config(
                    "grant must bind an instance, capability, version and exact arguments".into(),
                ));
            }
        }
        for grant in &self.trust_grants {
            crate::runtime::operation::permissions::PermissionEngine::validate_grant(grant)?;
        }
        Ok(())
    }
    pub fn allows(&self, request: &Value) -> bool {
        self.grants.iter().any(|g| {
            g.expires_at > crate::runtime::types::unix_now()
                && request.get("capabilityId").unwrap_or(&request["methodId"]) == &g.capability_id
                && request["instanceId"] == g.instance_id
                && request["catalogVersion"] == g.catalog_version
                && request["arguments"] == g.arguments
                && crate::runtime::types::hash(&request["resources"]) == g.resource_binding_hash
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(window: u64) -> crate::config::ModelConfig {
        serde_json::from_value(
            serde_json::json!({"id":"m","name":"m","protocol":"openai-chat",
            "model":"m","baseUrl":"http://localhost","options":{"contextWindow":window}}),
        )
        .unwrap()
    }

    #[test]
    fn auto_context_fits_output_to_available_space_without_expanding_caps() {
        let mut current = model(256_000);
        assert_eq!(output_reserve(&current), 64_000);
        current.options.max_output_tokens = Some(190_000);
        assert_eq!(fit_output(&mut current, 256_000, 170_000), 73_000);
        assert_eq!(current.options.max_output_tokens, Some(73_000));
        assert_eq!(fit_output(&mut current, 256_000, 3000), 73_000);
    }

    #[test]
    fn exhausted_reasoning_respects_window_and_provider_cutoff() {
        let mut model = model(256_000);
        let policy = RuntimeConfig {
            max_tokens: Some(32_768),
            ..Default::default()
        };
        assert_eq!(
            expanded_output(&policy, &model, 10_000, 16_000, 8192),
            Some(12_672)
        );
        assert_eq!(expanded_output(&policy, &model, 21_000, 16_000, 8192), None);
        model.options.max_output_tokens = Some(16_384);
        assert_eq!(expanded_output(&policy, &model, 1000, 1000, 8192), None);
    }

    #[test]
    fn small_windows_have_room_for_input_and_output() {
        let model = model(8192);
        assert_eq!(output_reserve(&model), 2048);
        assert_eq!(input_token_budget(&RuntimeConfig::default(), &model), 5120);
    }

    #[test]
    fn configured_budget_cannot_expand_the_model_window() {
        let policy = RuntimeConfig {
            max_tokens: Some(100_000),
            ..RuntimeConfig::default()
        };
        assert_eq!(budget(&policy, &model(8192)).1, 8192);
    }

    #[test]
    fn explicit_small_windows_and_output_caps_are_not_expanded() {
        let policy = RuntimeConfig::default();
        let mut model = model(2048);
        assert_eq!(budget(&policy, &model).1, 2048);
        assert_eq!(output_reserve(&model), 512);
        assert_eq!(input_token_budget(&policy, &model), 1280);
        model.options.max_output_tokens = Some(100_000);
        assert_eq!(output_reserve(&model), 1536);
    }

    #[test]
    fn calibration_does_not_repeatedly_shrink_for_the_same_estimator_error() {
        let mut scale = 100;
        for _ in 0..12 {
            scale = calibrated_scale(scale, 1000, 2000);
            assert_eq!(scale, 45);
        }
        assert_eq!(calibrated_scale(20, 1000, 2000), 20);
        assert_eq!(calibrated_scale(45, 1000, 900), 45);
        let mut model = model(256000);
        model.options.max_output_tokens = Some(15000);
        assert_eq!(auxiliary_output_reserve(&model), 15000);
        model.options.max_output_tokens = Some(512);
        assert_eq!(auxiliary_output_reserve(&model), 512);
        assert_eq!(auxiliary_timeout("memory", 600, 240_000), 240);
        assert_eq!(auxiliary_timeout("compaction", 600, 240_000), 240);
        assert_eq!(auxiliary_timeout("compaction", 30, 240_000), 30);
        assert_eq!(auxiliary_timeout("compaction", -1, 240_000), 1);
        assert_eq!(
            auxiliary_timeout("memory", -600, 240_000),
            240,
            "Background learning must not inherit an ended task deadline"
        );
    }
}
