use crate::{
    config::{ModelConfig, ModelProtocol},
    error::{Error, Result},
    extension::ToolDefinition,
    model::{
        Message, ModelResponse, ProtocolModel, Reasoning, ToolCall, Usage, parse_response,
        usage_from_anthropic, usage_from_gemini, usage_from_ollama, usage_from_openai_chat,
    },
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::OnceLock, time::Duration};
use tokio_util::sync::CancellationToken;

/// 各协议都只向调用者公开正文与阶段。推理、签名和半截工具参数只交解码器。
pub enum StreamEvent<'a> {
    Phase(&'static str),
    Text(&'a str),
}

fn text_only(
    mut emit: impl FnMut(&str) -> Result<()>,
) -> impl FnMut(StreamEvent<'_>) -> Result<()> {
    move |event| match event {
        StreamEvent::Text(text) => emit(text),
        StreamEvent::Phase(_) => Ok(()),
    }
}

/// 一个模型请求只拥有自己的临时正文。检索续读、交付复核、重试或取消
/// 均可提前离开当前分支，未提交的请求在离开时统一通知订阅者移除预览。
pub(super) struct Draft {
    journal: std::sync::Arc<super::store::journal::Journal>,
    run: super::types::Run,
    request: String,
    committed: bool,
}

impl Draft {
    pub(super) fn new(
        journal: &std::sync::Arc<super::store::journal::Journal>,
        run: &super::types::Run,
        request: &str,
    ) -> Self {
        Self {
            journal: journal.clone(),
            run: run.clone(),
            request: request.into(),
            committed: false,
        }
    }

    pub(super) fn event(&self, mut data: Value) -> Value {
        data["requestId"] = json!(self.request);
        data["turn"] = json!(self.run.decisions);
        data
    }

    pub(super) fn commit(&mut self, data: Value) -> Result<()> {
        self.journal
            .emit(&self.run, "assistant.completed", self.event(data))?;
        self.mark_committed();
        Ok(())
    }

    /// 最终正文由总结事务与运行终态一起写入；这里不能再次发送完成事件。
    pub(super) fn mark_committed(&mut self) {
        self.committed = true;
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        if !self.committed
            && let Err(error) = self.journal.emit(
                &self.run,
                "assistant.discarded",
                json!({"requestId":self.request,"turn":self.run.decisions}),
            )
        {
            log::warn!("记录模型草稿失效失败：{error}");
        }
    }
}

fn model_output_error(value: &Value) -> Option<Error> {
    // 兼容端点可能只在 error.code/type 或 SSE 的 response.failed 中报告超窗。
    // 只提取归类，不把上游报文里的输入原文带回日志。
    if let Some(error) = value
        .get("error")
        .or_else(|| value.pointer("/response/error"))
        && !error.is_null()
    {
        let detail = ["code", "type", "message"]
            .into_iter()
            .filter_map(|key| error[key].as_str())
            .chain(error.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if super::context_overflow_message(&detail) {
            return Some(Error::ModelProtocol("模型上下文超过可用窗口".into()));
        }
    }
    (value["error"]["type"] == "invalid_model_output" && value["error"]["tools_executed"] == false)
        .then(|| {
            Error::ModelFormat(
                value["error"]["message"]
                    .as_str()
                    .unwrap_or("模型输出未通过结构校验，本批工具未执行")
                    .into(),
            )
        })
}

/// 每一次模型调用都从这里过，请求与结果的记录放在这一层。
pub async fn complete(
    config: ModelConfig,
    messages: &[Message],
    tools: &[ToolDefinition],
    cancel: &CancellationToken,
    emit: impl FnMut(&str) -> Result<()>,
) -> Result<ModelResponse> {
    complete_with_allowed(config, messages, tools, None, cancel, emit).await
}

pub(crate) fn supports_tool_mask(config: &ModelConfig) -> bool {
    config.protocol == ModelProtocol::OpenaiResponses
        && url::Url::parse(&config.base_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .as_deref()
            == Some("api.openai.com")
}

fn apply_allowed_tools(body: &mut Value, allowed: &[String]) {
    body["tool_choice"] = if allowed.is_empty() {
        json!("none")
    } else {
        json!({"type":"allowed_tools","mode":"auto","tools":allowed.iter()
            .map(|name| json!({"type":"function","name":wire_name(name)})).collect::<Vec<_>>()})
    };
}

pub async fn complete_with_allowed(
    config: ModelConfig,
    messages: &[Message],
    tools: &[ToolDefinition],
    allowed: Option<&[String]>,
    cancel: &CancellationToken,
    emit: impl FnMut(&str) -> Result<()>,
) -> Result<ModelResponse> {
    complete_with_progress(config, messages, tools, allowed, cancel, text_only(emit)).await
}

pub async fn complete_with_progress(
    config: ModelConfig,
    messages: &[Message],
    tools: &[ToolDefinition],
    allowed: Option<&[String]>,
    cancel: &CancellationToken,
    emit: impl FnMut(StreamEvent<'_>) -> Result<()>,
) -> Result<ModelResponse> {
    complete_request(config, messages, tools, allowed, None, cancel, emit).await
}

pub(super) async fn complete_tool(
    config: ModelConfig,
    messages: &[Message],
    tool: &ToolDefinition,
    cancel: &CancellationToken,
    emit: impl FnMut(&str) -> Result<()>,
) -> Result<ModelResponse> {
    complete_request(
        config,
        messages,
        std::slice::from_ref(tool),
        None,
        Some(&tool.name),
        cancel,
        text_only(emit),
    )
    .await
}

async fn complete_request(
    config: ModelConfig,
    messages: &[Message],
    tools: &[ToolDefinition],
    allowed: Option<&[String]>,
    required: Option<&str>,
    cancel: &CancellationToken,
    emit: impl FnMut(StreamEvent<'_>) -> Result<()>,
) -> Result<ModelResponse> {
    let started = std::time::Instant::now();
    let logged = format!("{}（{}）", config.model, config.protocol);
    log::info!(
        "请求模型 {logged}：{} 条消息，{} 个工具",
        messages.len(),
        tools.len()
    );
    let result = complete_inner(config, messages, tools, allowed, required, cancel, emit).await;
    match &result {
        Ok(response) => log::info!(
            "模型 {logged} 返回：{} 字，{} 个调用，输入 {} / 输出 {} token，{:.1}s",
            response.text.chars().count(),
            response.tool_calls.len(),
            response.usage.input_tokens.unwrap_or(0),
            response.usage.output_tokens.unwrap_or(0),
            started.elapsed().as_secs_f64()
        ),
        Err(error) => log::warn!(
            "模型 {logged} 失败（{:.1}s）：{error}",
            started.elapsed().as_secs_f64()
        ),
    }
    result
}

/// 协议支持时指定函数；其余协议通过单工具提示及响应校验要求唯一结果。
fn apply_required_tool(body: &mut Value, protocol: ModelProtocol, name: &str) {
    let name = wire_name(name);
    match protocol {
        ModelProtocol::OpenaiChat => {
            body["tool_choice"] = json!({"type":"function","function":{"name":name}})
        }
        ModelProtocol::OpenaiResponses => {
            body["tool_choice"] = json!({"type":"function","name":name});
            // 保留可选字段和字典的原始契约，避免 Responses 自动规范化为另一份 schema。
            if let Some(tool) = body
                .get_mut("tools")
                .and_then(Value::as_array_mut)
                .and_then(|tools| tools.iter_mut().find(|tool| tool["name"] == name))
            {
                tool["strict"] = json!(false);
            }
        }
        ModelProtocol::Gemini => {
            body["toolConfig"] =
                json!({"functionCallingConfig":{"mode":"ANY","allowedFunctionNames":[name]}})
        }
        // 部分 Anthropic 模型拒绝强制 tool；auto 仍只提供一个候选并禁止并行。
        ModelProtocol::AnthropicMessages => {
            body["tool_choice"] = json!({"type":"auto","disable_parallel_tool_use":true})
        }
        ModelProtocol::OllamaChat => {}
    }
}

async fn complete_inner(
    mut config: ModelConfig,
    messages: &[Message],
    tools: &[ToolDefinition],
    allowed: Option<&[String]>,
    required: Option<&str>,
    cancel: &CancellationToken,
    mut emit: impl FnMut(StreamEvent<'_>) -> Result<()>,
) -> Result<ModelResponse> {
    let mut output = super::output::Negotiation::new(&config);
    output.apply(&mut config);
    let model = ProtocolModel::new(config.clone());
    let names = tools
        .iter()
        .map(|t| (wire_name(&t.name), t.name.clone()))
        .collect::<BTreeMap<_, _>>();
    let wire_tools = tools
        .iter()
        .map(|t| {
            let mut t = t.clone();
            t.name = wire_name(&t.name);
            t
        })
        .collect::<Vec<_>>();
    let wire_messages = messages
        .iter()
        .map(|m| {
            let mut m = m.clone();
            for c in &mut m.tool_calls {
                c.name = wire_name(&c.name);
            }
            m
        })
        .collect::<Vec<_>>();
    let mut body = model.body(&wire_messages, &wire_tools)?;
    if let Some(allowed) = allowed {
        apply_allowed_tools(&mut body, allowed);
    }
    if let Some(name) = required {
        apply_required_tool(&mut body, config.protocol, name);
    }
    let mut endpoint = model.endpoint();
    if config.protocol == ModelProtocol::Gemini {
        endpoint = endpoint.replace(":generateContent", ":streamGenerateContent?alt=sse");
    } else {
        body["stream"] = json!(true);
    }
    if config.protocol == ModelProtocol::OpenaiChat {
        body["stream_options"] = json!({"include_usage":true});
    }
    // `timeoutMs` 限制连接建立与流式帧之间的静默时间；整轮时限由运行预算约束。
    let idle = Duration::from_millis(config.options.timeout_ms.max(1000));
    let client = model_http_client(idle)?;
    // 本机 /gateway/ 是 QQ 宿主自己的代理，其响应写入由代理侧测量。
    let proxied = url::Url::parse(&config.base_url).is_ok_and(|url| {
        url.host_str()
            .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost" | "[::1]"))
            && url.path().starts_with("/gateway/")
    });
    let mut req = client.post(endpoint);
    for (key, value) in model.headers() {
        req = req.header(key, value);
    }
    // 只在收到响应体之前重试。已经开始的流不重放：它的工具参数与正文可能已被观测。
    let mut attempt = 0;
    let response = loop {
        emit(StreamEvent::Phase("requesting"))?;
        let request = req
            .try_clone()
            .ok_or_else(|| Error::Config("模型请求无法重试".into()))?
            .json(&body);
        let result = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            result = async {
                let queued = request.send();
                if !proxied && let Some(trace) = super::trace::current() {
                    trace.handoff("model-gateway", "upstream-llm", "HTTP 请求提交", None);
                }
                queued.await
            } => result,
        };
        // 参数校验失败时只修改生成上限字段。流开始后不会回到这里，也不重放工具。
        let result = match result {
            Ok(response) if matches!(response.status().as_u16(), 400 | 422) => {
                let status = response.status().as_u16();
                let detail = read_error_detail(response, cancel).await?;
                if output.adjust(&mut body, &detail) {
                    emit(StreamEvent::Phase("retrying"))?;
                    continue;
                }
                return Err(Error::Http(format!(
                    "模型服务返回错误（HTTP {status}）：{detail}"
                )));
            }
            other => other,
        };
        let retry = match &result {
            Ok(response) => {
                let declined = response
                    .headers()
                    .get("x-should-retry")
                    .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"false"));
                !declined
                    && matches!(
                        response.status().as_u16(),
                        429 | 500 | 502 | 503 | 504 | 522 | 529
                    )
            }
            // 等响应头超时不代表服务没有处理请求，不能再盲目重发整轮生成。
            Err(error) => {
                !error.is_timeout()
                    && !error.is_builder()
                    && (error.is_connect() || error.is_request() || error.is_body())
            }
        };
        if !retry || attempt >= 2 {
            break result.map_err(|error| {
                if error.is_timeout() {
                    Error::Timeout(if error.is_connect() {
                        "连接模型服务超时，本轮未完成".into()
                    } else {
                        "模型服务未在等待期限内返回响应，本轮未完成，未自动重发".into()
                    })
                } else {
                    error.into()
                }
            })?;
        }
        let response = result.as_ref().ok();
        let Some(delay) = retry_delay(
            response.map(|response| response.status().as_u16()),
            response
                .and_then(|response| response.headers().get("retry-after"))
                .and_then(|value| value.to_str().ok()),
            attempt,
            time::OffsetDateTime::now_utc(),
        ) else {
            break result?;
        };
        attempt += 1;
        emit(StreamEvent::Phase("retrying"))?;
        let delay =
            if response.is_some_and(|response| response.headers().contains_key("retry-after")) {
                delay
            } else {
                let fraction = uuid::Uuid::new_v4().as_bytes()[0] as f64 / 255.0;
                delay.mul_f64(0.75 + fraction * 0.25)
            };
        tokio::select! { _ = cancel.cancelled() => return Err(Error::Cancelled), _ = tokio::time::sleep(delay) => {} }
    };
    if !response.status().is_success() {
        let status = response.status().as_u16();
        if status == 408 {
            return Err(Error::Timeout(
                "模型服务等待数据超时，本轮未完成，未自动重发".into(),
            ));
        }
        let cooldown = retry_after_duration(
            response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok()),
            time::OffsetDateTime::now_utc(),
        )
        .map(|duration| {
            format!(
                "；服务端建议至少等待 {} 秒",
                duration
                    .as_secs()
                    .saturating_add(u64::from(duration.subsec_nanos() != 0))
            )
        })
        .unwrap_or_default();
        let message = match status {
            401 | 403 => "模型服务拒绝鉴权，请检查 API Key 和访问权限",
            429 => "模型服务限流",
            404 => "模型或 API 地址不存在，请检查模型配置",
            _ => "模型服务返回错误",
        };
        let detail = read_error_detail(response, cancel).await?;
        return Err(Error::Http(if detail.is_empty() {
            format!("{message}（HTTP {status}）{cooldown}")
        } else {
            format!("{message}（HTTP {status}）：{detail}{cooldown}")
        }));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let mut body_trace = if proxied {
        None
    } else {
        super::trace::BodyTrace::from_upstream()
    };
    emit(StreamEvent::Phase("receiving"))?;
    if !content_type.contains("event-stream") && !content_type.contains("ndjson") {
        let raw = read_json_with_trace(response, cancel, body_trace.as_mut()).await?;
        if let Some(error) = model_output_error(&raw) {
            return Err(error);
        }
        let mut result = parse_response(config.protocol, &raw)?;
        for c in &mut result.tool_calls {
            if let Some(name) = names.get(&c.name) {
                c.name = name.clone();
            }
        }
        validate(&result)?;
        output.accepted();
        if result.reasoning.is_some() {
            emit(StreamEvent::Phase("reasoning"))?;
        }
        if !result.tool_calls.is_empty() {
            emit(StreamEvent::Phase("preparingTool"))?;
        }
        if !result.text.is_empty() {
            emit(StreamEvent::Phase("responding"))?;
            emit(StreamEvent::Text(&result.text))?;
        }
        return Ok(result);
    }
    let mut stream = response.bytes_stream();
    let mut pending = Vec::new();
    let mut decoder = Decoder::new(config.protocol);
    let mut upstream_sequence = 0;
    let mut phase = "receiving";
    let content_idle = tokio::time::sleep(idle);
    tokio::pin!(content_idle);
    'frames: loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            _ = &mut content_idle => {
                if decoder.completed { break; }
                return Err(Error::Timeout("模型连接仍在，但没有继续生成内容。".into()));
            }
            chunk = stream.next() => chunk,
        };
        let Some(chunk) = chunk else { break };
        if decoder.completed && chunk.as_ref().is_err_and(reqwest::Error::is_timeout) {
            break;
        }
        let chunk = chunk.map_err(|error| {
            if error.is_timeout() {
                Error::Timeout("模型响应流长时间未继续返回数据，本轮未完成".into())
            } else {
                error.into()
            }
        })?;
        if let Some(trace) = &mut body_trace {
            trace.received(chunk.len());
        }
        pending.extend_from_slice(&chunk);
        if pending.len() > 4 * 1024 * 1024 {
            return Err(Error::ModelProtocol("stream frame exceeds limit".into()));
        }
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8(pending.drain(..=end).collect())
                .map_err(|_| Error::ModelProtocol("invalid UTF-8 stream".into()))?;
            let line = line.trim();
            let data = if content_type.contains("ndjson") {
                line
            } else if let Some(s) = line.strip_prefix("data:") {
                s.trim()
            } else {
                continue;
            };
            if data == "[DONE]" && decoder.completed {
                pending.clear();
                break 'frames;
            }
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let raw: Value = serde_json::from_str(data)
                .map_err(|error| Error::ModelFormat(error.to_string()))?;
            if proxied && raw["type"] == "host.upstream.progress" {
                if let Some(sequence) = raw["sequence"].as_u64()
                    && sequence > upstream_sequence
                    && raw["bytes"].as_u64().is_some_and(|bytes| bytes > 0)
                {
                    upstream_sequence = sequence;
                    content_idle
                        .as_mut()
                        .reset(tokio::time::Instant::now() + idle);
                }
                continue;
            }
            if advances_generation(config.protocol, &raw) {
                content_idle
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle);
            }
            let stage = frame_phase(config.protocol, &raw);
            let delta = decoder.push(raw)?;
            // 同一帧可能同时携带推理及正文，避免为每个片段往返切换、重复写库。
            if let Some(next) = stage
                && phase != next
                && (delta.is_none() || phase != "responding")
            {
                phase = next;
                emit(StreamEvent::Phase(next))?;
            }
            if let Some(delta) = delta {
                if phase != "responding" {
                    phase = "responding";
                    emit(StreamEvent::Phase(phase))?;
                }
                emit(StreamEvent::Text(&delta))?;
            }
            if decoder.completed
                && matches!(
                    config.protocol,
                    ModelProtocol::AnthropicMessages
                        | ModelProtocol::OpenaiResponses
                        | ModelProtocol::OllamaChat
                )
            {
                pending.clear();
                break 'frames;
            }
        }
    }
    if let Some(trace) = &mut body_trace {
        trace.finish("received");
    }
    if !pending.iter().all(u8::is_ascii_whitespace) {
        return Err(Error::ModelProtocol("truncated stream frame".into()));
    }
    let mut result = decoder.finish()?;
    output.accepted();
    for c in &mut result.tool_calls {
        if let Some(name) = names.get(&c.name) {
            c.name = name.clone();
        }
    }
    Ok(result)
}

