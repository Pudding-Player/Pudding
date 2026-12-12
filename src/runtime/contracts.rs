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

/// 仅排除已有等价只读观测的调用格式错误。保留原始失败、审批和所有业务回执。
pub(super) fn corrected_tool_input(
    attempt: &super::types::Attempt,
    records: &[EvidenceReceipt],
) -> bool {
    let request = &attempt.request;
    let failed = &attempt.evidence;
    let validation = &failed["validation"];
    let Some(key) = validation["readKey"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    if attempt.outcome != "notSubmitted"
        || attempt.job_id.is_some()
        || failed["submissionStatus"] != "notSubmitted"
        || failed["executed"] != false
        || validation["stage"] != "toolInput"
        || !request["stepId"].is_null()
        || !request["iterationKey"].is_null()
        || request["provider"].as_str().is_none_or(str::is_empty)
        || request["providerVersion"]
            .as_str()
            .is_none_or(str::is_empty)
    {
        return false;
    }
    let mut origins = records
        .iter()
        .enumerate()
        .filter(|(_, r)| r.call_id == attempt.call_id);
    let Some((index, origin)) = origins.next() else {
        return false;
    };
    if origins.next().is_some()
        || origin.run_id != attempt.run_id
        || request["goalRevision"] != origin.goal_revision
        || request["methodId"] != origin.tool.as_str()
        || origin.state != ReceiptState::Failed
        || origin.arguments_hash != super::types::hash(&request["arguments"])
        || origin.evidence["ok"] != false
        || origin.evidence["validationStage"] != "toolInput"
        || origin.evidence["submissionStatus"] != "notSubmitted"
        || origin.evidence["executed"] != false
    {
        return false;
    }
    records[index + 1..].iter().any(|r| {
        let proof = &r.evidence["readProof"];
        r.run_id == attempt.run_id
            && r.goal_revision == origin.goal_revision
            && r.effect == crate::extension::ToolEffect::ReadOnly
            && r.state == ReceiptState::Observed
            && r.evidence["ok"] == true
            && proof["provider"] == request["provider"]
            && proof["providerVersion"] == request["providerVersion"]
            && proof["key"] == key
    })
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

#[cfg(test)]
mod validation_tests {
    use super::*;
    use crate::{
        extension::ToolEffect,
        runtime::types::{Attempt, hash},
    };
    use serde_json::json;

    #[test]
    fn only_a_later_read_of_the_same_target_resolves_a_validation_error() {
        let attempt = Attempt {
            id: "a".into(),
            run_id: "r".into(),
            call_id: "bad".into(),
            instance_id: "scope".into(),
            request: json!({"provider":"source","providerVersion":"1","methodId":"invoke",
                            "arguments":{"target":1},"goalRevision":2}),
            request_hash: String::new(),
            job_id: None,
            outcome: "notSubmitted".into(),
            evidence: json!({"submissionStatus":"notSubmitted","executed":false,
                             "validation":{"stage":"toolInput","readKey":"x"}}),
        };
        let bad = EvidenceReceipt {
            id: "1".into(),
            run_id: "r".into(),
            goal_revision: 2,
            call_id: "bad".into(),
            tool: "invoke".into(),
            arguments_hash: hash(&attempt.request["arguments"]),
            effect: ToolEffect::ExternalWrite,
            state: ReceiptState::Failed,
            observed_at: String::new(),
            evidence: json!({"ok":false,"submissionStatus":"notSubmitted","executed":false,
                            "validationStage":"toolInput"}),
        };
        let read = EvidenceReceipt {
            id: "2".into(),
            call_id: "read".into(),
            tool: "inspect".into(),
            effect: ToolEffect::ReadOnly,
            state: ReceiptState::Observed,
            evidence: json!({"ok":true,"readProof":{"provider":"source","providerVersion":"1","key":"x"}}),
            ..bad.clone()
        };
        let mut receipts = [bad, read];
        assert!(corrected_tool_input(&attempt, &receipts));
        assert!(!corrected_tool_input(&attempt, &receipts[..1]));
        receipts.reverse();
        assert!(!corrected_tool_input(&attempt, &receipts));
        receipts.reverse();
        for field in ["provider", "providerVersion", "key"] {
            let mut changed = receipts.clone();
            changed[1].evidence["readProof"][field] = json!("other");
            assert!(!corrected_tool_input(&attempt, &changed));
        }
        let mut rejected = attempt.clone();
        rejected.evidence =
            json!({"submissionStatus":"notSubmitted","executed":false,"error":"409"});
        assert!(!corrected_tool_input(&rejected, &receipts));
        let mut pending = attempt.clone();
        pending.job_id = Some("accepted".into());
        assert!(!corrected_tool_input(&pending, &receipts));
        receipts[1].state = ReceiptState::Unknown;
        assert!(!corrected_tool_input(&attempt, &receipts));
        receipts[1].state = ReceiptState::Observed;
        receipts[1].goal_revision += 1;
        assert!(!corrected_tool_input(&attempt, &receipts));
    }
}
