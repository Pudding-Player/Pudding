//! 自动学习只持久化可迁移的判断及其证据来源。人工编辑与原始审计数据不做改写。
use super::*;

/// 本次工具参数中真实出现的名称、值和标识，不使用应用词典判断归属。
pub(super) fn collect_bindings(value: &Value, literals: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                if !matches!(name.as_str(), "methodId" | "tool" | "query" | "mode") {
                    collect_bindings(value, literals);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_bindings(item, literals);
            }
        }
        Value::String(value) => {
            let literal = value.trim();
            if (2..=160).contains(&literal.chars().count()) {
                literals.insert(literal.to_owned());
            }
        }
        _ => {}
    }
}

/// 对象身份和实际设置值只用来识别实例泄漏，不作为可迁移的事实。
pub(super) fn collect_result_bindings(value: &Value, literals: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if matches!(
                    key.as_str(),
                    "methodId" | "inputSchema" | "outputSchema" | "guide"
                ) {
                    continue;
                }
                if matches!(
                    key.as_str(),
                    "name" | "id" | "path" | "currentValue" | "newValue" | "oldValue"
                ) || key.ends_with("Id")
                    || key.ends_with("Path")
                    || key.ends_with("Name")
                {
                    collect_bindings(value, literals);
                } else {
                    collect_result_bindings(value, literals);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_result_bindings(item, literals);
            }
        }
        _ => {}
    }
}

/// 将实际参数替换为类型和字段关系。通用的工具标识和方法标识仍用于校验来源。
pub(super) fn abstract_arguments(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if key != "methodId" && key != "tool" {
                    abstract_arguments(value);
                }
            }
        }
        Value::Array(items) => {
            items.truncate(1);
            for item in items {
                abstract_arguments(item);
            }
        }
        Value::String(_) => *value = json!("[本轮文本参数]"),
        Value::Number(_) => *value = json!("[本轮数字参数]"),
        Value::Bool(_) => *value = json!("[本轮布尔参数]"),
        Value::Null => {}
    }
}

pub(super) fn mask_literals(value: &mut Value, bindings: &BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if !matches!(
                    key.as_str(),
                    "methodId" | "tool" | "callId" | "mergeInto" | "kind"
                ) {
                    mask_literals(value, bindings);
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| mask_literals(item, bindings)),
        Value::String(text) => {
            for binding in bindings {
                if text.contains(binding) {
                    *text = text.replace(binding, "[本轮取值]");
                }
            }
        }
        _ => {}
    }
}

fn instance_text(text: &str) -> bool {
    static INSTANCE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(|| regex::Regex::new(
        r#"(?ix)(?:[a-z]:[/\\]|\\\\|(?:^|[\s"'])/(?:[^/\s]+/)+|https?://|[0-9a-f]{24,}|[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}|[\r\n]|(?:^|\s)\d+[.)、]\s*.+\d+[.)、]|(?:\S+\s*(?:→|->)\s*){2}|\{[^{}]*[:=][^{}]*\}|\[本轮(?:取值|.{2}参数)\]|[\w.]+\s*[:=：]\s*(?:["']|\d+|true\b|false\b))"#
    ).unwrap()).is_match(text)
}

impl Experience {
    pub(super) fn portable(&self, bindings: &BTreeSet<String>) -> bool {
        let bindings = bindings
            .iter()
            .map(|s| s.to_lowercase())
            .collect::<Vec<_>>();
        let prose = [&self.title, &self.intent, &self.summary]
            .into_iter()
            .chain(&self.keywords)
            .chain(&self.conditions)
            .chain(&self.verification)
            .chain(&self.pitfalls)
            .chain(&self.anchors)
            .chain(self.steps.iter().flat_map(|step| {
                std::iter::once(&step.action)
                    .chain(step.input_roles.keys())
                    .chain(step.input_roles.values())
            }));
        for text in prose {
            if instance_text(text) || scrub_text(text) != *text {
                return false;
            }
            let normalized = text.to_lowercase();
            if bindings.iter().any(|v| normalized.contains(v)) {
                return false;
            }
        }
        true
    }
}

impl MemoryStore {
    pub(crate) fn available_to_agent(&self, entry: &MemoryEntry) -> Result<bool> {
        // 人工编辑只允许绕过可移植性检查，不能越过插件边界。
        if !self.plugins_available(entry) {
            return Ok(false);
        }
        if entry.user_edited {
            return Ok(true);
        }
        let key = crate::runtime::types::hash(&json!([
            entry.source_run_id,
            entry.source_conversation_id,
            entry.revision,
            entry.experience
        ]));
        let cached = self.portability_cache.lock().unwrap().get(&key).copied();
        if cached == Some(false) {
            return Ok(false);
        }
        let mut bindings = BTreeSet::new();
        let db = self.connection.lock().unwrap();
        // 独立记忆库不带对话表。正式运行库必须仍有对应的来源运行：
        // 对话删除会级联清除证据，但不会修改条目版本，即使命中缓存也要复核。
        let linked = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='runtime_message_owners')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        if linked
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_runs WHERE id=?1 AND conversation_id=?2)",
                params![entry.source_run_id, entry.source_conversation_id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
        if cached == Some(true) {
            return Ok(true);
        }
        if linked {
            let mut statement = db.prepare("SELECT m.tool_calls_json FROM messages m JOIN runtime_message_owners o ON m.id=o.message_id WHERE o.run_id=?1 AND m.conversation_id=?2 AND m.role='assistant' AND m.tool_calls_json IS NOT NULL AND m.tool_calls_json<>'[]'")?;
            let rows = statement.query_map(
                params![entry.source_run_id, entry.source_conversation_id],
                |row| row.get::<_, String>(0),
            )?;
            for row in rows {
                let Ok(calls) = serde_json::from_str::<Vec<crate::model::ToolCall>>(&row?) else {
                    return Ok(false);
                };
                for call in calls {
                    if !call.name.starts_with("memory.") {
                        collect_bindings(&call.arguments, &mut bindings);
                    }
                }
            }
        }
        let mut observations =
            db.prepare("SELECT payload FROM runtime_goal_evidence WHERE run_id=?1")?;
        let rows = observations.query_map([&entry.source_run_id], |row| row.get::<_, String>(0))?;
        for row in rows {
            if let Ok(receipt) = serde_json::from_str::<Value>(&row?) {
                collect_result_bindings(&receipt["evidence"]["value"], &mut bindings);
            }
        }
        drop(observations);
        drop(db);
        let allowed = entry.experience.portable(&bindings);
        let mut cache = self.portability_cache.lock().unwrap();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, allowed);
        Ok(allowed)
    }
}

