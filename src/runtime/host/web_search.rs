//! 服务端搜索仅发送本次公开查询。模型凭据只发往原模型端点的同源接口。
use super::web::{BLOCKED_SEARCH_DOMAIN, blocked_search_host, domains, public_url};
use crate::{
    config::{ModelConfig, ModelProtocol, NativeWebSearch},
    error::{Error, Result},
    model::ProtocolModel,
    runtime::{gateway, policy::WebSearchConfig},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use url::Url;

const OUTPUT_TOKENS: u64 = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Responses,
    DashScope,
    DashScopeGeneration,
    OpenaiChat,
    Messages,
    Gemini,
    Zhipu,
    DeepSeek,
    Ollama,
    Configured,
}

pub(crate) struct SearchRequest {
    pub backend: String,
    endpoint: Url,
    headers: HashMap<String, String>,
    body: Value,
    format: Format,
    pub model: Option<ModelConfig>,
    allowed: Vec<String>,
    blocked: Vec<String>,
    count: usize,
}

impl SearchRequest {
    pub fn estimated_tokens(&self) -> (u64, u64) {
        (
            crate::runtime::context::estimate_tokens(&self.body.to_string()),
            OUTPUT_TOKENS,
        )
    }

    pub async fn send(&self, timeout: Duration, cancel: &CancellationToken) -> Result<Value> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(timeout.min(Duration::from_secs(15)))
            .timeout(timeout)
            .build()?;
        let mut request = client.post(self.endpoint.clone()).json(&self.body);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        let response = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            response = request.send() => response?,
        };
        let status = response.status();
        if !status.is_success() {
            let detail = match status.as_u16() {
                301..=399 => "服务返回重定向",
                400 | 422 => "搜索参数、模型或能力被拒绝",
                401 | 403 => "当前凭据或账户没有搜索权限",
                402 => "账户余额或额度不足",
                404 | 405 | 501 => "该端点未提供此搜索接口",
                429 => "搜索请求触发限流",
                _ => "搜索服务请求失败",
            };
            return Err(Error::Tool(format!(
                "{detail}（HTTP {}）。",
                status.as_u16()
            )));
        }
        gateway::read_json(response, cancel).await
    }

    pub fn model_receipt(
        &self,
        raw: &Value,
        protocol: ModelProtocol,
    ) -> crate::model::ModelResponse {
        use crate::model::{
            usage_from_anthropic, usage_from_gemini, usage_from_openai_chat,
            usage_from_openai_responses,
        };
        let usage = match protocol {
            _ if self.format == Format::DashScopeGeneration => {
                usage_from_openai_responses(&raw["usage"])
            }
            ModelProtocol::OpenaiResponses => usage_from_openai_responses(&raw["usage"]),
            ModelProtocol::OpenaiChat => usage_from_openai_chat(&raw["usage"]),
            ModelProtocol::AnthropicMessages => usage_from_anthropic(&raw["usage"]),
            ModelProtocol::Gemini => usage_from_gemini(&raw["usageMetadata"]),
            ModelProtocol::OllamaChat => unreachable!("Ollama search is a separate REST service"),
        };
        crate::model::ModelResponse {
            text: String::new(),
            tool_calls: vec![],
            finish_reason: None,
            usage,
            reasoning: None,
        }
    }

    pub fn normalize(&self, raw: Value) -> Result<Value> {
        if self.format == Format::Configured && raw["available"] == false {
            let mut raw = raw;
            if raw["retryable"].is_null() {
                raw["retryable"] = json!(false);
            }
            return Ok(raw);
        }
        let mut rows = match self.format {
            Format::Responses | Format::DashScope => {
                response_sources(&raw, self.format == Format::DashScope)?
            }
            Format::DashScopeGeneration => array_at(&raw, "/output/search_info/search_results")?
                .iter()
                .collect(),
            Format::OpenaiChat => {
                let citations = array_at(&raw, "/choices/0/message/annotations")?;
                citations
                    .iter()
                    .map(|row| row.get("url_citation").unwrap_or(row))
                    .collect()
            }
            Format::Messages => messages_sources(&raw)?,
            Format::Gemini => array_at(&raw, "/candidates/0/groundingMetadata/groundingChunks")?
                .iter()
                .filter_map(|chunk| chunk.get("web"))
                .collect(),
            Format::Zhipu => array_at(&raw, "/search_result")?.iter().collect(),
            Format::DeepSeek | Format::Ollama | Format::Configured => {
                array_at(&raw, "/results")?.iter().collect()
            }
        };
        let original = rows.len();
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        for row in rows.drain(..) {
            let Some(link) = text_field(row, &["url", "link", "uri"]) else {
                continue;
            };
            let Ok(url) = public_url(link.trim()) else {
                continue;
            };
            let host = url.host_str().unwrap_or("").trim_end_matches('.');
            let matches = |domain: &String| host == domain || host.ends_with(&format!(".{domain}"));
            if (!self.allowed.is_empty() && !self.allowed.iter().any(matches))
                || self.blocked.iter().any(matches)
                || !seen.insert(url.as_str().to_owned())
            {
                continue;
            }
            items.push(json!({
                "url":url.as_str(),"title":text_field(row,&["title"]).unwrap_or(host),
                "excerpt":text_field(row,&["summary","snippet","excerpt","cited_text","content","text"]).unwrap_or(""),
                "publishedAt":text_field(row,&["publish_date","publishedDate","publishedAt","date"])
            }));
        }
        let filtered = original != items.len();
        items.truncate(self.count);
        let complete = !(filtered && items.is_empty());
        Ok(
            json!({"backend":self.backend,"operation":"search","searchExecuted":true,"searchVerified":true,
            "untrusted":true,"authority":"externalReferenceOnly","verified":false,"complete":complete,
            "found":complete.then_some(!items.is_empty()),"items":items,"providerSummary":"","sourceCount":seen.len(),
            "independenceVerified":false,"scopeFiltered":filtered,"warnings":[],
            "retrievedAt":time::OffsetDateTime::now_utc().unix_timestamp()}),
        )
    }
}

