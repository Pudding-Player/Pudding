//! 快捷任务：可保存的确定性定义与不可变修订。
//!
//! 定义持有名称、来源与发布指针，修订是不可变快照。运行只读取已发布的修订；
//! 控制流在这里做静态校验。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::{Error, Result},
    extension::{ToolDefinition, ToolEffect, ToolExecution},
};

/// 修订结构的版本号。外部导入的定义按此重新校验。
pub const SCHEMA_VERSION: u32 = 1;

pub const MAX_NODES: usize = 200;
pub const MAX_LOOP_EXPANSIONS: u32 = 100;
pub const MAX_TOOL_ATTEMPTS: u32 = 1000;
pub const MAX_FOREACH_ITEMS: usize = 100;
pub const MAX_FOREACH_ITEMS_LIMIT: usize = 1000;
pub const MAX_REPEAT_ITERATIONS: u32 = 100;
pub const MAX_WAIT_SECONDS: u64 = 86_400;
pub const MIN_WAIT_CHECK_SECONDS: u64 = 1;
pub const DEFAULT_WAIT_CHECK_SECONDS: u64 = 5;
pub const DEFAULT_RUN_SECONDS: i64 = 1800;
pub const MAX_RUN_SECONDS: i64 = 86_400;
pub const MAX_TEMPLATE_CHARS: usize = 16 * 1024;

/// 零 token 承诺的依据来自工具契约。
pub use crate::extension::ModelUsage;

/// 效果无法判定的工具不按确定性工具计。
pub fn resolve_usage(declared: ModelUsage, effect: ToolEffect) -> ModelUsage {
    match (declared, effect) {
        (ModelUsage::None, ToolEffect::Unknown) => ModelUsage::Unknown,
        (usage, _) => usage,
    }
}

/// 失败策略。默认 `stop`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FailurePolicy {
    #[default]
    Stop,
    ContinueIndependent,
    BoundedRetry {
        max_attempts: u32,
        backoff_ms: u64,
    },
    Compensate {
        #[serde(default)]
        tool: Option<String>,
        #[serde(default)]
        arguments: Value,
    },
}

/// 条件求值的三值结果。缺字段是 unknown。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Truth {
    True,
    False,
    Unknown,
}