fn model_http_client(idle: Duration) -> Result<reqwest::Client> {
    use std::sync::Mutex;
    static CLIENTS: OnceLock<Mutex<BTreeMap<Duration, reqwest::Client>>> = OnceLock::new();
    let mut clients = CLIENTS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap();
    if let Some(client) = clients.get(&idle) {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(idle.min(Duration::from_secs(30)))
        .read_timeout(idle)
        .build()?;
    // Keep the common configured timeouts pooled across turns without growing with edits.
    if clients.len() < 16 {
        clients.insert(idle, client.clone());
    }
    Ok(client)
}

fn frame_phase(protocol: ModelProtocol, frame: &Value) -> Option<&'static str> {
    let (reasoning, tool) = match protocol {
        ModelProtocol::AnthropicMessages => {
            let kind = frame["delta"]["type"]
                .as_str()
                .or_else(|| frame["content_block"]["type"].as_str())?;
            (
                matches!(kind, "thinking" | "redacted_thinking" | "thinking_delta"),
                matches!(kind, "tool_use" | "input_json_delta"),
            )
        }
        ModelProtocol::OpenaiChat => {
            let delta = &frame["choices"][0]["delta"];
            (
                ["reasoning_content", "reasoning"]
                    .iter()
                    .any(|key| delta[*key].as_str().is_some_and(|text| !text.is_empty())),
                delta["tool_calls"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty()),
            )
        }
        ModelProtocol::OpenaiResponses => {
            let kind = frame["type"].as_str()?;
            (
                kind.starts_with("response.reasoning") || frame["item"]["type"] == "reasoning",
                kind.starts_with("response.function_call_arguments.")
                    || frame["item"]["type"] == "function_call",
            )
        }
        ModelProtocol::Gemini => {
            let parts = frame["candidates"][0]["content"]["parts"].as_array()?;
            (
                parts.iter().any(|part| part["thought"] == true),
                parts.iter().any(|part| part["functionCall"].is_object()),
            )
        }
        ModelProtocol::OllamaChat => (
            frame["message"]["thinking"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            frame["message"]["tool_calls"]
                .as_array()
                .is_some_and(|v| !v.is_empty()),
        ),
    };
    if tool {
        Some("preparingTool")
    } else {
        reasoning.then_some("reasoning")
    }
}

fn advances_generation(protocol: ModelProtocol, frame: &Value) -> bool {
    match protocol {
        ModelProtocol::AnthropicMessages => matches!(
            frame["type"].as_str(),
            Some(
                "content_block_start"
                    | "content_block_delta"
                    | "content_block_stop"
                    | "message_delta"
                    | "message_stop"
            )
        ),
        ModelProtocol::OpenaiResponses => frame["type"].as_str().is_some_and(|kind| {
            kind.ends_with(".delta")
                || kind.starts_with("response.output_item.")
                || matches!(kind, "response.completed" | "response.incomplete")
        }),
        ModelProtocol::OpenaiChat => frame["choices"].as_array().is_some_and(|choices| {
            choices.iter().any(|choice| {
                choice["finish_reason"].is_string()
                    || ["content", "reasoning", "reasoning_content", "tool_calls"]
                        .iter()
                        .any(|field| !choice["delta"][field].is_null())
            })
        }),
        ModelProtocol::Gemini => frame["candidates"].as_array().is_some_and(|candidates| {
            candidates.iter().any(|candidate| {
                candidate["finishReason"].is_string()
                    || candidate["content"]["parts"]
                        .as_array()
                        .is_some_and(|parts| !parts.is_empty())
            })
        }),
        ModelProtocol::OllamaChat => {
            frame["done"] == true
                || ["content", "thinking", "tool_calls"]
                    .iter()
                    .any(|field| !frame["message"][field].is_null())
        }
    }
}

fn retry_delay(
    status: Option<u16>,
    retry_after: Option<&str>,
    attempt: u32,
    now: time::OffsetDateTime,
) -> Option<Duration> {
    let instructed = retry_after_duration(retry_after, now);
    let delay = instructed.unwrap_or_else(|| {
        if status == Some(429) {
            Duration::from_secs(5 * (1 << attempt.min(2)))
        } else {
            Duration::from_millis(500 * (1 << attempt.min(2)))
        }
    });
    // 更长的服务端冷却期直接交给用户；不能缩短等待时间继续撞限流。
    (delay <= Duration::from_secs(60)).then_some(delay)
}

fn retry_after_duration(retry_after: Option<&str>, now: time::OffsetDateTime) -> Option<Duration> {
    retry_after.and_then(|value| {
        let value = value.trim();
        if let Ok(seconds) = value.parse::<u64>() {
            return Some(Duration::from_secs(seconds));
        }
        let format = time::format_description::parse_borrowed::<2>(
            "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT",
        )
        .ok()?;
        let deadline = time::PrimitiveDateTime::parse(value, &format)
            .ok()?
            .assume_utc();
        Some(Duration::try_from(deadline - now).unwrap_or_default())
    })
}

async fn read_error_detail(
    response: reqwest::Response,
    cancel: &CancellationToken,
) -> Result<String> {
    const LIMIT: usize = 64 * 1024;
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while bytes.len() < LIMIT {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            chunk = stream.next() => chunk,
        };
        let Some(Ok(chunk)) = chunk else { break };
        let remaining = LIMIT - bytes.len();
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
    }
    if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
        && let Some(error) = model_output_error(&value)
    {
        return Err(error);
    }
    Ok(summarize_error_body(&bytes))
}

