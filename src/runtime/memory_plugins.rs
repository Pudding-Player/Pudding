//! 插件归属由实际注册的工具和技能决定，模型和记忆正文都不提供标签。
use super::{Experience, MemoryEntry, MemoryStore};
use crate::{
    config::AppConfig,
    error::Result,
    extension::{ToolDefinition, providers, skills::SkillRegistry},
    runtime::{Supervisor, types::hash},
};
use rusqlite::{Connection, params};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct PluginScope {
    owners: BTreeMap<String, String>,
    skills: BTreeMap<String, String>,
    available: BTreeSet<String>,
    known: BTreeSet<String>,
    tools: BTreeSet<String>,
}

impl PluginScope {
    fn new(config: &AppConfig, tools: &[ToolDefinition], skills: &SkillRegistry) -> Self {
        let mut scope = Self::default();
        scope.known.extend(
            config
                .plugins
                .enabled
                .iter()
                .chain(&config.plugins.disabled)
                .cloned(),
        );
        for tool in tools {
            if let Some(id) = providers::provider_of_tool(&tool.name, &tool.source) {
                scope.owners.insert(tool.name.clone(), id.clone());
                if !config.plugin_enabled(&id) {
                    continue;
                }
                scope.available.insert(id);
            }
            scope.tools.insert(tool.name.clone());
        }
        for skill in skills.list() {
            if let Some(id) = skill.source.plugin()
                && config.plugin_enabled(id)
            {
                scope.skills.insert(skill.name.clone(), id.to_owned());
                scope.available.insert(id.to_owned());
            }
        }
        scope
    }

    fn owner(&self, tool: &str) -> Option<String> {
        if let Some(id) = self.owners.get(tool) {
            return Some(id.clone());
        }
        if self.tools.contains(tool) {
            return None;
        }
        // 旧记录中的插件可能已停用，优先识别标准名。别名必须属于已知插件的命名空间。
        providers::infer_provider(tool).or_else(|| {
            self.known
                .iter()
                .filter(|id| {
                    tool.strip_prefix(id.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
                })
                .max_by_key(|id| id.len())
                .cloned()
        })
    }

    pub(super) fn active_json(&self) -> Result<String> {
        Ok(serde_json::to_string(&self.available)?)
    }

    pub(super) fn allows(&self, entry: &MemoryEntry) -> bool {
        entry.plugin_ids.is_subset(&self.available)
            && (self.tools.is_empty()
                || entry.experience.steps.iter().all(|step| {
                    self.tools.contains(&step.tool)
                        && self
                            .owners
                            .get(&step.tool)
                            .is_none_or(|id| entry.plugin_ids.contains(id))
                }))
    }

    pub(super) fn tags(
        &self,
        db: &Connection,
        experience: &Experience,
        run_id: &str,
    ) -> Result<BTreeSet<String>> {
        let mut tags = BTreeSet::new();
        let mut shared = BTreeSet::new();
        for step in &experience.steps {
            if let Some(owner) = self.owner(&step.tool) {
                tags.insert(owner);
            } else if matches!(
                step.tool.as_str(),
                "skills.read"
                    | "skills.reference"
                    | "software_source.list"
                    | "software_source.search"
                    | "software_source.read"
            ) {
                shared.insert(step.tool.as_str());
            }
        }
        // 共享入口没有固定提供方，只看来源运行中相应调用的结构化参数。
        if !shared.is_empty()
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='runtime_message_owners')",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            let mut q = db.prepare("SELECT m.tool_calls_json FROM messages m JOIN runtime_message_owners o ON o.message_id=m.id
                WHERE o.run_id=?1 AND m.role='assistant' AND m.tool_calls_json IS NOT NULL AND m.tool_calls_json<>'[]'")?;
            for value in q.query_map([run_id], |r| r.get::<_, String>(0))? {
                let calls: Vec<crate::model::ToolCall> = serde_json::from_str(&value?)?;
                for call in calls.iter().filter(|c| shared.contains(c.name.as_str())) {
                    if call.name.starts_with("skills.") {
                        if let Some(name) = call.arguments["name"].as_str()
                            && let Some(plugin) = self.skills.get(name)
                        {
                            tags.insert(plugin.clone());
                        }
                    } else if let Some(id) =
                        call.arguments["app"].as_str().filter(|id| !id.is_empty())
                    {
                        tags.insert(id.to_owned());
                    }
                }
            }
        }
        Ok(tags)
    }
}

impl MemoryStore {
    pub(crate) fn plugins_available(&self, entry: &MemoryEntry) -> bool {
        self.plugins.read().unwrap().allows(entry)
    }

    pub(super) fn plugin_tags(
        &self,
        db: &Connection,
        experience: &Experience,
        run_id: &str,
    ) -> Result<String> {
        Ok(serde_json::to_string(
            &self.plugins.read().unwrap().tags(db, experience, run_id)?,
        )?)
    }

    fn sync_plugins(&self, scope: PluginScope) -> Result<()> {
        let signature = hash(&json!([scope.available, scope.owners, scope.skills]));
        let mut db = self.connection.lock().unwrap();
        let mut current = self.plugins.write().unwrap();
        *current = scope;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx.query_row(
            "SELECT plugin_scope FROM runtime_memory_meta WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        if previous.as_deref() != Some(&signature)
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_experiences WHERE plugin_ids IS NULL)",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            // 仅在注册关系变化时补标。暂时消失的依赖不能因重启、卸载或停用被抹掉。
            let mut q =
                tx.prepare("SELECT id, body, source_run_id, plugin_ids FROM runtime_experiences")?;
            let rows = q.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            let mut updates = vec![];
            for row in rows {
                let (id, body, run, old) = row?;
                let experience: Experience = serde_json::from_str(&body)?;
                let mut tags = current.tags(&tx, &experience, &run)?;
                if let Some(saved) = &old {
                    tags.extend(serde_json::from_str::<BTreeSet<String>>(saved)?);
                }
                let value = serde_json::to_string(&tags)?;
                if old.as_ref() != Some(&value) {
                    updates.push((id, value));
                }
            }
            drop(q);
            for (id, value) in updates {
                tx.execute(
                    "UPDATE runtime_experiences SET plugin_ids=?1 WHERE id=?2",
                    params![value, id],
                )?;
            }
            tx.execute(
                "UPDATE runtime_memory_meta SET plugin_scope=?1,
                edit_epoch=edit_epoch+CASE WHEN plugin_scope IS NULL THEN 0 ELSE 1 END WHERE id=1",
                [signature],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

impl Supervisor {
    pub(crate) fn sync_memory_plugins(&self) -> Result<()> {
        let definitions = self.memory_definitions();
        let scope = PluginScope::new(&self.config.read().unwrap(), &definitions, &self.skills());
        self.memory.sync_plugins(scope)
    }
}