impl Truth {
    pub fn from_bool(value: bool) -> Self {
        if value { Self::True } else { Self::False }
    }
    pub fn negate(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompareOp {
    Equals,
    NotEquals,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl CompareOp {
    fn apply(self, left: &Value, right: &Value) -> Truth {
        if self == Self::Equals || self == Self::NotEquals {
            let equal = left == right;
            return Truth::from_bool(if self == Self::Equals { equal } else { !equal });
        }
        let (Some(left), Some(right)) = (number(left), number(right)) else {
            return Truth::Unknown;
        };
        let ordering = left.partial_cmp(&right);
        match (self, ordering) {
            (_, None) => Truth::Unknown,
            (CompareOp::Less, Some(order)) => Truth::from_bool(order.is_lt()),
            (CompareOp::LessOrEqual, Some(order)) => Truth::from_bool(order.is_le()),
            (CompareOp::Greater, Some(order)) => Truth::from_bool(order.is_gt()),
            (CompareOp::GreaterOrEqual, Some(order)) => Truth::from_bool(order.is_ge()),
            _ => Truth::Unknown,
        }
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        // 数值比较允许字符串化的数字：宿主返回值常以文本返回。
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// 取值引用：只允许解析后的节点与字段路径。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ValueRef {
    Literal {
        value: Value,
    },
    /// `nodes.<nodeId>.output.<field...>` 的解析形式。
    NodeOutput {
        node: String,
        #[serde(default)]
        path: Vec<String>,
    },
    /// 当前循环项；仅在 foreach 内部有定义。
    Item {
        #[serde(default)]
        path: Vec<String>,
    },
    /// 当前迭代序号，从 1 开始。
    Iteration,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Condition {
    Always {
        value: bool,
    },
    Exists {
        value: ValueRef,
    },
    Compare {
        op: CompareOp,
        left: ValueRef,
        right: ValueRef,
    },
    All {
        conditions: Vec<Condition>,
    },
    Any {
        conditions: Vec<Condition>,
    },
    Not {
        condition: Box<Condition>,
    },
}

impl Condition {
    pub fn evaluate(&self, scope: &Scope) -> Truth {
        match self {
            Condition::Always { value } => Truth::from_bool(*value),
            Condition::Exists { value } => match value.resolve(scope) {
                Some(Value::Null) | None => Truth::False,
                Some(_) => Truth::True,
            },
            Condition::Compare { op, left, right } => {
                let (Some(left), Some(right)) = (left.resolve(scope), right.resolve(scope)) else {
                    return Truth::Unknown;
                };
                op.apply(&left, &right)
            }
            // 三值逻辑：all 出现 false 即为假，any 出现 true 即为真。
            Condition::All { conditions } => {
                let mut unknown = false;
                for condition in conditions {
                    match condition.evaluate(scope) {
                        Truth::False => return Truth::False,
                        Truth::Unknown => unknown = true,
                        Truth::True => {}
                    }
                }
                if unknown { Truth::Unknown } else { Truth::True }
            }
            Condition::Any { conditions } => {
                let mut unknown = false;
                for condition in conditions {
                    match condition.evaluate(scope) {
                        Truth::True => return Truth::True,
                        Truth::Unknown => unknown = true,
                        Truth::False => {}
                    }
                }
                if unknown {
                    Truth::Unknown
                } else {
                    Truth::False
                }
            }
            Condition::Not { condition } => condition.evaluate(scope).negate(),
        }
    }

    fn visit(&self, visit: &mut impl FnMut(&ValueRef)) {
        match self {
            Condition::Always { .. } => {}
            Condition::Exists { value } => visit(value),
            Condition::Compare { left, right, .. } => {
                visit(left);
                visit(right);
            }
            Condition::All { conditions } | Condition::Any { conditions } => {
                for condition in conditions {
                    condition.visit(visit);
                }
            }
            Condition::Not { condition } => condition.visit(visit),
        }
    }
}

/// 运行期取值作用域：已完成节点的输出、当前循环项与迭代序号。
#[derive(Debug, Default, Clone)]
pub struct Scope {
    outputs: HashMap<String, Value>,
    item: Option<Value>,
    iteration: Option<u32>,
}

impl Scope {
    pub fn with_item(&self, item: Value, iteration: u32) -> Self {
        Self {
            outputs: self.outputs.clone(),
            item: Some(item),
            iteration: Some(iteration),
        }
    }
    pub fn record(&mut self, node: &str, output: Value) {
        self.outputs.insert(node.to_owned(), output);
    }
    pub fn output(&self, node: &str) -> Option<&Value> {
        self.outputs.get(node)
    }
    /// 循环只恢复 item/iteration；本次执行的节点结果仍是后续步骤的数据。
    pub fn retain_outputs_from(&mut self, nested: &Self) {
        self.outputs.extend(nested.outputs.clone());
    }
}

impl ValueRef {
    pub fn resolve(&self, scope: &Scope) -> Option<Value> {
        match self {
            ValueRef::Literal { value } => Some(value.clone()),
            ValueRef::NodeOutput { node, path } => {
                Some(descend(scope.output(node)?, path)?.clone())
            }
            ValueRef::Item { path } => Some(descend(scope.item.as_ref()?, path)?.clone()),
            ValueRef::Iteration => scope.iteration.map(Value::from),
        }
    }
}

/// 只有 `null` 与缺失被视为「取不到」；`false`、`0`、空串都是有效值。
fn descend<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        current = match current {
            Value::Object(map) => map.get(segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolNode {
    pub id: String,
    pub title: String,
    /// 为空时由编译按工具名补齐；外部导入的定义必须自带。
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub capability_id: Option<String>,
    pub arguments: Value,
    #[serde(default)]
    pub execution: Option<Box<ToolExecution>>,
    #[serde(default)]
    pub provider_version: Option<String>,
    #[serde(default)]
    pub resource_versions: Vec<String>,
    #[serde(default)]
    pub on_failure: FailurePolicy,
    /// 工具调用成功但业务核验未通过时使用的策略。
    #[serde(default)]
    pub on_unverified: FailurePolicy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SequenceNode {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub nodes: Vec<TaskNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConditionNode {
    pub id: String,
    pub title: String,
    pub condition: Condition,
    #[serde(default)]
    pub then: Vec<TaskNode>,
    #[serde(default)]
    pub otherwise: Vec<TaskNode>,
    /// 缺字段时走这里；必须有内容。
    pub unknown: Vec<TaskNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForEachNode {
    pub id: String,
    pub title: String,
    pub items: ValueRef,
    /// 稳定项键，用于重启后识别已完成的项。
    pub item_key: String,
    pub nodes: Vec<TaskNode>,
    #[serde(default = "default_foreach_limit")]
    pub max_items: usize,
}

fn default_foreach_limit() -> usize {
    MAX_FOREACH_ITEMS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepeatNode {
    pub id: String,
    pub title: String,
    /// 固定次数；与 `until` 至少有一个。
    #[serde(default)]
    pub count: Option<u32>,
    /// 退出条件，每轮结束后求值。
    #[serde(default)]
    pub until: Option<Condition>,
    pub nodes: Vec<TaskNode>,
    #[serde(default = "default_repeat_iterations")]
    pub max_iterations: u32,
}

fn default_repeat_iterations() -> u32 {
    MAX_REPEAT_ITERATIONS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitNode {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub seconds: Option<u64>,
    /// 契约支持的只读条件等待；与 `seconds` 至少有一个。
    #[serde(default)]
    pub until: Option<Condition>,
    /// 条件等待时每轮调用的只读检查步骤。
    #[serde(default)]
    pub probe: Option<Box<ToolNode>>,
    #[serde(default = "default_wait_check")]
    pub check_seconds: u64,
    /// 绝对期限（秒）。无条件等待取 `seconds`，条件等待必须显式给出。
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
}

fn default_wait_check() -> u64 {
    DEFAULT_WAIT_CHECK_SECONDS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResultNode {
    pub id: String,
    pub title: String,
    /// 受限模板：只允许 `{{ nodes.<id>.output.<path> }}` 与 `{{ item }}`。
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub outputs: Vec<ValueRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TaskNode {
    Tool(ToolNode),
    Sequence(SequenceNode),
    Condition(ConditionNode),
    ForEach(ForEachNode),
    Repeat(RepeatNode),
    Wait(WaitNode),
    Result(ResultNode),
}

impl TaskNode {
    pub fn id(&self) -> &str {
        match self {
            TaskNode::Tool(node) => &node.id,
            TaskNode::Sequence(node) => &node.id,
            TaskNode::Condition(node) => &node.id,
            TaskNode::ForEach(node) => &node.id,
            TaskNode::Repeat(node) => &node.id,
            TaskNode::Wait(node) => &node.id,
            TaskNode::Result(node) => &node.id,
        }
    }
    pub fn title(&self) -> &str {
        match self {
            TaskNode::Tool(node) => &node.title,
            TaskNode::Sequence(node) => &node.title,
            TaskNode::Condition(node) => &node.title,
            TaskNode::ForEach(node) => &node.title,
            TaskNode::Repeat(node) => &node.title,
            TaskNode::Wait(node) => &node.title,
            TaskNode::Result(node) => &node.title,
        }
    }
    /// 该节点在界面上的中文动作名。
    pub fn kind_label(&self) -> &'static str {
        match self {
            TaskNode::Tool(_) => "调用工具",
            TaskNode::Sequence(_) => "顺序执行",
            TaskNode::Condition(_) => "判断条件",
            TaskNode::ForEach(_) => "逐项执行",
            TaskNode::Repeat(_) => "重复执行",
            TaskNode::Wait(_) => "等待",
            TaskNode::Result(_) => "生成结果",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskLimits {
    pub max_nodes: usize,
    pub max_loop_expansions: u32,
    pub max_tool_attempts: u32,
    pub max_seconds: i64,
}

impl Default for TaskLimits {
    fn default() -> Self {
        Self {
            max_nodes: MAX_NODES,
            max_loop_expansions: MAX_LOOP_EXPANSIONS,
            max_tool_attempts: MAX_TOOL_ATTEMPTS,
            max_seconds: MAX_RUN_SECONDS,
        }
    }
}

/// 静态验证结论：只说明结构合法。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskValidation {
    pub model_usage: ModelUsage,
    pub node_count: usize,
    pub max_expansion: u32,
    #[serde(default)]
    pub issues: Vec<TaskIssue>,
    #[serde(default)]
    pub missing_bindings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskIssue {
    pub node_id: String,
    pub message: String,
}

impl TaskValidation {
    pub fn publishable(&self) -> bool {
        self.issues.is_empty() && self.missing_bindings.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowRevision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<super::shortcuts::ShortcutBinding>,
    pub task_id: String,
    pub revision: u64,
    pub schema_version: u32,
    pub name: String,
    pub description: String,
    pub nodes: Vec<TaskNode>,
    #[serde(default)]
    pub limits: TaskLimits,
    pub model_usage: ModelUsage,
    #[serde(default)]
    pub validation: TaskValidation,
    pub created_at: String,
}

/// 绑定命令、参数、来源和实际执行权限。发版号和展示文案不构成新的授权范围。
pub fn bound_fingerprint(
    revision: &WorkflowRevision,
    definitions: &[ToolDefinition],
) -> Result<String> {
    let mut snapshot = revision.clone();
    visit_bindings_mut(&mut snapshot.nodes, &mut |tool| {
        tool.provider_version = None
    });
    let mut contracts = Vec::new();
    for tool in bound_tools(&snapshot.nodes) {
        let definition = resolve_binding(tool, definitions)?;
        let policy = &definition.execution;
        contracts.push((
            &definition.name,
            &definition.source,
            (
                policy.effect,
                policy.effect_is_dynamic,
                policy.risk,
                policy.model_usage,
            ),
            (
                &policy.concurrency,
                &policy.lease_scope,
                policy.concurrency_safe,
            ),
            (
                &policy.idempotency,
                &policy.cancellation,
                &policy.verification,
                &policy.compensation,
            ),
            (
                policy.unattended,
                &policy.scope,
                &policy.scope_target,
                &policy.scope_reader,
            ),
        ));
    }
    fingerprint(&(snapshot, contracts))
}

fn resolve_binding<'a>(
    tool: &ToolNode,
    definitions: &'a [ToolDefinition],
) -> Result<&'a ToolDefinition> {
    definitions
        .iter()
        .find(|d| Some(d.name.as_str()) == tool.tool.as_deref())
        .ok_or_else(|| Error::Conflict(format!("步骤「{}」所需的操作不可用", tool.title)))
}

fn fingerprint(value: &impl Serialize) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

/// 旧定时任务曾把完整工具描述写入摘要。用当时记录的版本还原旧摘要，
/// 其余字段仍须完全匹配，不改写已保存的任务或审批。
pub(crate) fn matches_bound_fingerprint(
    revision: &WorkflowRevision,
    definitions: &[ToolDefinition],
    expected: &str,
) -> Result<bool> {
    if bound_fingerprint(revision, definitions)? == expected {
        return Ok(true);
    }
    let mut legacy = Vec::new();
    for tool in bound_tools(&revision.nodes) {
        let mut definition = resolve_binding(tool, definitions)?.clone();
        if tool.provider_version.is_some() {
            definition
                .provider_version
                .clone_from(&tool.provider_version);
        }
        legacy.push(definition);
    }
    Ok(fingerprint(&(revision, legacy))? == expected)
}

/// 保存后核对的范围包括所有分支和等待条件中的探测操作。
pub(super) fn bound_tools(nodes: &[TaskNode]) -> impl Iterator<Item = &ToolNode> {
    super::executor::flatten(nodes)
        .into_iter()
        .filter_map(|node| match node {
            TaskNode::Tool(tool) => Some(tool),
            TaskNode::Wait(wait) => wait.probe.as_deref(),
            _ => None,
        })
}

impl WorkflowRevision {
    /// 列表、详情与执行前检查使用同一份规则。缺少操作不能证明软件未连接。
    pub(crate) fn binding_issue(
        &self,
        definitions: &[ToolDefinition],
    ) -> Option<(DefinitionState, TaskIssue)> {
        for tool in bound_tools(&self.nodes) {
            let issue = |state, reason: &str| {
                Some((
                    state,
                    TaskIssue {
                        node_id: tool.id.clone(),
                        message: format!("步骤「{}」{reason}", tool.title),
                    },
                ))
            };
            if tool.tool.is_none() {
                return issue(DefinitionState::Invalid, "没有指定操作，请重新配置任务。");
            }
            let Ok(current) = resolve_binding(tool, definitions) else {
                return issue(
                    DefinitionState::Unavailable,
                    "所需的操作不可用。请检查对应插件是否已安装并启用，或重新配置任务。",
                );
            };
            if !arguments_match(tool, &current.input_schema) {
                return issue(
                    DefinitionState::Invalid,
                    "的参数已不再适用，请在对话中调整这一步。",
                );
            }
            if let Some(saved) = &tool.execution
                && !compatible_effect(saved, &current.execution)
            {
                return issue(
                    DefinitionState::Invalid,
                    "的操作权限已变化，请在对话中重新确认这一步。",
                );
            }
            if retry_not_supported(tool, &current.execution) {
                return issue(DefinitionState::Invalid, "不支持自动重试，请调整重试设置。");
            }
        }
        None
    }
}

/// 动态写入的具体效果由插件在调用时判定。旧版可能记录的是其中一种写入分类。
/// 只读、内部操作与写入之间的变化仍需确认，不能把已有读取授权扩大为写入。
pub(crate) fn compatible_effect(saved: &ToolExecution, current: &ToolExecution) -> bool {
    let dynamic_write = |policy: &ToolExecution| {
        policy.effect_is_dynamic
            && matches!(
                policy.effect,
                ToolEffect::Write | ToolEffect::GameWrite | ToolEffect::ExternalWrite
            )
    };
    saved.effect == current.effect || (dynamic_write(saved) && dynamic_write(current))
}

fn arguments_match(tool: &ToolNode, input_schema: &Value) -> bool {
    let schema = symbolic_argument_schema(input_schema, &tool.arguments, input_schema, 0);
    crate::extension::validate(&tool.arguments, &schema, "$").is_empty()
}

/// 定义状态机的可见形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionState {
    Draft,
    Invalid,
    ReadyUnverified,
    ReadyVerified,
    Unavailable,
}

impl DefinitionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "正在制作",
            Self::Invalid => "任务需要调整",
            Self::ReadyUnverified => "可运行（尚未实机验证）",
            Self::ReadyVerified => "可运行",
            Self::Unavailable => "插件操作不可用",
        }
    }
    pub fn action(self) -> &'static str {
        match self {
            Self::Draft => "补充信息",
            Self::Invalid => "查看原因",
            Self::ReadyUnverified | Self::ReadyVerified => "运行",
            Self::Unavailable => "检查插件",
        }
    }
    pub fn runnable(self) -> bool {
        matches!(self, Self::ReadyUnverified | Self::ReadyVerified)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub source_conversation_id: Option<String>,
    #[serde(default)]
    pub source_message_id: Option<String>,
    /// 来源会话被删除后仍可读的标题快照。
    #[serde(default)]
    pub source_title_snapshot: String,
    #[serde(default)]
    pub published_revision: Option<u64>,
    #[serde(default)]
    pub draft_revision: Option<u64>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub last_run_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// 编译与校验用的工具目录视图。
pub struct ToolCatalog {
    entries: HashMap<String, ToolContract>,
}

#[derive(Debug, Clone)]
pub struct ToolContract {
    pub execution: ToolExecution,
    pub provider_version: Option<String>,
    pub input_schema: Value,
}

impl ToolCatalog {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
    pub fn insert(&mut self, name: &str, contract: ToolContract) {
        self.entries.insert(name.to_owned(), contract);
    }
    pub fn get(&self, name: &str) -> Option<&ToolContract> {
        self.entries.get(name)
    }
}

impl Default for ToolCatalog {
    fn default() -> Self {
        Self::new()
    }
}

/// 编译：结构/类型校验 → 工具与控制流校验 → 资源绑定 → 效果与权限计算。
/// 只做静态检查，不产生工具写入。
pub fn compile(
    task_id: &str,
    revision: u64,
    name: &str,
    description: &str,
    mut nodes: Vec<TaskNode>,
    limits: Option<TaskLimits>,
    catalog: &ToolCatalog,
) -> Result<WorkflowRevision> {
    let limits = limits.unwrap_or_default();
    // 先把契约快照写进修订，校验再读修订自己的字段。
    bind_contracts(&mut nodes, catalog);
    let mut validation = TaskValidation::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut available: HashSet<String> = HashSet::new();
    let mut expansions: u32 = 0;
    let mut attempts: u32 = 0;
    let mut model_usage = ModelUsage::None;
    walk(
        &nodes,
        &mut Walk {
            catalog,
            seen: &mut seen,
            available: &mut available,
            validation: &mut validation,
            expansions: &mut expansions,
            attempts: &mut attempts,
            model_usage: &mut model_usage,
            item_scoped: false,
            iteration_scoped: false,
        },
    );
    if seen.len() > limits.max_nodes {
        validation.issues.push(TaskIssue {
            node_id: String::new(),
            message: format!(
                "任务包含 {} 个节点，超过上限 {}",
                seen.len(),
                limits.max_nodes
            ),
        });
    }
    if expansions > limits.max_loop_expansions {
        validation.issues.push(TaskIssue {
            node_id: String::new(),
            message: format!(
                "循环最多展开 {expansions} 次，超过上限 {}",
                limits.max_loop_expansions
            ),
        });
    }
    if attempts > limits.max_tool_attempts {
        validation.issues.push(TaskIssue {
            node_id: String::new(),
            message: format!(
                "工具调用最多 {attempts} 次，超过上限 {}",
                limits.max_tool_attempts
            ),
        });
    }
    if limits.max_seconds > MAX_RUN_SECONDS {
        validation.issues.push(TaskIssue {
            node_id: String::new(),
            message: format!("单次运行上限不能超过 {} 小时", MAX_RUN_SECONDS / 3600),
        });
    }
    validation.node_count = seen.len();
    validation.max_expansion = expansions;
    validation.model_usage = model_usage;
    if name.trim().is_empty() || name.chars().count() > 120 {
        validation.issues.push(TaskIssue {
            node_id: String::new(),
            message: "任务名称应为 1 到 120 个字符".into(),
        });
    }
    Ok(WorkflowRevision {
        shortcut: None,
        task_id: task_id.into(),
        revision,
        schema_version: SCHEMA_VERSION,
        name: name.trim().into(),
        description: description.trim().into(),
        nodes,
        limits,
        model_usage,
        validation,
        created_at: crate::runtime::types::now(),
    })
}

/// 保存当时的执行信息以便审计；运行时根据命令和实参核对当前插件。
fn bind_contracts(nodes: &mut [TaskNode], catalog: &ToolCatalog) {
    visit_bindings_mut(nodes, &mut |tool| {
        if let Some(contract) = tool.tool.as_deref().and_then(|name| catalog.get(name)) {
            tool.execution
                .get_or_insert_with(|| Box::new(contract.execution.clone()));
            if tool.provider_version.is_none() {
                tool.provider_version.clone_from(&contract.provider_version);
            }
        }
    });
}

fn visit_bindings_mut(nodes: &mut [TaskNode], visit: &mut impl FnMut(&mut ToolNode)) {
    for node in nodes {
        match node {
            TaskNode::Tool(tool) => visit(tool),
            TaskNode::Sequence(node) => visit_bindings_mut(&mut node.nodes, visit),
            TaskNode::Condition(node) => {
                visit_bindings_mut(&mut node.then, visit);
                visit_bindings_mut(&mut node.otherwise, visit);
                visit_bindings_mut(&mut node.unknown, visit);
            }
            TaskNode::ForEach(node) => visit_bindings_mut(&mut node.nodes, visit),
            TaskNode::Repeat(node) => visit_bindings_mut(&mut node.nodes, visit),
            TaskNode::Wait(node) => {
                if let Some(probe) = node.probe.as_mut() {
                    visit(probe);
                }
            }
            TaskNode::Result(_) => {}
        }
    }
}

struct Walk<'a> {
    catalog: &'a ToolCatalog,
    seen: &'a mut HashSet<String>,
    available: &'a mut HashSet<String>,
    validation: &'a mut TaskValidation,
    expansions: &'a mut u32,
    attempts: &'a mut u32,
    model_usage: &'a mut ModelUsage,
    /// 当前是否在 foreach 体内（item 有定义）。
    item_scoped: bool,
    /// 当前是否在 repeat 体内（iteration 有定义）。
    iteration_scoped: bool,
}

fn walk(nodes: &[TaskNode], state: &mut Walk<'_>) {
    for node in nodes {
        let id = node.id().to_owned();
        if id.trim().is_empty() {
            state.validation.issues.push(TaskIssue {
                node_id: id,
                message: "节点缺少 ID".into(),
            });
            continue;
        }
        if !state.seen.insert(id.clone()) {
            state.validation.issues.push(TaskIssue {
                node_id: id,
                message: "节点 ID 重复".into(),
            });
            continue;
        }
        match node {
            TaskNode::Tool(tool) => walk_tool(tool, state),
            TaskNode::Sequence(sequence) => {
                walk(&sequence.nodes, state);
                state.available.insert(id);
            }
            TaskNode::Condition(condition) => {
                check_condition(&condition.condition, state, &id);
                if condition.unknown.is_empty() {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "条件缺少 unknown 分支：缺字段时不能当作 false".into(),
                    });
                }
                walk(&condition.then, state);
                walk(&condition.otherwise, state);
                walk(&condition.unknown, state);
                state.available.insert(id);
            }
            TaskNode::ForEach(each) => {
                check_ref(&each.items, state, &id);
                if each.item_key.trim().is_empty() {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "逐项执行需要稳定的项键".into(),
                    });
                }
                if each.max_items == 0 || each.max_items > MAX_FOREACH_ITEMS_LIMIT {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: format!("逐项上限应为 1 到 {MAX_FOREACH_ITEMS_LIMIT}"),
                    });
                }
                *state.expansions = state.expansions.saturating_add(each.max_items as u32);
                let outer = state.item_scoped;
                state.item_scoped = true;
                walk(&each.nodes, state);
                state.item_scoped = outer;
                state.available.insert(id);
            }
            TaskNode::Repeat(repeat) => {
                if repeat.count.is_none() && repeat.until.is_none() {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "重复执行需要明确次数或退出条件".into(),
                    });
                }
                if repeat.max_iterations == 0 || repeat.max_iterations > MAX_REPEAT_ITERATIONS {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: format!("重复次数上限应在 1 到 {MAX_REPEAT_ITERATIONS} 之间"),
                    });
                }
                if let Some(count) = repeat.count
                    && (count == 0 || count > repeat.max_iterations)
                {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "重复次数必须为正且不超过上限".into(),
                    });
                }
                *state.expansions = state.expansions.saturating_add(repeat.max_iterations);
                let outer = state.iteration_scoped;
                state.iteration_scoped = true;
                walk(&repeat.nodes, state);
                if let Some(until) = &repeat.until {
                    check_condition(until, state, &id);
                }
                state.iteration_scoped = outer;
                state.available.insert(id);
            }
            TaskNode::Wait(wait) => {
                if wait.seconds.is_none() && wait.until.is_none() {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "等待需要固定时长或只读条件".into(),
                    });
                }
                if let Some(seconds) = wait.seconds
                    && (seconds == 0 || seconds > MAX_WAIT_SECONDS)
                {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: format!("等待时长应在 1 到 {MAX_WAIT_SECONDS} 秒之间"),
                    });
                }
                if wait.check_seconds < MIN_WAIT_CHECK_SECONDS {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: format!("检查间隔不能小于 {MIN_WAIT_CHECK_SECONDS} 秒"),
                    });
                }
                if wait.until.is_some() && wait.timeout_seconds.is_none() {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "条件等待必须有绝对期限".into(),
                    });
                }
                if let Some(probe) = &wait.probe {
                    let probe_id = probe.id.clone();
                    if !state.seen.insert(probe_id.clone()) {
                        state.validation.issues.push(TaskIssue {
                            node_id: id.clone(),
                            message: "检查步骤的 ID 与已有节点重复".into(),
                        });
                    }
                    walk_tool(probe, state);
                    // 检查步骤必须是只读的。
                    if let Some(name) = probe.tool.as_deref()
                        && let Some(contract) = state.catalog.get(name)
                        && contract.execution.effect != ToolEffect::ReadOnly
                    {
                        state.validation.issues.push(TaskIssue {
                            node_id: id.clone(),
                            message: "等待中的检查步骤必须是只读的".into(),
                        });
                    }
                    state.available.insert(probe_id);
                }
                if let Some(until) = &wait.until {
                    check_condition(until, state, &id);
                }
                state.available.insert(id);
            }
            TaskNode::Result(result) => {
                for reference in &result.outputs {
                    check_ref(reference, state, &id);
                }
                if result.template.chars().count() > MAX_TEMPLATE_CHARS {
                    state.validation.issues.push(TaskIssue {
                        node_id: id.clone(),
                        message: "结果模板过长".into(),
                    });
                }
                for reference in template_refs(&result.template) {
                    check_ref(&reference, state, &id);
                }
                state.available.insert(id);
            }
        }
    }
}