fn summarize_error_body(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes);
    let parsed = serde_json::from_slice::<Value>(bytes).ok();
    let message = parsed
        .as_ref()
        .and_then(|value| {
            ["/error/message", "/message", "/detail", "/error"]
                .iter()
                .find_map(|pointer| value.pointer(pointer).and_then(Value::as_str))
        })
        .unwrap_or(raw.as_ref());
    let param = parsed
        .as_ref()
        .and_then(|value| value.pointer("/error/param"))
        .and_then(Value::as_str)
        .filter(|param| {
            matches!(
                *param,
                "max_tokens"
                    | "max_output_tokens"
                    | "max_completion_tokens"
                    | "maxOutputTokens"
                    | "num_predict"
            )
        })
        .unwrap_or_default();
    format!("{param} {message}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(800)
        .collect()
}
pub(crate) async fn read_json(
    response: reqwest::Response,
    cancel: &CancellationToken,
) -> Result<Value> {
    read_json_with_trace(response, cancel, None).await
}

async fn read_json_with_trace(
    response: reqwest::Response,
    cancel: &CancellationToken,
    mut body_trace: Option<&mut super::trace::BodyTrace>,
) -> Result<Value> {
    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    loop {
        let next = tokio::select! {_ = cancel.cancelled()=>return Err(Error::Cancelled),next=stream.next()=>next};
        let Some(chunk) = next else { break };
        let chunk = chunk?;
        if let Some(trace) = &mut body_trace {
            trace.received(chunk.len());
        }
        if buffer.len() + chunk.len() > 8 * 1024 * 1024 {
            return Err(Error::Http("response exceeds size limit".into()));
        }
        buffer.extend_from_slice(&chunk);
    }
    if let Some(trace) = &mut body_trace {
        trace.finish("received");
    }
    serde_json::from_slice(&buffer).map_err(|error| Error::ModelFormat(error.to_string()))
}