fn text_field<'a>(row: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| row[*name].as_str().filter(|text| !text.trim().is_empty()))
}

fn array_at<'a>(value: &'a Value, pointer: &str) -> Result<&'a [Value]> {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| Error::Tool("厂商响应缺少可验证的搜索结果。".into()))
}

fn messages_sources(value: &Value) -> Result<Vec<&Value>> {
    let mut sources = Vec::new();
    let mut received = false;
    let mut failure = None;
    for block in array_at(value, "/content")? {
        if block["type"] != "web_search_tool_result" {
            continue;
        }
        if let Some(rows) = block["content"].as_array() {
            received = true;
            sources.extend(rows.iter().filter(|row| row["type"] == "web_search_result"));
        } else {
            failure = Some(match block["content"]["error_code"].as_str() {
                Some("too_many_requests" | "rate_limit_exceeded") => "厂商搜索已限流。",
                Some("max_uses_exceeded") => "本次厂商搜索达到调用次数上限。",
                Some("query_too_long") => "查询超过厂商搜索的长度上限。",
                Some("unavailable") => "厂商搜索当前不可用。",
                _ => "厂商返回搜索工具错误。",
            });
        }
    }
    if !received {
        return Err(Error::Tool(
            failure.unwrap_or("厂商未返回实际搜索回执。").into(),
        ));
    }
    Ok(sources)
}