fn walk_tool(tool: &ToolNode, state: &mut Walk<'_>) {
    let id = tool.id.clone();
    if !tool.arguments.is_object() {
        state.validation.issues.push(TaskIssue {
            node_id: id.clone(),
            message: "工具参数必须是对象".into(),
        });
    }
    let Some(name) = tool.tool.as_deref() else {
        state.validation.issues.push(TaskIssue {
            node_id: id.clone(),
            message: "工具节点没有绑定工具".into(),
        });
        return;
    };
    let Some(contract) = state.catalog.get(name) else {
        // 缺契约时只记 issue，是否发布由调用方判定。
        state.validation.issues.push(TaskIssue {
            node_id: id.clone(),
            message: "找不到这一步需要的操作，请检查插件和任务设置。".into(),
        });
        *state.model_usage = ModelUsage::Unknown;
        return;
    };
    if !arguments_match(tool, &contract.input_schema) {
        state.validation.issues.push(TaskIssue {
            node_id: id.clone(),
            message: "参数不符合工具契约".into(),
        });
    }
    check_refs_in_value(&tool.arguments, state, &id);
    let usage = resolve_usage(contract.execution.model_usage, contract.execution.effect);
    if !usage.is_deterministic() {
        *state.model_usage = if usage == ModelUsage::Unknown {
            ModelUsage::Unknown
        } else if *state.model_usage != ModelUsage::Unknown {
            ModelUsage::Possible
        } else {
            *state.model_usage
        };
    }
    if retry_not_supported(tool, &contract.execution) {
        state.validation.issues.push(TaskIssue {
            node_id: id.clone(),
            message: "该工具没有幂等保证，不能配置自动重试".into(),
        });
    }
    *state.attempts = state.attempts.saturating_add(match tool.on_failure {
        FailurePolicy::BoundedRetry { max_attempts, .. } => max_attempts.max(1),
        _ => 1,
    });
    state.available.insert(id);
}

