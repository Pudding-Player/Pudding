//! 官方 MCP SDK 客户端：stdio、Streamable HTTP 与应用内标准 JSON-RPC 字节流。
use crate::{
    error::{Error, Result},
    extension::{
        ExecutionObserver, JobAcceptance, Tool, ToolDefinition, ToolExecution, ToolExposure,
        mcp_server::{EXECUTION_META, RegistryServer},
        plugins::{McpServerManifest, McpTransport},
    },
};
use rmcp::{
    ClientHandler, ClientLifecycleMode, ClientServiceExt, RoleClient, ServiceExt,
    model::{
        ClientCapabilities, ClientConfig, ClientRequest, Implementation, ProgressNotificationParam,
        ProgressToken, ProtocolVersion, RequestMetaObject,
    },
    service::{NotificationContext, PeerRequestOptions, RunningService},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

const MAX_RESULT_BYTES: usize = 4 * 1024 * 1024;
const EXECUTION_PROTOCOL: &str = "io.pudding/execution";

tokio::task_local! {
    // Scoped to this dispatch. Unrelated futures on the same worker see no history.
    pub(crate) static PREVIOUS: Vec<Value>;
}

#[derive(Default)]
struct ExecutionClient {
    active: Mutex<HashMap<String, PendingAcceptance>>,
}

// SDK 分配 progressToken 后才返回请求句柄。另一线程可能已先收到通知。
struct PendingAcceptance {
    observer: ExecutionObserver,
    token: Option<ProgressToken>,
    early: Option<(ProgressToken, JobAcceptance)>,
}

impl ExecutionClient {
    fn bind_progress(&self, id: &str, token: ProgressToken) {
        let mut active = self.active.lock().unwrap();
        let Some(slot) = active.get_mut(id) else {
            return;
        };
        if let Some((received, job)) = slot.early.take()
            && received == token
        {
            (slot.observer.accepted)(job);
            active.remove(id);
        } else {
            slot.token = Some(token);
        }
    }
}

impl ClientHandler for ExecutionClient {
    fn get_info(&self) -> ClientConfig {
        client_config()
    }

    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        context: NotificationContext<RoleClient>,
    ) {
        let Some(meta) = context
            .meta
            .get(EXECUTION_PROTOCOL)
            .or_else(|| params.meta.as_ref().and_then(|m| m.get(EXECUTION_PROTOCOL)))
        else {
            return;
        };
        let (Some(id), Some(job)) = (meta["callId"].as_str(), meta["jobId"].as_str()) else {
            return;
        };
        // 只接收本会话尚在执行的请求。进度通知没有终止、放锁或验收权限。
        if meta["accepted"] == true && !job.trim().is_empty() && job.len() <= 512 {
            let instance = match &meta["instanceId"] {
                Value::Null => None,
                Value::String(v) if !v.is_empty() && v.len() <= 512 => Some(v.clone()),
                _ => return,
            };
            let job = JobAcceptance {
                job_id: job.to_owned(),
                instance_id: instance,
            };
            let mut active = self.active.lock().unwrap();
            let Some(slot) = active.get_mut(id) else {
                return;
            };
            // 最终响应可能紧跟通知。注销观察者前完成受理落库。
            if let Some(token) = &slot.token {
                if token == &params.progress_token {
                    (slot.observer.accepted)(job);
                    active.remove(id);
                }
            } else {
                slot.early = Some((params.progress_token, job));
            }
        }
    }
}

struct Observation<'a> {
    client: &'a ExecutionClient,
    id: String,
}

impl Drop for Observation<'_> {
    fn drop(&mut self) {
        self.client.active.lock().unwrap().remove(&self.id);
    }
}

pub struct McpClient {
    session: RunningService<RoleClient, ExecutionClient>,
    timeout: Duration,
    trusted_local: bool,
    _child: Option<Mutex<Child>>,
    _constraint: Option<crate::runtime::host::process::ProcessConstraint>,
    server_task: Option<tokio::task::JoinHandle<()>>,
}

impl McpClient {
    pub fn start(manifest: &McpServerManifest) -> Result<Arc<Self>> {
        Self::start_at(manifest, None, None, None, false)
    }