/// 原始记录继续可由用户审计，传入模型的部分逐条重查修订和依赖。
fn visible(store: &MemoryStore, value: &Value, enabled: bool) -> bool {
    enabled
        && value["id"]
            .as_str()
            .and_then(|id| store.get(id).ok())
            .is_some_and(|entry| {
                value["revision"] == entry.revision
                    && store.available_to_agent(&entry).unwrap_or(false)
            })
}

fn filter_result(store: &MemoryStore, payload: &mut Value, enabled: bool) {
    if payload["ok"] == false {
        return;
    }
    if let Some(entries) = payload
        .get_mut("value")
        .and_then(|v| v.get_mut("entries"))
        .and_then(Value::as_array_mut)
    {
        entries.retain(|item| visible(store, &item["entry"], enabled));
    } else if !visible(store, &payload["value"]["entry"], enabled) {
        *payload = json!({"ok":false,"error":"该历史记忆已更新或不再用于当前任务。"});
    }
}

/// 按 ID 回读时，先过滤再分页；既不返回原始记忆正文，也不暴露其长度。
pub(super) fn project_material(
    store: &MemoryStore,
    content: &str,
    enabled: bool,
) -> Option<String> {
    if let Some(body) = content
        .strip_prefix(MEMORY_HEADER)
        .and_then(|v| v.strip_prefix('\n'))
    {
        let mut value = serde_json::from_str::<Value>(body).unwrap_or_default();
        if let Some(entries) = value["entries"].as_array_mut() {
            entries.retain(|entry| visible(store, entry, enabled));
            if !entries.is_empty() {
                return Some(format!("{MEMORY_HEADER}\n{value}"));
            }
        }
        return Some("当前没有可用的历史经验。".into());
    }
    if !content.contains("requiresCurrentVerification") && !content.contains(MEMORY_HEADER) {
        return None;
    }
    let mut payload: Value = serde_json::from_str(content).ok()?;
    if payload["value"]["requiresCurrentVerification"] == true
        && (payload["value"]["entries"].is_array() || payload["value"]["entry"].is_object())
    {
        filter_result(store, &mut payload, enabled);
        return Some(payload.to_string());
    }
    if payload["value"]["historical"] == true {
        filter_material(store, &mut payload["value"], enabled);
        return Some(payload.to_string());
    }
    None
}

pub(super) fn filter_material(store: &MemoryStore, item: &mut Value, enabled: bool) {
    if !matches!(item["role"].as_str(), None | Some("tool" | "context")) {
        return;
    }
    if let Some(content) = item["content"].as_str()
        && let Some(filtered) = project_material(store, content, enabled)
    {
        item["content"] = json!(filtered);
        if item.get("totalChars").is_some() {
            item["totalChars"] =
                json!(item["content"].as_str().unwrap_or_default().chars().count());
            item["truncated"] = json!(false);
            item["nextOffset"] = Value::Null;
        }
    }
}

/// 保持模型协议中的调用与回执配对。
pub(super) fn project_reads(
    store: &MemoryStore,
    history: &mut [crate::model::Message],
    enabled: bool,
) {
    let calls = history
        .iter()
        .flat_map(|m| &m.tool_calls)
        .filter(|c| {
            matches!(
                c.name.as_str(),
                "memory.read" | "memory.search" | "history.read" | "observation.read"
            )
        })
        .map(|c| (c.id.clone(), c.name.clone()))
        .collect::<BTreeMap<_, _>>();
    for message in history {
        for call in &mut message.tool_calls {
            if call.name == "memory.revise" && !visible(store, &call.arguments, enabled) {
                // 旧修订的参数包含完整经验。只在发给模型的副本中移除正文。
                call.arguments = json!({"unavailable":true});
            }
        }
        if message.role != crate::model::Role::Tool {
            continue;
        }
        let Some(name) = message.tool_call_id.as_ref().and_then(|id| calls.get(id)) else {
            continue;
        };
        let mut payload = serde_json::from_str::<Value>(&message.content).unwrap_or_default();
        if name.starts_with("memory.") {
            filter_result(store, &mut payload, enabled);
        } else if payload["value"]["historical"] == true {
            filter_material(store, &mut payload["value"], enabled);
        } else {
            continue;
        }
        message.content = payload.to_string();
    }
}