/// 无幂等保证的写入不能套通用重试。
fn retry_not_supported(tool: &ToolNode, execution: &ToolExecution) -> bool {
    execution.idempotency == crate::extension::IdempotencyMode::NeverRetry
        && [&tool.on_failure, &tool.on_unverified]
            .iter()
            .any(|policy| matches!(policy, FailurePolicy::BoundedRetry { max_attempts, .. } if *max_attempts > 1))
}

fn check_condition(condition: &Condition, state: &mut Walk<'_>, id: &str) {
    condition.visit(&mut |reference| check_ref(reference, state, id));
}

fn check_ref(reference: &ValueRef, state: &mut Walk<'_>, id: &str) {
    match reference {
        ValueRef::Literal { .. } => {}
        ValueRef::NodeOutput { node, .. } => {
            if !state.available.contains(node) {
                state.validation.issues.push(TaskIssue {
                    node_id: id.to_owned(),
                    message: format!("引用了尚未执行或不在当前作用域的节点「{node}」"),
                });
            }
        }
        ValueRef::Item { .. } => {
            if !state.item_scoped {
                state.validation.issues.push(TaskIssue {
                    node_id: id.to_owned(),
                    message: "循环项只在逐项执行的步骤内有定义".into(),
                });
            }
        }
        ValueRef::Iteration => {
            if !state.iteration_scoped {
                state.validation.issues.push(TaskIssue {
                    node_id: id.to_owned(),
                    message: "迭代序号只在重复执行的步骤内有定义".into(),
                });
            }
        }
    }
}