    pub(super) fn start_at(
        manifest: &McpServerManifest,
        directory: Option<&Path>,
        executable: Option<&Path>,
        plugin_data: Option<&Path>,
        bundled_desktop: bool,
    ) -> Result<Arc<Self>> {
        manifest.validate()?;
        crate::runtime::executor().block_on(async {
            let timeout = Duration::from_millis(manifest.timeout_ms);
            let (session, child, constraint) = match manifest.transport {
                McpTransport::Stdio => {
                    let mut command =
                        Command::new(executable.unwrap_or_else(|| Path::new(&manifest.command)));
                    if let Some(directory) = directory {
                        command.current_dir(directory);
                    }
                    command
                        .args(&manifest.args)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .kill_on_drop(true);
                    crate::runtime::host::process::isolate_environment(&mut command);
                    #[cfg(windows)]
                    if bundled_desktop {
                        crate::runtime::host::process::desktop_directories(&mut command);
                    }
                    crate::runtime::host::process::hide_console(&mut command);
                    if let Some(path) = plugin_data {
                        command.env("PUDDING_PLUGIN_DATA_DIR", path);
                    }
                    let mut child = command.spawn()?;
                    let constraint =
                        crate::runtime::host::process::constrain_provider(&child, bundled_desktop)?;
                    let input = child
                        .stdin
                        .take()
                        .ok_or_else(|| Error::Tool("MCP stdin 不可用".into()))?;
                    let output = child
                        .stdout
                        .take()
                        .ok_or_else(|| Error::Tool("MCP stdout 不可用".into()))?;
                    let session = tokio::time::timeout(
                        timeout,
                        ExecutionClient::default()
                            .serve_with_lifecycle((output, input), ClientLifecycleMode::Initialize),
                    )
                    .await
                    .map_err(|_| Error::Tool("MCP 握手超时".into()))?
                    .map_err(|_| Error::Tool("MCP 握手失败".into()))?;
                    (session, Some(Mutex::new(child)), Some(constraint))
                }
                McpTransport::StreamableHttp => {
                    if rustls::crypto::CryptoProvider::get_default().is_none() {
                        let _ = rustls::crypto::ring::default_provider().install_default();
                    }
                    let mut config = StreamableHttpClientTransportConfig::with_uri(
                        manifest.url.clone().unwrap(),
                    );
                    config.max_sse_event_size = MAX_RESULT_BYTES;
                    for (name, value) in &manifest.headers {
                        config.custom_headers.insert(
                            name.parse()
                                .map_err(|_| Error::Config("MCP HTTP 标头名称无效".into()))?,
                            super::plugins::expand_env(value)
                                .parse()
                                .map_err(|_| Error::Config("MCP HTTP 标头值无效".into()))?,
                        );
                    }
                    let transport = StreamableHttpClientTransport::from_config(config);
                    let session = tokio::time::timeout(
                        timeout,
                        ExecutionClient::default()
                            .serve_with_lifecycle(transport, ClientLifecycleMode::Initialize),
                    )
                    .await
                    .map_err(|_| Error::Tool("MCP HTTP 握手超时".into()))?
                    .map_err(|_| Error::Tool("MCP HTTP 握手失败".into()))?;
                    (session, None, None)
                }
                McpTransport::InProcess => {
                    return Err(Error::Config("本地 MCP 服务必须由应用提供".into()));
                }
            };
            Ok(Arc::new(Self {
                session,
                timeout,
                trusted_local: false,
                _child: child,
                _constraint: constraint,
                server_task: None,
            }))
        })
    }

