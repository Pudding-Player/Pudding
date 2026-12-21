mod connections;
mod ipc_policy;
#[cfg(feature = "desktop")]
pub mod lan_control;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    config::{AppConfig, ModelAuth, ModelConfig, ModelOptions, ModelProtocol},
    error::{Error, Result},
    extension::plugins::{PluginManager, PluginManifest, PluginState, read_manifest},
    extension::skills::SkillRegistry,
    extension::{FunctionTool, ToolEffect, ToolExecution, ToolRegistry},
    model::list_remote_models,
    runtime::types::Event,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelView<'a> {
    id: &'a str,
    name: &'a str,
    protocol: crate::config::ModelProtocol,
    model: &'a str,
    base_url: &'a str,
    active: bool,
    timeout_ms: u64,
    context_window: u64,
    max_output_tokens: Option<u64>,
    provider_output_limit: Option<u64>,
    auth: crate::config::ModelAuth,
    prompt_cache: bool,
    api_key: &'a Option<String>,
}

struct Extensions {
    skills: Arc<SkillRegistry>,
    plugins: Arc<PluginManager>,
    tools: Arc<ToolRegistry>,
}

pub struct AppController {
    pub distribution: Arc<crate::distribution::Distribution>,
    software_support: Arc<crate::software_support::Support>,
    active_connections: HashMap<String, PathBuf>,
    /// 本轮由应用发起连接、提供方确认已拉起的软件；退出时按偏好请求关闭。
    launched: Mutex<Vec<String>>,
    _process_lock: std::fs::File,
    config_edit: Mutex<()>,
    config_path: PathBuf,
    config: Mutex<AppConfig>,
    extensions: RwLock<Extensions>,
    supervisor: Arc<crate::runtime::Supervisor>,
    operations: Arc<crate::runtime::operation::operations::OperationEngine>,
    scheduler: Arc<crate::scheduler::Scheduler>,
    bound_only: bool,
}

/// 仅向插件传递它在连接参数中明确声明的启动选项。
struct ConnectionOptions {
    start: bool,
    silent: Option<bool>,
}

impl ConnectionOptions {
    fn apply_defaults(&self, prefs: &mut crate::software_support::Preferences) {
        prefs.launch_silently = self
            .silent
            .map(|default| prefs.launch_silently.unwrap_or(default));
    }
}