/// Gemini 与 Ollama 的 tool 参数可能是对象，也可能是已序列化的 JSON 字符串，
/// 这里统一成 JSON 文本。
fn arguments_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// 接受 JSON 对象本身，或包一层字符串的形态。
fn parse_arguments(text: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|error| Error::ModelFormat(error.to_string()))?;
    match value {
        Value::String(inner) if !inner.trim().is_empty() => {
            serde_json::from_str(&inner).map_err(|error| Error::ModelFormat(error.to_string()))
        }
        other => Ok(other),
    }
}

/// 内部工具名 → 发给提供方的名字：内部名前 40 个可读字符加内部名哈希的前 8 位。
///
/// 工具目录与调用记录存内部名；请求里的工具、历史里的调用名和回包都用 wire 名。
pub(crate) fn wire_name(name: &str) -> String {
    let readable = name
        .chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    format!("{}_{}", readable, &super::types::hash(&json!(name))[..8])
}

pub use crate::model::output_truncated;

pub fn validate(r: &ModelResponse) -> Result<()> {
    let truncated = output_truncated(r.finish_reason.as_deref());
    if truncated && r.text.trim().is_empty() && r.tool_calls.is_empty() {
        return Err(Error::OutputBudget {
            input_tokens: r.usage.input_tokens.unwrap_or(0),
            output_tokens: r.usage.output_tokens.unwrap_or(0),
        });
    }
    if !r.tool_calls.is_empty() {
        crate::model::check_tool_completion(r.finish_reason.as_deref())?;
    }
    if !truncated
        && !matches!(
            r.finish_reason.as_deref(),
            Some("stop" | "completed" | "end_turn" | "tool_use" | "tool_calls" | "STOP")
        )
    {
        return Err(Error::ModelProtocol(
            "response interrupted, refused, or missing completion marker".into(),
        ));
    }
    if r.text.trim().is_empty() && r.tool_calls.is_empty() {
        return Err(Error::ModelProtocol(if r.reasoning.is_some() {
            "模型只返回了思考内容，没有可见回复".into()
        } else {
            "empty model response".into()
        }));
    }
    let mut ids = std::collections::HashSet::new();
    for c in &r.tool_calls {
        let reason = if c.id.is_empty() {
            Some("tool call has no id")
        } else if c.name.is_empty() {
            Some("tool call has no name")
        } else if !c.arguments.is_object() {
            Some("tool call arguments are not an object")
        } else if !ids.insert(&c.id) {
            Some("duplicate tool call id")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(Error::ModelProtocol(reason.into()));
        }
    }
    Ok(())
}

