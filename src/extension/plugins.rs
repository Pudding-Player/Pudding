use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize, Serializer, de::DeserializeOwned};
use serde_json::Value;

use crate::runtime::host::adapter::AdapterClient;
use crate::{
    error::{Error, Result},
    extension::mcp::McpClient,
    extension::plugin_entry::{PluginEntry, PluginEntryManifest},
    extension::providers,
    extension::skills::{SkillRegistry, SkillSource},
    extension::{FunctionTool, ToolExecution, ToolRegistry},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HttpToolManifest {
    pub name: String,
    /// 面向用户的名字，界面在执行记录里显示它；省略时退回工具名。
    #[serde(default)]
    pub title: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default)]
    pub output_schema: Option<Value>,
    #[serde(default = "default_post")]
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub execution: ToolExecution,
}

fn default_post() -> String {
    "POST".into()
}
pub(super) const fn default_timeout() -> u64 {
    30_000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpServerManifest {
    pub id: String,
    #[serde(default)]
    pub transport: McpTransport,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// 应用注入的本地 MCP 服务标识，不允许从清单指定任意 Rust 实现。
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    /// 按 MCP 服务的原始工具名索引。
    #[serde(default)]
    pub tool_execution: HashMap<String, ToolExecution>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum McpTransport {
    #[default]
    Stdio,
    StreamableHttp,
    InProcess,
}

impl McpServerManifest {
    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() || self.timeout_ms == 0 {
            return Err(Error::Config(
                "MCP id 不能为空，timeoutMs 必须大于零".into(),
            ));
        }
        let valid = match self.transport {
            McpTransport::Stdio => {
                !self.command.trim().is_empty()
                    && self.url.is_none()
                    && self.server.is_none()
                    && self.headers.is_empty()
            }
            McpTransport::StreamableHttp => {
                self.command.is_empty()
                    && self.args.is_empty()
                    && self.server.is_none()
                    && self.url.as_deref().is_some_and(|url| {
                        url::Url::parse(url).is_ok_and(|url| {
                            matches!(url.scheme(), "http" | "https")
                                && url.host_str().is_some()
                                && url.username().is_empty()
                                && url.password().is_none()
                                && url.fragment().is_none()
                        })
                    })
            }
            McpTransport::InProcess => {
                self.command.is_empty()
                    && self.args.is_empty()
                    && self.url.is_none()
                    && self.headers.is_empty()
                    && self.server.as_deref().is_some_and(|id| !id.is_empty())
            }
        };
        if !valid {
            return Err(Error::Config("MCP 传输配置无效或混用了多种传输字段".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdapterManifest {
    pub id: String,
    pub version: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "default_adapter_response")]
    pub max_response_bytes: usize,
    #[serde(default)]
    pub resource_roots: Vec<PathBuf>,
}

const fn default_adapter_response() -> usize {
    4 * 1024 * 1024
}

/// 每个插件版本锁定同一份源码归档，可按顺序提供多个下载地址。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfficialSource {
    pub repository: String,
    pub urls: Vec<String>,
    pub revision: String,
    pub version: String,
    pub published_at: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    /// Optional version metadata maintained by the plugin publisher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_url: Option<String>,
    /// 相对插件根目录的图标路径。未声明时查找清单旁的 icon.*。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official_source: Option<OfficialSource>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub skills: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<PluginEntryManifest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub http_tools: Vec<HttpToolManifest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<McpServerManifest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adapters: Vec<AdapterManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_library: Option<super::native::NativeLibraryManifest>,
    /// 插件为定时任务提供的收尾动作，键是它自己的工具所属的软件；工具归属、
    /// 契约与无人值守准入在执行前另行校验。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub schedule_defaults: HashMap<
        crate::scheduler::model::DefaultAction,
        crate::runtime::operation::shortcuts::ShortcutCall,
    >,
    /// 桌面和已授权的局域网页面共用的控制操作，键为操作名，值为本插件注册的完整工具名。
    /// 控制工具不进入模型与计划的工具清单，业务参数由插件处理。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub controls: HashMap<String, String>,
}

pub const MANIFEST_PATH: &str = ".pudding-plugin/manifest.json";
pub(crate) const LEGACY_MANIFEST_PATH: &str = ".pudding-plugin/plugin.json";

pub fn read_manifest<T: DeserializeOwned>(directory: &Path) -> Result<Option<T>> {
    for relative in [MANIFEST_PATH, LEGACY_MANIFEST_PATH] {
        let path = directory.join(relative);
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(Some(serde_json::from_reader(fs::File::open(path)?)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

impl PluginManifest {
    pub(crate) fn external_connection(&self) -> bool {
        !self.supports_connection()
            && self.schema_version == 2
            && self
                .entry
                .as_ref()
                .is_some_and(PluginEntryManifest::reports_http_status)
            && crate::software_support::Support::validate_app(&self.id).is_ok()
    }

    /// 只有同时提供 status 和 connect 的插件能管理软件连接。
    pub(crate) fn supports_connection(&self) -> bool {
        is_path_component(&self.id)
            && self.controls.contains_key("status")
            && self.controls.contains_key("connect")
    }

    /// 外置桥可以单独提供源码，不因此获得宿主的启动、重连或更新权限。
    pub(crate) fn supports_software(&self) -> bool {
        self.supports_connection()
            || self.external_connection()
            || (self.official_source.is_some()
                && self.unified_entry().is_ok()
                && crate::software_support::Support::validate_app(&self.id).is_ok())
    }

    pub(crate) fn unified_entry(&self) -> Result<Option<PluginEntry>> {
        if let Some(source) = &self.official_source {
            source.validate()?;
        }
        match self.schema_version {
            1 if self.entry.is_none() => Ok(None),
            2 if self.native_library.is_none()
                && self.mcp_servers.is_empty()
                && self.http_tools.is_empty()
                && self.adapters.is_empty() =>
            {
                self.entry
                    .as_ref()
                    .map(PluginEntryManifest::resolve)
                    .transpose()
            }
            1 | 2 => Err(Error::Config("插件运行入口与清单版本不匹配".into())),
            _ => Err(Error::Config("不支持的插件清单版本".into())),
        }
    }
}

/// 插件在一次加载之后的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginState {
    /// 清单里的技能与工具都已登记。
    Enabled,
    /// 配置里没启用，只读到了清单。
    Disabled,
    /// 用户已启用，但设置为手动接入，本轮尚未连接。
    Disconnected,
    /// 清单无效，或装载中途失败，改动已回滚。
    Failed,
}

impl PluginState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Disconnected => "disconnected",
            Self::Failed => "failed",
        }
    }
}

impl Serialize for PluginState {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginStatus {
    pub manifest: PluginManifest,
    pub state: PluginState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 插件自带的图片（data URI），停用的插件同样读取。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[derive(Default, Clone)]
pub struct PluginManager {
    plugins: Vec<PluginStatus>,
    product_root: Option<PathBuf>,
    connection_overrides: HashMap<String, PathBuf>,
    /// 通过清单校验且用户已启用的软件。外部桥暂时离线时仍可查阅本地源码。
    pub(crate) source_plugins: HashMap<String, (String, Option<OfficialSource>)>,
    mcp_clients: Vec<(String, std::sync::Arc<McpClient>)>,
    external_directories: HashMap<String, PathBuf>,
    mcp_servers: HashMap<String, crate::extension::mcp_server::RegistryServer>,
    adapters: std::sync::Arc<Vec<std::sync::Arc<AdapterClient>>>,
    broker_specs: Vec<(String, Vec<PathBuf>)>,
    data_root: Option<PathBuf>,
    /// 各插件声明的控制工具，与给模型的工具清单分开保存。
    controls: ToolRegistry,
}

/// 插件 id 必须是单一路径组件，才能安全拼进数据目录。
fn is_path_component(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && !id.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
}

impl PluginManager {
    pub(crate) fn override_connection(&mut self, id: &str, directory: PathBuf) {
        self.connection_overrides.insert(id.into(), directory);
    }
    pub(crate) fn set_data_root(&mut self, root: PathBuf) {
        self.data_root = Some(root);
    }
    /// 本插件独占的数据目录；id 不能作为单一路径组件时不给目录。
    fn plugin_data_dir(&self, id: &str) -> Option<PathBuf> {
        let root = self.data_root.as_ref()?;
        is_path_component(id).then(|| root.join(id))
    }
    pub fn provide_mcp(&mut self, id: &str, server: crate::extension::mcp_server::RegistryServer) {
        self.mcp_servers.insert(id.into(), server);
    }

    pub(crate) fn load_configured(
        &mut self,
        config: &crate::config::PluginsConfig,
        tools: &mut ToolRegistry,
        skills: &mut SkillRegistry,
        connect_external: impl Fn(&str) -> bool,
    ) -> Result<()> {
        self.product_root = config.product_root.clone();
        self.load_with_connections(
            &config.directories,
            &config.enabled,
            &config.disabled,
            tools,
            skills,
            connect_external,
        )
    }

    /// 目录按顺序扫描，随包插件优先于用户旧副本，其余重复 id 记失败。
    pub fn load(
        &mut self,
        directories: &[PathBuf],
        enabled: &[String],
        disabled: &[String],
        tools: &mut ToolRegistry,
        skills: &mut SkillRegistry,
    ) -> Result<()> {
        self.load_with_connections(directories, enabled, disabled, tools, skills, |_| true)
    }

    fn load_with_connections(
        &mut self,
        directories: &[PathBuf],
        enabled: &[String],
        disabled: &[String],
        tools: &mut ToolRegistry,
        skills: &mut SkillRegistry,
        connect_external: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let mut ids = HashSet::new();
        let mut product_ids = HashSet::new();
        for root in directories {
            if !root.exists() {
                continue;
            }
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if !entry.path().is_dir() {
                    continue;
                }
                let mut directory = entry.path();
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                // 产品目录中的旧声明是历次覆盖安装的残留。用户插件目录继续支持旧输入。
                if self.product_root.as_ref() == Some(root)
                    && !directory.join(MANIFEST_PATH).try_exists()?
                {
                    continue;
                }
                let mut manifest: PluginManifest = match read_manifest(&directory) {
                    Ok(Some(value)) => value,
                    Ok(None) => continue,
                    Err(error) => {
                        self.plugins.push(PluginStatus {
                            manifest: failed_manifest(&directory),
                            state: PluginState::Failed,
                            error: Some(error.to_string()),
                            icon: super::plugin_icon::load(&directory, None),
                        });
                        continue;
                    }
                };
                // 独立插件改为随包分发后，旧导入目录仍保留用户文件。
                // 产品根由配置加载器排在首位，只装载这一份正式实现。
                if self.product_root.as_ref() == Some(root) {
                    if is_path_component(&manifest.id) {
                        product_ids.insert(manifest.id.clone());
                    }
                } else if product_ids.contains(&manifest.id) {
                    log::debug!("插件 {} 使用随包版本，保留用户目录中的旧副本", manifest.id);
                    continue;
                }
                if let Some(replacement) = self.connection_overrides.get(&manifest.id)
                    && let Ok(Some(next)) = read_manifest::<PluginManifest>(replacement)
                    && next.id == manifest.id
                    && next.unified_entry().is_ok()
                    && crate::distribution::compare_versions(&next.version, &manifest.version)
                        .is_ok_and(|order| order.is_gt())
                {
                    directory = replacement.clone();
                    manifest = next;
                }
                let icon = super::plugin_icon::load(&directory, manifest.icon.as_deref());
                if !is_path_component(&manifest.id) || ids.contains(&manifest.id) {
                    self.plugins.push(PluginStatus {
                        manifest,
                        state: PluginState::Failed,
                        error: Some("插件 ID 无效或重复".into()),
                        icon,
                    });
                    continue;
                }
                let runner = match manifest.unified_entry() {
                    Ok(runner) => runner,
                    Err(error) => {
                        self.plugins.push(PluginStatus {
                            manifest,
                            state: PluginState::Failed,
                            error: Some(error.to_string()),
                            icon,
                        });
                        continue;
                    }
                };
                ids.insert(manifest.id.clone());
                if !providers::plugin_enabled(&manifest.id, enabled, disabled) {
                    log::info!("插件 {} 已停用，本次不加载", manifest.id);
                    self.plugins.push(PluginStatus {
                        manifest,
                        state: PluginState::Disabled,
                        error: None,
                        icon,
                    });
                    continue;
                }
                if manifest.external_connection() {
                    self.external_directories
                        .insert(manifest.id.clone(), directory.clone());
                    if !connect_external(&manifest.id) {
                        self.source_plugins.insert(
                            manifest.id.clone(),
                            (manifest.version.clone(), manifest.official_source.clone()),
                        );
                        self.plugins.push(PluginStatus {
                            manifest,
                            state: PluginState::Disconnected,
                            error: None,
                            icon,
                        });
                        continue;
                    }
                }
                let mut next_tools = tools.clone();
                let mut next_skills = skills.clone();
                let client_count = self.mcp_clients.len();
                let adapter_count = self.adapters.len();
                let broker_count = self.broker_specs.len();
                let result = self.enable(
                    &directory,
                    &manifest,
                    runner.as_ref(),
                    &mut next_tools,
                    &mut next_skills,
                );
                let added = (
                    next_skills.len().saturating_sub(skills.len()),
                    next_tools.len().saturating_sub(tools.len()),
                );
                if result.is_ok() {
                    *tools = next_tools;
                    *skills = next_skills;
                } else {
                    self.mcp_clients.truncate(client_count);
                    std::sync::Arc::make_mut(&mut self.adapters).truncate(adapter_count);
                    self.broker_specs.truncate(broker_count);
                }
                let error = result.err().map(|error| error.to_string());
                if (manifest.supports_connection() && error.is_none())
                    || manifest.official_source.is_some()
                {
                    self.source_plugins.insert(
                        manifest.id.clone(),
                        (manifest.version.clone(), manifest.official_source.clone()),
                    );
                }
                match &error {
                    None => log::info!(
                        "插件 {} {} 已加载：{} 个技能，{} 个工具",
                        manifest.id,
                        manifest.version,
                        added.0,
                        added.1
                    ),
                    Some(error) => log::warn!("插件 {} 加载失败：{error}", manifest.id),
                }
                self.plugins.push(PluginStatus {
                    manifest,
                    state: if error.is_none() {
                        PluginState::Enabled
                    } else {
                        PluginState::Failed
                    },
                    error,
                    icon,
                });
            }
        }
        Ok(())
    }

    /// 仅在候选快照中重建一个已启用的外部服务。握手或工具校验失败时丢弃候选快照。
    pub(crate) fn reconnect_external(
        &mut self,
        id: &str,
        tools: &mut ToolRegistry,
        skills: &mut SkillRegistry,
    ) -> Result<()> {
        let directory = self
            .external_directories
            .get(id)
            .cloned()
            .ok_or_else(|| Error::Tool("请先启用插件，再连接软件。".into()))?;
        let index = self
            .plugins
            .iter()
            .position(|p| {
                p.manifest.id == id
                    && p.state != PluginState::Disabled
                    && p.manifest.external_connection()
            })
            .ok_or_else(|| Error::Tool("此插件没有可用的外部连接。".into()))?;
        let manifest = self.plugins[index].manifest.clone();
        let runner = manifest.unified_entry()?;
        if !matches!(&runner, Some(PluginEntry::Service { server, .. }) if server.transport==McpTransport::StreamableHttp)
        {
            return Err(Error::Config("插件入口不支持独立重连".into()));
        }
        tools.prepare_provider_refresh(id);
        skills.remove_provider(id);
        self.mcp_clients.retain(|(owner, _)| owner != id);
        if self.plugins[index].state == PluginState::Enabled {
            for name in manifest.controls.values() {
                self.controls.take(name)?;
            }
        }
        self.enable(&directory, &manifest, runner.as_ref(), tools, skills)?;
        self.plugins[index].state = PluginState::Enabled;
        self.plugins[index].error = None;
        Ok(())
    }

    fn enable(
        &mut self,
        directory: &Path,
        manifest: &PluginManifest,
        runner: Option<&PluginEntry>,
        tools: &mut ToolRegistry,
        skills: &mut SkillRegistry,
    ) -> Result<()> {
        let skill_paths = manifest
            .skills
            .iter()
            .map(|path| {
                (
                    if path.is_absolute() {
                        path.clone()
                    } else {
                        directory.join(path)
                    },
                    SkillSource::Plugin(manifest.id.clone()),
                )
            })
            .collect::<Vec<_>>();
        skills.load(&skill_paths)?;
        for definition in &manifest.http_tools {
            definition.execution.validate()?;
            let definition = definition.clone();
            let source = format!("plugin:{}:http", manifest.id);
            let name = format!("{}.http.{}", manifest.id, definition.name);
            let label = definition.title.clone();
            let description = definition.description.clone();
            let schema = definition.input_schema.clone();
            let output_schema = definition.output_schema.clone();
            let execution = definition.execution.clone();
            tools.register(
                FunctionTool::new(name, description, schema, source, move |arguments| {
                    call_http(&definition, arguments)
                })
                .with_label(label)
                .with_output_schema(output_schema)
                .with_execution(execution)
                .with_provider_version(Some(manifest.version.clone())),
            )?;
        }
        let entry_service = match runner {
            Some(PluginEntry::Service { server, .. }) => Some(server),
            _ => None,
        };
        for server in manifest.mcp_servers.iter().chain(entry_service) {
            for execution in server.tool_execution.values() {
                execution.validate()?;
            }
            let client = if server.transport == McpTransport::InProcess {
                let key = server.server.as_deref().unwrap_or_default();
                let implementation = self
                    .mcp_servers
                    .get(key)
                    .filter(|_| key == manifest.id)
                    .ok_or_else(|| Error::Config("插件引用的本地 MCP 服务不可用".into()))?;
                McpClient::in_process(server, implementation.clone())?
            } else if let Some(entry) = runner {
                let executable = entry.packaged_file(directory)?;
                // 仅产品目录中由 ID 定位、且入口在包内的桌面连接插件可以带起完整 GUI。
                let bundled_desktop = manifest.supports_connection()
                    && executable.is_some()
                    && self
                        .product_root
                        .as_ref()
                        .is_some_and(|root| root.join(&manifest.id) == directory);
                McpClient::start_at(
                    server,
                    Some(directory),
                    executable.as_deref(),
                    self.plugin_data_dir(&manifest.id).as_deref(),
                    bundled_desktop,
                )?
            } else {
                McpClient::start_at(
                    server,
                    None,
                    None,
                    self.plugin_data_dir(&manifest.id).as_deref(),
                    false,
                )?
            };
            if let Some(instructions) = client.instructions() {
                skills.load_mcp_instructions(&manifest.id, &server.id, &instructions)?;
            }
            let entry_tools = if entry_service.is_some() {
                client.list_entry_tools(
                    &manifest.id,
                    &manifest.version,
                    &server.tool_execution,
                    &manifest
                        .entry
                        .as_ref()
                        .map(|entry| entry.tool_aliases().clone())
                        .unwrap_or_default(),
                )?
            } else {
                client.list_tools(
                    &manifest.id,
                    &server.id,
                    &manifest.version,
                    &server.tool_execution,
                )?
            };
            for tool in entry_tools {
                tools.register_shared(tool)?;
            }
            self.mcp_clients.push((manifest.id.clone(), client));
        }
        for adapter in &manifest.adapters {
            if adapter.id.trim().is_empty()
                || adapter.version.trim().is_empty()
                || adapter.command.trim().is_empty()
            {
                return Err(Error::Config(
                    "Adapter 的 id、version 与 command 必填".into(),
                ));
            }
            let client = AdapterClient::start(&manifest.id, adapter)?;
            let capabilities = client.capabilities()?;
            client.set_hook_events(
                capabilities["hookEvents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
            for value in capabilities["tools"].as_array().into_iter().flatten() {
                let remote_name = value["name"]
                    .as_str()
                    .ok_or_else(|| Error::Tool("Adapter 工具缺少 name".into()))?;
                let execution: ToolExecution =
                    serde_json::from_value(value.get("execution").cloned().unwrap_or_default())?;
                execution.validate()?;
                if execution.effect != crate::extension::ToolEffect::ReadOnly {
                    return Err(Error::Config(
                        "Adapter 工具只能读取、诊断或生成 MutationPlan，副作用由 Core Broker 提交"
                            .into(),
                    ));
                }
                let source = format!("plugin:{}:adapter:{}", manifest.id, adapter.id);
                let name = format!("{}.adapter.{}", manifest.id, remote_name);
                let label = value["title"].as_str().unwrap_or_default().to_owned();
                let description = value["description"]
                    .as_str()
                    .unwrap_or("Adapter 能力")
                    .to_owned();
                let input_schema = value["inputSchema"].clone();
                let output_schema = value
                    .get("outputSchema")
                    .filter(|schema| !schema.is_null())
                    .cloned();
                let adapter_client = client.clone();
                let remote_name = remote_name.to_owned();
                tools.register(
                    FunctionTool::new(name, description, input_schema, source, move |arguments| {
                        adapter_client.request(
                            "tools/call",
                            serde_json::json!({"name":remote_name,"arguments":arguments}),
                        )
                    })
                    .with_label(label)
                    .with_output_schema(output_schema)
                    .with_execution(execution)
                    .with_provider_version(Some(manifest.version.clone())),
                )?;
            }
            std::sync::Arc::make_mut(&mut self.adapters).push(client);
            let roots = adapter
                .resource_roots
                .iter()
                .map(|root| {
                    if root.is_absolute() {
                        root.clone()
                    } else {
                        directory.join(root)
                    }
                })
                .collect::<Vec<_>>();
            if !roots.is_empty() {
                self.broker_specs
                    .push((format!("{}/{}", manifest.id, adapter.id), roots));
            }
        }
        let library = match runner {
            Some(PluginEntry::Native(library)) => Some(library),
            _ => manifest.native_library.as_ref(),
        };
        if let Some(library) = library {
            super::native::register(directory, library, manifest, tools)?;
        }
        self.take_controls(manifest, tools)?;
        Ok(())
    }

    /// 把清单声明的控制工具从待启用的工具表移到管理器自己的表里。全部核对通过后才
    /// 移动，任何一个不合规都使本插件加载失败。
    fn take_controls(&mut self, manifest: &PluginManifest, tools: &mut ToolRegistry) -> Result<()> {
        let prefix = format!("plugin:{}:", manifest.id);
        let mut actions = manifest.controls.iter().collect::<Vec<_>>();
        actions.sort();
        let mut taken = std::collections::HashSet::new();
        for (action, name) in actions {
            if action.trim().is_empty() {
                return Err(Error::Config("插件声明的控制操作名不能为空".into()));
            }
            let tool = tools.tool(name).ok_or_else(|| {
                Error::Config(format!(
                    "插件控制操作 {action} 引用的工具 {name} 未由本插件注册"
                ))
            })?;
            if !tool
                .definition()
                .source
                .strip_prefix(&prefix)
                .is_some_and(|rest| !rest.is_empty())
            {
                return Err(Error::Config(format!(
                    "插件控制操作 {action} 引用的工具 {name} 不属于本插件"
                )));
            }
            if !taken.insert(name.as_str()) || self.controls.tool(name).is_some() {
                return Err(Error::Config(format!(
                    "插件控制操作 {action} 重复引用工具 {name}"
                )));
            }
        }
        for name in manifest.controls.values() {
            self.controls.register_shared(
                tools
                    .take(name)
                    .map_err(|error| Error::Config(format!("取出插件控制工具失败：{error}")))?,
            )?;
        }
        Ok(())
    }

    /// 已启用插件声明的控制操作。返回工具表的副本，调用方在扩展锁之外执行，
    /// 不让一次插件调用占住全部扩展。
    pub fn control(&self, id: &str, action: &str) -> Option<(ToolRegistry, String)> {
        let plugin = self
            .plugins
            .iter()
            .find(|plugin| plugin.manifest.id == id && plugin.state == PluginState::Enabled)?;
        let name = plugin.manifest.controls.get(action)?;
        self.controls
            .tool(name)
            .map(|_| (self.controls.clone(), name.clone()))
    }

    pub fn list(&self) -> &[PluginStatus] {
        &self.plugins
    }

    pub fn public_list(&self, tools: &ToolRegistry) -> Value {
        let mut names_by_provider = HashMap::<String, Vec<String>>::new();
        for tool in tools.definitions() {
            if let Some(provider) = providers::provider_of_tool(&tool.name, &tool.source) {
                names_by_provider
                    .entry(provider)
                    .or_default()
                    .push(tool.name);
            }
        }
        for names in names_by_provider.values_mut() {
            names.sort();
        }
        serde_json::json!(self.plugins.iter().map(|plugin| {
            let manifest = &plugin.manifest;
            serde_json::json!({
                "id": manifest.id,
                "name": manifest.name,
                "version": manifest.version,
                "description": manifest.description,
                "status": plugin.state.as_str(),
                "toolNames": names_by_provider.remove(&manifest.id).unwrap_or_default(),
                "adapterIds": manifest.adapters.iter().map(|adapter| &adapter.id).collect::<Vec<_>>()
            })
        }).collect::<Vec<_>>())
    }

    pub fn adapters(&self) -> &[std::sync::Arc<AdapterClient>] {
        &self.adapters
    }
    pub fn broker_specs(&self) -> &[(String, Vec<PathBuf>)] {
        &self.broker_specs
    }
}

impl Drop for PluginManager {
    fn drop(&mut self) {
        // 单独恢复 HTTP 连接时，新旧工具表共享其他适配器，最后一个使用者退出时才关停。
        if let Some(adapters) = std::sync::Arc::into_inner(std::mem::take(&mut self.adapters)) {
            for adapter in adapters {
                let _ = adapter.shutdown();
            }
        }
    }
}

fn call_http(definition: &HttpToolManifest, arguments: &Value) -> Result<Value> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(definition.timeout_ms)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let headers = definition
        .headers
        .iter()
        .map(|(name, value)| (name.as_str(), expand_env(value)))
        .collect::<Vec<_>>();
    let mut response = if definition.method.eq_ignore_ascii_case("GET") {
        let pairs = arguments
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| {
                (
                    name.as_str(),
                    value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string()),
                )
            })
            .collect::<Vec<_>>();
        let mut request = agent
            .get(&definition.url)
            .query_pairs(pairs.iter().map(|(name, value)| (*name, value.as_str())));
        for (name, value) in headers {
            request = request.header(name, value);
        }
        request.call()?
    } else if definition.method.eq_ignore_ascii_case("POST") {
        let mut request = agent.post(&definition.url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        request.send_json(arguments)?
    } else {
        return Err(Error::Config(format!(
            "插件 HTTP 方法不支持：{}",
            definition.method
        )));
    };
    let status = response.status();
    if status.is_success() {
        Ok(response.body_mut().read_json()?)
    } else {
        let detail = response
            .body_mut()
            .with_config()
            .limit(16 * 1024)
            .read_to_string()
            .unwrap_or_default();
        // 不包含请求 URL 或标头；桥的结构化业务错误须保留，避免误判为断线。
        let message = format!(
            "插件 HTTP {}：{}",
            status.as_u16(),
            detail.chars().take(4096).collect::<String>()
        );
        // 只信明确的拒绝提交回执；HTTP 状态、executed:false 或普通错误均不足以
        // 证明服务没有接纳异步任务。未携带回执的写入错误仍按结果未知处理。
        let receipt = serde_json::from_str::<Value>(&detail).ok();
        let rejected = receipt.as_ref().is_some_and(is_not_submitted_receipt);
        Err(if rejected {
            Error::NotSubmitted(
                receipt
                    .as_ref()
                    .and_then(|value| value.pointer("/error/message").and_then(Value::as_str))
                    .filter(|text| !text.trim().is_empty())
                    .map(|text| text.chars().take(4096).collect())
                    .unwrap_or(message),
            )
        } else {
            Error::Tool(message)
        })
    }
}

pub(super) fn is_not_submitted_receipt(value: &Value) -> bool {
    value["submissionStatus"] == "notSubmitted"
        && value["error"].is_object()
        && value["accepted"] != true
        && value.get("jobId").is_none()
}

pub(crate) fn expand_env(value: &str) -> String {
    value
        .strip_prefix("${ENV:")
        .and_then(|rest| rest.strip_suffix('}'))
        .map(|name| std::env::var(name).unwrap_or_default())
        .unwrap_or_else(|| value.to_owned())
}

fn failed_manifest(directory: &Path) -> PluginManifest {
    let id = directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("invalid-plugin")
        .to_owned();
    PluginManifest {
        schema_version: 1,
        id: id.clone(),
        name: id,
        version: "未知".into(),
        version_url: None,
        icon: None,
        official_source: None,
        description: String::new(),
        skills: vec![],
        entry: None,
        http_tools: vec![],
        mcp_servers: vec![],
        adapters: vec![],
        native_library: None,
        schedule_defaults: HashMap::new(),
        controls: HashMap::new(),
    }
}

#[cfg(test)]
mod http_reply_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    fn reply(status: u16, body: &str) -> Result<Value> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let body = body.to_owned();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.extend(byte);
                assert!(request.len() < 8192);
            }
            write!(
                stream,
                "HTTP/1.1 {status} Reply\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let result = call_http(
            &HttpToolManifest {
                name: "fixture".into(),
                title: String::new(),
                description: String::new(),
                input_schema: serde_json::json!({"type":"object"}),
                output_schema: None,
                method: "GET".into(),
                url: format!("http://{address}/fixture"),
                headers: HashMap::new(),
                timeout_ms: 2000,
                execution: ToolExecution::read_only(),
            },
            &serde_json::json!({}),
        );
        server.join().unwrap();
        result
    }

    #[test]
    fn plugin_http_preserves_conflict_body() {
        let error = reply(
            409,
            r#"{"error":{"code":"revision_conflict","message":"配置已变化，请重新读取"}}"#,
        )
        .unwrap_err();
        let Error::Tool(message) = error else {
            panic!("业务拒绝应保留为工具错误");
        };
        assert!(message.contains("409"));
        assert!(message.contains("revision_conflict"));
        assert!(message.contains("配置已变化"));
    }

    #[test]
    fn plugin_http_requires_explicit_not_submitted_receipt() {
        assert!(matches!(
            reply(
                409,
                r#"{"submissionStatus":"notSubmitted","error":{"message":"已拒绝"}}"#
            ),
            Err(Error::NotSubmitted(_))
        ));
        for body in [
            r#"{"executed":false,"error":{"message":"结果未知"}}"#,
            r#"{"submissionStatus":"notSubmitted","accepted":true,"error":{}}"#,
            r#"{"submissionStatus":"notSubmitted","jobId":"pending","error":{}}"#,
            r#"{"submissionStatus":"notSubmitted"}"#,
        ] {
            assert!(matches!(reply(409, body), Err(Error::Tool(_))), "{body}");
        }
    }

    #[test]
    fn plugin_http_keeps_success_shape_and_bounds_error_body() {
        assert_eq!(
            reply(200, r#"{"accepted":true}"#).unwrap(),
            serde_json::json!({"accepted":true})
        );
        let error = reply(400, &"x".repeat(8000)).unwrap_err().to_string();
        assert!(error.len() < 5000);
    }
}