/// 参数里的引用写成 `{"$ref":{"node":"a","path":["b"]}}`，编译时解析成显式路径。
fn check_refs_in_value(value: &Value, state: &mut Walk<'_>, id: &str) {
    match value {
        Value::Object(map) => {
            if let Some(reference) = map.get("$ref") {
                match serde_json::from_value::<ValueRef>(reference.clone()) {
                    Ok(parsed) if map.len() == 1 => check_ref(&parsed, state, id),
                    _ => state.validation.issues.push(TaskIssue {
                        node_id: id.to_owned(),
                        message: "参数引用必须是唯一的 $ref 字段，并使用合法的取值引用".into(),
                    }),
                }
                return;
            }
            for nested in map.values() {
                check_refs_in_value(nested, state, id);
            }
        }
        Value::Array(items) => {
            for nested in items {
                check_refs_in_value(nested, state, id);
            }
        }
        _ => {}
    }
}

/// 结果模板只允许 `{{ ... }}` 里的受限引用，其余按字面量转义输出。
pub fn template_refs(template: &str) -> Vec<ValueRef> {
    let mut refs = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let expression = after[..end].trim();
        if let Some(reference) = parse_expression(expression) {
            refs.push(reference);
        }
        rest = &after[end + 2..];
    }
    refs
}