/// 正在拼装的独立推理块（Anthropic 内容块、Responses 输出项）。
///
/// `block` 保留提供方起始帧的原样载荷，拼装时只补文本与签名；私有键
/// （如 `redacted_thinking` 的 `data`）原样回传。
struct ReasoningBlock {
    block: Value,
    text: String,
    signature: String,
}

impl ReasoningBlock {
    fn new(block: Value) -> Self {
        Self {
            text: block["thinking"].as_str().unwrap_or_default().into(),
            signature: block["signature"].as_str().unwrap_or_default().into(),
            block,
        }
    }

    /// 提供方跳过起始帧、直接送增量帧时的占位块。
    fn orphan() -> Self {
        Self::new(json!({"type":"thinking","thinking":""}))
    }
}

/// 推理载荷的收集状态。
///
/// 收集形态取决于各协议把签名放在哪里：Anthropic 与 Responses 有独立的块，
/// Gemini 的签名附着在 part 上，另外两个协议只有可读文本。
enum Pending {
    /// 按块下标索引。不同下标的帧会交错到达，`BTreeMap` 按提供方的块顺序还原。
    Blocks(BTreeMap<usize, ReasoningBlock>),
    /// 签名按 `functionCall` 在轮内的序号索引 —— 运行时会重写 call id，
    /// 而 part 顺序稳定。`thought` part 的文本单独累计。
    Gemini {
        text: String,
        signatures: BTreeMap<usize, String>,
    },
    /// 只有可读文本，不需要回传。
    Text(String),
    Chat(BTreeMap<String, String>),
}

impl Pending {
    fn for_protocol(protocol: ModelProtocol) -> Self {
        match protocol {
            ModelProtocol::AnthropicMessages | ModelProtocol::OpenaiResponses => {
                Self::Blocks(BTreeMap::new())
            }
            ModelProtocol::Gemini => Self::Gemini {
                text: String::new(),
                signatures: BTreeMap::new(),
            },
            ModelProtocol::OpenaiChat => Self::Chat(BTreeMap::new()),
            ModelProtocol::OllamaChat => Self::Text(String::new()),
        }
    }

