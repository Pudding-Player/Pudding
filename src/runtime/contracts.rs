//! Runtime-owned provenance; provider roles and tool data cannot revise goals.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InputOrigin {
    HumanMessage,
    HumanSupplement,
    HumanAnswer { request_id: String },
    ShortcutClick { task_id: String, revision: u64 },
    StrategyClick { strategy_id: String, revision: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalInput {
    pub revision: u64,
    pub origin: InputOrigin,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub revision: u64,
    pub inputs: Vec<GoalInput>,
}

impl Goal {
    pub fn new(text: &str) -> Self {
        Self {
            revision: 1,
            inputs: vec![GoalInput {
                revision: 1,
                origin: InputOrigin::HumanMessage,
                text: text.into(),
            }],
        }
    }
    pub fn revise(&mut self, origin: InputOrigin, text: &str) {
        self.revision += 1;
        self.inputs.push(GoalInput {
            revision: self.revision,
            origin,
            text: text.into(),
        });
    }
    pub fn text(&self) -> String {
        self.inputs
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn preparation_scope(&self) -> Option<bool> {
        self.inputs.iter().rev().find_map(|input| {
            let text = input.text.trim().to_lowercase();
            let clauses = text.split(['，', '。', '；', ',', ';', '\n']);
            let mut scope = None;
            for clause in clauses {
                let clause = clause.trim();
                let denies_start = [
                    "不运行",
                    "不要运行",
                    "别运行",
                    "不启动",
                    "别启动",
                    "不要启动",
                    "不执行",
                    "别执行",
                    "不要执行",
                    "没让你运行",
                    "没让你启动",
                    "不需要运行",
                    "不用运行",
                    "先别跑",
                    "不用跑",
                    "不要跑",
                    "只配置",
                    "do not run",
                    "don't run",
                    "without running",
                    "configure only",
                ];
                if denies_start.iter().any(|phrase| clause.contains(phrase)) {
                    return Some(true);
                }
                let starts = [
                    "运行", "执行", "启动", "开跑", "run ", "execute ", "launch ",
                ];
                let explicit_start = [
                    "帮我运行",
                    "帮我执行",
                    "帮我启动",
                    "帮我跑",
                    "我要运行",
                    "请运行",
                    "直接运行",
                    "直接跑",
                    "现在运行",
                    "现在执行",
                    "现在启动",
                    "然后运行",
                    "并运行",
                    "并执行",
                    "好就运行",
                    "开始运行",
                    "现在开始",
                    "运行一下",
                    "跑一下",
                    "then run",
                    "and run",
                ];
                if explicit_start.iter().any(|phrase| clause.contains(phrase))
                    || starts.iter().any(|verb| clause.starts_with(verb))
                        && ![
                            "运行配置",
                            "运行参数",
                            "运行条件",
                            "执行方式",
                            "启动设置",
                            "启动参数",
                        ]
                        .iter()
                        .any(|phrase| clause.starts_with(phrase))
                {
                    scope = Some(false);
                    continue;
                }
                if scope.is_none()
                    && (clause.starts_with("配置")
                        || [
                            "帮我配",
                            "配个",
                            "配一下",
                            "先配",
                            "修改配置",
                            "保存配置",
                            "检查配置",
                            "设一下",
                            "设置参数",
                            "保存参数",
                            "configure",
                            "set up",
                            "save settings",
                        ]
                        .iter()
                        .any(|phrase| clause.contains(phrase)))
                {
                    scope = Some(true);
                }
            }
            scope
        })
    }
}

/// Transport success is an observation, not business verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceiptState {
    Observed,
    Accepted,
    Verified,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceReceipt {
    pub id: String,
    pub run_id: String,
    pub goal_revision: u64,
    pub call_id: String,
    pub tool: String,
    pub arguments_hash: String,
    pub effect: crate::extension::ToolEffect,
    pub state: ReceiptState,
    pub observed_at: String,
    pub evidence: Value,
}

pub fn receipt_state(value: &Value, effect: crate::extension::ToolEffect) -> ReceiptState {
    use super::operation::executor::{StepResult, launch_submitted, verification};
    if value["ok"] != true {
        return if value["outcome"] == "unknown" {
            ReceiptState::Unknown
        } else {
            ReceiptState::Failed
        };
    }
    let body = if value["value"]["includedIn"].is_string() {
        &value["value"]["result"]
    } else {
        &value["value"]
    };
    let status = verification(body);
    if status == Some(StepResult::Failed)
        || matches!(
            body["outcome"].as_str(),
            Some("verifiedFailed" | "failed" | "cancelled" | "interrupted")
        )
    {
        return ReceiptState::Failed;
    }
    if status == Some(StepResult::Unknown)
        || matches!(
            body["outcome"].as_str(),
            Some("unknown" | "submitting" | "running")
        )
    {
        return ReceiptState::Unknown;
    }
    if launch_submitted(body) {
        return ReceiptState::Accepted;
    }
    if body["outcome"] == "verifiedSucceeded"
        || effect == crate::extension::ToolEffect::LocalWrite && body["verified"] == true
        || status == Some(StepResult::Succeeded)
    {
        return ReceiptState::Verified;
    }
    if effect != crate::extension::ToolEffect::ReadOnly {
        return ReceiptState::Unknown;
    }
    ReceiptState::Observed
}

pub fn progress_value(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_str(),
                        "observedAt" | "elapsedMs" | "snapshotId" | "callId" | "requestId"
                    )
                })
                .map(|(key, value)| (key.clone(), progress_value(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(progress_value).collect()),
        other => other.clone(),
    }
}
