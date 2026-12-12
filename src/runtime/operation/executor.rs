//! 确定性执行器：只解释通过验证的修订。
//!
//! 全程不调用语言模型；结果文案来自模板与结构化结果。恢复按已落库的尝试记录
//! 进行：核验成功的步骤复用证据，未确认的步骤保留锁并转入待核对。

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    error::{Error, Result},
    model::ToolCall,
    runtime::{
        Supervisor,
        policy::RuntimeConfig,
        types::{Run, RunState, unix_now},
    },
};

use super::task::{
    FailurePolicy, ForEachNode, RepeatNode, Scope, TaskNode, ToolNode, Truth, WaitNode,
    WorkflowRevision, render_template, resolve_arguments,
};

/// 单个步骤的执行结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepResult {
    Succeeded,
    Failed,
    Skipped,
    Unknown,
}

impl StepResult {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "verifiedSucceeded",
            Self::Failed => "verifiedFailed",
            Self::Skipped => "skipped",
            Self::Unknown => "unknown",
        }
    }
    /// 落库的尝试结果转为步骤结果；未确认的结果归为 unknown。
    fn from_attempt(outcome: &str) -> Self {
        match outcome {
            "verifiedSucceeded" => Self::Succeeded,
            "skipped" => Self::Skipped,
            "unknown" | "running" | "submitting" | "prepared" | "completed" => Self::Unknown,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone)]
struct NodeReport {
    result: StepResult,
    detail: String,
    /// 该步骤是 launch 交接（目标软件后台继续执行）还是同步完成。
    submitted: bool,
}

/// 运行期记账：调用次数、循环展开与期限，上限来自修订自带的 limits。
struct Budget {
    attempts: u32,
    expansions: u32,
    deadline: i64,
    max_attempts: u32,
    max_expansions: u32,
}

impl Budget {
    fn spend_attempt(&mut self) -> Result<()> {
        if self.attempts >= self.max_attempts {
            return Err(Error::Conflict("工具调用次数已达任务上限".into()));
        }
        self.attempts += 1;
        Ok(())
    }
    fn spend_expansion(&mut self, count: u32) -> Result<()> {
        if self.expansions.saturating_add(count) > self.max_expansions {
            return Err(Error::Conflict("循环展开次数已达任务上限".into()));
        }
        self.expansions += count;
        Ok(())
    }
    fn check_time(&self, run: &Run) -> Result<()> {
        // 修订声明的上限独立生效。运行的空闲期限会在每次有效等待后顺延。
        if unix_now() > self.deadline.min(run.deadline) {
            return Err(Error::Conflict("任务超过时限".into()));
        }
        Ok(())
    }
}

pub struct TaskExecutor<'a> {
    supervisor: &'a Supervisor,
    policy: &'a RuntimeConfig,
    cancel: &'a CancellationToken,
    revision: &'a WorkflowRevision,
    run: &'a mut Run,
    reports: Vec<NodeReport>,
    scope: Scope,
    exposed: HashSet<String>,
    budget: Budget,
    /// 循环作用域键，逐层拼接；重启后同键命中已落库的尝试。
    loop_key: String,
}

impl<'a> TaskExecutor<'a> {
    pub fn new(
        supervisor: &'a Supervisor,
        policy: &'a RuntimeConfig,
        cancel: &'a CancellationToken,
        revision: &'a WorkflowRevision,
        run: &'a mut Run,
    ) -> Self {
        let deadline = unix_now().saturating_add(revision.limits.max_seconds);
        let exposed = if matches!(
            run.source,
            crate::runtime::types::RunSource::BoundWorkflow { .. }
        ) {
            super::task_store::tool_names(&revision.nodes)
                .into_iter()
                .collect()
        } else {
            HashSet::new()
        };
        Self {
            supervisor,
            policy,
            cancel,
            revision,
            run,
            reports: Vec::new(),
            scope: Scope::default(),
            exposed,
            budget: Budget {
                attempts: 0,
                expansions: 0,
                deadline,
                max_attempts: revision.limits.max_tool_attempts,
                max_expansions: revision.limits.max_loop_expansions,
            },
            loop_key: String::new(),
        }
    }

    /// 预检：检查依赖与契约版本，不做任何外部写入。
    pub async fn preflight(&self) -> Result<()> {
        let definitions = if matches!(
            self.run.source,
            crate::runtime::types::RunSource::BoundWorkflow { .. }
        ) {
            self.supervisor.execution_tool_definitions()
        } else {
            self.supervisor.tool_definitions()
        };
        let mut missing: Vec<String> = Vec::new();
        for node in flatten(&self.revision.nodes) {
            let tool = match node {
                TaskNode::Tool(tool) => tool,
                TaskNode::Wait(wait) => match &wait.probe {
                    Some(probe) => probe,
                    None => continue,
                },
                _ => continue,
            };
            let Some(name) = tool.tool.as_deref() else {
                return Err(Error::Conflict(format!(
                    "步骤「{}」没有绑定工具",
                    tool.title
                )));
            };
            let Some(definition) = definitions.iter().find(|entry| entry.name == name) else {
                if !missing.iter().any(|entry| entry == name) {
                    missing.push(name.to_owned());
                }
                continue;
            };
            if let (Some(bound), Some(current)) =
                (&tool.provider_version, &definition.provider_version)
                && bound != current
            {
                return Err(Error::Conflict(format!(
                    "步骤「{}」依赖的工具契约已变化，需要重新验证任务",
                    tool.title
                )));
            }
            if let Some(execution) = &tool.execution
                && execution.effect != definition.execution.effect
            {
                return Err(Error::Conflict(format!(
                    "步骤「{}」记录的执行效果与当前工具不一致",
                    tool.title
                )));
            }
        }
        if !missing.is_empty() {
            return Err(Error::Conflict(
                crate::extension::providers::missing_plugin_issue(
                    &missing,
                    &self.supervisor.introduced_providers(),
                ),
            ));
        }
        Ok(())
    }