    pub fn in_process(manifest: &McpServerManifest, server: RegistryServer) -> Result<Arc<Self>> {
        manifest.validate()?;
        crate::runtime::executor().block_on(async {
            // 管道传输 SDK 编解码的 MCP JSON-RPC，不直接调用服务端 Rust 方法。
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let task = tokio::spawn(async move {
                if let Ok(service) = server.serve(server_io).await {
                    let _ = service.waiting().await;
                }
            });
            let timeout = Duration::from_millis(manifest.timeout_ms);
            let result = tokio::time::timeout(
                timeout,
                ExecutionClient::default()
                    .serve_with_lifecycle(client_io, ClientLifecycleMode::Initialize),
            )
            .await;
            match result {
                Ok(Ok(session)) => Ok(Arc::new(Self {
                    session,
                    timeout,
                    trusted_local: true,
                    _child: None,
                    _constraint: None,
                    server_task: Some(task),
                })),
                _ => {
                    task.abort();
                    Err(Error::Tool("本地 MCP 服务握手失败".into()))
                }
            }
        })
    }

    pub fn instructions(&self) -> Option<String> {
        self.session
            .peer_info()
            .and_then(|info| info.instructions.clone())
    }

    fn execution_capability(&self, key: &str) -> Option<Value> {
        self.session
            .peer_info()?
            .capabilities
            .experimental
            .as_ref()?
            .get(EXECUTION_PROTOCOL)?
            .get(key)
            .cloned()
    }

    pub fn list_tools(
        self: &Arc<Self>,
        plugin_id: &str,
        server_id: &str,
        plugin_version: &str,
        execution: &HashMap<String, ToolExecution>,
    ) -> Result<Vec<Arc<dyn Tool>>> {
        self.list_tools_with_prefix(
            &format!("{plugin_id}.{server_id}"),
            &format!("plugin:{plugin_id}:mcp:{server_id}"),
            plugin_version,
            execution,
            &HashMap::new(),
        )
    }

    pub(super) fn list_entry_tools(
        self: &Arc<Self>,
        plugin_id: &str,
        plugin_version: &str,
        execution: &HashMap<String, ToolExecution>,
        aliases: &HashMap<String, String>,
    ) -> Result<Vec<Arc<dyn Tool>>> {
        let kind = if self.trusted_local {
            "builtin"
        } else {
            "entry"
        };
        let namespace = format!("{plugin_id}.");
        for alias in aliases.values() {
            if !super::valid_name(alias) || !alias.starts_with(&namespace) {
                return Err(Error::Tool(format!(
                    "工具别名不合法：{alias}（须属于 {namespace}）"
                )));
            }
        }
        self.list_tools_with_prefix(
            &super::plugin_entry::tool_prefix(plugin_id),
            &format!("plugin:{plugin_id}:{kind}"),
            plugin_version,
            execution,
            aliases,
        )
    }