fn response_sources(value: &Value, dashscope: bool) -> Result<Vec<&Value>> {
    let output = array_at(value, "/output")?;
    let mut sources = Vec::new();
    let mut completed = false;
    let mut explicit_results = false;
    for block in output {
        match block["type"].as_str() {
            Some("web_search_call")
                if block["status"] == "completed" || dashscope && block["status"].is_null() =>
            {
                completed = true;
                for pointer in ["/action/sources", "/action/results", "/results"] {
                    if let Some(rows) = block.pointer(pointer).and_then(Value::as_array) {
                        explicit_results = true;
                        sources.extend(rows);
                    }
                }
            }
            Some("message") => {
                if let Some(parts) = block["content"].as_array() {
                    for part in parts {
                        if let Some(annotations) = part["annotations"].as_array() {
                            sources.extend(
                                annotations
                                    .iter()
                                    .filter(|item| item["type"] == "url_citation")
                                    .map(|item| item.get("url_citation").unwrap_or(item)),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if !completed || !explicit_results && sources.is_empty() {
        return Err(Error::Tool("厂商未返回实际搜索回执或可核对的来源。".into()));
    }
    Ok(sources)
}

fn safe_endpoint(text: &str) -> Result<Url> {
    let url = Url::parse(text).map_err(|_| Error::Config("搜索接口地址无效。".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Config(
            "搜索接口需要有效的 HTTP(S) 地址；鉴权通过请求头发送。".into(),
        ));
    }
    if url.host_str().is_some_and(blocked_search_host) {
        return Err(Error::Config("配置的搜索服务已被禁用。".into()));
    }
    Ok(url)
}

fn provider_format(model: &ModelConfig, base: &Url) -> Option<(&'static str, Format)> {
    if let Some(explicit) = model.options.native_web_search {
        return match explicit {
            NativeWebSearch::Disabled => None,
            NativeWebSearch::OpenaiResponses => Some(("compatibleResponses", Format::Responses)),
            NativeWebSearch::OpenaiChat => Some(("compatibleChatSearch", Format::OpenaiChat)),
            NativeWebSearch::AnthropicMessages => Some(("compatibleMessages", Format::Messages)),
            NativeWebSearch::Gemini => Some(("compatibleGemini", Format::Gemini)),
        };
    }
    let host = base.host_str()?.trim_end_matches('.');
    if base.scheme() != "https" {
        return None;
    }
    match host {
        "open.bigmodel.cn" | "api.z.ai" if model.protocol == ModelProtocol::AnthropicMessages => {
            Some(("zhipu", Format::Messages))
        }
        "open.bigmodel.cn" | "api.z.ai" => Some(("zhipu", Format::Zhipu)),
        "api.deepseek.com" => Some(("deepseek", Format::DeepSeek)),
        "api.openai.com"
            if model.protocol == ModelProtocol::OpenaiChat && model.model == "gpt-5-search-api" =>
        {
            Some(("openai", Format::OpenaiChat))
        }
        "api.openai.com"
            if matches!(
                model.protocol,
                ModelProtocol::OpenaiResponses | ModelProtocol::OpenaiChat
            ) =>
        {
            Some(("openai", Format::Responses))
        }
        "api.anthropic.com" if model.protocol == ModelProtocol::AnthropicMessages => {
            Some(("anthropic", Format::Messages))
        }
        "generativelanguage.googleapis.com" if model.protocol == ModelProtocol::Gemini => {
            Some(("google", Format::Gemini))
        }
        "ollama.com" => Some(("ollama", Format::Ollama)),
        _ if ([
            "dashscope.aliyuncs.com",
            "dashscope-intl.aliyuncs.com",
            "dashscope-us.aliyuncs.com",
        ]
        .contains(&host)
            || host.ends_with(".maas.aliyuncs.com"))
            && (base
                .path()
                .trim_end_matches('/')
                .ends_with("/compatible-mode/v1")
                || model.protocol == ModelProtocol::OpenaiResponses) =>
        {
            let legacy = ["qwen-plus", "qwen-max", "qwen-flash"]
                .iter()
                .any(|prefix| {
                    model.model == *prefix
                        || model
                            .model
                            .strip_prefix(prefix)
                            .is_some_and(|suffix| suffix.starts_with('-'))
                });
            Some((
                "dashscope",
                if legacy && model.protocol == ModelProtocol::OpenaiChat {
                    Format::DashScopeGeneration
                } else {
                    Format::DashScope
                },
            ))
        }
        _ => infer_model_search(model),
    }
}

fn infer_model_search(model: &ModelConfig) -> Option<(&'static str, Format)> {
    let name = model.model.trim().to_ascii_lowercase();
    let (namespace, name) = name.rsplit_once('/').unwrap_or(("", name.as_str()));
    let family = namespace.rsplit('/').next().unwrap_or_default();
    let matches = |prefix: &str, owners: &[&str]| {
        name.starts_with(prefix) && (family.is_empty() || owners.contains(&family))
    };
    match model.protocol {
        ModelProtocol::AnthropicMessages if matches("glm-", &["zai", "z-ai", "zhipu"]) => {
            Some(("zhipu", Format::Messages))
        }
        ModelProtocol::OpenaiChat | ModelProtocol::OpenaiResponses
            if matches("glm-", &["zai", "z-ai", "zhipu"]) =>
        {
            Some(("zhipu", Format::Zhipu))
        }
        ModelProtocol::AnthropicMessages if matches("claude-", &["anthropic"]) => {
            Some(("anthropic", Format::Messages))
        }
        ModelProtocol::Gemini if matches("gemini-", &["google"]) => {
            Some(("google", Format::Gemini))
        }
        ModelProtocol::AnthropicMessages
        | ModelProtocol::OpenaiChat
        | ModelProtocol::OpenaiResponses
            if matches("deepseek-", &["deepseek", "deepseek-ai"]) =>
        {
            Some(("deepseek", Format::DeepSeek))
        }
        ModelProtocol::OpenaiChat if name == "gpt-5-search-api" && matches("gpt-", &["openai"]) => {
            Some(("openai", Format::OpenaiChat))
        }
        ModelProtocol::OpenaiResponses | ModelProtocol::OpenaiChat
            if (matches("gpt-5", &["openai"]) || matches("gpt-6", &["openai"]))
                && name
                    .as_bytes()
                    .get(5)
                    .is_none_or(|byte| matches!(byte, b'-' | b'.')) =>
        {
            Some(("openai", Format::Responses))
        }
        ModelProtocol::OpenaiResponses | ModelProtocol::OpenaiChat
            if (matches("qwen-", &["qwen", "alibaba", "dashscope"])
                || matches("qwen3", &["qwen", "alibaba", "dashscope"])
                || matches("qwen4", &["qwen", "alibaba", "dashscope"])) =>
        {
            Some(("dashscope", Format::DashScope))
        }
        _ => None,
    }
}

fn configured_endpoint(service: &WebSearchConfig) -> Result<Url> {
    if ["exa", "examcp", "exa-mcp", "exa.ai"]
        .contains(&service.provider.trim().to_ascii_lowercase().as_str())
    {
        return Err(Error::Config("配置的搜索服务已被禁用。".into()));
    }
    safe_endpoint(&service.endpoint)
}

pub(crate) fn available(model: Option<&ModelConfig>, configured: Option<&WebSearchConfig>) -> bool {
    if let Some(service) = configured {
        return configured_endpoint(service).is_ok();
    }
    model.is_some_and(|model| {
        safe_endpoint(&model.base_url)
            .ok()
            .and_then(|base| provider_format(model, &base))
            .is_some()
    })
}

fn model_headers(model: &ModelConfig) -> HashMap<String, String> {
    ProtocolModel::new(model.clone()).headers()
}

fn bearer_headers(model: &ModelConfig) -> Result<HashMap<String, String>> {
    let existing = model_headers(model);
    let header = |key: &str| {
        existing
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value)
    };
    let authorization = header("authorization")
        .cloned()
        .or_else(|| {
            header("x-api-key")
                .or(model.api_key.as_ref())
                .filter(|value| !value.is_empty())
                .map(|key| format!("Bearer {key}"))
        })
        .ok_or_else(|| Error::Config("当前厂商搜索需要模型配置中的 API 密钥。".into()))?;
    Ok(HashMap::from([("authorization".into(), authorization)]))
}

fn domain_query(query: &str, allowed: &[String], blocked: &[String]) -> String {
    let mut terms = vec![query.to_owned()];
    if !allowed.is_empty() {
        terms.push(format!(
            "({})",
            allowed
                .iter()
                .map(|host| format!("site:{host}"))
                .collect::<Vec<_>>()
                .join(" OR ")
        ));
    }
    terms.extend(blocked.iter().map(|host| format!("-site:{host}")));
    terms.join(" ")
}

pub(crate) fn prepare(
    args: &Value,
    model: Option<&ModelConfig>,
    configured: Option<&WebSearchConfig>,
) -> Result<SearchRequest> {
    let query = args["query"]
        .as_str()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .ok_or_else(|| Error::Tool("请提供搜索内容。".into()))?;
    let allowed = domains(args, "allowedDomains")?;
    let blocked = domains(args, "blockedDomains")?;
    if !allowed.is_empty() && !blocked.is_empty() {
        return Err(Error::Tool("允许与排除域名不能同时使用。".into()));
    }
    let count = args["limit"].as_u64().unwrap_or(8).clamp(1, 30) as usize;
    if let Some(service) = configured {
        return Ok(SearchRequest {
            backend: service.provider.clone(),
            endpoint: configured_endpoint(service)?,
            headers: HashMap::from([(
                "authorization".into(),
                format!("Bearer {}", service.api_key),
            )]),
            body: json!({"query":query,"limit":count,"allowedDomains":allowed,"blockedDomains":blocked}),
            format: Format::Configured,
            model: None,
            allowed,
            blocked,
            count,
        });
    }
    let model = model.ok_or_else(|| Error::Config("当前任务没有可用的模型配置。".into()))?;
    let base = safe_endpoint(&model.base_url)?;
    let (backend, format) = provider_format(model, &base).ok_or_else(|| {
        Error::Tool("当前模型端点未声明可用的原生搜索能力。已知的公开网页仍可直接读取。".into())
    })?;
    let mut native_model = model.clone();
    let filtered_query = domain_query(query, &allowed, &blocked);
    let prompt = format!(
        "请使用厂商的联网搜索工具查找以下公开问题，并给出可核对的来源链接。查询：{filtered_query}"
    );
    let mut exclude = blocked.clone();
    exclude.push(BLOCKED_SEARCH_DOMAIN.into());
    let mut protocol = None;
    let body = match format {
        Format::Responses | Format::DashScope => {
            protocol = Some(ModelProtocol::OpenaiResponses);
            let mut tool = json!({"type":"web_search"});
            if format == Format::Responses {
                tool["filters"] = if allowed.is_empty() {
                    json!({"blocked_domains":exclude})
                } else {
                    json!({"allowed_domains":allowed})
                };
            }
            let mut body = json!({"model":model.model,"input":prompt,"tools":[tool],
                "store":false,"max_output_tokens":OUTPUT_TOKENS});
            if format == Format::Responses {
                body["tool_choice"] = json!({"type":"web_search"});
                body["include"] = json!(["web_search_call.action.sources"]);
            }
            body
        }
        Format::OpenaiChat => {
            protocol = Some(ModelProtocol::OpenaiChat);
            json!({"model":model.model,"messages":[{"role":"user","content":prompt}],
                "web_search_options":{},"max_completion_tokens":OUTPUT_TOKENS})
        }
        Format::Messages => {
            protocol = Some(ModelProtocol::AnthropicMessages);
            let mut tool = json!({"type":"web_search_20250305","name":"web_search","max_uses":1});
            if backend != "zhipu" {
                if allowed.is_empty() {
                    tool["blocked_domains"] = json!(exclude);
                } else {
                    tool["allowed_domains"] = json!(allowed);
                }
            }
            json!({"model":model.model,"messages":[{"role":"user","content":prompt}],
                "tools":[tool],"max_tokens":OUTPUT_TOKENS})
        }
        Format::Gemini => {
            protocol = Some(ModelProtocol::Gemini);
            json!({"contents":[{"role":"user","parts":[{"text":prompt}]}],
                "tools":[{"google_search":{}}],"generationConfig":{"maxOutputTokens":OUTPUT_TOKENS}})
        }
        Format::Zhipu => {
            let mut body = json!({"search_query":filtered_query,"search_engine":"search_std",
                "search_intent":false,"count":count});
            if let [domain] = allowed.as_slice() {
                body["search_domain_filter"] = json!(domain);
            }
            body
        }
        Format::DashScopeGeneration => json!({"model":model.model,
            "input":{"messages":[{"role":"user","content":prompt}]},
            "parameters":{"enable_search":true,"search_options":{"enable_source":true,"search_strategy":"agent"},
                "result_format":"message","max_tokens":OUTPUT_TOKENS}}),
        Format::DeepSeek => {
            if filtered_query.chars().count() > 128 {
                return Err(Error::Tool(
                    "DeepSeek 搜索词连同域名条件最多 128 字，请缩短后重试。".into(),
                ));
            }
            json!({"query":filtered_query,"count":count})
        }
        Format::Ollama => json!({"query":filtered_query,"max_results":count.min(10)}),
        Format::Configured => unreachable!(),
    };
    let (endpoint, headers, metered) = if let Some(protocol) = protocol {
        native_model.protocol = protocol;
        let client = ProtocolModel::new(native_model.clone());
        (
            safe_endpoint(&client.endpoint())?,
            client.headers(),
            Some(native_model),
        )
    } else {
        let path = match format {
            Format::Zhipu => "/api/paas/v4/web_search",
            Format::DeepSeek => "/v1/tools/search",
            Format::Ollama => "/api/web_search",
            Format::DashScopeGeneration => "/api/v1/services/aigc/text-generation/generation",
            _ => unreachable!(),
        };
        let endpoint = if format == Format::DeepSeek && base.host_str() != Some("api.deepseek.com")
        {
            let mut endpoint = base.clone();
            let base_path = base.path().trim_end_matches('/');
            let suffix = if base_path.ends_with("/v1") {
                "/tools/search"
            } else {
                path
            };
            endpoint.set_path(&format!("{base_path}{suffix}"));
            endpoint
        } else if format == Format::Zhipu
            && !matches!(base.host_str(), Some("open.bigmodel.cn" | "api.z.ai"))
        {
            let base_path = base.path().trim_end_matches('/');
            let mut endpoint = base.clone();
            let search_path = if base_path.ends_with("/api/paas/v4") {
                format!("{base_path}/web_search")
            } else {
                let gateway_prefix = base_path.strip_suffix("/v1").unwrap_or(base_path);
                format!("{gateway_prefix}{path}")
            };
            endpoint.set_path(&search_path);
            endpoint
        } else {
            base.join(path)
                .map_err(|_| Error::Config("无法解析厂商搜索接口地址。".into()))?
        };
        (
            endpoint,
            bearer_headers(model)?,
            (format == Format::DashScopeGeneration).then_some(native_model),
        )
    };
    if endpoint.origin() != base.origin() {
        return Err(Error::Config("搜索接口和当前模型端点必须同源。".into()));
    }
    Ok(SearchRequest {
        backend: backend.into(),
        endpoint,
        headers,
        body,
        format,
        model: metered,
        allowed,
        blocked,
        count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn delegated_search_cancellation_closes_the_transport() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (accepted, ready) = tokio::sync::oneshot::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = [0; 2048];
            assert!(stream.read(&mut bytes).unwrap() > 0);
            let _ = accepted.send(());
            loop {
                match stream.read(&mut bytes) {
                    Ok(0) => return true,
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        });
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let pending = tokio::spawn(async move {
            let provider = WebSearchConfig {
                provider: "fixture".into(),
                endpoint: format!("http://{address}"),
                api_key: "fixture".into(),
            };
            prepare(&json!({"query":"public fact"}), None, Some(&provider))
                .unwrap()
                .send(Duration::from_secs(10), &token)
                .await
        });
        ready.await.unwrap();
        cancel.cancel();
        assert!(matches!(pending.await.unwrap(), Err(Error::Cancelled)));
        assert!(
            tokio::task::spawn_blocking(move || server.join().unwrap())
                .await
                .unwrap()
        );
    }
}