    pub async fn run(&mut self) -> Result<RunState> {
        let nodes = self.revision.nodes.clone();
        let mut stopped: Option<String> = None;
        self.walk(&nodes, &mut stopped).await?;
        if self.revision.shortcut.is_some() {
            let (state, error, result) = shortcut_outcome(
                &self.reports,
                self.revision.nodes.len(),
                &self.revision.name,
            );
            self.run.error = error;
            self.run.result = Some(result);
            return Ok(state);
        }
        let tally = |result: StepResult| {
            self.reports
                .iter()
                .filter(|report| report.result == result)
                .count()
        };
        let (failed, unknown, succeeded, skipped) = (
            tally(StepResult::Failed),
            tally(StepResult::Unknown),
            tally(StepResult::Succeeded),
            tally(StepResult::Skipped),
        );
        self.run.result = Some(summary(&self.reports, succeeded, failed, skipped, unknown));
        Ok(if unknown > 0 {
            RunState::NeedsReview
        } else if failed > 0 && succeeded > 0 {
            RunState::Partial
        } else if failed > 0 && succeeded == 0 {
            RunState::Failed
        } else {
            RunState::Succeeded
        })
    }

    async fn walk(&mut self, nodes: &[TaskNode], stopped: &mut Option<String>) -> Result<()> {
        for node in nodes {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if stopped.is_some() {
                // 前一步未达要求，后续步骤跳过并记账。
                self.report(
                    node.id(),
                    node.title(),
                    StepResult::Skipped,
                    "前面的步骤没有达到要求".into(),
                )?;
                continue;
            }
            self.budget.check_time(self.run)?;
            match self.execute(node).await {
                Ok(()) => {
                    if self.revision.shortcut.is_some()
                        && self
                            .reports
                            .last()
                            .is_some_and(|report| report.result != StepResult::Succeeded)
                    {
                        *stopped = Some(node.id().to_owned());
                    }
                }
                Err(error @ Error::Cancelled) => return Err(error),
                Err(error @ Error::ExecutionUnconfirmed(_)) => {
                    self.report(
                        node.id(),
                        node.title(),
                        StepResult::Unknown,
                        error.user_message(),
                    )?;
                    *stopped = Some(node.id().to_owned());
                }
                Err(error) => {
                    let message = error.user_message();
                    self.fail(node.id(), message.clone())?;
                    self.report(node.id(), node.title(), StepResult::Failed, message)?;
                    match failure_of(node) {
                        // 独立分支继续执行。
                        FailurePolicy::ContinueIndependent => continue,
                        FailurePolicy::Compensate {
                            tool: Some(tool), ..
                        } if !tool.trim().is_empty() => {
                            self.compensate(&tool).await?;
                            *stopped = Some(node.id().to_owned());
                        }
                        _ => *stopped = Some(node.id().to_owned()),
                    }
                }
            }
        }
        Ok(())
    }

    async fn execute(&mut self, node: &TaskNode) -> Result<()> {
        self.supervisor.journal.emit(
            self.run,
            "step.started",
            json!({"id":node.id(),"title":node.title(),"kind":node.kind_label()}),
        )?;
        match node {
            TaskNode::Tool(tool) => self.tool(tool).await,
            TaskNode::Sequence(sequence) => {
                let mut stopped = None;
                Box::pin(self.walk(&sequence.nodes, &mut stopped)).await
            }
            TaskNode::Condition(condition) => {
                let truth = condition.condition.evaluate(&self.scope);
                let branch = match truth {
                    Truth::True => &condition.then,
                    Truth::False => &condition.otherwise,
                    Truth::Unknown => &condition.unknown,
                };
                let label = match truth {
                    Truth::True => "条件成立",
                    Truth::False => "条件不成立",
                    Truth::Unknown => "缺少字段，按未确定分支处理",
                };
                self.report(node.id(), node.title(), StepResult::Succeeded, label.into())?;
                let mut stopped = None;
                Box::pin(self.walk(branch, &mut stopped)).await
            }
            TaskNode::ForEach(each) => self.for_each(each).await,
            TaskNode::Repeat(repeat) => self.repeat(repeat).await,
            TaskNode::Wait(wait) => self.wait(wait).await,
            TaskNode::Result(result) => {
                let (rendered, missing) = render_template(&result.template, &self.scope);
                let values = result
                    .outputs
                    .iter()
                    .filter_map(|reference| reference.resolve(&self.scope))
                    .collect::<Vec<_>>();
                let mut output = json!({"text":rendered,"values":values});
                if !missing.is_empty() {
                    output["missing"] = json!(missing);
                }
                self.scope.record(node.id(), output);
                self.report(
                    node.id(),
                    node.title(),
                    StepResult::Succeeded,
                    format!("结果：{rendered}"),
                )
            }
        }
    }