fn parse_expression(expression: &str) -> Option<ValueRef> {
    if expression == "item" {
        return Some(ValueRef::Item { path: vec![] });
    }
    if expression == "iteration" {
        return Some(ValueRef::Iteration);
    }
    let path = expression.strip_prefix("nodes.")?;
    let mut segments = path.split('.').map(str::to_owned).collect::<Vec<_>>();
    if segments.is_empty() {
        return None;
    }
    let node = segments.remove(0);
    let path = segments
        .into_iter()
        .filter(|segment| segment != "output")
        .collect::<Vec<_>>();
    Some(ValueRef::NodeOutput { node, path })
}

/// 受限模板渲染：取不到的引用保持为空串并列入 missing。
pub fn render_template(template: &str, scope: &Scope) -> (String, Vec<String>) {
    let mut missing = Vec::new();
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        rendered.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            rendered.push_str(&rest[start..]);
            return (rendered, missing);
        };
        let expression = after[..end].trim();
        match parse_expression(expression).and_then(|reference| reference.resolve(scope)) {
            Some(Value::String(text)) => rendered.push_str(&text),
            Some(value) => rendered.push_str(&value.to_string()),
            None => missing.push(expression.to_owned()),
        }
        rest = &after[end + 2..];
    }
    rendered.push_str(rest);
    (rendered, missing)
}