    /// 已收集内容的字节数，用于流式响应上限。
    fn len(&self) -> usize {
        match self {
            Self::Blocks(blocks) => blocks
                .values()
                .map(|r| r.text.len() + r.signature.len())
                .sum(),
            Self::Gemini { text, signatures } => {
                text.len() + signatures.values().map(String::len).sum::<usize>()
            }
            Self::Text(text) => text.len(),
            Self::Chat(fields) => fields.values().map(String::len).sum(),
        }
    }

    /// 组装成回传载荷。没有收集到任何内容时返回 `None`。
    fn into_reasoning(self, protocol: ModelProtocol) -> Option<Reasoning> {
        let mut display = String::new();
        let mut blocks = Vec::new();
        match self {
            Self::Blocks(collected) => {
                for (_, r) in collected {
                    display.push_str(&r.text);
                    // Responses 的 reasoning 项本身就是完整载荷，原样回传。
                    if protocol != ModelProtocol::AnthropicMessages {
                        blocks.push(r.block);
                        continue;
                    }
                    let mut block = r.block;
                    if block["type"] == "thinking"
                        && let Some(map) = block.as_object_mut()
                    {
                        map.insert("thinking".into(), json!(r.text));
                        if !r.signature.is_empty() {
                            map.insert("signature".into(), json!(r.signature));
                        }
                    }
                    // `redacted_thinking` 只有 `data`，原样回传。
                    blocks.push(block);
                }
            }
            Self::Gemini { text, signatures } => {
                display = text;
                blocks = signatures
                    .into_iter()
                    .map(|(call_index, signature)| {
                        json!({"callIndex": call_index, "signature": signature})
                    })
                    .collect();
            }
            Self::Text(text) => display = text,
            Self::Chat(fields) => {
                display = fields
                    .get("reasoning_content")
                    .or_else(|| fields.get("reasoning"))
                    .cloned()
                    .unwrap_or_default();
                if !fields.is_empty() {
                    blocks.push(json!(fields));
                }
            }
        }
        (!blocks.is_empty() || !display.is_empty()).then_some(Reasoning {
            protocol,
            blocks,
            text: display,
        })
    }
}

pub struct Decoder {
    protocol: ModelProtocol,
    text: String,
    calls: BTreeMap<usize, (String, String, String)>,
    pending: Pending,
    reason: Option<String>,
    usage: Usage,
    completed: bool,
    final_response: Option<ModelResponse>,
}

impl Decoder {
    pub fn new(protocol: ModelProtocol) -> Self {
        Self {
            protocol,
            text: String::new(),
            calls: BTreeMap::new(),
            pending: Pending::for_protocol(protocol),
            reason: None,
            usage: Usage::default(),
            completed: false,
            final_response: None,
        }
    }

    /// 独立块表。当前协议不是块形态时返回 `None`。
    fn blocks(&mut self) -> Option<&mut BTreeMap<usize, ReasoningBlock>> {
        match &mut self.pending {
            Pending::Blocks(blocks) => Some(blocks),
            _ => None,
        }
    }

    /// 追加仅供展示的推理文本。
    fn push_reasoning_text(&mut self, text: &str) {
        match &mut self.pending {
            Pending::Text(display) => display.push_str(text),
            Pending::Gemini { text: display, .. } => display.push_str(text),
            Pending::Blocks(_) => {}
            Pending::Chat(_) => {}
        }
    }