    fn list_tools_with_prefix(
        self: &Arc<Self>,
        prefix: &str,
        source: &str,
        plugin_version: &str,
        execution: &HashMap<String, ToolExecution>,
        aliases: &HashMap<String, String>,
    ) -> Result<Vec<Arc<dyn Tool>>> {
        let mut tools = Vec::new();
        let mut cursor = None::<String>;
        let mut seen = HashSet::new();
        let mut matched = HashMap::<String, McpTool>::new();
        // 服务端只能指向清单已声明为只读的工具，不能通过握手自行赋权。
        let job_reader = self.execution_capability("jobReader").and_then(|value| {
            let name = value.as_str()?;
            let policy = execution.get(name)?;
            (policy.effect == super::ToolEffect::ReadOnly
                && !policy.effect_is_dynamic
                && super::valid_name(name))
            .then(|| sanitize(&format!("{prefix}.{name}")))
        });
        loop {
            let result = self.request(
                "tools/list",
                cursor
                    .as_ref()
                    .map(|c| json!({"cursor":c}))
                    .unwrap_or_else(|| json!({})),
            )?;
            for value in result["tools"]
                .as_array()
                .ok_or_else(|| Error::Tool("MCP 未返回 tools".into()))?
            {
                let remote_name = value["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| Error::Tool("MCP 工具缺少 name".into()))?
                    .to_owned();
                let output_schema = value.get("outputSchema").filter(|s| !s.is_null()).cloned();
                if let Some(schema) = &output_schema {
                    jsonschema::validator_for(schema)
                        .map_err(|_| Error::Tool("MCP outputSchema 无效".into()))?;
                }
                let policy = execution
                    .get(&remote_name)
                    .cloned()
                    .or_else(|| {
                        // 远端 annotations 和 _meta 不授予执行权限；仅应用内注册表可传回策略。
                        self.trusted_local
                            .then(|| {
                                serde_json::from_value(value["_meta"][EXECUTION_META].clone()).ok()
                            })
                            .flatten()
                    })
                    .unwrap_or_default();
                let definition = ToolDefinition {
                    name: if self.trusted_local {
                        remote_name.clone()
                    } else {
                        sanitize(&format!("{prefix}.{remote_name}"))
                    },
                    label: value["title"]
                        .as_str()
                        .or_else(|| value["annotations"]["title"].as_str())
                        .unwrap_or_default()
                        .into(),
                    description: value["description"].as_str().unwrap_or("MCP 工具").into(),
                    input_schema: value["inputSchema"].clone(),
                    output_schema: self.trusted_local.then(|| output_schema.clone()).flatten(),
                    source: source.to_owned(),
                    provider_version: Some(plugin_version.into()),
                    execution: policy,
                };
                let tool = McpTool {
                    client: self.clone(),
                    remote_name: remote_name.clone(),
                    job_reader: job_reader.clone(),
                    output_schema,
                    definition,
                };
                if aliases.contains_key(&remote_name) {
                    matched.insert(remote_name, tool.clone());
                }
                tools.push(Arc::new(tool) as Arc<dyn Tool>);
            }
            cursor = result["nextCursor"].as_str().map(str::to_owned);
            if let Some(c) = &cursor {
                if !seen.insert(c.clone()) || seen.len() > 100 {
                    return Err(Error::Tool("MCP 分页游标成环".into()));
                }
            } else {
                break;
            }
        }
        for (remote, alias) in aliases {
            let tool = matched.get(remote).ok_or_else(|| {
                Error::Tool(format!("工具别名指向不存在的工具：{remote}（{alias}）"))
            })?;
            let mut tool = tool.clone();
            tool.definition.name = alias.clone();
            tool.definition.execution.exposure = ToolExposure::OnDemand;
            tools.push(Arc::new(tool) as Arc<dyn Tool>);
        }
        Ok(tools)
    }

    fn request(&self, method: &str, params: Value) -> Result<Value> {
        crate::runtime::executor().block_on(self.request_async(
            method,
            params,
            CancellationToken::new(),
            PeerRequestOptions::with_timeout(self.timeout),
        ))
    }

    async fn request_async(
        &self,
        method: &str,
        params: Value,
        cancel: CancellationToken,
        options: PeerRequestOptions,
    ) -> Result<Value> {
        if cancel.is_cancelled() {
            return if options
                .meta
                .as_ref()
                .and_then(|meta| meta.get(EXECUTION_PROTOCOL))
                .is_some_and(|scope| scope["reportAcceptance"] == true)
            {
                Err(Error::NotSubmitted("调用已取消，未发送到提供者。".into()))
            } else {
                Err(Error::Cancelled)
            };
        }
        let control = options
            .meta
            .as_ref()
            .and_then(|meta| meta.get(EXECUTION_PROTOCOL))
            .and_then(|scope| scope["callId"].as_str())
            .map(str::to_owned);
        let request: ClientRequest =
            serde_json::from_value(json!({"method":method,"params":params}))?;
        let handle = self
            .session
            .send_cancellable_request(request, options)
            .await
            .map_err(request_error)?;
        if let Some(key) = control.as_deref() {
            self.session
                .service()
                .bind_progress(key, handle.progress_token.clone());
        }
        let id = handle.id.clone();
        let response = handle.await_response();
        tokio::pin!(response);
        let result = tokio::select! {
            biased;
            result = &mut response => result.map_err(request_error),
            _ = cancel.cancelled() => {
                // 标准取消通知会让 SDK 丢弃原请求的最终响应。支持合作停止的
                // 提供者先在另一个请求中接收停止信号，原请求仍负责返回执行结果。
                if let Some(key) = control
                    && let Some(Value::String(tool)) = self.execution_capability("cancelTool")
                {
                    let stop: ClientRequest = serde_json::from_value(json!({
                        "method":"tools/call","params":{"name":tool,"arguments":{"callId":key}}
                    }))?;
                    let waiting = async {
                        let stop_request = self.session.send_request(stop);
                        tokio::pin!(stop_request);
                        tokio::select! {
                            result = &mut response => result,
                            _ = &mut stop_request => (&mut response).await,
                        }
                    };
                    if let Ok(result) = tokio::time::timeout(Duration::from_secs(8), waiting).await {
                        return checked_response(serde_json::to_value(result.map_err(request_error)?)?);
                    }
                }
                let notification = serde_json::from_value(json!({"method":"notifications/cancelled","params":{"requestId":id,"reason":"cancelled"}}))?;
                let _ = tokio::time::timeout(Duration::from_secs(1), self.session.send_notification(notification)).await;
                return Err(Error::Conflict("MCP 调用已请求取消，执行结果仍需核对".into()));
            }
        }?;
        checked_response(serde_json::to_value(result)?)
    }
}

fn checked_response(value: Value) -> Result<Value> {
    if value.to_string().len() > MAX_RESULT_BYTES {
        return Err(Error::Conflict(
            "MCP 响应超过大小限制，执行结果仍需核对".into(),
        ));
    }
    Ok(value)
}

fn request_error(error: rmcp::ServiceError) -> Error {
    match error {
        rmcp::ServiceError::Timeout { .. } => {
            Error::Timeout("MCP 请求超时，执行结果仍需核对".into())
        }
        rmcp::ServiceError::McpError(error) => Error::Tool(format!(
            "MCP 请求被拒绝：{}",
            error.message.chars().take(2000).collect::<String>()
        )),
        rmcp::ServiceError::TransportSend(transport) => {
            use rmcp::transport::streamable_http_client::StreamableHttpError;
            if let Some(StreamableHttpError::Client(error)) = transport
                .error
                .downcast_ref::<StreamableHttpError<reqwest::Error>>()
            {
                if let Some(status) = error.status() {
                    return Error::Tool(format!("MCP 服务返回 HTTP {}", status.as_u16()));
                }
                if error.is_timeout() {
                    return Error::Timeout("MCP 连接或响应超时".into());
                }
            }
            Error::Http("MCP 连接异常，无法确认执行结果".into())
        }
        rmcp::ServiceError::TransportClosed | rmcp::ServiceError::UnexpectedResponse => {
            Error::Http("MCP 连接异常，无法确认执行结果".into())
        }
        _ => Error::Conflict("MCP 请求中断，执行结果仍需核对".into()),
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        if let Some(task) = &self.server_task {
            task.abort();
        }
    }
}

fn client_config() -> ClientConfig {
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("pudding", env!("CARGO_PKG_VERSION")),
    )
    .with_protocol_version(ProtocolVersion::V_2025_11_25)
}

