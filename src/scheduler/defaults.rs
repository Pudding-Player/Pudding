use super::{Scheduler, model::*};
use crate::{
    Error, Result,
    extension::{ToolDefinition, ToolEffect},
    runtime::operation::{
        shortcuts::ShortcutCall,
        task::{TaskNode, ToolNode, WorkflowRevision},
    },
};
use serde_json::Value;
use std::collections::HashMap;

/// 默认动作登记与插件声明共用的准入条件。
fn default_action_valid(provider: &str, tool: &str, arguments: &Value) -> bool {
    !provider.is_empty()
        && !tool.is_empty()
        && !tool.starts_with("scheduler.")
        && arguments.is_object()
}

impl Scheduler {
    /// 供可信应用代码登记单项动作；插件清单的声明走 `sync_default_actions`。
    pub fn register_default_action(
        &self,
        provider: &str,
        action: DefaultAction,
        tool: &str,
        arguments: Value,
    ) -> Result<()> {
        if !default_action_valid(provider, tool, &arguments) {
            return Err(Error::Config("默认动作登记无效".into()));
        }
        self.default_actions.lock().unwrap().insert(
            (provider.into(), action),
            ShortcutCall {
                tool: tool.into(),
                arguments,
            },
        );
        Ok(())
    }

    /// 用当前已启用插件的声明整体替换默认动作映射，停用或换版本后不留下旧声明。
    /// 不符合条件的单项跳过；工具是否已加载、是否属于该软件、契约与无人值守准入
    /// 仍由 `default_workflow` 在执行前检查。
    pub fn sync_default_actions<'a>(
        &self,
        declared: impl IntoIterator<Item = (&'a str, &'a HashMap<DefaultAction, ShortcutCall>)>,
    ) {
        let mut next = HashMap::new();
        for (provider, actions) in declared {
            for (action, call) in actions {
                if default_action_valid(provider, &call.tool, &call.arguments) {
                    next.insert((provider.to_owned(), *action), call.clone());
                }
            }
        }
        *self.default_actions.lock().unwrap() = next;
    }

    /// 执行前把收尾动作解析成具体命令：按当前登记的操作识别前一个任务所属的软件，
    /// 再用该软件插件启用的声明。识别不出软件、没有声明或不符合无人值守准入都不执行。
    pub(super) fn default_workflow(
        &self,
        source: &WorkflowRevision,
        action: DefaultAction,
        definitions: &[ToolDefinition],
    ) -> Result<WorkflowRevision> {
        let mut providers = std::collections::HashSet::new();
        for node in &source.nodes {
            // 固定时长等待不调用操作，软件只按实际动作识别。
            let TaskNode::Tool(node) = node else {
                continue;
            };
            let tool = definitions
                .iter()
                .find(|tool| Some(tool.name.as_str()) == node.tool.as_deref())
                .ok_or_else(|| Error::Conflict("前一个任务的工具已不可用".into()))?;
            if node.execution.as_deref().unwrap_or(&tool.execution).effect != ToolEffect::ReadOnly {
                providers.insert(
                    crate::extension::providers::provider_of_tool(&tool.name, &tool.source)
                        .ok_or_else(|| Error::Config("无法识别前一个任务所属的软件".into()))?,
                );
            }
        }
        if providers.len() != 1 {
            return Err(Error::Config(
                "前一个任务涉及多个软件或没有可识别的软件，无法执行关闭动作".into(),
            ));
        }
        let provider = providers.into_iter().next().unwrap();
        let call = self
            .default_actions
            .lock()
            .unwrap()
            .get(&(provider.clone(), action))
            .cloned()
            .ok_or_else(|| {
                Error::Config(format!("前一个任务所属软件尚未支持{}", action.title()))
            })?;
        let tool = definitions
            .iter()
            .find(|tool| tool.name == call.tool)
            .ok_or_else(|| Error::Conflict(format!("{}接口尚未启用", action.title())))?;
        if crate::extension::providers::provider_of_tool(&tool.name, &tool.source).as_deref()
            != Some(&provider)
        {
            return Err(Error::Config("关闭接口不属于前一个任务的软件".into()));
        }
        super::service::admits_unattended(&call.tool, tool)?;
        if !crate::extension::validate(&call.arguments, &tool.input_schema, "$").is_empty() {
            return Err(Error::Config("关闭接口的参数契约已变化".into()));
        }
        let mut workflow = source.clone();
        workflow.name = action.title().into();
        workflow.shortcut = None;
        workflow.limits.max_seconds = DEFAULT_ACTION_SECONDS;
        let mut execution = tool.execution.clone();
        execution.model_usage = crate::extension::ModelUsage::None;
        workflow.nodes = vec![TaskNode::Tool(ToolNode {
            id: "close".into(),
            title: action.title().into(),
            tool: Some(call.tool),
            arguments: call.arguments,
            execution: Some(Box::new(execution)),
            capability_id: None,
            provider_version: tool.provider_version.clone(),
            resource_versions: vec![],
            on_failure: Default::default(),
            on_unverified: Default::default(),
        })];
        Ok(workflow)
    }
}