    pub fn push(&mut self, v: Value) -> Result<Option<String>> {
        if let Some(error) = model_output_error(&v) {
            return Err(error);
        }
        if v["error"]["code"] == "upstream_idle_timeout" {
            return Err(Error::Timeout(
                "模型响应流长时间未继续返回数据，本轮未完成，未自动重发".into(),
            ));
        }
        if !v["error"].is_null() || v["type"] == "error" {
            return Err(Error::ModelProtocol("provider stream error".into()));
        }
        let mut delta = String::new();
        match self.protocol {
            ModelProtocol::OpenaiResponses => match v["type"].as_str().unwrap_or("") {
                "response.output_text.delta" => delta = v["delta"].as_str().unwrap_or("").into(),
                "response.completed" | "response.incomplete" => {
                    self.final_response = Some(parse_response(self.protocol, &v["response"])?);
                    self.completed = true;
                }
                "response.failed" | "response.refusal.delta" => {
                    return Err(Error::ModelProtocol("response did not complete".into()));
                }
                _ => {}
            },
            ModelProtocol::OpenaiChat => {
                let c = &v["choices"][0];
                delta = c["delta"]["content"].as_str().unwrap_or("").into();
                if let Pending::Chat(fields) = &mut self.pending {
                    for field in ["reasoning_content", "reasoning"] {
                        if let Some(thinking) = c["delta"][field].as_str() {
                            fields.entry(field.into()).or_default().push_str(thinking);
                        }
                    }
                }
                if !c["delta"]["refusal"].is_null() {
                    return Err(Error::ModelProtocol("model refused".into()));
                }
                for call in c["delta"]["tool_calls"].as_array().into_iter().flatten() {
                    let slot = self
                        .calls
                        .entry(call["index"].as_u64().unwrap_or(0) as usize)
                        .or_default();
                    if let Some(s) = call["id"].as_str() {
                        slot.0 = s.into();
                    }
                    if let Some(s) = call["function"]["name"].as_str() {
                        slot.1.push_str(s);
                    }
                    if let Some(s) = call["function"]["arguments"].as_str() {
                        slot.2.push_str(s);
                    }
                }
                if let Some(s) = c["finish_reason"].as_str() {
                    self.reason = Some(s.into());
                    self.completed = true;
                }
                if v.get("usage").is_some() {
                    self.usage.merge(usage_from_openai_chat(&v["usage"]));
                }
            }
            ModelProtocol::AnthropicMessages => match v["type"].as_str().unwrap_or("") {
                "message_start" => {
                    self.usage
                        .merge(usage_from_anthropic(&v["message"]["usage"]));
                }
                // 按块类型分派：用 `if ... type == "tool_use"` 守卫会吞掉思考块的起始帧。
                "content_block_start" => {
                    let index = v["index"].as_u64().unwrap_or(0) as usize;
                    let b = &v["content_block"];
                    match b["type"].as_str().unwrap_or("") {
                        "text" => delta = b["text"].as_str().unwrap_or_default().into(),
                        "tool_use" => {
                            self.calls.insert(
                                index,
                                (
                                    b["id"].as_str().unwrap_or("").into(),
                                    b["name"].as_str().unwrap_or("").into(),
                                    b["input"]
                                        .as_object()
                                        .filter(|map| !map.is_empty())
                                        .map(|_| b["input"].to_string())
                                        .unwrap_or_default(),
                                ),
                            );
                        }
                        // `redacted_thinking` 同样要回传，且只带 `data`。
                        "thinking" | "redacted_thinking" => {
                            if let Some(blocks) = self.blocks() {
                                blocks.insert(index, ReasoningBlock::new(b.clone()));
                            }
                        }
                        _ => {}
                    }
                }
                "content_block_delta" => {
                    let index = v["index"].as_u64().unwrap_or(0) as usize;
                    // 提供方可能不带 `delta.type`，此分支兜底。
                    match v["delta"]["type"].as_str().unwrap_or("") {
                        // 推理分支不写 `delta`，不会流进 assistant.delta。
                        "thinking_delta" => {
                            if let (Some(text), Some(blocks)) =
                                (v["delta"]["thinking"].as_str(), self.blocks())
                            {
                                blocks
                                    .entry(index)
                                    .or_insert_with(ReasoningBlock::orphan)
                                    .text
                                    .push_str(text);
                            }
                        }
                        "signature_delta" => {
                            if let (Some(signature), Some(blocks)) =
                                (v["delta"]["signature"].as_str(), self.blocks())
                            {
                                blocks
                                    .entry(index)
                                    .or_insert_with(ReasoningBlock::orphan)
                                    .signature
                                    .push_str(signature);
                            }
                        }
                        _ => {
                            delta = v["delta"]["text"].as_str().unwrap_or("").into();
                            if let Some(s) = v["delta"]["partial_json"].as_str() {
                                self.calls.entry(index).or_default().2.push_str(s);
                            }
                        }
                    }
                }
                "message_delta" => {
                    self.reason = v["delta"]["stop_reason"].as_str().map(str::to_owned);
                    self.usage.merge(usage_from_anthropic(&v["usage"]));
                }
                "message_stop" => self.completed = true,
                _ => {}
            },
            ModelProtocol::Gemini => {
                let c = &v["candidates"][0];
                for p in c["content"]["parts"].as_array().into_iter().flatten() {
                    // 思考文本不进正文，只保留协议所需载荷。
                    if p["thought"] == true {
                        if let (Some(s), Pending::Gemini { text, .. }) =
                            (p["text"].as_str(), &mut self.pending)
                        {
                            text.push_str(s);
                        }
                        continue;
                    }
                    if let Some(s) = p["text"].as_str() {
                        delta.push_str(s);
                    }
                    if let Some(f) = p.get("functionCall") {
                        // 签名按 functionCall 序号索引：并行调用时只有第一个
                        // part 带签名，回传时必须附回同一个 part。
                        let call_index = self.calls.len();
                        if let (Some(signature), Pending::Gemini { signatures, .. }) = (
                            p["thoughtSignature"]
                                .as_str()
                                .or_else(|| p["thought_signature"].as_str()),
                            &mut self.pending,
                        ) {
                            signatures.insert(call_index, signature.into());
                        }
                        self.calls.insert(
                            call_index,
                            (
                                uuid::Uuid::new_v4().to_string(),
                                f["name"].as_str().unwrap_or("").into(),
                                arguments_text(&f["args"]),
                            ),
                        );
                    }
                }
                if let Some(s) = c["finishReason"].as_str() {
                    self.reason = Some(s.into());
                    self.completed = true;
                }
                if v.get("usageMetadata").is_some() {
                    self.usage.merge(usage_from_gemini(&v["usageMetadata"]));
                }
            }
            ModelProtocol::OllamaChat => {
                delta = v["message"]["content"].as_str().unwrap_or("").into();
                // Ollama 不要求回传思考内容。
                if let Some(thinking) = v["message"]["thinking"].as_str() {
                    self.push_reasoning_text(thinking);
                }
                for c in v["message"]["tool_calls"].as_array().into_iter().flatten() {
                    self.calls.insert(
                        self.calls.len(),
                        (
                            uuid::Uuid::new_v4().to_string(),
                            c["function"]["name"].as_str().unwrap_or("").into(),
                            c["function"]["arguments"].to_string(),
                        ),
                    );
                }
                if v["done"] == true {
                    self.completed = true;
                    self.reason = Some(v["done_reason"].as_str().unwrap_or("stop").into());
                    self.usage.merge(usage_from_ollama(&v));
                }
            }
        }
        self.text.push_str(&delta);
        if self.text.len() > 2 * 1024 * 1024
            || self.calls.values().map(|c| c.2.len()).sum::<usize>() > 4 * 1024 * 1024
            || self.pending.len() > 4 * 1024 * 1024
        {
            return Err(Error::ModelProtocol("response exceeds limit".into()));
        }
        Ok((!delta.is_empty()).then_some(delta))
    }
    pub fn finish(self) -> Result<ModelResponse> {
        if !self.completed {
            return Err(Error::ModelProtocol(
                "stream ended without completion".into(),
            ));
        }
        let result = if let Some(r) = self.final_response {
            r
        } else {
            if !self.calls.is_empty() {
                crate::model::check_tool_completion(self.reason.as_deref())?;
            }
            let calls = self
                .calls
                .into_values()
                .map(|(id, name, args)| {
                    Ok(ToolCall {
                        id,
                        name,
                        arguments: parse_arguments(&args)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let reasoning = self.pending.into_reasoning(self.protocol);
            ModelResponse {
                text: self.text,
                tool_calls: calls,
                finish_reason: self.reason,
                usage: self.usage,
                reasoning,
            }
        };
        validate(&result)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tool_mask_tests {
    use super::*;

    #[test]
    fn exhausted_reasoning_stream_distinguishes_empty_and_partial_calls() {
        let mut decoder = Decoder::new(ModelProtocol::AnthropicMessages);
        decoder.push(json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":8192}})).unwrap();
        decoder.push(json!({"type":"message_stop"})).unwrap();
        assert!(matches!(
            decoder.finish(),
            Err(Error::OutputBudget {
                output_tokens: 8192,
                ..
            })
        ));
        let mut decoder = Decoder::new(ModelProtocol::OpenaiChat);
        decoder.push(json!({"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"{"}}]},"finish_reason":"length"}]})).unwrap();
        assert!(matches!(decoder.finish(), Err(Error::ModelProtocol(_))));
        let chat = json!({"choices":[{"message":{"tool_calls":[{"function":{"arguments":"{"}}]},"finish_reason":"length"}]});
        let responses = json!({"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"function_call","arguments":"{"}]});
        for (protocol, raw) in [
            (ModelProtocol::OpenaiChat, chat),
            (ModelProtocol::OpenaiResponses, responses),
        ] {
            assert!(matches!(
                parse_response(protocol, &raw),
                Err(Error::ModelProtocol(_))
            ));
        }
        assert!(output_truncated(Some("MAX_TOKENS")));
    }

    #[test]
    fn streamed_chat_reasoning_keeps_native_field_and_whitespace() {
        let mut decoder = Decoder::new(ModelProtocol::OpenaiChat);
        for delta in [
            json!({"reasoning_content":"\n核对"}),
            json!({"reasoning":"alias"}),
            json!({"reasoning_content":"状态。 \n"}),
        ] {
            decoder.push(json!({"choices":[{"delta":delta}]})).unwrap();
        }
        decoder
            .push(json!({"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]}))
            .unwrap();
        let result = decoder.finish().unwrap();
        let reasoning = result.reasoning.unwrap();
        assert_eq!(reasoning.text, "\n核对状态。 \n");
        assert_eq!(reasoning.blocks[0]["reasoning_content"], "\n核对状态。 \n");
        assert_eq!(reasoning.blocks[0]["reasoning"], "alias");
    }

    #[test]
    fn rate_limit_backoff_respects_seconds_dates_and_long_cooldowns() {
        let now = time::OffsetDateTime::from_unix_timestamp(1_445_412_470).unwrap();
        assert_eq!(
            retry_delay(Some(429), Some("30"), 0, now),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            retry_delay(Some(429), Some("Wed, 21 Oct 2015 07:28:00 GMT"), 0, now),
            Some(Duration::from_secs(10))
        );
        assert_eq!(retry_delay(Some(429), Some("120"), 0, now), None);
        assert_eq!(
            retry_delay(Some(429), Some("garbage"), 0, now),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            retry_delay(Some(429), None, 1, now),
            Some(Duration::from_secs(10))
        );
        assert_eq!(
            retry_delay(Some(503), None, 0, now),
            Some(Duration::from_millis(500))
        );
    }

    #[test]
    fn restricting_calls_keeps_declared_tool_bytes_unchanged() {
        let definitions = json!([
            {"type":"function","name":wire_name("read"),"parameters":{"type":"object"}},
            {"type":"function","name":wire_name("write"),"parameters":{"type":"object"}},
        ]);
        let mut body = json!({"tools":definitions});
        apply_allowed_tools(&mut body, &["read".into()]);
        assert_eq!(body["tools"], definitions);
        assert_eq!(body["tool_choice"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(body["tool_choice"]["tools"][0]["name"], wire_name("read"));
        apply_allowed_tools(&mut body, &[]);
        assert_eq!(body["tool_choice"], "none");
        assert_eq!(body["tools"], definitions);
    }

    #[test]
    fn compatibility_endpoints_do_not_receive_unprobed_mask_fields() {
        let mut config: ModelConfig = serde_json::from_value(json!({"id":"m","name":"m",
            "model":"m","protocol":"openai-responses","baseUrl":"https://api.openai.com/v1"}))
        .unwrap();
        assert!(supports_tool_mask(&config));
        config.base_url = "https://example.com/v1".into();
        assert!(!supports_tool_mask(&config));
        config.protocol = ModelProtocol::OpenaiChat;
        config.base_url = "https://api.openai.com/v1".into();
        assert!(!supports_tool_mask(&config));
    }
    #[test]
    fn auxiliary_tool_choice_uses_each_protocol_shape_without_mutating_schema() {
        for protocol in [
            ModelProtocol::OpenaiChat,
            ModelProtocol::OpenaiResponses,
            ModelProtocol::AnthropicMessages,
            ModelProtocol::Gemini,
            ModelProtocol::OllamaChat,
        ] {
            let definitions = json!([{"name":"original","parameters":{"type":"object"}}]);
            let mut body = json!({"tools":definitions});
            apply_required_tool(&mut body, protocol, "runtime.scope_decision");
            assert_eq!(body["tools"], definitions);
            let name = wire_name("runtime.scope_decision");
            match protocol {
                ModelProtocol::OpenaiChat => {
                    assert_eq!(body["tool_choice"]["function"]["name"], name)
                }
                ModelProtocol::OpenaiResponses => {
                    assert_eq!(body["tool_choice"], json!({"type":"function","name":name}))
                }
                ModelProtocol::Gemini => assert_eq!(
                    body["toolConfig"]["functionCallingConfig"],
                    json!({"mode":"ANY","allowedFunctionNames":[name]})
                ),
                ModelProtocol::AnthropicMessages => assert_eq!(
                    body["tool_choice"],
                    json!({"type":"auto","disable_parallel_tool_use":true})
                ),
                ModelProtocol::OllamaChat => assert!(body.get("tool_choice").is_none()),
            }
        }
    }
    #[test]
    fn response_decision_keeps_optional_fields_without_strict_normalization() {
        let name = wire_name("runtime.scope_decision");
        let schema = json!({"type":"object","properties":{"decision":{"type":"string"},"reason":{"type":"string"}},"required":["decision"],"additionalProperties":false});
        let mut body = json!({"tools":[{"type":"function","name":name,"parameters":schema}]});
        apply_required_tool(
            &mut body,
            ModelProtocol::OpenaiResponses,
            "runtime.scope_decision",
        );
        assert_eq!(body["tools"][0]["strict"], false);
        assert_eq!(body["tools"][0]["parameters"], schema);
    }
}