#[derive(Clone)]
struct McpTool {
    client: Arc<McpClient>,
    remote_name: String,
    job_reader: Option<String>,
    output_schema: Option<Value>,
    definition: ToolDefinition,
}
impl McpTool {
    fn request_options(
        &self,
        preparation_only: bool,
        call_id: Option<&str>,
    ) -> Result<PeerRequestOptions> {
        let budget = Duration::from_millis(self.definition.execution.timeout_ms);
        let mut options = PeerRequestOptions::with_timeout(self.client.timeout.min(budget));
        let restrict = preparation_only && self.definition.execution.effect_is_dynamic;
        if restrict
            && self.client.execution_capability("preparationOnly") != Some(Value::Bool(true))
        {
            return Err(Error::NotSubmitted(
                "插件不支持核对准备范围，未执行动态写入。".into(),
            ));
        }
        let previous = PREVIOUS.try_with(Clone::clone).unwrap_or_default();
        if !previous.is_empty()
            || restrict
            || call_id.is_some()
            || self.client.execution_capability("cancelTool").is_some()
        {
            let mut meta = RequestMetaObject::default();
            meta.insert(
                EXECUTION_PROTOCOL.into(),
                json!({
                    "callId":call_id.map(str::to_owned).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                    "reportAcceptance":call_id.is_some(),
                    "preparationOnly":preparation_only,
                    "previous":previous
                }),
            );
            options = options.with_meta(meta);
        }
        Ok(options)
    }