/// 运行前把参数里的 `$ref` 解析成真实值；取不到时返回缺失路径名。
pub fn resolve_arguments(arguments: &Value, scope: &Scope) -> std::result::Result<Value, String> {
    match arguments {
        Value::Object(map) => {
            if let Some(reference) = map.get("$ref")
                && map.len() == 1
            {
                let parsed: ValueRef = serde_json::from_value(reference.clone())
                    .map_err(|_| "引用格式无效".to_owned())?;
                return parsed
                    .resolve(scope)
                    .ok_or_else(|| format!("引用 {} 当前取不到值", describe_ref(&parsed)));
            }
            let mut resolved = serde_json::Map::new();
            for (key, value) in map {
                resolved.insert(key.clone(), resolve_arguments(value, scope)?);
            }
            Ok(Value::Object(resolved))
        }
        Value::Array(items) => items
            .iter()
            .map(|item| resolve_arguments(item, scope))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Value::Array),
        other => Ok(other.clone()),
    }
}

fn describe_ref(reference: &ValueRef) -> String {
    match reference {
        ValueRef::Literal { .. } => "常量".into(),
        ValueRef::NodeOutput { node, path } => {
            if path.is_empty() {
                node.clone()
            } else {
                format!("{node}.{}", path.join("."))
            }
        }
        ValueRef::Item { .. } => "循环项".into(),
        ValueRef::Iteration => "迭代序号".into(),
    }
}

