//! A shortcut stores concrete calls in execution order, without a model at run time.
use super::task::{FailurePolicy, MAX_WAIT_SECONDS, TaskNode, ToolCatalog, ToolNode, WaitNode};
use crate::{
    error::{Error, Result},
    extension::ToolEffect,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutCall {
    pub tool: String,
    pub arguments: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ShortcutCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<ShortcutStep>,
    #[serde(default)]
    pub prepare: Vec<ShortcutCall>,
    #[serde(default)]
    pub target_name: String,
    #[serde(default)]
    pub application_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutStep {
    pub title: String,
    #[serde(default)]
    pub prepare: Vec<ShortcutCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ShortcutCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_seconds: Option<u64>,
}

pub fn schema() -> Value {
    let call = json!({"type":"object","properties":{"tool":{"type":"string","minLength":1,"description":"当前 Agent 工具目录中的 canonical 名称；不是应用接口标识、SDK 别名或显示名称。"},"arguments":{"type":"object","description":"该工具的完整参数对象，保留外层封装与应用接口参数的层级。"}},"required":["tool","arguments"],"additionalProperties":false});
    json!({"type":"object","properties":{
        "id":{"type":"string"},"name":{"type":"string","minLength":1},"description":{"type":"string"},
        "binding":{"type":"object","properties":{"action":call,"steps":{"type":"array","minItems":1,"items":{"type":"object","properties":{"title":{"type":"string","minLength":1},"prepare":{"type":"array","items":call,"maxItems":4},"action":call,"waitSeconds":{"type":"integer","minimum":1,"maximum":MAX_WAIT_SECONDS,"description":"固定等待秒数；与 action 二选一，等待结束再执行后续步骤，可取消。"}},"required":["title"],"oneOf":[{"required":["action"],"not":{"required":["waitSeconds"]}},{"required":["waitSeconds"],"not":{"required":["action"]},"properties":{"prepare":{"maxItems":0}}}],"additionalProperties":false}},"prepare":{"type":"array","items":call,"maxItems":4},"targetName":{"type":"string"},"applicationName":{"type":"string"}},"required":["targetName","applicationName"],"oneOf":[{"required":["action"],"not":{"required":["steps"]}},{"required":["steps"],"not":{"required":["action"]}}],"additionalProperties":false}
    },"required":["name","binding"],"additionalProperties":false})
}
pub fn schema_for_tools(names: impl IntoIterator<Item = String>) -> Value {
    let mut names = names
        .into_iter()
        .filter(|name| {
            !matches!(
                name.as_str(),
                "shortcut.save" | "task.save" | "task.schema" | "user.ask"
            )
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    let mut value = schema();
    for pointer in [
        "/properties/binding/properties/action/properties/tool",
        "/properties/binding/properties/prepare/items/properties/tool",
        "/properties/binding/properties/steps/items/properties/action/properties/tool",
        "/properties/binding/properties/steps/items/properties/prepare/items/properties/tool",
    ] {
        value.pointer_mut(pointer).unwrap()["enum"] = json!(names);
    }
    value
}

fn missing_tool(tool: &str) -> Error {
    Error::Config(format!(
        "入口绑定工具未登记：{tool}。请从当前工具目录选择 canonical 工具名，应用接口标识放在该工具的参数中。尚未保存，也未执行目标。"
    ))
}

fn transient(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, value)| {
            matches!(
                key.as_str(),
                "jobId" | "requestId" | "contextId" | "objectId" | "attemptId"
            ) || transient(value)
        }),
        Value::Array(items) => items.iter().any(transient),
        _ => false,
    }
}
pub fn nodes(binding: &ShortcutBinding, catalog: &ToolCatalog) -> Result<Vec<TaskNode>> {
    if binding.action.is_some() == !binding.steps.is_empty() {
        return Err(Error::Config(
            "快捷任务需要一个运行动作或一组按顺序执行的步骤".into(),
        ));
    }
    let mut nodes = vec![];
    preparation(&mut nodes, "prepare", &binding.prepare, catalog)?;
    if let Some(action) = &binding.action {
        action_node(
            &mut nodes,
            "launch".into(),
            &binding.target_name,
            action,
            catalog,
        )?;
    }
    for (at, step) in binding.steps.iter().enumerate() {
        if step.title.trim().is_empty() {
            return Err(Error::Config("请指定每个步骤的名称".into()));
        }
        if let Some(seconds) = step.wait_seconds {
            if step.action.is_some()
                || !step.prepare.is_empty()
                || !(1..=MAX_WAIT_SECONDS).contains(&seconds)
            {
                return Err(Error::Config(format!(
                    "等待步骤只接受 1–{MAX_WAIT_SECONDS} 秒，不能同时包含工具调用"
                )));
            }
            nodes.push(TaskNode::Wait(WaitNode {
                id: format!("step-{at}"),
                title: step.title.clone(),
                seconds: Some(seconds),
                until: None,
                probe: None,
                check_seconds: seconds.min(5),
                timeout_seconds: None,
            }));
            continue;
        }
        let action = step
            .action
            .as_ref()
            .ok_or_else(|| Error::Config("步骤需要工具调用或等待时长".into()))?;
        preparation(
            &mut nodes,
            &format!("step-{at}-prepare"),
            &step.prepare,
            catalog,
        )?;
        action_node(
            &mut nodes,
            format!("step-{at}"),
            &step.title,
            action,
            catalog,
        )?;
    }
    Ok(nodes)
}

fn preparation(
    nodes: &mut Vec<TaskNode>,
    prefix: &str,
    calls: &[ShortcutCall],
    catalog: &ToolCatalog,
) -> Result<()> {
    if calls.len() > 4 {
        return Err(Error::Config("每个步骤最多附加四个只读准备调用".into()));
    }
    for (at, call) in calls.iter().enumerate() {
        let contract = catalog
            .get(&call.tool)
            .ok_or_else(|| missing_tool(&call.tool))?;
        if contract.execution.effect != ToolEffect::ReadOnly
            || !call.arguments.is_object()
            || transient(&call.arguments)
        {
            return Err(Error::Config(
                "快捷任务的准备阶段只能读取和核对当前目标".into(),
            ));
        }
        validate_against_schema(&call.tool, &call.arguments, &contract.input_schema)?;
        nodes.push(tool_node(format!("{prefix}-{at}"), "检查运行条件", call));
    }
    Ok(())
}

fn action_node(
    nodes: &mut Vec<TaskNode>,
    id: String,
    title: &str,
    call: &ShortcutCall,
    catalog: &ToolCatalog,
) -> Result<()> {
    if !call.arguments.is_object() || transient(&call.arguments) {
        return Err(Error::Config(
            "快捷任务需要稳定目标参数，不能保存旧运行的临时标识".into(),
        ));
    }
    if matches!(
        call.tool.as_str(),
        "shortcut.save" | "task.save" | "task.schema" | "user.ask"
    ) {
        return Err(Error::Config("不能把保存入口或交互问答作为运行动作".into()));
    }
    let contract = catalog
        .get(&call.tool)
        .ok_or_else(|| missing_tool(&call.tool))?;
    // 保存时按目录登记的 input_schema 校验参数；缺必填字段、含契约外的键
    // 或内层参数不合规在此拒绝。
    validate_against_schema(&call.tool, &call.arguments, &contract.input_schema)?;
    nodes.push(tool_node(id, title, call));
    Ok(())
}
/// 与运行时工具调用同一实现的外层参数校验；错误信息带工具名便于定位。
fn validate_against_schema(tool: &str, arguments: &Value, schema: &Value) -> Result<()> {
    let errors = crate::extension::validate(arguments, schema, "$");
    if errors.is_empty() {
        return Ok(());
    }
    let first = errors[0]["message"].as_str().unwrap_or("参数不符合契约");
    let path = errors[0]["path"].as_str().unwrap_or("$");
    Err(Error::Config(format!(
        "入口绑定 {tool} 的参数不符合契约（{path}）：{first}；请按契约层次填写，编辑已有入口只改内层参数"
    )))
}

fn tool_node(id: String, title: &str, call: &ShortcutCall) -> TaskNode {
    TaskNode::Tool(ToolNode {
        id,
        title: title.into(),
        tool: Some(call.tool.clone()),
        capability_id: None,
        arguments: call.arguments.clone(),
        execution: None,
        provider_version: None,
        resource_versions: vec![],
        on_failure: FailurePolicy::default(),
        on_unverified: FailurePolicy::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extension::ToolExecution;
    use crate::runtime::operation::task::ToolContract;
    #[test]
    fn fixed_wait_steps_are_composable_and_reject_ambiguous_or_invalid_steps() {
        let mut catalog = ToolCatalog::new();
        read_only_catalog(&mut catalog, &["plugin.run"]);
        let step = json!({"title":"等待十秒","waitSeconds":10});
        let input = |step: Value| json!({"name":"顺序任务","binding":{"applicationName":"App","targetName":"有序任务","steps":[{"title":"前一项","action":{"tool":"plugin.run","arguments":{}}},step,{"title":"后一项","action":{"tool":"plugin.run","arguments":{}}}]}});
        let value = input(step.clone());
        assert!(crate::extension::validate(&value, &schema(), "$").is_empty());
        let binding: ShortcutBinding = serde_json::from_value(value["binding"].clone()).unwrap();
        let compiled = nodes(&binding, &catalog).unwrap();
        assert!(matches!(&compiled[0], TaskNode::Tool(_)));
        assert!(matches!(&compiled[1],TaskNode::Wait(wait) if wait.seconds == Some(10)));
        assert!(matches!(&compiled[2], TaskNode::Tool(_)));
        for step in [
            json!({"title":"缺少动作"}),
            json!({"title":"零秒","waitSeconds":0}),
            json!({"title":"过长","waitSeconds":86401}),
            json!({"title":"混用","waitSeconds":10,"action":{"tool":"plugin.run","arguments":{}}}),
            json!({"title":"准备混用","waitSeconds":10,"prepare":[{"tool":"plugin.run","arguments":{}}]}),
        ] {
            let value = input(step);
            assert!(!crate::extension::validate(&value, &schema(), "$").is_empty());
            let binding: ShortcutBinding =
                serde_json::from_value(value["binding"].clone()).unwrap();
            assert!(nodes(&binding, &catalog).is_err());
        }
    }
    #[test]
    fn binding_rejects_write_preparation_and_old_job_identity() {
        let mut catalog = ToolCatalog::new();
        catalog.insert(
            "plugin.run",
            ToolContract {
                execution: ToolExecution::default(),
                provider_version: None,
                input_schema: json!({"type":"object"}),
            },
        );
        let mut binding = ShortcutBinding {
            action: Some(ShortcutCall {
                tool: "plugin.run".into(),
                arguments: json!({"name":"named target"}),
            }),
            steps: vec![],
            prepare: vec![],
            target_name: "named target".into(),
            application_name: "Other tool".into(),
        };
        assert_eq!(nodes(&binding, &catalog).unwrap().len(), 1);
        binding.prepare.push(binding.action.clone().unwrap());
        assert!(nodes(&binding, &catalog).is_err());
        binding.prepare.clear();
        binding.action.as_mut().unwrap().arguments = json!({"jobId":"old-job"});
        assert!(nodes(&binding, &catalog).is_err());
    }

    fn read_only_catalog(catalog: &mut ToolCatalog, names: &[&str]) {
        for name in names {
            catalog.insert(
                name,
                ToolContract {
                    execution: ToolExecution {
                        effect: ToolEffect::ReadOnly,
                        ..ToolExecution::default()
                    },
                    provider_version: None,
                    input_schema: json!({"type":"object"}),
                },
            );
        }
    }

    fn call(tool: &str) -> ShortcutCall {
        ShortcutCall {
            tool: tool.into(),
            arguments: json!({"name":"named target"}),
        }
    }

    /// 按目录登记的明确契约校验：扁平化或缺失分层的参数在保存时必须被拒，
    /// 合法的单个／多个目标绑定保持通过。
    #[test]
    fn bindings_validate_against_catalog_schemas() {
        let mut catalog = ToolCatalog::new();
        catalog.insert(
            "plugin.invoke",
            ToolContract {
                execution: ToolExecution::default(),
                provider_version: None,
                input_schema: json!({
                    "type":"object",
                    "required":["methodId","arguments"],
                    "properties":{
                        "methodId":{"type":"string"},
                        "arguments":{"type":"object"}
                    },
                    "additionalProperties":false
                }),
            },
        );
        catalog.insert(
            "plugin.describe",
            ToolContract {
                execution: ToolExecution {
                    effect: ToolEffect::ReadOnly,
                    ..ToolExecution::default()
                },
                provider_version: None,
                input_schema: json!({
                    "type":"object",
                    "required":["methodId"],
                    "properties":{"methodId":{"type":"string"}},
                    "additionalProperties":false
                }),
            },
        );
        let base = |action_arguments: Value| ShortcutBinding {
            action: Some(ShortcutCall {
                tool: "plugin.invoke".into(),
                arguments: action_arguments,
            }),
            steps: vec![],
            prepare: vec![ShortcutCall {
                tool: "plugin.describe".into(),
                arguments: json!({"methodId":"fixture.run_items"}),
            }],
            target_name: "已有目标".into(),
            application_name: "Fixture".into(),
        };
        // 正例：单个与多个目标都按契约分层。
        let single = base(json!({
            "methodId":"fixture.run_item",
            "arguments":{"name":"已有目标","waitForCompletion":false}
        }));
        assert!(nodes(&single, &catalog).is_ok(), "单目标分层绑定应通过");
        let multi = base(json!({
            "methodId":"fixture.run_items",
            "arguments":{"names":["已有目标","另一目标"],"closeAfter":true,"waitForCompletion":false}
        }));
        assert!(nodes(&multi, &catalog).is_ok(), "多目标分层绑定应通过");
        // 负例：扁平化参数（丢失 methodId 与内层 arguments）。
        let flat = base(json!({"name":"已有目标","waitForCompletion":false}));
        assert!(nodes(&flat, &catalog).is_err(), "扁平参数必须被拒");
        // 负例：缺 methodId。
        let missing_method = base(json!({"arguments":{"name":"已有目标"}}));
        assert!(
            nodes(&missing_method, &catalog).is_err(),
            "缺 methodId 必须被拒"
        );
        // 负例：缺内层 arguments。
        let missing_inner = base(json!({"methodId":"fixture.run_item"}));
        assert!(
            nodes(&missing_inner, &catalog).is_err(),
            "缺内层 arguments 必须被拒"
        );
        // 负例：methodId 放错到内层。
        let misplaced = base(json!({"arguments":{"methodId":"fixture.run_item"}}));
        assert!(nodes(&misplaced, &catalog).is_err(), "错层必须被拒");
    }

    #[test]
    fn public_schema_rejects_method_ids_at_every_tool_position() {
        let schema = schema_for_tools(
            [
                "plugin.invoke",
                "plugin.describe",
                "shortcut.save",
                "user.ask",
            ]
            .map(str::to_owned),
        );
        let call = json!({"tool":"plugin.invoke","arguments":{"methodId":"app.run","arguments":{"name":"existing"}}});
        let base = json!({"name":"entry","binding":{"applicationName":"App","targetName":"existing","action":call}});
        assert!(crate::extension::validate(&base, &schema, "$").is_empty());
        for location in ["action", "prepare", "stepAction", "stepPrepare"] {
            let invalid = json!({"tool":"app.run","arguments":{"name":"existing"}});
            let mut value = base.clone();
            match location {
                "action" => value["binding"]["action"] = invalid,
                "prepare" => value["binding"]["prepare"] = json!([invalid]),
                _ => {
                    value["binding"].as_object_mut().unwrap().remove("action");
                    value["binding"]["steps"] = if location == "stepAction" {
                        json!([{"title":"run","action":invalid}])
                    } else {
                        json!([{"title":"run","prepare":[invalid],"action":call}])
                    };
                }
            }
            assert!(
                !crate::extension::validate(&value, &schema, "$").is_empty(),
                "{location}"
            );
        }
        let binding: ShortcutBinding = serde_json::from_value(json!({"applicationName":"App","targetName":"existing","action":{"tool":"app.run","arguments":{}}})).unwrap();
        let error = nodes(&binding, &ToolCatalog::new())
            .unwrap_err()
            .to_string();
        assert!(error.contains("app.run") && error.contains("未登记"));
        assert!(!error.contains("当前不可用"));
    }

    #[test]
    fn binding_requires_exactly_one_of_action_or_steps() {
        let mut catalog = ToolCatalog::new();
        read_only_catalog(&mut catalog, &["plugin.read", "plugin.run"]);
        let base = |action: Option<ShortcutCall>, steps: Vec<ShortcutStep>| ShortcutBinding {
            action,
            steps,
            prepare: vec![],
            target_name: "named target".into(),
            application_name: "Other tool".into(),
        };
        let mut binding = base(
            Some(call("plugin.run")),
            vec![ShortcutStep {
                title: "第二段".into(),
                prepare: vec![],
                action: Some(call("plugin.run")),
                wait_seconds: None,
            }],
        );
        // 动作与步骤混用拒绝。
        assert!(nodes(&binding, &catalog).is_err());
        binding.action = None;
        // 多步保序：每步 prepare 在该步 action 之前，步骤按数组顺序。
        binding.steps = vec![
            ShortcutStep {
                title: "第一段".into(),
                prepare: vec![call("plugin.read")],
                action: Some(call("plugin.run")),
                wait_seconds: None,
            },
            ShortcutStep {
                title: "第二段".into(),
                prepare: vec![call("plugin.read")],
                action: Some(call("plugin.run")),
                wait_seconds: None,
            },
            ShortcutStep {
                title: "第三段".into(),
                prepare: vec![],
                action: Some(call("plugin.run")),
                wait_seconds: None,
            },
        ];
        let compiled = nodes(&binding, &catalog).unwrap();
        let ids: Vec<&str> = compiled
            .iter()
            .map(|node| match node {
                TaskNode::Tool(tool) => tool.id.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                "step-0-prepare-0",
                "step-0",
                "step-1-prepare-0",
                "step-1",
                "step-2"
            ]
        );
        // 两者都缺拒绝。
        let binding = base(None, vec![]);
        assert!(nodes(&binding, &catalog).is_err());
    }
}