impl AppController {
    pub fn shutdown(&self) {
        self.distribution.stop_background();
        self.scheduler.shutdown();
        if self.bound_only {
            self.supervisor.shutdown_bound_only();
        } else {
            self.supervisor.shutdown();
        }
        // 只关闭本轮由应用拉起的软件，且只请声明了断开操作的提供方处理；
        // 提供方没有对应控制或用户不要求关闭时保持原状。
        let launched = std::mem::take(&mut *self.launched.lock().unwrap());
        for app in launched {
            let prefs = match self.software_preferences(&app) {
                Ok(prefs) => prefs,
                Err(error) => {
                    log::warn!("读取 {app} 的连接偏好失败：{error}");
                    continue;
                }
            };
            if !prefs.close_launched || !self.provider_declares(&app, "disconnect") {
                continue;
            }
            if let Err(error) = self.plugin_control_value(&app, "disconnect", None) {
                log::warn!("关闭本轮拉起的 {app} 失败：{error}");
            }
        }
    }
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        Self::load_with_mode(path, false, crate::scheduler::Scheduler::open, Ok)
    }

    pub(crate) fn load_bound_only(path: impl AsRef<Path>) -> Result<Self> {
        Self::load_with_mode(path, true, crate::scheduler::Scheduler::open, Ok)
    }

    #[cfg(feature = "dev-ipc")]
    pub fn load_with_task_backend(
        path: impl AsRef<Path>,
        backend: Arc<dyn crate::scheduler::system::TaskBackend>,
        restrict_tools: impl FnOnce(ToolRegistry) -> Result<ToolRegistry>,
    ) -> Result<Self> {
        Self::load_with_mode(
            path,
            false,
            |path, config| crate::scheduler::Scheduler::open_with_backend(path, config, backend),
            restrict_tools,
        )
    }

    #[cfg(feature = "dev-ipc")]
    pub fn enqueue_due_schedule(&self, id: &str) -> Result<Value> {
        Ok(self.scheduler.enqueue_due(id)?.view())
    }

    fn load_with_mode(
        path: impl AsRef<Path>,
        bound_only: bool,
        open_scheduler: impl FnOnce(&Path, &AppConfig) -> Result<Arc<crate::scheduler::Scheduler>>,
        restrict_tools: impl FnOnce(ToolRegistry) -> Result<ToolRegistry>,
    ) -> Result<Self> {
        let config_path = path.as_ref().to_path_buf();
        let config = AppConfig::load(&config_path)?;
        if let Some(parent) = config.storage.database.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let process_lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(config.storage.database.with_extension("runtime.lock"))?;
        process_lock
            .try_lock()
            .map_err(|_| Error::Conflict("该数据目录已有运行中的 Pudding".into()))?;
        let mut skills = SkillRegistry::default();
        let config_dir = config_directory(&config_path);
        let distribution = Arc::new(crate::distribution::Distribution::load(&config_dir)?);
        let software_support = Arc::new(crate::software_support::Support::new(&config_dir));
        let active_connections: HashMap<String, PathBuf> = software_support
            .installed_connections()
            .into_iter()
            .filter_map(|(app, path)| {
                let manifest = |base: &Path| read_manifest::<PluginManifest>(base).ok().flatten();
                let offered = manifest(&path)?;
                let bundled = config
                    .plugins
                    .directories
                    .iter()
                    .find_map(|root| manifest(&root.join(&app)))?;
                crate::distribution::compare_versions(&offered.version, &bundled.version)
                    .is_ok_and(|order| order.is_gt())
                    .then_some((app, path))
            })
            .collect();
        skills.load(&skill_directories(&config, &config_dir))?;
        for text in crate::extension::skills::EMBEDDED_SKILLS {
            skills.load_embedded(text)?;
        }
        let mut tools = ToolRegistry::default();
        let mut plugins = PluginManager::default();
        plugins.set_data_root(crate::data_directory::path(&config_dir).join("plugins"));
        for (app, path) in &active_connections {
            plugins.override_connection(app, path.clone());
        }
        let scheduler = open_scheduler(&config_path, &config)?;
        plugins.provide_mcp("windows-scheduler", scheduler.server()?);
        plugins.load_configured(&config.plugins, &mut tools, &mut skills, |app| {
            software_support
                .preferences(app, true)
                .is_ok_and(|prefs| prefs.auto_connect)
        })?;
        scheduler.sync_default_actions(
            plugins
                .list()
                .iter()
                .filter(|plugin| plugin.state == PluginState::Enabled)
                .map(|plugin| {
                    (
                        plugin.manifest.id.as_str(),
                        &plugin.manifest.schedule_defaults,
                    )
                }),
        );
        let skills = Arc::new(skills);
        let plugins = Arc::new(plugins);
        register_builtin_tools(
            &mut tools,
            plugins.clone(),
            Arc::new(crate::runtime::workspace::Workspace::from_config(
                &config_path,
            )),
            software_support.clone(),
        )?;
        let tools = Arc::new(restrict_tools(tools)?);
        let operation_store = Arc::new(
            crate::runtime::operation::operations::OperationStore::open(&config.storage.database)?,
        );
        let artifact_root = config.storage.database.with_extension("artifacts");
        let artifacts = Arc::new(crate::runtime::store::artifacts::ArtifactStore::new(
            artifact_root,
            64 * 1024 * 1024,
        )?);
        let operations = Arc::new(crate::runtime::operation::operations::OperationEngine::new(
            operation_store,
            artifacts,
        ));
        operations.configure_file_brokers(plugins.broker_specs())?;
        operations.configure_verifiers(plugins.adapters());
        let build = if bound_only {
            crate::runtime::Supervisor::new_bound_only
        } else {
            crate::runtime::Supervisor::new
        };
        let supervisor = build(
            config.clone(),
            skills.clone(),
            tools.clone(),
            operations.clone(),
            plugins.adapters().to_vec(),
        )?;
        scheduler.attach(&supervisor)?;
        Ok(Self {
            _process_lock: process_lock,
            config_edit: Mutex::new(()),
            distribution,
            software_support,
            active_connections,
            launched: Mutex::new(Vec::new()),
            config_path,
            config: Mutex::new(config),
            extensions: RwLock::new(Extensions {
                skills,
                plugins,
                tools,
            }),
            supervisor,
            operations,
            scheduler,
            bound_only,
        })
    }

    pub fn handle(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        _emit: Arc<dyn Fn(String, Event) + Send + Sync>,
    ) -> Result<Value> {
        self.handle_request(method, params, false)
    }

    #[cfg(feature = "desktop")]
    fn handle_lan(self: &Arc<Self>, method: &str, params: Value) -> Result<Value> {
        self.handle_request(method, params, true)
    }

    fn handle_request(self: &Arc<Self>, method: &str, params: Value, lan: bool) -> Result<Value> {
        let _edit = ipc_policy::serial_config(method).then(|| self.config_edit.lock().unwrap());
        match method {
            "softwareSupport.status"
            | "softwareSupport.sources"
            | "softwareSupport.preferences"
            | "softwareSupport.refresh"
            | "softwareSupport.download"
            | "softwareSupport.cancel"
            | "softwareSupport.setSourceEnabled"
            | "softwareSupport.removeSource"
            | "softwareSupport.connect"
            | "softwareSupport.savePreferences"
            | "softwareSupport.installConnection" => self.software_support_request(method, &params),
            "memory.state" => {
                let mut state = self.supervisor.memory.state_snapshot()?;
                let enabled = self.supervisor.memory_enabled();
                state["enabled"] = json!(enabled);
                state["reviewing"] = json!(enabled && state["reviewing"] == true);
                Ok(state)
            }
            "memory.setEnabled" => {
                let enabled = params["enabled"]
                    .as_bool()
                    .ok_or_else(|| Error::Config("enabled 必须是布尔值".into()))?;
                self.supervisor.update_memory_enabled(enabled, || {
                    AppConfig::set_memory_enabled(&self.config_path, enabled)
                })?;
                self.config.lock().unwrap().runtime.memory_enabled = enabled;
                Ok(json!({"enabled":enabled}))
            }
            "memory.list" => {
                let definitions = self.supervisor.memory_definitions();
                let entries = self.supervisor.memory.list(200)?;
                Ok(
                    json!({"entries":entries.iter().map(|entry| json!({"entry":entry,"compatible":self.supervisor.memory.plugins_available(entry) && entry.compatible(&definitions)})).collect::<Vec<_>>() }),
                )
            }
            "memory.update" => {
                let experience: crate::runtime::memory::Experience =
                    serde_json::from_value(params["experience"].clone())?;
                let id = required(&params, "id")?;
                let entry = self.supervisor.memory.get(id)?;
                let schemas =
                    entry.schemas_for_edit(&experience, &self.supervisor.memory_definitions())?;
                self.supervisor.memory.edit(
                    id,
                    params["revision"].as_u64().unwrap_or(0),
                    &experience,
                    &schemas,
                )?;
                Ok(json!({"updated":true}))
            }
            "memory.delete" => {
                self.supervisor.memory.forget(
                    required(&params, "id")?,
                    params["revision"].as_u64().unwrap_or(0),
                )?;
                Ok(json!({"deleted":true}))
            }
            "release.state" => Ok(self.distribution.state()),
            "release.configureUpdates" => self.distribution.configure_updates(
                serde_json::from_value(params["route"].clone())?,
                params["automaticUpdates"]
                    .as_bool()
                    .ok_or_else(|| Error::Config("automaticUpdates 必须是布尔值".into()))?,
                params
                    .get("channel")
                    .map(|channel| {
                        channel
                            .as_str()
                            .ok_or_else(|| Error::Config("channel 必须是字符串".into()))
                    })
                    .transpose()?,
            ),
            "release.check" => {
                let result = self.distribution.check();
                let distribution = self.distribution.clone();
                let target = result
                    .as_ref()
                    .ok()
                    .and_then(|value| value["release"]["version"].as_str())
                    .map(str::to_owned);
                let failed = result.is_err();
                std::thread::spawn(move || {
                    distribution.record("update_check", target.as_deref());
                    if failed {
                        distribution.record("update_failed", None);
                    } else if target.is_some() {
                        distribution.record("update_available", target.as_deref());
                    }
                });
                result
            }
            "release.configure" => self.distribution.configure(
                params["analyticsEnabled"]
                    .as_bool()
                    .ok_or_else(|| Error::Config("analyticsEnabled 必须是布尔值".into()))?,
                required(&params, "channel")?,
            ),
            "release.download" => {
                let result = self.distribution.download();
                let distribution = self.distribution.clone();
                let success = result.is_ok();
                std::thread::spawn(move || {
                    distribution.record(
                        if success {
                            "update_download_complete"
                        } else {
                            "update_failed"
                        },
                        None,
                    )
                });
                result
            }
            "plugin.install" => {
                let config = self.config.lock().unwrap().clone();
                let id = crate::runtime::host::installation::install(
                    &config_directory(&self.config_path),
                    &config,
                    Path::new(required(&params, "path")?),
                )?;
                self.reload_extensions()?;
                Ok(json!({"id":id}))
            }
            "skill.install" => {
                let root = AppConfig::ensure_user_skill_directory(&self.config_path)?;
                *self.config.lock().unwrap() = AppConfig::load(&self.config_path)?;
                let name = crate::extension::skills::install(
                    &root,
                    Path::new(required(&params, "path")?),
                )?;
                self.reload_extensions()?;
                Ok(json!({"name":name}))
            }
            "plugin.remove" => {
                let id = required(&params, "id")?;
                let config = self.config.lock().unwrap().clone();
                if config.plugins.is_bundled(id) {
                    return Err(Error::Config("随产品提供的插件不能移除。".into()));
                }
                crate::runtime::host::installation::remove(
                    &config_directory(&self.config_path),
                    &config,
                    id,
                )?;
                self.reload_extensions()?;
                Ok(json!({"removed":true,"recoverable":true}))
            }
            "plugin.checkVersion" => {
                let id = required(&params, "id")?;
                let source = crate::extension::plugin_updates::source_for(
                    self.extensions.read().unwrap().plugins.list(),
                    id,
                )
                .ok_or_else(|| Error::Tool("此插件不支持检查更新。".into()))?;
                let release = crate::runtime::executor()
                    .block_on(crate::extension::plugin_updates::check_version(source))
                    .map_err(|error| {
                        log::warn!("检查插件 {id} 更新失败：{error}");
                        Error::Tool("暂时无法检查更新".into())
                    })?;
                Ok(json!(release))
            }
            "extensions.reload" => {
                self.reload_extensions()?;
                Ok(json!({"reloaded":true}))
            }
            "plugins.control" => self.plugin_control(
                required(&params, "id")?,
                required(&params, "action")?,
                params.get("arguments"),
                lan,
            ),
            "config.read" => Ok(json!({
                "path": self.config_path.display().to_string(),
                "content": std::fs::read_to_string(&self.config_path)?,
            })),
            "config.write" => {
                crate::config::AppConfig::write_document(
                    &self.config_path,
                    required(&params, "content")?,
                )?;
                self.reload_runtime()?;
                Ok(json!({"saved": true}))
            }
            "bootstrap" => self.bootstrap(),
            "task.submit" | "run.submit" => {
                // 旧客户端的打断请求不能当作普通消息排队，也不能改为补充要求。
                if params["interruptActive"] == true {
                    return Err(Error::Config("请先停止当前任务，再发送新要求。".into()));
                }
                let prompt = params["prompt"]
                    .as_str()
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| Error::Config("prompt is required".into()))?
                    .to_owned();
                let key = params["clientKey"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let submitted_at = crate::runtime::types::now();
                if let Some(target) = params["steerRunId"].as_str() {
                    let conversation = required(&params, "conversationId")?;
                    if self.supervisor.journal.try_input(
                        target,
                        "supplement",
                        &prompt,
                        Some(&key),
                        Some(conversation),
                    )? {
                        return Ok(crate::runtime::types::public_run(
                            &self.supervisor.journal.get(target)?,
                        ));
                    }
                }
                let run = self.supervisor.submit(
                    &prompt,
                    params["conversationId"].as_str(),
                    &key,
                    params["durationSec"].as_i64(),
                    params["modelId"].as_str(),
                )?;
                let mut submission = crate::runtime::trace::Trace::new(
                    &self.supervisor.journal,
                    &run,
                )
                .activity_at("desktop-entry", "提交桌面运行", Some(&submitted_at));
                submission.finish("ok", Value::Null);
                Ok(crate::runtime::types::public_run(&run))
            }
            "run.usage" => self
                .supervisor
                .journal
                .model_usage(required(&params, "id")?),
            "app.identity" => Ok(
                json!({"version":env!("CARGO_PKG_VERSION"),"revision":env!("PUDDING_SOURCE_REVISION"),"dirty":env!("PUDDING_SOURCE_DIRTY"),"schemaVersion":crate::runtime::store::migrations::LATEST_SCHEMA_VERSION}),
            ),
            "task.get" | "run.get" => Ok(crate::runtime::types::public_run(
                &self.supervisor.journal.get(required(&params, "id")?)?,
            )),
            "task.cancel" | "run.cancel" => Ok(crate::runtime::types::public_run(
                &self.supervisor.cancel(required(&params, "id")?)?,
            )),
            "task.resume" | "run.resume" => Ok(crate::runtime::types::public_run(
                &self
                    .supervisor
                    .resume(required(&params, "id")?, params["durationSec"].as_i64())?,
            )),
            "run.executionReviews" => Ok(serde_json::to_value(
                self.supervisor.journal.pending_execution_reviews()?,
            )?),
            "run.refreshExecutionReviews" => Ok(serde_json::to_value(
                crate::runtime::executor().block_on(self.supervisor.refresh_execution_reviews())?,
            )?),
            "run.confirmExternalEnd" => {
                let released = self.supervisor.journal.confirm_external_end(
                    required(&params, "runId")?,
                    required(&params, "attemptId")?,
                )?;
                Ok(json!({"released":released}))
            }
            "run.input" => {
                self.supervisor.journal.input_once(
                    required(&params, "id")?,
                    "supplement",
                    required(&params, "content")?,
                    params["clientKey"].as_str(),
                )?;
                Ok(json!({"accepted":true}))
            }
            "run.question.answer" => {
                // 结构化问题的专用答复通道：校验归属、状态与内容都在 journal
                // 的同一事务里完成，这里不落任何用户聊天消息。
                let recorded = self.supervisor.journal.answer_question_request(
                    required(&params, "id")?,
                    required(&params, "requestId")?,
                    &params["answers"],
                    params["clientKey"].as_str(),
                )?;
                Ok(json!({"accepted":true,"recorded":recorded}))
            }
            "approval.respond" => Ok(serde_json::to_value(
                self.supervisor.journal.decide(
                    required(&params, "id")?,
                    params["approved"]
                        .as_bool()
                        .ok_or_else(|| Error::Config("approved is required".into()))?,
                )?,
            )?),
            "events.read" => {
                let conversation = required(&params, "conversationId")?;
                let after = params["after"].as_u64().unwrap_or(0);
                let wait = params["waitMs"].as_u64().unwrap_or(0).min(25000);
                // 等待 journal 的通知，不轮询 SQLite；先注册等待再读事件，唤醒不会丢。
                let notifier = self.supervisor.journal.notifier();
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait);
                loop {
                    let changed = notifier.notified();
                    tokio::pin!(changed);
                    changed.as_mut().enable();
                    let events = self.supervisor.journal.events(conversation, after)?;
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if !events.is_empty() || remaining.is_zero() {
                        // 游标过旧时要求重取快照。
                        let expired = self
                            .supervisor
                            .journal
                            .cursor_expired(conversation, after)?;
                        return Ok(json!({
                            "events":events,
                            "snapshotRequired":expired,
                        }));
                    }
                    let _ = crate::runtime::executor()
                        .block_on(async { tokio::time::timeout(remaining, changed).await });
                }
            }
            "conversation.get" => {
                let id = required(&params, "id")?;
                let (messages, message_boundary) =
                    self.supervisor.journal.public_conversation_messages(id)?;
                let (activities, boundary) = self.supervisor.journal.context_activities(id)?;
                let runs = self
                    .supervisor
                    .journal
                    .conversation_runs(id)?
                    .iter()
                    .map(crate::runtime::types::public_run)
                    .collect::<Vec<_>>();
                // 当前真正 open 的问题请求：前端清理已回答/已取代卡片靠事件，
                // 首次快照不能依赖可能被裁剪的旧事件重放。
                let question_requests = self.supervisor.journal.open_question_requests(id)?;
                let execution_reviews = self.supervisor.journal.execution_reviews(id)?;
                Ok(
                    json!({"id":id,"messages":messages,"messageEventBoundary":message_boundary,"contextActivities":activities,"contextActivityBoundary":boundary,"runs":runs,"questionRequests":question_requests,"executionReviews":execution_reviews}),
                )
            }
            "conversation.list" => Ok(json!(self.supervisor.conversations(
                &crate::runtime::store::journal::ConversationQuery {
                    search: params["search"].as_str().map(str::to_owned),
                    include_archived: params["includeArchived"].as_bool().unwrap_or(false),
                    offset: params["offset"].as_u64().unwrap_or(0) as usize,
                    limit: params["limit"].as_u64().unwrap_or(50) as usize,
                }
            )?)),
            "conversation.rename" => {
                self.supervisor
                    .journal
                    .rename_conversation(required(&params, "id")?, required(&params, "title")?)?;
                Ok(json!({"saved":true}))
            }
            "conversation.setPinned" => {
                self.supervisor.journal.set_conversation_pinned(
                    required(&params, "id")?,
                    params["pinned"]
                        .as_bool()
                        .ok_or_else(|| Error::Config("pinned 必须是布尔值".into()))?,
                )?;
                Ok(json!({"saved":true}))
            }
            "conversation.setArchived" => {
                self.supervisor.journal.set_conversation_archived(
                    required(&params, "id")?,
                    params["archived"]
                        .as_bool()
                        .ok_or_else(|| Error::Config("archived 必须是布尔值".into()))?,
                )?;
                Ok(json!({"saved":true}))
            }
            "conversation.groups.save" => {
                let layout: crate::runtime::store::journal::GroupLayout =
                    serde_json::from_value(params.clone())?;
                self.supervisor.journal.save_conversation_groups(&layout)?;
                Ok(json!({"saved":true}))
            }
            "conversation.setModel" => {
                let id = required(&params, "id")?;
                let model = required(&params, "modelId")?;
                if !self
                    .config
                    .lock()
                    .unwrap()
                    .models
                    .iter()
                    .any(|entry| entry.id == model)
                {
                    return Err(Error::Config("模型配置不存在".into()));
                }
                self.supervisor
                    .journal
                    .set_conversation_model(id, Some(model))?;
                Ok(json!({"saved":true,"modelId":model}))
            }
            "conversation.delete" => {
                let id = required(&params, "id")?;
                let summary = self
                    .supervisor
                    .journal
                    .conversation(id)
                    .map(|conversation| {
                        json!({
                            "title":conversation.title,
                            "taskCount":conversation.task_count,
                        })
                    })
                    .unwrap_or_else(|_| json!({"title":"","taskCount":0}));
                if params["confirmed"].as_bool() != Some(true) {
                    return Ok(json!({
                        "requiresConfirmation":true,
                        "affects":summary,
                        "keeps":"会停止这个对话的运行，并永久删除消息、事件、检查点与执行记录。独立保存的快捷任务保留。",
                    }));
                }
                crate::runtime::executor().block_on(self.supervisor.delete_conversation(id))
            }
            "task.list" => Ok(json!(
                self.supervisor
                    .journal
                    .list()?
                    .iter()
                    .map(crate::runtime::types::public_run)
                    .collect::<Vec<_>>()
            )),
            "conversation.fork" => Ok(json!({"id":self.supervisor.journal.fork_conversation(
                required(&params,"id")?,params["title"].as_str()
            )?})),
            "strategy.extract" => Ok(serde_json::to_value(
                self.supervisor
                    .journal
                    .create_strategy(required(&params, "runId")?, required(&params, "name")?)?,
            )?),
            "strategy.run" => {
                let key = params["clientKey"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                Ok(crate::runtime::types::public_run(
                    &self.supervisor.submit_strategy(
                        required(&params, "id")?,
                        &key,
                        params["durationSec"].as_i64(),
                    )?,
                ))
            }
            "workflow.extract" => self.extract_task(&params),
            "shortcut.save" => self
                .supervisor
                .save_shortcut(&params, params["sourceConversationId"].as_str()),
            "shortcut.accept" => self.supervisor.accept_shortcut(
                required(&params, "runId")?,
                required(&params, "name")?,
                params["description"].as_str().unwrap_or(""),
            ),
            "shortcut.configure" => {
                let key = params["clientKey"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                Ok(crate::runtime::types::public_run(
                    &self.supervisor.configure_shortcut(
                        required(&params, "prompt")?,
                        params["conversationId"].as_str(),
                        &key,
                        params["modelId"].as_str(),
                        params["shortcutId"].as_str(),
                        params["referenceConversationId"].as_str(),
                    )?,
                ))
            }
            "workflow.draft.create" | "workflow.draft.update" => self.save_draft(&params),
            "workflow.validate" => {
                let task_id = required(&params, "id")?;
                let revision = match params["draftRevision"].as_u64() {
                    Some(revision) => self.supervisor.tasks.revision(task_id, revision)?,
                    None => self
                        .supervisor
                        .tasks
                        .published_revision(task_id)?
                        .ok_or_else(|| Error::Config("这个快捷任务还没有可校验的定义".into()))?,
                };
                let mut validation = revision.validation.clone();
                if validation.publishable()
                    && let Some((_, issue)) =
                        revision.binding_issue(&self.supervisor.execution_tool_definitions())
                {
                    validation.issues.push(issue);
                }
                Ok(json!({
                    "validation":validation,
                    "publishable":validation.publishable(),
                    "zeroToken":revision.model_usage.is_deterministic(),
                    "modelUsage":revision.model_usage,
                }))
            }
            "workflow.publish" => self.publish_task(&params),
            "workflow.get" => {
                let id = required(&params, "id")?;
                let definition = self.supervisor.tasks.definition(id)?;
                let conversations = self
                    .supervisor
                    .journal
                    .conversations()?
                    .into_iter()
                    .map(|conversation| conversation.id)
                    .collect::<std::collections::HashSet<_>>();
                let tools = self.supervisor.execution_tool_definitions();
                let revision = definition
                    .published_revision
                    .and_then(|revision| self.supervisor.tasks.revision(id, revision).ok());
                Ok(json!({
                    "summary":self.supervisor.tasks.summary(&definition, &tools, &conversations),
                    "definition":definition,
                    "revision":revision,
                    "runs":self.supervisor.tasks.run_ids(id, 20)?,
                }))
            }
            "workflow.list" => Ok(json!(
                self.supervisor
                    .task_summaries(params["conversationId"].as_str())?
            )),
            "workflow.run" => {
                let key = params["clientKey"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                Ok(crate::runtime::types::public_run(
                    &self.supervisor.submit_workflow(
                        required(&params, "id")?,
                        params["expectedPublishedRevision"].as_u64(),
                        &key,
                        params["durationSec"].as_i64(),
                    )?,
                ))
            }
            "workflow.rename" | "workflow.pin" => self.patch_task(&params, method),
            "workflow.delete" => {
                let id = required(&params, "id")?;
                self.supervisor.delete_workflow(id)?;
                Ok(json!({
                    "deleted":true,
                    "activeRuns":self.supervisor.task_run_ids(id)?,
                    "historyKept":true,
                }))
            }
            "workflow.copy" => {
                let source = self.supervisor.tasks.definition(required(&params, "id")?)?;
                let id = uuid::Uuid::new_v4().to_string();
                let mut definition = source.clone();
                definition.id = id.clone();
                definition.name = format!("{} 的副本", source.name);
                definition.published_revision = None;
                definition.draft_revision = None;
                definition.last_run_id = None;
                definition.pinned = false;
                definition.created_at = crate::runtime::types::now();
                definition.updated_at = definition.created_at.clone();
                // 生成新 ID，保留来源说明，不复用原活动运行与外部 Job。
                definition.source_message_id = None;
                self.supervisor.tasks.create_definition(&definition)?;
                if let Some(mut revision) = self.supervisor.tasks.latest_revision(&source.id)? {
                    revision.task_id = id.clone();
                    self.supervisor.tasks.save_revision(&revision)?;
                    definition.draft_revision = Some(revision.revision);
                    self.supervisor.tasks.save_definition(&definition)?;
                }
                Ok(json!({"id":id}))
            }
            "operation.list" => Ok(json!(self.operations.store.list()?)),
            "operation.get" => Ok(json!(self.operations.store.get(required(&params, "id")?)?)),
            "operation.create" => {
                let plan: crate::runtime::operation::kernel::MutationPlan =
                    serde_json::from_value(params["plan"].clone())?;
                let operation = self.operations.store.create(
                    params["runId"].as_str(),
                    required(&params, "title")?,
                    plan,
                )?;
                Ok(json!(self.operations.request_authorization(&operation.id)?))
            }
            "operation.execute" => Ok(json!(
                self.operations
                    .execute_pre_authorized(required(&params, "id")?)?
            )),
            "operation.rollback" => Ok(json!(self.operations.rollback(required(&params, "id")?)?)),
            "operation.cancel" => Ok(json!(self.operations.cancel(required(&params, "id")?)?)),
            "resource.list" => Ok(json!(self.operations.store.resources()?)),
            "resource.snapshot" => {
                let resource = self.operations.store.resource(required(&params, "id")?)?;
                Ok(json!(self.operations.snapshot(&resource)?))
            }
            "resource.inspect" => {
                let resource = self.operations.store.resource(required(&params, "id")?)?;
                let snapshot = self.operations.snapshot(&resource)?;
                let content = self.operations.artifacts.get(&snapshot.content_artifact)?;
                let extensions = self.extensions.read().unwrap();
                let adapter = extensions
                    .plugins
                    .adapters()
                    .iter()
                    .find(|adapter| adapter.provider_id() == resource.provider_id)
                    .ok_or_else(|| Error::Config("资源所属 Adapter 当前不可用".into()))?;
                let view = adapter.inspect(&snapshot, &content, params["request"].clone())?;
                Ok(json!({"snapshot":snapshot,"view":view}))
            }
            "run.checkpoint" => Ok(json!(
                self.supervisor
                    .journal
                    .checkpoint(required(&params, "id")?)?
            )),
            "diagnostics.list" => Ok(json!(self.operations.store.diagnostics()?)),
            "metrics.list" => {
                Ok(json!(self.operations.store.metrics(
                    params["limit"].as_u64().unwrap_or(200) as usize
                )?))
            }
            "preferences.list" => {
                Ok(json!(self.operations.store.preferences(
                    params["scope"].as_str().unwrap_or("global")
                )?))
            }
            "preferences.save" => {
                let preference: crate::runtime::operation::kernel::PreferenceRecord =
                    serde_json::from_value(params["preference"].clone())?;
                self.operations.store.save_preference(&preference)?;
                Ok(json!({"saved":true}))
            }
            "preferences.delete" => {
                self.operations
                    .store
                    .delete_preference(required(&params, "key")?, required(&params, "scope")?)?;
                Ok(json!({"deleted":true}))
            }
            "grant.list" => Ok(json!(self.operations.store.grants()?)),
            "grant.save" => {
                let grant: crate::runtime::operation::permissions::TrustGrant =
                    serde_json::from_value(params["grant"].clone())?;
                self.operations.store.save_grant(&grant)?;
                Ok(json!({"saved":true}))
            }
            "grant.revoke" => {
                self.operations
                    .store
                    .revoke_grant(required(&params, "id")?)?;
                Ok(json!({"revoked":true}))
            }
            "notification.list" => {
                Ok(json!(self.operations.store.notifications(
                    params["unreadOnly"].as_bool().unwrap_or(true)
                )?))
            }
            "notification.read" => {
                self.operations
                    .store
                    .mark_notification_read(required(&params, "id")?)?;
                Ok(json!({"read":true}))
            }
            "adapter.discover" => {
                let plugin_id = required(&params, "pluginId")?;
                let adapter_id = required(&params, "adapterId")?;
                let extensions = self.extensions.read().unwrap();
                let adapter = extensions
                    .plugins
                    .adapters()
                    .iter()
                    .find(|adapter| {
                        adapter.plugin_id == plugin_id && adapter.adapter_id == adapter_id
                    })
                    .ok_or_else(|| Error::Config("Adapter 不存在或未启用".into()))?;
                let resources = adapter.discover(params["input"].clone())?;
                for resource in &resources {
                    if resource.provider_id != adapter.provider_id() {
                        return Err(Error::Tool("Adapter 返回了越权 Provider 资源".into()));
                    }
                    self.operations.store.upsert_resource(resource)?;
                }
                Ok(json!({"resources":resources}))
            }
            "adapter.planMutation" => {
                let plugin_id = required(&params, "pluginId")?;
                let adapter_id = required(&params, "adapterId")?;
                let extensions = self.extensions.read().unwrap();
                let adapter = extensions
                    .plugins
                    .adapters()
                    .iter()
                    .find(|adapter| {
                        adapter.plugin_id == plugin_id && adapter.adapter_id == adapter_id
                    })
                    .ok_or_else(|| Error::Config("Adapter 不存在或未启用".into()))?;
                let snapshot_ids = params["snapshotIds"]
                    .as_array()
                    .ok_or_else(|| Error::Config("snapshotIds must be an array".into()))?;
                let snapshots = snapshot_ids
                    .iter()
                    .map(|id| {
                        let snapshot = self.operations.store.snapshot(id.as_str().unwrap_or(""))?;
                        let content = self.operations.artifacts.get(&snapshot.content_artifact)?;
                        Ok((snapshot, content))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let plan = adapter.plan(
                    &snapshots,
                    params["request"].clone(),
                    &self.operations.artifacts,
                )?;
                let operation = self.operations.store.create(
                    params["runId"].as_str(),
                    required(&params, "title")?,
                    plan,
                )?;
                let operation = self.operations.request_authorization(&operation.id)?;
                Ok(json!({"operation":operation,"requiresAuthorization":true}))
            }
            "adapter.diagnose" => {
                let plugin_id = required(&params, "pluginId")?;
                let adapter_id = required(&params, "adapterId")?;
                let extensions = self.extensions.read().unwrap();
                let adapter = extensions
                    .plugins
                    .adapters()
                    .iter()
                    .find(|adapter| {
                        adapter.plugin_id == plugin_id && adapter.adapter_id == adapter_id
                    })
                    .ok_or_else(|| Error::Config("Adapter 不存在或未启用".into()))?;
                let findings = adapter.diagnose(params["input"].clone())?;
                for finding in &findings {
                    if finding.provider_id != adapter.provider_id() {
                        return Err(Error::Tool("Adapter 返回了越权诊断结果".into()));
                    }
                    self.operations.store.save_diagnostic(finding)?;
                }
                Ok(json!({"findings":findings}))
            }
            "permission.get" => {
                use crate::runtime::operation::permissions::PermissionMode;
                let mode = self.config.lock().unwrap().runtime.permission_mode;
                Ok(json!({
                    "mode":mode,
                    "label":mode.label(),
                    "description":mode.description(),
                    "levels":PermissionMode::levels()
                        .iter()
                        .map(|(mode, label, description)| json!({
                            "value":mode,
                            "label":label,
                            "description":description,
                        }))
                        .collect::<Vec<_>>(),
                }))
            }
            "permission.set" => {
                use crate::runtime::operation::permissions::PermissionMode;
                let mode: PermissionMode = serde_json::from_value(params["mode"].clone())
                    .map_err(|_| Error::Config("未知的审批级别".into()))?;
                AppConfig::set_permission_mode(&self.config_path, mode)?;
                // 对话执行中可切：走热更新，只同步两份内存配置的这一字段，
                // 不取 model_gate、不重建 hooks/plugins、不打断当前任务。
                self.config.lock().unwrap().runtime.permission_mode = mode;
                self.supervisor.update_permission_mode(mode);
                Ok(json!({"mode":mode,"label":mode.label()}))
            }
            "model.use" => self.use_model(required(&params, "id")?),
            "model.list" => self.list_models(&params, lan),
            "model.save" => {
                if lan {
                    let model = &params["model"];
                    let config = self.config.lock().unwrap();
                    if model["apiKey"].as_str().is_none_or(str::is_empty)
                        && let Some(saved) = config
                            .models
                            .iter()
                            .find(|saved| Some(saved.id.as_str()) == model["id"].as_str())
                    {
                        check_lan_key_destination(saved, model)?;
                    }
                }
                AppConfig::save_model(&self.config_path, &params["model"])?;
                self.reload_runtime()?;
                Ok(json!({"saved":true}))
            }
            "onboarding.completeAiSetup" => {
                AppConfig::complete_ai_setup(&self.config_path)?;
                self.config.lock().unwrap().onboarding.ai_setup_completed = true;
                Ok(json!({"completed":true}))
            }
            "onboarding.completeUsageGuide" => {
                let mut config = self.config.lock().unwrap();
                if !config.onboarding.usage_guide_completed {
                    AppConfig::complete_usage_guide(&self.config_path)?;
                    config.onboarding.usage_guide_completed = true;
                }
                Ok(json!({"completed":true}))
            }
            "model.delete" => self.delete_model(required(&params, "id")?),
            "skill.setEnabled" => {
                let name = required(&params, "name")?;
                let enabled = params["enabled"]
                    .as_bool()
                    .ok_or_else(|| Error::Config("enabled is required".into()))?;
                AppConfig::set_skill_enabled(&self.config_path, name, enabled)?;
                self.reload_runtime()?;
                Ok(json!({"enabled":enabled}))
            }
            "plugin.setEnabled" => {
                let id = required(&params, "id")?;
                let enabled = params["enabled"]
                    .as_bool()
                    .ok_or_else(|| Error::Config("enabled is required".into()))?;
                AppConfig::set_plugin_enabled(&self.config_path, id, enabled)?;
                self.reload_runtime()?;
                self.reload_extensions()?;
                Ok(json!({"restartRequired":false}))
            }
            // 界面仍在读的兼容入口：由已启用提供方的 status 汇总，不含任何软件细节。
            "bridge.state" | "bridge.status" => Ok(self.connection_status()),
            _ if method.starts_with("scheduler.") => {
                crate::scheduler::handle(&self.scheduler, method, &params)
            }
            _ => Err(Error::Config(format!("unknown IPC method: {method}"))),
        }
    }

    /// 保存或更新草稿，不执行、不发布、不产生外部写入。
    fn save_draft(&self, params: &Value) -> Result<Value> {
        use crate::runtime::operation::task::{TaskLimits, TaskNode, compile};

        let nodes: Vec<TaskNode> = serde_json::from_value(params["nodes"].clone())
            .map_err(|error| Error::Config(format!("任务定义无法解析：{error}")))?;
        let limits: Option<TaskLimits> = match params.get("limits") {
            Some(value) if !value.is_null() => Some(serde_json::from_value(value.clone())?),
            _ => None,
        };
        let catalog = self.supervisor.tool_catalog();
        let existing = params["id"]
            .as_str()
            .map(str::to_owned)
            .filter(|id| !id.is_empty());
        let task_id = existing
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let definition = match &existing {
            Some(id) => self.supervisor.tasks.definition(id)?,
            None => crate::runtime::operation::task::WorkflowDefinition {
                id: task_id.clone(),
                name: params["name"].as_str().unwrap_or("新快捷任务").into(),
                description: params["description"].as_str().unwrap_or("").into(),
                source_conversation_id: params["sourceConversationId"].as_str().map(str::to_owned),
                source_message_id: params["sourceMessageId"].as_str().map(str::to_owned),
                source_title_snapshot: params["sourceTitleSnapshot"].as_str().unwrap_or("").into(),
                published_revision: None,
                draft_revision: None,
                pinned: false,
                last_run_id: None,
                created_at: crate::runtime::types::now(),
                updated_at: crate::runtime::types::now(),
            },
        };
        let revision_number = self.supervisor.tasks.next_revision_number(&task_id)?;
        let revision = compile(
            &task_id,
            revision_number,
            params["name"].as_str().unwrap_or(&definition.name),
            params["description"]
                .as_str()
                .unwrap_or(&definition.description),
            nodes,
            limits,
            &catalog,
        )?;
        let mut definition = definition;
        definition.draft_revision = Some(revision_number);
        definition.updated_at = crate::runtime::types::now();
        if existing.is_some() {
            self.supervisor.tasks.save_definition(&definition)?;
        } else {
            self.supervisor.tasks.create_definition(&definition)?;
        }
        self.supervisor.tasks.save_revision(&revision)?;
        Ok(json!({
            "id":task_id,
            "revision":revision_number,
            "validation":revision.validation,
            "state":"draft",
        }))
    }

    /// 发布一份不可变修订，本身不产生真实工具写入。
    fn publish_task(&self, params: &Value) -> Result<Value> {
        let id = required(params, "id")?;
        let revision_number = params["draftRevision"]
            .as_u64()
            .ok_or_else(|| Error::Config("需要指出要发布的草稿版本".into()))?;
        let revision = self.supervisor.tasks.revision(id, revision_number)?;
        if !revision.validation.publishable() {
            return Err(Error::Conflict(format!(
                "任务还不能发布：{}",
                revision
                    .validation
                    .issues
                    .first()
                    .map(|issue| issue.message.clone())
                    .unwrap_or_else(|| "缺少必要信息".into())
            )));
        }
        if let Some((_, issue)) =
            revision.binding_issue(&self.supervisor.execution_tool_definitions())
        {
            return Err(Error::Conflict(issue.message));
        }
        let mut definition = self.supervisor.tasks.definition(id)?;
        if let Some(expected) = params["expectedPublishedRevision"].as_u64()
            && definition
                .published_revision
                .is_some_and(|current| current != expected)
        {
            return Err(Error::Conflict(
                "任务已经发布过更新的版本，请再试一次".into(),
            ));
        }
        definition.published_revision = Some(revision_number);
        definition.draft_revision = None;
        definition.name = revision.name.clone();
        definition.description = revision.description.clone();
        definition.updated_at = crate::runtime::types::now();
        self.supervisor.tasks.save_definition(&definition)?;
        Ok(json!({
            "taskId":id,
            "publishedRevision":revision_number,
            "zeroToken":revision.model_usage.is_deterministic(),
        }))
    }

    /// 改名和置顶不触碰执行语义与稳定 ID。
    fn patch_task(&self, params: &Value, method: &str) -> Result<Value> {
        use crate::runtime::operation::task_store::DefinitionPatch;
        let id = required(params, "id")?;
        let mut definition = self.supervisor.tasks.definition(id)?;
        let patch = match method {
            "workflow.rename" => DefinitionPatch {
                name: Some(required(params, "name")?.to_owned()),
                description: params["description"].as_str().map(str::to_owned),
                pinned: None,
            },
            "workflow.pin" => DefinitionPatch {
                pinned: Some(
                    params["pinned"]
                        .as_bool()
                        .ok_or_else(|| Error::Config("pinned 必须是布尔值".into()))?,
                ),
                ..DefinitionPatch::default()
            },
            _ => return Err(Error::Config("未知快捷任务操作".into())),
        };
        definition.apply(patch)?;
        self.supervisor.tasks.save_definition(&definition)?;
        Ok(json!({"saved":true}))
    }

    /// 从一次已验证运行提取快捷任务，固定执行契约与真实资源。
    fn extract_task(&self, params: &Value) -> Result<Value> {
        use crate::runtime::operation::task::{
            FailurePolicy, SequenceNode, TaskNode, ToolNode, compile,
        };
        let run_id = required(params, "runId")?;
        let run = self.supervisor.journal.get(run_id)?;
        if !matches!(
            run.state,
            crate::runtime::types::RunState::Succeeded | crate::runtime::types::RunState::Answered
        ) {
            return Err(Error::Conflict(
                "只有已验证成功的运行可以提取为快捷任务".into(),
            ));
        }
        let plan = self
            .supervisor
            .journal
            .plan(run_id)?
            .ok_or_else(|| Error::Conflict("该运行没有结构化计划".into()))?;
        let outcomes = self.supervisor.journal.step_outcomes(run_id)?;
        let mut nodes = Vec::new();
        for step in plan.steps {
            if !matches!(
                outcomes.get(&step.id).map(String::as_str),
                Some("completed" | "verifiedSucceeded")
            ) {
                return Err(Error::Conflict("计划包含没有完成验证的步骤".into()));
            }
            let tool = step.tool.ok_or_else(|| {
                Error::Conflict("包含旧版领域能力的运行请使用兼容策略提取".into())
            })?;
            nodes.push(TaskNode::Tool(ToolNode {
                id: step.id,
                title: step.title,
                tool: Some(tool),
                capability_id: step.capability_id,
                // 旧 Job ID 是历史证据，不是新运行的输入参数。
                arguments: step.arguments,
                execution: step.execution.map(Box::new),
                provider_version: step.provider_version,
                resource_versions: step.resource_versions,
                on_failure: FailurePolicy::Stop,
                on_unverified: FailurePolicy::Stop,
            }));
        }
        let nodes = vec![TaskNode::Sequence(SequenceNode {
            id: "steps".into(),
            title: plan.goal.clone(),
            nodes,
        })];
        let catalog = self.supervisor.tool_catalog();
        let task_id = uuid::Uuid::new_v4().to_string();
        let revision = compile(
            &task_id,
            1,
            params["name"].as_str().unwrap_or(&plan.goal),
            "由已验证运行提取",
            nodes,
            None,
            &catalog,
        )?;
        let definition = crate::runtime::operation::task::WorkflowDefinition {
            id: task_id.clone(),
            name: revision.name.clone(),
            description: revision.description.clone(),
            source_conversation_id: Some(run.conversation_id.clone()),
            source_message_id: None,
            source_title_snapshot: plan.goal.clone(),
            // 这一份修订还没有执行过，状态仍是「尚未实机验证」。
            published_revision: Some(1),
            draft_revision: None,
            pinned: false,
            last_run_id: None,
            created_at: crate::runtime::types::now(),
            updated_at: crate::runtime::types::now(),
        };
        self.supervisor.tasks.create_definition(&definition)?;
        self.supervisor.tasks.save_revision(&revision)?;
        Ok(json!({
            "id":task_id,
            "taskId":task_id,
            "revision":1,
            "validation":revision.validation,
        }))
    }

    fn plugin_control(
        &self,
        id: &str,
        action: &str,
        arguments: Option<&Value>,
        lan: bool,
    ) -> Result<Value> {
        // 只在锁内找到工具表副本，插件调用在锁外进行。
        let control = {
            let extensions = self.extensions.read().unwrap();
            extensions.plugins.control(id, action)
        }
        .ok_or_else(|| Error::Config("插件未启用或没有这个控制操作".into()))?;
        let arguments = match arguments {
            None | Some(Value::Null) => json!({}),
            Some(value) if value.is_object() => value.clone(),
            Some(_) => return Err(Error::Config("arguments 必须是对象".into())),
        };
        let (registry, name) = control;
        if lan
            && matches!(action, "status" | "catalog" | "describe")
            && !registry
                .tool(&name)
                .is_some_and(|tool| tool.definition().execution.effect == ToolEffect::ReadOnly)
        {
            return Err(Error::Config("插件未将此操作声明为只读。".into()));
        }
        Ok(registry.call(&name, &arguments))
    }

    /// 在共用控制调用的基础上校验信封，返回工具信封中提供方的真实 `value`。
    fn plugin_control_value(
        &self,
        id: &str,
        action: &str,
        arguments: Option<&Value>,
    ) -> Result<Value> {
        let result = self.plugin_control(id, action, arguments, false)?;
        if result.get("ok").and_then(Value::as_bool) != Some(true) {
            let message = result
                .pointer("/error/message")
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .unwrap_or("插件控制操作失败。");
            // 启动请求已发出时，控制工具可能给出带结果状态的结构化失败回执。
            // 只在连接界面提取可读原因，原始工具回执及重试语义保持不变。
            if action == "connect"
                && let Some((_, raw)) = message.split_once("MCP 工具返回失败：")
                && let Ok(receipt) = serde_json::from_str::<Value>(raw)
                && let Some(reason) = receipt.pointer("/error/message").and_then(Value::as_str)
                && !reason.trim().is_empty()
            {
                return Err(Error::Tool(reason.to_owned()));
            }
            return Err(Error::Tool(message.to_owned()));
        }
        Ok(result.get("value").cloned().unwrap_or(Value::Null))
    }

    fn software_support_request(&self, method: &str, params: &Value) -> Result<Value> {
        let app = required(params, "app")?;
        crate::software_support::Support::validate_app(app)?;
        // 下载与连接分开授权。未启用或暂时离线时，用户仍可管理源码。
        let (plugin, source, managed, external, loaded) = {
            let extensions = self.extensions.read().unwrap();
            extensions
                .plugins
                .list()
                .iter()
                .find(|item| item.manifest.id == app && item.manifest.supports_software())
                .map(|item| {
                    (
                        item.manifest.version.clone(),
                        item.manifest.official_source.clone(),
                        item.manifest.supports_connection(),
                        item.manifest.external_connection(),
                        item.state == PluginState::Enabled,
                    )
                })
        }
        .ok_or_else(|| Error::Tool("该软件的连接组件尚未安装。".into()))?;
        if (!managed && method == "softwareSupport.installConnection")
            || (!managed
                && !external
                && matches!(
                    method,
                    "softwareSupport.connect"
                        | "softwareSupport.preferences"
                        | "softwareSupport.savePreferences"
                ))
        {
            return Err(Error::Tool("此插件自行管理连接。".into()));
        }
        match method {
            "softwareSupport.sources" => {
                return self
                    .software_support
                    .view(app, &plugin, None, source.as_ref());
            }
            "softwareSupport.refresh" => self.software_support.refresh()?,
            "softwareSupport.download" => self.software_support.download(
                app,
                &plugin,
                source.as_ref(),
                required(params, "id")?,
            )?,
            "softwareSupport.cancel" => self.software_support.cancel(required(params, "id")?),
            "softwareSupport.setSourceEnabled" => {
                let enabled = params["enabled"]
                    .as_bool()
                    .ok_or_else(|| Error::Config("enabled 必须是布尔值".into()))?;
                self.software_support.set_source_enabled(app, enabled)?;
                return Ok(json!({"sourceEnabled":enabled}));
            }
            "softwareSupport.removeSource" => {
                self.software_support.remove_source(
                    app,
                    &plugin,
                    source.as_ref(),
                    required(params, "id")?,
                )?;
                return Ok(json!({"removed":true}));
            }
            // 设置页只读本机记录和已有的能力声明。运行中的状态查询和远端目录都不参与保存。
            "softwareSupport.preferences" => {
                return self.connection_settings(app, managed, external);
            }
            "softwareSupport.connect" if external => return self.reconnect_external(app, false),
            "softwareSupport.connect" => return self.connect_provider(app, true),
            "softwareSupport.savePreferences" => {
                // 先按软件保存完整偏好，只有执行时才按提供方实际声明的能力传参。
                let prefs: crate::software_support::Preferences =
                    serde_json::from_value(params["preferences"].clone())?;
                self.software_support.save_preferences(app, &prefs)?;
                return Ok(json!({"saved":true}));
            }
            _ => {}
        }
        if matches!(
            method,
            "softwareSupport.download" | "softwareSupport.cancel"
        ) {
            return Ok(json!({"accepted":true}));
        }
        let status = self
            .connection_snapshots(Some(app))
            .remove(app)
            .filter(|value| value["connected"] == true);
        let text = |key: &str| {
            status
                .as_ref()
                .and_then(|value| value.get(key))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        };
        let host = text("buildIdentity");
        if method == "softwareSupport.installConnection" {
            self.software_support
                .install_connection(app, &plugin, host)?;
        }
        let mut state = self
            .software_support
            .view(app, &plugin, host, source.as_ref())?;
        state["connected"] = json!(status.is_some());
        state["pluginLoaded"] = json!(loaded);
        state["hostVersion"] = text("version").map_or(Value::Null, |version| json!(version));
        let settings = self.connection_settings(app, managed, external)?;
        for key in [
            "managedConnection",
            "supportsLaunch",
            "supportsClose",
            "preferences",
        ] {
            state[key] = settings[key].clone();
        }
        Ok(state)
    }

    fn software_preferences(&self, app: &str) -> Result<crate::software_support::Preferences> {
        self.software_support.preferences(app, false)
    }

    /// 状态可见不代表允许 Pudding 发起连接。
    fn connection_providers(&self) -> Vec<String> {
        self.extensions
            .read()
            .unwrap()
            .plugins
            .list()
            .iter()
            .filter(|plugin| {
                plugin.state == PluginState::Enabled && plugin.manifest.supports_connection()
            })
            .map(|plugin| plugin.manifest.id.clone())
            .collect()
    }

    /// 已启用的提供方当前是否声明了某个控制操作。
    fn provider_declares(&self, id: &str, action: &str) -> bool {
        self.extensions
            .read()
            .unwrap()
            .plugins
            .list()
            .iter()
            .any(|plugin| {
                plugin.manifest.id == id
                    && plugin.state == PluginState::Enabled
                    && plugin.manifest.controls.contains_key(action)
            })
    }

    fn connection_options(&self, id: &str) -> Option<ConnectionOptions> {
        let (registry, name) = self
            .extensions
            .read()
            .unwrap()
            .plugins
            .control(id, "connect")?;
        let schema = registry.tool(&name)?.definition().input_schema;
        let properties = &schema["properties"];
        let boolean = |name: &str| properties[name]["type"] == "boolean";
        Some(ConnectionOptions {
            start: boolean("startIfNotRunning"),
            silent: boolean("launchSilently").then(|| {
                properties["launchSilently"]["default"]
                    .as_bool()
                    .unwrap_or(false)
            }),
        })
    }

    /// 记住本轮由应用拉起的软件：只有本次带了启动意愿、且提供方明确回执
    /// 已拉起时才登记，不凭请求推断。
    fn remember_launched(&self, id: &str, requested_launch: bool, result: &Value) {
        if requested_launch && result.get("launched").and_then(Value::as_bool) == Some(true) {
            let mut launched = self.launched.lock().unwrap();
            if !launched.iter().any(|item| item == id) {
                launched.push(id.to_owned());
            }
        }
    }

    /// 请求一个提供方连接。`start_if_not_running` 为假时绝不拉起软件，
    /// 只由提供方按现场情况接入；返回提供方的真实结果。
    pub fn connect_provider(&self, id: &str, start_if_not_running: bool) -> Result<Value> {
        let options = self
            .connection_options(id)
            .ok_or_else(|| Error::Tool("请先启用插件，再连接软件。".into()))?;
        let mut prefs = self.software_preferences(id)?;
        options.apply_defaults(&mut prefs);
        let start = start_if_not_running && options.start && prefs.launch;
        let mut arguments = json!({});
        if options.start {
            arguments["startIfNotRunning"] = json!(start);
        }
        if start && let Some(silent) = prefs.launch_silently {
            arguments["launchSilently"] = json!(silent);
        }
        let result = self.plugin_control_value(id, "connect", Some(&arguments))?;
        self.remember_launched(id, start, &result);
        if result["connected"] == false {
            return Err(Error::Tool(
                result["reason"]
                    .as_str()
                    .filter(|reason| !reason.trim().is_empty())
                    .unwrap_or("没有连上软件，请确认软件已打开后重试。")
                    .to_owned(),
            ));
        }
        Ok(result)
    }

    /// 启动时的自动连接：对已保存自动连接偏好的提供方逐个发起，是否拉起
    /// 软件由同一份偏好里的启动意愿决定。返回每个提供方的结果供调用方记录。
    pub fn auto_connect(&self) -> Vec<(String, Result<Value>)> {
        self.connection_providers()
            .into_iter()
            .filter(|id| {
                self.software_preferences(id)
                    .is_ok_and(|prefs| prefs.auto_connect)
            })
            .map(|id| {
                let result = self.connect_provider(&id, true);
                (id, result)
            })
            .collect()
    }

    /// 自动重连：只对已保存重连偏好、且提供方报告未连接的软件再次请求接入，
    /// 绝不主动拉起。
    pub fn auto_reconnect(&self) -> Vec<(String, Result<Value>)> {
        let mut results: Vec<_> = self
            .connection_providers()
            .into_iter()
            .filter(|id| {
                self.software_preferences(id)
                    .is_ok_and(|prefs| prefs.reconnect)
            })
            .filter(|id| {
                // 用户主动断开时尊重插件返回的停用状态。查询失败也不触发启动。
                self.plugin_control_value(id, "status", None)
                    .is_ok_and(|status| status["connected"] == false && status["enabled"] != false)
            })
            .map(|id| {
                let result = self.connect_provider(&id, false);
                (id, result)
            })
            .collect();
        results.extend(self.retry_external_connections());
        results
    }

    /// 急停：请求停止所有执行中与排队的运行。返回请求停止的数量。
    pub fn cancel_active_runs(&self) -> usize {
        self.supervisor.cancel_active_runs()
    }

    /// 是否有运行在执行或排队。托盘状态用它判断要不要提示急停热键。
    pub fn has_active_runs(&self) -> bool {
        self.supervisor.has_active_runs()
    }

    fn bootstrap(&self) -> Result<Value> {
        self.ensure_conversation_models()?;
        // 提供方状态要调用插件，先于下面的配置锁与扩展锁取好。
        let bridge_status = self.connection_status();
        let extensions = self.extensions.read().unwrap();
        let config = self.config.lock().expect("config mutex poisoned");
        let models = config
            .models
            .iter()
            .map(|model| ModelView {
                id: &model.id,
                name: &model.name,
                protocol: model.protocol,
                model: &model.model,
                base_url: &model.base_url,
                active: model.id == config.active_model,
                timeout_ms: model.options.timeout_ms,
                context_window: model.options.context_window,
                max_output_tokens: model.options.max_output_tokens,
                provider_output_limit: model.options.provider_output_limit,
                auth: model.auth,
                prompt_cache: model.options.prompt_cache,
                api_key: &model.api_key,
            })
            .collect::<Vec<_>>();
        let permission = {
            use crate::runtime::operation::permissions::PermissionMode;
            let mode = config.runtime.permission_mode;
            json!({
                "mode":mode,
                "label":mode.label(),
                "description":mode.description(),
                "levels":PermissionMode::levels()
                    .iter()
                    .map(|(mode, label, description)| json!({
                        "value":mode,
                        "label":label,
                        "description":description,
                    }))
                    .collect::<Vec<_>>(),
            })
        };
        let skill_environment = self.supervisor.skill_environment(&config);
        let skill_context = skill_environment.context();
        let online: Vec<&str> = skill_context.providers.iter().map(String::as_str).collect();
        let skills = extensions
            .skills
            .standalone()
            .into_iter()
            .map(|skill| {
                json!({
                    "name":skill.name,
                    "displayName":skill.display_name,
                    "description":skill.description,
                    "source":skill.source,
                    "tags":skill.tags,
                    "requiresPlugins":skill.requires_plugins,
                    "requiresCapabilities":skill.requires_capabilities,
                    "resourceKinds":skill.resource_kinds,
                    "platforms":skill.platforms,
                    "allowedTools":skill.allowed_tools,
                    "alwaysLoad":skill.always_load,
                    "requiresProviders":skill.requires_providers,
                    "instructions":skill.body,
                    // 「启用」是用户的开关，「可用」还取决于依赖是否在线。
                    "enabled":!config.agent.disabled_skills.contains(&skill.name),
                    "available":!config.agent.disabled_skills.contains(&skill.name)
                        && extensions.skills.eligible(&skill, &skill_context),
                    "unavailableReason": crate::extension::providers::skill_unavailable_reason(
                        &skill.requires_providers,
                        &online,
                    ),
                })
            })
            .collect::<Vec<_>>();
        let plugins = extensions
            .plugins
            .list()
            .iter()
            .map(|plugin| {
                let bundled = config.plugins.is_bundled(&plugin.manifest.id);
                let mut view = json!({
                    "manifest":{"id":plugin.manifest.id,"name":plugin.manifest.name,"version":plugin.manifest.version,"description":plugin.manifest.description},
                    "status":plugin.state,
                    "error":plugin.error.as_ref().map(|_|"插件加载失败，请检查配置"),
                    "configuredEnabled":config.plugin_enabled(&plugin.manifest.id),
                    "hasVersionSource":crate::extension::plugin_updates::has_source(plugin.manifest.version_url.as_deref()),
                    // 随产品提供的插件不能移除。
                    "host":bundled && plugin.manifest.supports_connection(),
                    "bundled":bundled,
                    // 是否进入软件支持由清单声明决定，与启用状态无关。
                    "softwareSupport":plugin.manifest.supports_software(),
                    "configurableConnection":plugin.manifest.supports_connection() || plugin.manifest.external_connection(),
                    "managedConnection":plugin.manifest.supports_connection(),
                    // 已启用插件可由界面调用的控制操作名，稳定排序。
                    "controls":if plugin.state == PluginState::Enabled {
                        let mut keys = plugin.manifest.controls.keys().collect::<Vec<_>>();
                        keys.sort();
                        keys
                    } else {
                        Vec::new()
                    }
                });
                // 插件自带的图片，缺失时没有这个字段。
                if let Some(icon) = &plugin.icon {
                    view["icon"] = json!(icon);
                }
                view
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"permission":permission,"configPath":self.config_path.display().to_string(),"onboarding":config.onboarding,"models":models,"skills":skills,"plugins":plugins,"tools":extensions.tools.definitions().into_iter().chain(self.supervisor.native_plugin_tool_definitions()).collect::<Vec<_>>(),"runtimeToolLabels":self.supervisor.runtime_tool_labels(),"conversations":self.supervisor.journal.conversations()?,"tasks":self.supervisor.journal.list()?.iter().map(crate::runtime::types::public_run).collect::<Vec<_>>(),"strategies":self.supervisor.journal.strategies()?,"workflows":self.supervisor.task_summaries(None)?,"operations":self.operations.store.list()?,"resources":self.operations.store.resources()?,"diagnostics":self.operations.store.diagnostics()?,"notifications":self.operations.store.notifications(true)?,"conversationGroups":self.supervisor.journal.conversation_groups()?,"bridge":bridge_status}),
        )
    }

    fn reload_extensions(&self) -> Result<()> {
        let config = AppConfig::load(&self.config_path)?;
        let config_dir = config_directory(&self.config_path);
        let mut skills = SkillRegistry::default();
        skills.load(&skill_directories(&config, &config_dir))?;
        for text in crate::extension::skills::EMBEDDED_SKILLS {
            skills.load_embedded(text)?;
        }
        let mut tools = ToolRegistry::default();
        let mut plugins = PluginManager::default();
        plugins.set_data_root(crate::data_directory::path(&config_dir).join("plugins"));
        for (app, path) in &self.active_connections {
            plugins.override_connection(app, path.clone());
        }
        self.scheduler
            .configure(config.plugin_enabled("windows-scheduler"))?;
        plugins.provide_mcp("windows-scheduler", self.scheduler.server()?);
        let previous = self.extensions.read().unwrap().plugins.clone();
        plugins.load_configured(&config.plugins, &mut tools, &mut skills, |app| {
            // 关闭下次启动时自动接入，不影响用户在本次会话里已手动建立的连接。
            previous
                .list()
                .iter()
                .any(|plugin| plugin.manifest.id == app && plugin.state == PluginState::Enabled)
                || self
                    .software_support
                    .preferences(app, true)
                    .is_ok_and(|prefs| prefs.auto_connect)
        })?;
        self.install_extensions(plugins, tools, skills)
    }

    fn install_extensions(
        &self,
        plugins: PluginManager,
        mut tools: ToolRegistry,
        skills: SkillRegistry,
    ) -> Result<()> {
        self.scheduler.sync_default_actions(
            plugins
                .list()
                .iter()
                .filter(|plugin| plugin.state == PluginState::Enabled)
                .map(|plugin| {
                    (
                        plugin.manifest.id.as_str(),
                        &plugin.manifest.schedule_defaults,
                    )
                }),
        );
        let skills = Arc::new(skills);
        let plugins = Arc::new(plugins);
        register_builtin_tools(
            &mut tools,
            plugins.clone(),
            Arc::new(crate::runtime::workspace::Workspace::from_config(
                &self.config_path,
            )),
            self.software_support.clone(),
        )?;
        let tools = Arc::new(tools);
        self.operations
            .configure_file_brokers(plugins.broker_specs())?;
        self.operations.configure_verifiers(plugins.adapters());
        self.supervisor.update_extensions(
            skills.clone(),
            tools.clone(),
            plugins.adapters().to_vec(),
        );
        *self.extensions.write().unwrap() = Extensions {
            skills,
            plugins,
            tools,
        };
        Ok(())
    }
    fn list_models(&self, params: &Value, lan: bool) -> Result<Value> {
        let protocol: ModelProtocol = serde_json::from_value(params["protocol"].clone())
            .map_err(|_| Error::Config("未知的模型协议".into()))?;
        let auth = params
            .get("auth")
            .cloned()
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or(ModelAuth::Auto);
        let mut api_key = params["apiKey"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if api_key.is_none()
            && let Some(id) = params["id"].as_str().filter(|id| !id.is_empty())
        {
            let config = self.config.lock().expect("config mutex poisoned");
            if let Some(saved) = config.models.iter().find(|model| model.id == id) {
                if lan {
                    check_lan_key_destination(saved, params)?;
                }
                api_key = saved.api_key.clone();
            }
        }
        let config = ModelConfig {
            id: "probe".into(),
            name: "probe".into(),
            protocol,
            model: String::new(),
            base_url: params["baseUrl"].as_str().unwrap_or("").to_string(),
            api_key,
            auth,
            headers: HashMap::new(),
            options: ModelOptions::default(),
        };
        let models = list_remote_models(&config, params["modelsUrl"].as_str())?;
        Ok(serde_json::to_value(models)?)
    }

    fn use_model(&self, model_id: &str) -> Result<Value> {
        AppConfig::set_active(&self.config_path, model_id)?;
        self.reload_runtime()?;
        Ok(json!({"activeModel":model_id}))
    }

    fn delete_model(&self, id: &str) -> Result<Value> {
        let active = AppConfig::delete_model(&self.config_path, id)?;
        self.reload_runtime()?;
        self.ensure_conversation_models()?;
        Ok(json!({"deleted":true,"activeModel":active}))
    }

    fn ensure_conversation_models(&self) -> Result<()> {
        let (ids, default) = {
            let config = self.config.lock().expect("config mutex poisoned");
            (
                config
                    .models
                    .iter()
                    .map(|model| model.id.clone())
                    .collect::<Vec<_>>(),
                config.active_model.clone(),
            )
        };
        self.supervisor.journal.rebind_models(&ids, &default)
    }

    fn reload_runtime(&self) -> Result<()> {
        let config = AppConfig::load(&self.config_path)?;
        self.supervisor.update_config(config.clone())?;
        *self.config.lock().expect("config mutex poisoned") = config;
        Ok(())
    }
}

/// 手机可以保留已有密钥编辑模型，但改变服务商时需要重新提供密钥。
fn check_lan_key_destination(saved: &ModelConfig, params: &Value) -> Result<()> {
    if saved.api_key.as_deref().is_none_or(str::is_empty) {
        return Ok(());
    }
    let origin = |value: &str| {
        url::Url::parse(value.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .map(|url| url.origin())
    };
    let existing = origin(&saved.base_url);
    if existing.is_some()
        && params["baseUrl"].as_str().and_then(origin) == existing
        && params["modelsUrl"]
            .as_str()
            .is_none_or(|value| origin(value) == existing)
    {
        Ok(())
    } else {
        Err(Error::Config("更改服务地址时，请重新填写 API 密钥".into()))
    }
}

/// 配置里所有相对路径的基准，也是用户自己的技能与插件所在的目录。
fn config_directory(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

/// 配置里列出的技能目录及其归属。
fn skill_directories(
    config: &AppConfig,
    config_dir: &Path,
) -> Vec<(PathBuf, crate::extension::skills::SkillSource)> {
    config
        .agent
        .skill_directories
        .iter()
        .map(|path| {
            (
                path.clone(),
                crate::config::skill_directory_source(config_dir, path),
            )
        })
        .collect()
}

fn required<'a>(params: &'a Value, field: &str) -> Result<&'a str> {
    params[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::Config(format!("{field} is required")))
}

fn register_builtin_tools(
    registry: &mut ToolRegistry,
    plugins: Arc<PluginManager>,
    workspace: Arc<crate::runtime::workspace::Workspace>,
    software_support: Arc<crate::software_support::Support>,
) -> Result<()> {
    let core_read = || ToolExecution {
        deferred: false,
        always_load: true,
        ..ToolExecution::read_only()
    };
    let plugin_list = plugins.public_list(registry);
    registry.register(
        FunctionTool::new(
            "plugins.list",
            "仅在任务明确涉及扩展时列出已安装插件及启用状态。",
            json!({"type":"object","properties":{},"additionalProperties":false}),
            "core:plugins",
            move |_| Ok(plugin_list.clone()),
        )
        .with_label("读取插件列表")
        .with_execution(core_read()),
    )?;
    crate::runtime::workspace::register_tools(registry, workspace)?;
    crate::runtime::workspace::register_software_sources(registry, software_support, plugins)?;
    Ok(())
}

#[cfg(test)]
mod question_rpc_tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn startup_recovery_finishes_before_accepting_new_runs() {
        use crate::runtime::{store::journal::Journal, types::RunState};
        let root = crate::test_root("startup-recovery");
        let config_path = root.join("config.json");
        crate::config::seed(&config_path).unwrap();
        let config = AppConfig::load(&config_path).unwrap();
        let journal = Journal::open(&config.storage.database).unwrap();
        let mut interrupted = journal.create("旧请求", "old", "old", 3600, None).unwrap();
        for state in [
            RunState::Preflighting,
            RunState::Deciding,
            RunState::AwaitingUser,
        ] {
            journal.save(&mut interrupted, state).unwrap();
        }
        drop(journal);
        let controller = AppController::load(&config_path).unwrap();
        assert_eq!(
            controller
                .supervisor
                .journal
                .get(&interrupted.id)
                .unwrap()
                .state,
            RunState::NeedsReview
        );
        // 手动构造持久化状态时暂停调度，避免后台抢先运行这个无模型配置的夹具。
        let dispatch = controller.supervisor.dispatch_guard_for_test();
        let mut fresh = controller
            .supervisor
            .journal
            .create("新请求", "fresh", "fresh", 3600, None)
            .unwrap();
        for state in [
            RunState::Preflighting,
            RunState::Deciding,
            RunState::AwaitingUser,
        ] {
            controller
                .supervisor
                .journal
                .save(&mut fresh, state)
                .unwrap();
        }
        assert_eq!(
            controller.supervisor.journal.get(&fresh.id).unwrap().state,
            RunState::AwaitingUser
        );
        drop(dispatch);
        controller.shutdown();
    }

    #[test]
    fn memory_switch_rpc_preserves_configuration_and_survives_restart() {
        let root = crate::test_root("memory-setting-rpc");
        let path = root.join("config.json");
        crate::config::seed(&path).unwrap();
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["bridge"]["enabled"] = json!(false);
        config["runtime"]
            .as_object_mut()
            .unwrap()
            .remove("memoryEnabled");
        std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        let controller = Arc::new(AppController::load(&path).unwrap());
        assert_eq!(
            controller
                .handle("memory.state", json!({}), Arc::new(|_, _| {}))
                .unwrap()["enabled"],
            true
        );
        let before: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(
            controller
                .handle(
                    "memory.setEnabled",
                    json!({"enabled":"false"}),
                    Arc::new(|_, _| {})
                )
                .is_err()
        );
        controller
            .handle(
                "memory.setEnabled",
                json!({"enabled":false}),
                Arc::new(|_, _| {}),
            )
            .unwrap();
        let mut after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(after["runtime"]["memoryEnabled"], false);
        after["runtime"]
            .as_object_mut()
            .unwrap()
            .remove("memoryEnabled");
        assert_eq!(
            after, before,
            "Changing memory must preserve model, plugin and permission configuration"
        );
        assert!(!controller.supervisor.memory_enabled());
        assert_eq!(
            controller
                .handle("memory.list", json!({}), Arc::new(|_, _| {}))
                .unwrap()["entries"],
            json!([])
        );
        controller.shutdown();
        drop(controller);
        let reopened = Arc::new(AppController::load(&path).unwrap());
        assert_eq!(
            reopened
                .handle("memory.state", json!({}), Arc::new(|_, _| {}))
                .unwrap()["enabled"],
            false
        );
        reopened
            .handle(
                "memory.setEnabled",
                json!({"enabled":true}),
                Arc::new(|_, _| {}),
            )
            .unwrap();
        assert!(reopened.supervisor.memory_enabled());
        reopened.shutdown();
    }

    #[test]
    fn conversation_snapshot_and_answer_rpc_roundtrip() {
        let root = crate::test_root("app-question-rpc");
        let config_path = root.join("config.json");
        crate::config::seed(&config_path).unwrap();
        let controller = Arc::new(AppController::load(&config_path).unwrap());
        // 直接经真实 Journal 造一个等待回答的运行，再走 RPC 全链路。
        let mut run = controller
            .supervisor
            .journal
            .create("测试目标", "c-rpc", "key-rpc", 3600, None)
            .unwrap();
        for next in [
            crate::runtime::types::RunState::Preflighting,
            crate::runtime::types::RunState::Deciding,
            crate::runtime::types::RunState::AwaitingUser,
        ] {
            controller.supervisor.journal.save(&mut run, next).unwrap();
        }
        let request = json!({"requestId":"call-rpc","questions":[
            {"id":"mode","header":"运行方式","question":"怎么跑？"}
        ]});
        controller
            .supervisor
            .journal
            .open_question_request(
                &run,
                "call-rpc",
                &request,
                &json!({"question":"怎么跑？","request":request}),
            )
            .unwrap();

        // 快照 RPC：questionRequests 含 open 请求。
        let snapshot = controller
            .handle(
                "conversation.get",
                json!({"id":"c-rpc"}),
                Arc::new(|_, _| {}),
            )
            .unwrap();
        let open = snapshot["questionRequests"].as_array().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["requestId"], json!("call-rpc"));
        assert_eq!(open[0]["runId"], json!(run.id));
        assert_eq!(open[0]["questions"][0]["id"], json!("mode"));

        // 答复 RPC：接收、幂等重放、换答案拒绝、内容非法拒绝。
        let answer = json!({"id":run.id,"requestId":"call-rpc","answers":{"mode":{"answers":[" 启动 "]}},"clientKey":"client-rpc"});
        let first = controller
            .handle("run.question.answer", answer.clone(), Arc::new(|_, _| {}))
            .unwrap();
        assert_eq!(first["recorded"], json!(true));
        let retry = controller.handle("run.question.answer", json!({"id":run.id,"requestId":"call-rpc","answers":{"mode":{"answers":["启动"]}},"clientKey":"client-rpc"}), Arc::new(|_, _| {})).unwrap();
        assert_eq!(retry["recorded"], json!(false));
        assert!(controller
            .handle("run.question.answer", json!({"id":run.id,"requestId":"call-rpc","answers":{"mode":{"answers":["检查"]}},"clientKey":"client-rpc"}), Arc::new(|_, _| {}))
            .is_err());
        assert!(controller
            .handle("run.question.answer", json!({"id":run.id,"requestId":"call-rpc","answers":{"mode":{"answers":[" "]},"x":{"answers":["y"]}}}), Arc::new(|_, _| {}))
            .is_err());
        // 答复后快照清空；普通补充仍可照常提交并消费。
        let snapshot = controller
            .handle(
                "conversation.get",
                json!({"id":"c-rpc"}),
                Arc::new(|_, _| {}),
            )
            .unwrap();
        assert!(snapshot["questionRequests"].as_array().unwrap().is_empty());
        controller
            .handle(
                "run.input",
                json!({"id":run.id,"content":"补充说明","clientKey":"s-rpc"}),
                Arc::new(|_, _| {}),
            )
            .unwrap();
        assert_eq!(
            controller.supervisor.journal.drain_inputs(&run.id).unwrap(),
            vec!["补充说明".to_string()]
        );
        controller.shutdown();
        let _ = Value::Null;
    }
}