/// 动态参数的值在运行时才能取得；只放宽有效引用所在的值，其余结构继续校验。
/// 调用工具前仍由运行时按真实参数执行完整契约校验。
fn symbolic_argument_schema(schema: &Value, value: &Value, root: &Value, depth: usize) -> Value {
    if depth > 64 {
        return schema.clone();
    }
    if value.as_object().is_some_and(|map| {
        map.len() == 1
            && map.get("$ref").is_some_and(|reference| {
                serde_json::from_value::<ValueRef>(reference.clone()).is_ok()
            })
    }) {
        return Value::Bool(true);
    }
    let mut selected = schema.clone();
    if let Some(reference) = schema["$ref"]
        .as_str()
        .and_then(|reference| reference.strip_prefix('#'))
        && let Some(target) = root.pointer(reference)
    {
        selected = symbolic_argument_schema(target, value, root, depth + 1);
    }
    if !selected.is_object() {
        return selected;
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(branches) = selected.get_mut(keyword).and_then(Value::as_array_mut) {
            for branch in branches {
                *branch = symbolic_argument_schema(branch, value, root, depth + 1);
            }
        }
    }
    if let Some(fields) = value.as_object() {
        for (name, argument) in fields {
            if let Some(property) = selected["properties"].get(name).cloned() {
                selected["properties"][name] =
                    symbolic_argument_schema(&property, argument, root, depth + 1);
            }
        }
    }
    if let Some(items) = value.as_array()
        && (selected["items"].is_object() || selected["items"].is_boolean())
    {
        let item_schema = selected["items"].clone();
        selected["prefixItems"] = Value::Array(
            items
                .iter()
                .map(|item| symbolic_argument_schema(&item_schema, item, root, depth + 1))
                .collect(),
        );
    }
    selected
}