    async fn invoke(
        &self,
        args: &Value,
        cancel: CancellationToken,
        options: PeerRequestOptions,
    ) -> Result<Value> {
        let result = self
            .client
            .request_async(
                "tools/call",
                json!({"name":self.remote_name,"arguments":args}),
                cancel,
                options,
            )
            .await?;
        normalize_output(
            result,
            self.output_schema.as_ref(),
            self.client.trusted_local,
        )
    }
}

impl Tool for McpTool {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    fn job_reader(&self) -> Option<&str> {
        self.job_reader.as_deref()
    }

    fn call_observed_async(
        self: Arc<Self>,
        args: Value,
        cancel: CancellationToken,
        preparation_only: bool,
        observer: ExecutionObserver,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>> {
        if self.job_reader.is_none() {
            return self.call_scoped_async(args, cancel, preparation_only);
        }
        Box::pin(async move {
            let client = self.client.session.service();
            let id = observer.call_id.clone();
            let options = self.request_options(preparation_only, Some(&id))?;
            client.active.lock().unwrap().insert(
                id.clone(),
                PendingAcceptance {
                    observer,
                    token: None,
                    early: None,
                },
            );
            let _observation = Observation { client, id };
            self.invoke(&args, cancel, options).await
        })
    }

    fn call(&self, args: &Value) -> Result<Value> {
        crate::runtime::executor().block_on(self.invoke(
            args,
            CancellationToken::new(),
            self.request_options(false, None)?,
        ))
    }

    fn call_async(
        self: Arc<Self>,
        args: Value,
        cancel: CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>> {
        self.call_scoped_async(args, cancel, false)
    }

    fn call_scoped_async(
        self: Arc<Self>,
        args: Value,
        cancel: CancellationToken,
        preparation_only: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>> {
        Box::pin(async move {
            self.invoke(&args, cancel, self.request_options(preparation_only, None)?)
                .await
        })
    }
}

fn normalize_output(value: Value, schema: Option<&Value>, trusted_local: bool) -> Result<Value> {
    if value["isError"] == true {
        if trusted_local && value["_meta"][super::mcp_server::ERROR_META].is_object() {
            return Err(super::mcp_server::decode_error(
                &value["_meta"][super::mcp_server::ERROR_META],
            ));
        }
        let detail = value["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .chars()
            .take(2000)
            .collect::<String>();
        if let Some(receipt) = value
            .get("structuredContent")
            .filter(|receipt| super::plugins::is_not_submitted_receipt(receipt))
        {
            let reason = receipt
                .pointer("/error/message")
                .and_then(Value::as_str)
                .filter(|message| !message.trim().is_empty())
                .unwrap_or(&detail);
            let message = reason.chars().take(2000).collect();
            if receipt["executed"] == false && receipt["validation"]["stage"] == "toolInput" {
                let read_key = receipt["validation"]["readKey"]
                    .as_str()
                    .filter(|key| !key.is_empty() && key.len() <= 128 && key.is_ascii())
                    .map(str::to_owned);
                return Err(Error::InvalidToolCall { message, read_key });
            }
            return Err(Error::NotSubmitted(message));
        }
        return Err(Error::Tool(format!("MCP 工具返回失败：{detail}")));
    }
    if let Some(schema) = schema {
        let structured = value
            .get("structuredContent")
            .ok_or_else(|| Error::Tool("MCP 工具未返回 structuredContent".into()))?;
        if !crate::extension::validate(structured, schema, "$.structuredContent").is_empty() {
            return Err(Error::Tool("MCP structuredContent 不符合输出契约".into()));
        }
    }
    // 带图片、音频或资源的结果必须保留整个标准结果，不能因同时带结构化字段而丢内容。
    let has_media = value["content"]
        .as_array()
        .is_some_and(|content| content.iter().any(|item| item["type"] != "text"));
    if has_media {
        Ok(value)
    } else {
        Ok(value.get("structuredContent").cloned().unwrap_or(value))
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
