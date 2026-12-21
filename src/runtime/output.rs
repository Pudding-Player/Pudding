//! 模型服务的输出参数协商。只处理请求提交阶段明确拒绝的参数，不处理生成后的截断。
use crate::config::{ModelConfig, ModelProtocol};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

// 只缓存服务端明确声明并接受的上限。按连接、账号和型号隔离，不保存密钥或原始响应。
static LIMITS: LazyLock<Mutex<HashMap<String, (Instant, u64)>>> = LazyLock::new(Default::default);
const TTL: Duration = Duration::from_secs(600);

fn key(model: &ModelConfig) -> String {
    super::types::hash(&json!([
        model.id,
        model.base_url,
        model.protocol,
        model.model,
        model.api_key,
        model.headers,
        model.options.provider_output_limit
    ]))
}

pub(super) fn learned_limit(model: &ModelConfig) -> Option<u64> {
    let limits = LIMITS.lock().unwrap();
    if limits.is_empty() {
        return None;
    }
    limits
        .get(&key(model))
        .filter(|(at, _)| at.elapsed() < TTL)
        .map(|(_, limit)| *limit)
}

pub(super) struct Negotiation {
    key: String,
    chat: bool,
    switched: bool,
    reductions: usize,
    declared: Option<u64>,
}

impl Negotiation {
    pub(super) fn new(model: &ModelConfig) -> Self {
        Self {
            key: key(model),
            chat: model.protocol == ModelProtocol::OpenaiChat,
            switched: false,
            reductions: 0,
            declared: None,
        }
    }

    pub(super) fn apply(&self, model: &mut ModelConfig) {
        if let (Some(requested), Some(limit)) =
            (model.requested_output_tokens(), learned_limit(model))
        {
            model.options.max_output_tokens = Some(requested.min(limit));
        }
    }

    pub(super) fn adjust(&mut self, body: &mut Value, detail: &str) -> bool {
        let text = detail.to_lowercase();
        if super::context_overflow_message(&text) || text.contains("rate limit") {
            return false;
        }
        // 只在服务端明确要求替换字段时切换一次，保留原数值。
        if self.chat
            && !self.switched
            && text.contains("max_completion_tokens")
            && text.contains("max_tokens")
            && [
                "not supported",
                "unsupported",
                "instead",
                "不支持",
                "请使用",
            ]
            .iter()
            .any(|term| text.contains(term))
        {
            let (old, new) = if body.get("max_tokens").is_some() {
                ("max_tokens", "max_completion_tokens")
            } else {
                ("max_completion_tokens", "max_tokens")
            };
            if let Some(value) = body.as_object_mut().and_then(|map| map.remove(old)) {
                body[new] = value;
                self.switched = true;
                return true;
            }
        }
        let Some((path, requested)) = [
            "/max_tokens",
            "/max_completion_tokens",
            "/max_output_tokens",
            "/generationConfig/maxOutputTokens",
            "/options/num_predict",
        ]
        .iter()
        .find_map(|path| body.pointer(path)?.as_u64().map(|v| (*path, v))) else {
            return false;
        };
        if ![
            "max_tokens",
            "max_completion_tokens",
            "max_output_tokens",
            "maxoutputtokens",
            "num_predict",
            "最大输出",
        ]
        .iter()
        .any(|term| text.contains(term))
            || self.reductions >= 10
        {
            return false;
        }
        // 不把报错里回显的请求值、模型版本或区间下界误当上限。
        static UPPER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?x)
                (?: at\s+most | less\s+than\s+or\s+equal\s+to | <= | ≤
                  | maximum(?:\s+(?:allowed|value|is|of|output|tokens?|limit|length))*
                  | (?:cannot|must\s+not)\s+exceed | 不得超过 | 不能超过 | 最大值为 | 上限为
                  | between\s+[0-9]+\s+and | [\[(]\s*[0-9]+\s*[,，]
                  | [0-9]+\s*> )
                [\s:=：]*([0-9]+(?:,[0-9]{3})*)(?:\b|个|枚)
            ",
            )
            .unwrap()
        });
        let parsed = UPPER
            .captures(&text)
            .and_then(|m| m[1].replace(',', "").parse::<u64>().ok());
        let next = if let Some(max) = parsed {
            if max == 0 || max >= requested {
                return false;
            }
            self.declared = Some(max);
            max
        } else if requested > 256
            && [
                "too large",
                "too high",
                "exceed",
                "out of range",
                "above the limit",
                "less than",
                "must be smaller",
                "超出",
                "过大",
                "超过",
            ]
            .iter()
            .any(|term| text.contains(term))
        {
            self.declared = None;
            (requested / 2).max(256)
        } else {
            return false;
        };
        *body.pointer_mut(path).unwrap() = json!(next);
        self.reductions += 1;
        true
    }

    pub(super) fn accepted(self) {
        if let Some(limit) = self.declared {
            let mut limits = LIMITS.lock().unwrap();
            limits.retain(|_, (at, _)| at.elapsed() < TTL);
            if limits.len() < 128 {
                limits.insert(self.key, (Instant::now(), limit));
            }
        }
    }
}