    async fn tool(&mut self, node: &ToolNode) -> Result<()> {
        let name = node
            .tool
            .clone()
            .ok_or_else(|| Error::Conflict("步骤没有绑定工具".into()))?;
        let arguments = match resolve_arguments(&node.arguments, &self.scope) {
            Ok(arguments) => arguments,
            Err(missing) => {
                return Err(Error::Conflict(format!("步骤「{}」{missing}", node.title)));
            }
        };
        let key = self.loop_key.clone();
        if let Some(previous) = self.replay(&node.id, &key)? {
            let result = StepResult::from_attempt(&previous.outcome);
            let output = previous.evidence;
            if result == StepResult::Succeeded {
                let submitted = launch_submitted(&output);
                self.scope.record(&node.id, output);
                return self.push_report(
                    &node.id,
                    &node.title,
                    StepResult::Succeeded,
                    "使用本次运行已核验的结果".into(),
                    submitted,
                );
            }
            // 已有未成功的尝试：不再重放。
            return Err(match result {
                StepResult::Unknown => {
                    Error::ExecutionUnconfirmed("上一次执行的结果还没确认，暂未重复运行。".into())
                }
                _ => Error::Conflict("该步骤先前未成功".into()),
            });
        }
        let attempts = match &node.on_failure {
            FailurePolicy::BoundedRetry { max_attempts, .. } => (*max_attempts).max(1),
            _ => 1,
        };
        let mut last: Option<Error> = None;
        for attempt in 1..=attempts {
            self.budget.spend_attempt()?;
            match self
                .invoke(&node.id, &name, arguments.clone(), &key, attempt)
                .await
            {
                Ok(output) => {
                    let result = verification_of(&output);
                    // launch 交接只代表目标软件接了计划：卡片写「已安排运行」，
                    // 不当同步完成；其余步骤按各自核验结论表述。
                    let submitted = result == StepResult::Succeeded && launch_submitted(&output);
                    let detail = if submitted {
                        format!("已安排运行「{}」", node.title)
                    } else {
                        verification_detail(result, &output)
                    };
                    self.scope.record(&node.id, output);
                    return if submitted {
                        self.report_submitted(&node.id, &node.title, result, detail)
                    } else {
                        self.report(&node.id, &node.title, result, detail)
                    };
                }
                Err(error @ Error::Cancelled) => return Err(error),
                // 外部影响未知：不换请求键重做，也不释放锁。
                Err(error) if is_unconfirmed(&error) => return Err(error),
                Err(error) => {
                    last = Some(error);
                    if attempt < attempts
                        && let FailurePolicy::BoundedRetry { backoff_ms, .. } = &node.on_failure
                    {
                        self.backoff(*backoff_ms).await?;
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| Error::Tool("工具调用失败".into())))
    }

    async fn for_each(&mut self, node: &ForEachNode) -> Result<()> {
        let items = node
            .items
            .resolve(&self.scope)
            .ok_or_else(|| Error::Conflict(format!("步骤「{}」取不到要遍历的列表", node.title)))?;
        let Value::Array(items) = items else {
            return Err(Error::Conflict(format!(
                "步骤「{}」要遍历的不是列表",
                node.title
            )));
        };
        if items.is_empty() {
            // 空列表按合法完成处理。
            return self.report(
                &node.id,
                &node.title,
                StepResult::Succeeded,
                "列表为空，没有需要处理的目标".into(),
            );
        }
        if items.len() > node.max_items {
            return Err(Error::Conflict(format!(
                "步骤「{}」有 {} 项，超过上限 {}",
                node.title,
                items.len(),
                node.max_items
            )));
        }
        self.budget.spend_expansion(items.len() as u32)?;
        let outer = self.loop_key.clone();
        let mut occurrences = HashMap::<String, usize>::new();
        for (index, item) in items.into_iter().enumerate() {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.budget.check_time(self.run)?;
            let key = item
                .get(&node.item_key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| index.to_string());
            // 同一项可以重复出现；仅凭业务键重放会吞掉第二次有意调用。
            let occurrence = occurrences.entry(key.clone()).or_default();
            self.loop_key = format!(
                "{outer}/{}",
                key.replace('~', "~0").replace('/', "~1").replace('#', "~2")
            );
            if *occurrence > 0 {
                self.loop_key.push_str(&format!("~n{occurrence}"));
            }
            *occurrence += 1;
            let scoped = self.scope.with_item(item, index as u32 + 1);
            let previous = std::mem::replace(&mut self.scope, scoped);
            let mut stopped = None;
            let result = Box::pin(self.walk(&node.nodes, &mut stopped)).await;
            // 循环变量是局部作用域，退出体后必须还原。
            let nested = std::mem::replace(&mut self.scope, previous);
            self.scope.retain_outputs_from(&nested);
            if let Err(error) = result {
                self.loop_key = outer;
                return Err(error);
            }
        }
        self.loop_key = outer;
        self.report(
            &node.id,
            &node.title,
            StepResult::Succeeded,
            "已逐项处理".into(),
        )
    }

    async fn repeat(&mut self, node: &RepeatNode) -> Result<()> {
        let mut iteration: u32 = 0;
        let limit = node
            .count
            .unwrap_or(node.max_iterations)
            .min(node.max_iterations);
        self.budget.spend_expansion(limit)?;
        let outer = self.loop_key.clone();
        let mut stopped: Option<String> = None;
        while iteration < limit {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.budget.check_time(self.run)?;
            iteration += 1;
            self.loop_key = format!("{outer}#{iteration}");
            let scoped = self.scope.with_item(Value::Null, iteration);
            let previous = std::mem::replace(&mut self.scope, scoped);
            let result = Box::pin(self.walk(&node.nodes, &mut stopped)).await;
            let reached = node
                .until
                .as_ref()
                .is_some_and(|until| until.evaluate(&self.scope) == Truth::True);
            let nested = std::mem::replace(&mut self.scope, previous);
            self.scope.retain_outputs_from(&nested);
            if let Err(error) = result {
                self.loop_key = outer;
                return Err(error);
            }
            if stopped.is_some() {
                break;
            }
            if reached {
                break;
            }
        }
        self.loop_key = outer;
        self.report(
            &node.id,
            &node.title,
            StepResult::Succeeded,
            format!("已执行 {iteration} 次"),
        )
    }

    async fn wait(&mut self, node: &WaitNode) -> Result<()> {
        let key = self.loop_key.clone();
        // 期限在第一次进入时落库；重启后按原期限继续。
        let (attempt_id, deadline) = match self.replay(&node.id, &key)? {
            Some(prior) if prior.outcome == "verifiedSucceeded" => {
                return self.report(
                    &node.id,
                    &node.title,
                    StepResult::Succeeded,
                    "等待已结束".into(),
                );
            }
            Some(prior) => {
                let deadline = prior.evidence["deadline"]
                    .as_i64()
                    .or_else(|| prior.request["deadline"].as_i64())
                    .ok_or_else(|| Error::Conflict("已保存的等待步骤缺少截止时间".into()))?;
                (prior.call_id, deadline)
            }
            None => {
                let attempt_id = format!(
                    "wait-{}",
                    crate::runtime::types::hash(&json!([node.id, key]))
                );
                let seconds = node
                    .seconds
                    .or(node.timeout_seconds)
                    .unwrap_or(node.check_seconds);
                let deadline = unix_now() + seconds as i64;
                let attempt = self.supervisor.journal.prepare(
                    self.run,
                    &attempt_id,
                    json!({"stepId":node.id,"iterationKey":key,"kind":"wait","deadline":deadline}),
                    "-",
                )?;
                let mut attempt = attempt;
                attempt.evidence = json!({"deadline":deadline});
                self.supervisor.journal.attempt(&attempt)?;
                (attempt_id, deadline)
            }
        };
        loop {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let now = unix_now();
            if now >= deadline {
                break;
            }
            if let Some(until) = &node.until {
                let truth = match &node.probe {
                    Some(probe) => {
                        self.budget.spend_attempt()?;
                        let name = probe.tool.clone().ok_or_else(|| {
                            Error::Conflict("条件等待缺少可执行的检查步骤".into())
                        })?;
                        let arguments = resolve_arguments(&probe.arguments, &self.scope)
                            .map_err(Error::Conflict)?;
                        match self.invoke(&probe.id, &name, arguments, &key, 1).await {
                            Ok(output) => {
                                self.scope.record(&probe.id, output);
                                until.evaluate(&self.scope)
                            }
                            Err(error @ Error::Cancelled) => return Err(error),
                            Err(_) => Truth::Unknown,
                        }
                    }
                    None => until.evaluate(&self.scope),
                };
                if truth == Truth::True {
                    self.close_wait(&attempt_id)?;
                    return self.report(
                        &node.id,
                        &node.title,
                        StepResult::Succeeded,
                        "等待的条件已满足".into(),
                    );
                }
            }
            let remaining = (deadline - now).max(1) as u64;
            self.sleep(node.check_seconds.min(remaining)).await?;
        }
        if node.until.is_some() && node.seconds.is_none() {
            // 条件一直不满足：按等待超时结束。
            return Err(Error::Conflict("等待的条件在期限内没有满足".into()));
        }
        self.close_wait(&attempt_id)?;
        self.report(
            &node.id,
            &node.title,
            StepResult::Succeeded,
            "等待结束".into(),
        )
    }

    fn close_wait(&self, attempt_id: &str) -> Result<()> {
        if let Some(mut attempt) = self
            .supervisor
            .journal
            .attempt_by_call(&self.run.id, attempt_id)?
        {
            attempt.outcome = "verifiedSucceeded".into();
            self.supervisor.journal.attempt(&attempt)?;
        }
        Ok(())
    }

    /// 预检失败时供调用方写回运行状态。
    pub fn run_mut(&mut self) -> &mut Run {
        self.run
    }

    /// 是否已有结果未知的步骤。
    pub fn reports_have_unknown(&self) -> bool {
        self.reports
            .iter()
            .any(|report| report.result == StepResult::Unknown)
    }

    /// 已落库的尝试：核验成功的复用证据，其余不重放。
    fn replay(&self, node_id: &str, key: &str) -> Result<Option<crate::runtime::types::Attempt>> {
        // 旧版本未在工具请求内记录步骤，完整的 call_id 仍包含运行、步骤和循环键。
        let legacy_key = key.replace("~2", "#").replace("~1", "/").replace("~0", "~");
        let legacy_id = format!("task-{}-{node_id}-{legacy_key}-", self.run.id);
        Ok(self
            .supervisor
            .journal
            .attempts(&self.run.id)?
            .into_iter()
            .rev()
            .find(|attempt| {
                if let Some(iteration) = attempt.request["iterationKey"].as_str() {
                    return attempt.request["stepId"] == node_id
                        && (iteration == key
                            || (attempt.call_id == format!("wait-{node_id}")
                                && iteration == legacy_key));
                }
                attempt
                    .call_id
                    .strip_prefix(&legacy_id)
                    .is_some_and(|number| number.parse::<u32>().is_ok())
            }))
    }

    async fn invoke(
        &mut self,
        node_id: &str,
        name: &str,
        arguments: Value,
        key: &str,
        attempt: u32,
    ) -> Result<Value> {
        if let crate::runtime::types::RunSource::BoundWorkflow { scope_hash, .. } = &self.run.source
            && super::task::bound_fingerprint(
                self.revision,
                &self.supervisor.execution_tool_definitions(),
            )? != *scope_hash
        {
            return Err(Error::Conflict(
                "本次固定任务的执行范围或工具契约已经变化".into(),
            ));
        }
        self.run.tool_calls += 1;
        let call = ToolCall {
            id: format!("task-{}-{}-{}-{}", self.run.id, node_id, key, attempt),
            name: name.to_owned(),
            arguments,
        };
        let supervisor = self.supervisor;
        let policy = self.policy;
        let cancel = self.cancel;
        supervisor
            .tool_at_step(
                self.run,
                &call,
                policy,
                cancel,
                &mut self.exposed,
                Some((node_id, key)),
            )
            .await
    }

    fn report(&mut self, id: &str, title: &str, result: StepResult, detail: String) -> Result<()> {
        self.push_report(id, title, result, detail, false)
    }

    /// launch 交接步骤的记账：与同步完成区分，收尾聚合据此写「已安排运行」。
    fn report_submitted(
        &mut self,
        id: &str,
        title: &str,
        result: StepResult,
        detail: String,
    ) -> Result<()> {
        self.push_report(id, title, result, detail, true)
    }

    fn push_report(
        &mut self,
        id: &str,
        title: &str,
        result: StepResult,
        detail: String,
        submitted: bool,
    ) -> Result<()> {
        self.reports.push(NodeReport {
            result,
            detail: detail.clone(),
            submitted,
        });
        self.supervisor.journal.emit(
            self.run,
            "step.finished",
            json!({"id":id,"title":title,"outcome":result.as_str(),"detail":detail,"submitted":submitted}),
        )
    }

    fn fail(&self, id: &str, message: String) -> Result<()> {
        self.supervisor
            .journal
            .emit(self.run, "step.failed", json!({"id":id,"error":message}))
    }

    /// 执行补偿步骤；失败按未知收场。
    async fn compensate(&mut self, tool: &str) -> Result<()> {
        self.supervisor.journal.emit(
            self.run,
            "step.started",
            json!({"id":format!("compensate:{tool}"),"title":"补偿","kind":"补偿"}),
        )?;
        let key = format!("{}/compensate", self.loop_key);
        let name = tool.to_owned();
        self.budget.spend_attempt()?;
        match self
            .invoke(&format!("compensate:{tool}"), &name, json!({}), &key, 1)
            .await
        {
            Ok(_) => self.report(
                &format!("compensate:{tool}"),
                "补偿",
                StepResult::Succeeded,
                "补偿操作已完成".into(),
            ),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => self.report(
                &format!("compensate:{tool}"),
                "补偿",
                StepResult::Unknown,
                format!("补偿未完成：{}", error.user_message()),
            ),
        }
    }

    async fn sleep(&mut self, seconds: u64) -> Result<()> {
        self.wait_interval(std::time::Duration::from_secs(seconds.max(1)))
            .await
    }

    async fn backoff(&mut self, ms: u64) -> Result<()> {
        self.wait_interval(std::time::Duration::from_millis(ms))
            .await
    }

    async fn wait_interval(&mut self, duration: std::time::Duration) -> Result<()> {
        let remaining = self.run.deadline.saturating_sub(unix_now());
        tokio::select! {
            _ = tokio::time::sleep(duration) => {}
            _ = self.cancel.cancelled() => return Err(Error::Cancelled),
        }
        self.run.deadline = unix_now().saturating_add(remaining);
        Ok(())
    }
}

/// 是否为外部影响或停止状态未确认的冲突。
fn is_unconfirmed(error: &Error) -> bool {
    matches!(error, Error::ExecutionUnconfirmed(_))
        || matches!(error, Error::Conflict(message) if message.contains("未确认"))
}

/// 快捷任务的收尾状态：任何未确认都进待核对，只有全部步骤成功才算完成；
/// 停链后未执行的步骤记为跳过，不能抵消已发生的失败。
fn shortcut_outcome(
    reports: &[NodeReport],
    total_nodes: usize,
    name: &str,
) -> (RunState, Option<String>, String) {
    // 只要有一步是 launch 交接，整体成功也只能表述为「已安排运行」：目标软件
    // 还在后台执行，不能宣称业务已完成。
    let submitted = reports.iter().any(|report| report.submitted);
    let state = if reports
        .iter()
        .any(|report| report.result == StepResult::Unknown)
    {
        RunState::NeedsReview
    } else if reports.len() == total_nodes
        && reports
            .iter()
            .all(|report| report.result == StepResult::Succeeded)
    {
        RunState::Succeeded
    } else {
        RunState::Failed
    };
    let error = reports
        .iter()
        .find(|report| matches!(report.result, StepResult::Failed | StepResult::Unknown))
        .map(|report| report.detail.clone());
    let result = match state {
        RunState::Succeeded if submitted => format!("已安排运行「{name}」"),
        RunState::Succeeded => format!("已完成「{name}」"),
        RunState::NeedsReview => format!("暂时无法确认「{name}」是否执行成功"),
        _ => format!("未能运行「{name}」"),
    };
    (state, error, result)
}

/// 取工具返回的核验结论。
///
/// 工具可以直接返回带状态的 Job，也可以返回含 evidence 的已存尝试。
/// 只有显式的任务与核验字段参与汇总，普通返回值由调用方按工具性质处理。
pub(crate) fn verification(output: &Value) -> Option<StepResult> {
    let mut statuses = Vec::new();
    let wrapped = output.get("evidence").is_some()
        && (output.get("outcome").is_some() || output.get("jobId").is_some());
    let evidence = if wrapped {
        if let Some(outcome) = output["outcome"].as_str() {
            statuses.push(normalize_status(outcome));
        }
        if !output["evidence"].is_object() {
            statuses.push("unknown");
        }
        &output["evidence"]
    } else {
        output
    };
    let job = evidence["jobId"].as_str().is_some_and(|id| !id.is_empty());
    if job {
        match evidence["state"].as_str() {
            Some("failed" | "cancelled" | "interrupted") => statuses.push("failed"),
            Some("completed") => {}
            _ => statuses.push("unknown"),
        }
        // 仅有任务 ID 和状态不能证明业务完成。
        if evidence.pointer("/verification/status").is_none()
            && evidence.pointer("/result/verification/status").is_none()
        {
            statuses.push("unknown");
        }
    }
    if evidence["termination"] == "unconfirmed" {
        statuses.push("unknown");
    }
    for record in [
        Some(output),
        wrapped.then_some(evidence),
        (job || wrapped).then_some(&evidence["result"]),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(verification) = record.get("verification") {
            statuses.push(normalize_status(
                verification["status"].as_str().unwrap_or_default(),
            ));
            if verification["scope"] == "submission" {
                statuses.push("unknown");
            }
        }
        if record["verificationScope"] == "submission" {
            statuses.push("unknown");
        }
    }
    if statuses.contains(&"failed") {
        Some(StepResult::Failed)
    } else if statuses.contains(&"unknown") {
        Some(StepResult::Unknown)
    } else if statuses.contains(&"succeeded") {
        Some(StepResult::Succeeded)
    } else {
        None
    }
}

fn verification_of(output: &Value) -> StepResult {
    verification(output).unwrap_or(StepResult::Succeeded)
}

fn normalize_status(status: &str) -> &'static str {
    match status {
        "succeeded" | "verifiedSucceeded" => "succeeded",
        "failed" | "verifiedFailed" | "cancelled" | "interrupted" => "failed",
        _ => "unknown",
    }
}

/// 仅有启动范围的成功回执证明已交接，不能据此声称后台业务完成。
pub(crate) fn launch_submitted(output: &Value) -> bool {
    if verification(output) != Some(StepResult::Succeeded) {
        return false;
    }
    let evidence = if output.get("outcome").is_some() || output.get("jobId").is_some() {
        output.get("evidence").unwrap_or(output)
    } else {
        output
    };
    let result = &evidence["result"];
    if result["accepted"] == false || evidence["accepted"] == false {
        return false;
    }
    if evidence
        .pointer("/verification/scope")
        .is_some_and(|s| s == "launch")
    {
        return true;
    }
    result["accepted"] == true
        && result["executionMode"] == "launch"
        && result["verificationScope"] == "launch"
        && (result
            .pointer("/verification/status")
            .is_some_and(|s| s == "succeeded")
            || result["verified"] == true
                && evidence
                    .pointer("/verification/status")
                    .is_some_and(|s| s == "succeeded"))
}

fn failure_of(node: &TaskNode) -> FailurePolicy {
    match node {
        TaskNode::Tool(tool) => tool.on_failure.clone(),
        _ => FailurePolicy::Stop,
    }
}

fn detail_of(result: StepResult) -> String {
    match result {
        StepResult::Succeeded => "已核验".into(),
        StepResult::Failed => "工具报告核验失败".into(),
        StepResult::Unknown => "结果未确认".into(),
        StepResult::Skipped => "已跳过".into(),
    }
}

fn verification_detail(result: StepResult, output: &Value) -> String {
    if !matches!(result, StepResult::Failed | StepResult::Unknown) {
        return detail_of(result);
    }
    let expected = if result == StepResult::Failed {
        "failed"
    } else {
        "unknown"
    };
    let verification_reason = [
        "/verification",
        "/result/verification",
        "/evidence/verification",
        "/evidence/result/verification",
    ]
    .into_iter()
    .filter_map(|path| output.pointer(path))
    .filter(|verification| {
        verification["status"]
            .as_str()
            .is_some_and(|status| normalize_status(status) == expected)
    })
    .find_map(|verification| {
        verification["reason"]
            .as_str()
            .filter(|reason| !reason.trim().is_empty())
    });
    let reason = {
        [
            "/error",
            "/error/message",
            "/result/error",
            "/result/error/message",
            "/evidence/error",
            "/evidence/error/message",
            "/evidence/result/error",
            "/evidence/result/error/message",
        ]
        .into_iter()
        .find_map(|path| {
            output
                .pointer(path)
                .and_then(Value::as_str)
                .filter(|reason| !reason.trim().is_empty())
        })
    }
    .or(verification_reason);
    match reason {
        Some(reason) => format!(
            "{}：{}",
            detail_of(result),
            reason.trim().chars().take(800).collect::<String>()
        ),
        None => detail_of(result),
    }
}

#[cfg(test)]
#[test]
fn failure_detail_uses_failed_layer_instead_of_successful_layer() {
    let output = json!({"jobId":"j","outcome":"unknown","evidence":{
        "verification":{"status":"succeeded","reason":"启动已接收"},
        "result":{"verification":{"status":"failed","reason":"缺少脚本文件"}}}});
    assert_eq!(verification_of(&output), StepResult::Failed);
    assert_eq!(
        verification_detail(StepResult::Failed, &output),
        "工具报告核验失败：缺少脚本文件"
    );
    assert_eq!(
        verification_detail(StepResult::Failed, &json!({"error":"桥连接中断"})),
        "工具报告核验失败：桥连接中断"
    );
    assert_eq!(
        verification_detail(
            StepResult::Unknown,
            &json!({"verification":{"status":"unknown","reason":"等待任务结束"}})
        ),
        "结果未确认：等待任务结束"
    );
    assert_eq!(
        verification_detail(StepResult::Succeeded, &output),
        "已核验"
    );
}

fn summary(
    reports: &[NodeReport],
    succeeded: usize,
    failed: usize,
    skipped: usize,
    unknown: usize,
) -> String {
    // 同步完成与仅安排到后台的步骤分别计数，不能把请求已受理算作任务完成。
    let submitted = reports.iter().filter(|report| report.submitted).count();
    let completed = succeeded.saturating_sub(submitted);
    let mut text = if submitted > 0 && completed > 0 {
        format!("已完成 {completed} 项，另有 {submitted} 项已安排运行")
    } else if submitted > 0 {
        format!("已安排运行 {submitted} 项")
    } else {
        format!("已完成 {succeeded} 个步骤")
    };
    if failed > 0 {
        text.push_str(&format!("，{failed} 个失败"));
    }
    if skipped > 0 {
        text.push_str(&format!("，{skipped} 个跳过"));
    }
    if unknown > 0 {
        text.push_str(&format!("，{unknown} 个尚未确认结果"));
    }
    if let Some(report) = reports
        .iter()
        .rev()
        .find(|report| report.detail.starts_with("结果："))
    {
        text.push('\n');
        text.push_str(&report.detail);
    }
    text
}

/// 编译期可达的全部节点。
pub fn flatten(nodes: &[TaskNode]) -> Vec<&TaskNode> {
    let mut flat = Vec::new();
    collect(nodes, &mut flat);
    flat
}

fn collect<'a>(nodes: &'a [TaskNode], flat: &mut Vec<&'a TaskNode>) {
    for node in nodes {
        flat.push(node);
        match node {
            TaskNode::Sequence(node) => collect(&node.nodes, flat),
            TaskNode::Condition(node) => {
                collect(&node.then, flat);
                collect(&node.otherwise, flat);
                collect(&node.unknown, flat);
            }
            TaskNode::ForEach(node) => collect(&node.nodes, flat),
            TaskNode::Repeat(node) => collect(&node.nodes, flat),
            TaskNode::Tool(_) | TaskNode::Wait(_) | TaskNode::Result(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(result: StepResult) -> NodeReport {
        NodeReport {
            result,
            detail: match result {
                StepResult::Failed => "工具报告核验失败".into(),
                StepResult::Unknown => "结果未确认".into(),
                _ => "已核验".into(),
            },
            submitted: false,
        }
    }

    #[test]
    fn raw_job_and_saved_attempt_share_verification_semantics() {
        let mut job = json!({
            "jobId":"job-a","state":"completed",
            "verification":{"status":"succeeded","scope":"launch"},
            "result":{"executionMode":"launch","accepted":true,"verificationScope":"launch",
                      "verified":true,"verification":{"status":"succeeded"}}
        });
        let goal_receipt = |value: &Value| {
            crate::runtime::contracts::receipt_state(
                &json!({"ok":true,"value":value}),
                crate::extension::ToolEffect::GameWrite,
            )
        };
        use crate::runtime::contracts::ReceiptState;
        assert_eq!(goal_receipt(&job), ReceiptState::Accepted);
        let stored = json!({"outcome":"verifiedSucceeded","evidence":job});
        assert_eq!(goal_receipt(&stored), ReceiptState::Accepted);
        assert_eq!(
            goal_receipt(&json!({"verification":{"status":"succeeded","scope":"launch"}})),
            ReceiptState::Accepted
        );
        job["result"]["verification"]["status"] = json!("unknown");
        assert_eq!(goal_receipt(&job), ReceiptState::Unknown);
        job["result"]["verification"]["status"] = json!("failed");
        assert_eq!(goal_receipt(&job), ReceiptState::Failed);
        job["result"]["verification"]["status"] = json!("succeeded");
        job["state"] = json!("running");
        assert_eq!(goal_receipt(&job), ReceiptState::Unknown);
        for state in ["failed", "cancelled", "interrupted"] {
            job["state"] = json!(state);
            assert_eq!(goal_receipt(&job), ReceiptState::Failed);
            assert!(!launch_submitted(&job));
        }
    }

    #[test]
    fn verification_reads_bridge_envelope_and_nests() {
        // 成功包装：宿主判定成功且任务级核验成功。
        let ok = json!({"jobId":"j1","outcome":"verifiedSucceeded","evidence":{"verification":{"status":"succeeded"}}});
        assert_eq!(verification_of(&ok), StepResult::Succeeded);
        // 明确失败不被嵌套成功覆盖。
        let failed = json!({"jobId":"j2","outcome":"verifiedFailed","evidence":{"verification":{"status":"failed"},"result":{"verification":{"status":"succeeded"}}}});
        assert_eq!(verification_of(&failed), StepResult::Failed);
        // 组合进度判定失败优于外层未知。
        let progress_failed = json!({"jobId":"j3","outcome":"unknown","evidence":{"verification":{"status":"unknown"},"result":{"verification":{"status":"failed"}}}});
        assert_eq!(verification_of(&progress_failed), StepResult::Failed);
        // 旧单组 completion 未核验：整体未知，不许按成功收尾。
        let unverified = json!({"jobId":"j4","outcome":"unknown","evidence":{"verification":{"status":"unknown"},"verified":false}});
        assert_eq!(verification_of(&unverified), StepResult::Unknown);
        // cancelled 是明确终止，不是成功。
        let cancelled = json!({"jobId":"j5","outcome":"cancelled","evidence":{"verification":{"status":"succeeded"}}});
        assert_eq!(verification_of(&cancelled), StepResult::Failed);
        // 未识别的核验状态（running、notSubmitted、garbage）一律未知，
        // 未知优先于成功。
        assert_eq!(
            verification_of(&json!({"verification":{"status":"running"}})),
            StepResult::Unknown
        );
        assert_eq!(
            verification_of(&json!({"verification":{"status":"notSubmitted"}})),
            StepResult::Unknown
        );
        assert_eq!(
            verification_of(&json!({"verification":{"status":"garbage"}})),
            StepResult::Unknown
        );
        assert_eq!(
            verification_of(
                &json!({"jobId":"j6","outcome":"verifiedSucceeded","evidence":{"verification":{"status":"running"}}})
            ),
            StepResult::Unknown
        );
        assert_eq!(
            verification_of(
                &json!({"jobId":"j7","outcome":"notSubmitted","evidence":{"verification":{"status":"succeeded"}}})
            ),
            StepResult::Unknown
        );
        // 包装在但证据丢失或不是对象：按未知，不被默认成功吞掉。
        assert_eq!(
            verification_of(&json!({"jobId":"j8","outcome":"verifiedSucceeded","evidence":"lost"})),
            StepResult::Unknown
        );
        assert_eq!(
            verification_of(&json!({"jobId":"j9","outcome":"verifiedSucceeded"})),
            StepResult::Unknown
        );
        // 证据缺失时明确失败仍然优先。
        assert_eq!(
            verification_of(&json!({"jobId":"j10","outcome":"verifiedFailed","evidence":null})),
            StepResult::Failed
        );
        // 普通只读结果没有核验元数据：保留默认成功。
        assert_eq!(
            verification_of(&json!({"path":"a.txt","text":"hi"})),
            StepResult::Succeeded
        );
        // 业务字段恰好叫 outcome 但没有 jobId/evidence 包装：不当核验结论。
        assert_eq!(
            verification_of(&json!({"outcome":"timeout"})),
            StepResult::Succeeded
        );
        // 顶层 verification 仍然生效。
        assert_eq!(
            verification_of(&json!({"verification":{"status":"succeeded"}})),
            StepResult::Succeeded
        );
        assert_eq!(
            verification_of(&json!({"verification":{"status":"failed"}})),
            StepResult::Failed
        );
    }

    /// 仅验证收尾结果聚合；步骤是否真的没有执行由
    /// tests/runtime/task-workflow-check.py 的真实驱动集成用例负责。
    #[test]
    fn shortcut_outcome_aggregates_failure_unknown_and_incomplete() {
        // 第二步失败后第三步不执行（记为跳过）：整体失败，错误取失败步骤。
        let (state, error, _) = shortcut_outcome(
            &[
                report(StepResult::Succeeded),
                report(StepResult::Failed),
                report(StepResult::Skipped),
            ],
            3,
            "挖矿讨伐",
        );
        assert_eq!(state, RunState::Failed);
        assert_eq!(error.as_deref(), Some("工具报告核验失败"));
        // 未确认的步骤进入待核对，不能按成功收尾。
        let (state, error, _) = shortcut_outcome(
            &[
                report(StepResult::Succeeded),
                report(StepResult::Unknown),
                report(StepResult::Skipped),
            ],
            3,
            "挖矿讨伐",
        );
        assert_eq!(state, RunState::NeedsReview);
        assert_eq!(error.as_deref(), Some("结果未确认"));
        // 全部成功且没有缺漏节点才算完成。
        let (state, _, _) = shortcut_outcome(
            &[report(StepResult::Succeeded), report(StepResult::Succeeded)],
            2,
            "t",
        );
        assert_eq!(state, RunState::Succeeded);
        // 有步骤根本没跑到（不是跳过记账）：不算完成。
        let (state, _, _) = shortcut_outcome(&[report(StepResult::Succeeded)], 2, "t");
        assert_eq!(state, RunState::Failed);
    }

    #[test]
    fn pending_launches_are_not_counted_as_completed_tasks_in_summary() {
        let mut launch = report(StepResult::Succeeded);
        launch.submitted = true;
        assert_eq!(summary(&[launch.clone()], 1, 0, 0, 0), "已安排运行 1 项");
        assert_eq!(
            summary(&[report(StepResult::Succeeded), launch], 2, 0, 0, 0),
            "已完成 1 项，另有 1 项已安排运行"
        );
    }

    fn launch_output(outcome: &str, result: Value) -> Value {
        json!({"jobId":"job-1","outcome":outcome,"evidence":{"result":result}})
    }

    #[test]
    fn launch_submitted_reads_batch_contract() {
        // 新批量契约：launch 核验在 result.verification。
        let output = launch_output(
            "verifiedSucceeded",
            json!({"accepted":true,"executionMode":"launch","verificationScope":"launch","verification":{"status":"succeeded"}}),
        );
        assert!(launch_submitted(&output));
    }

    #[test]
    fn launch_submitted_reads_legacy_single_group() {
        // 旧单组契约没有 result.verification；Job 级核验成功 + result.verified
        // 同样证明交接。
        let mut output = launch_output(
            "verifiedSucceeded",
            json!({"accepted":true,"executed":true,"executionMode":"launch","verificationScope":"launch","verified":true}),
        );
        output["evidence"]["verification"] = json!({"status":"succeeded"});
        assert!(launch_submitted(&output));
        // 缺 Job 级核验：不能算交接成功。
        let unverifiable = json!({"jobId":"job-2","outcome":"unknown","evidence":{"result":json!({"accepted":true,"executionMode":"launch","verificationScope":"launch","verified":true})}});
        assert!(!launch_submitted(&unverifiable));
    }

    #[test]
    fn launch_submitted_rejects_unknown_and_failed() {
        // 外层核验未确认：不许终结。
        let mut output = launch_output(
            "unknown",
            json!({"accepted":true,"executionMode":"launch","verificationScope":"launch","verification":{"status":"succeeded"}}),
        );
        output["evidence"]["verification"] = json!({"status":"unknown"});
        assert!(!launch_submitted(&output));
        // 任何一层明确失败：不许终结。
        let failed = json!({"jobId":"job-3","outcome":"verifiedFailed","evidence":{"result":json!({"accepted":true,"executionMode":"launch","verificationScope":"launch","verification":{"status":"failed"}})}});
        assert!(!launch_submitted(&failed));
        // executionMode 不是 launch（completion 显式等待）：不走交接终结。
        let completion = launch_output(
            "verifiedSucceeded",
            json!({"accepted":true,"executionMode":"completion","verificationScope":"schedulerProgress","verification":{"status":"failed"}}),
        );
        assert!(!launch_submitted(&completion));
    }
}
