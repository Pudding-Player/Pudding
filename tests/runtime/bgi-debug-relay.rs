use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use url::Url;

const LAUNCH: &str = "bgi.start_game";
const READ_METHODS: &[&str] = &[
    "bgi.get_status",
    "bgi.ping",
    "bgi.probe",
    "bgi.list_pages",
    "bgi.list_commands",
    "bgi.list_setting_sections",
    "bgi.search_settings",
];
const MAX_BODY: u64 = 4 * 1024 * 1024;

fn metadata_path(path: &str) -> bool {
    matches!(path, "/bridge/v1/info" | "/bridge/v1/catalog")
        || path.starts_with("/bridge/v1/catalog/")
}

pub(super) struct LiveBridge {
    base: Url,
    token: String,
    client: Client,
    info: Value,
}

impl LiveBridge {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let config: Value =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| "无法读取桥配置")?)
                .map_err(|_| "桥配置格式无效")?;
        let listen = config["listen"].as_str().ok_or("桥配置缺少 listen")?;
        let mut base = Url::parse(&format!("http://{}", listen.trim_start_matches("http://")))
            .map_err(|_| "桥地址无效")?;
        if !matches!(base.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
            || base.port().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err("桥必须使用明确端口的 HTTP 回环地址".into());
        }
        if base.host_str() == Some("localhost") {
            base.set_host(Some("127.0.0.1")).map_err(|_| "桥地址无效")?;
        }
        let token = config["token"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or("桥配置缺少鉴权值")?
            .to_owned();
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| "无法创建桥 HTTP 客户端")?;
        let mut live = Self {
            base,
            token,
            client,
            info: Value::Null,
        };
        let (status, info) = live.read("/bridge/v1/info", None)?;
        if status != 200
            || info["enabled"] != true
            || info["protocolVersion"] != "1"
            || info["hostOrigin"]["state"] != "official"
            || info["instanceId"].as_str().is_none_or(str::is_empty)
            || info["catalogVersion"].as_str().is_none_or(str::is_empty)
        {
            return Err("现有 BetterGI 桥未处于可用状态".into());
        }
        live.info = info;
        for method in READ_METHODS {
            let (status, descriptor) = live.read(&format!("/bridge/v1/catalog/{method}"), None)?;
            if status != 200 || descriptor["effect"] != "readOnly" {
                return Err(format!("现有桥未公开只读方法 {method}"));
            }
        }
        Ok(live)
    }

    pub(super) fn host_identity(&self) -> Value {
        json!({"version":self.info["hostVersion"],"processId":self.info["processId"],"methods":self.info["methods"]})
    }

    fn read(&self, path: &str, arguments: Option<&Value>) -> Result<(u16, Value), String> {
        // 写请求的唯一上游路径是固定清单内的只读方法。
        let url = self.base.join(path).map_err(|_| "桥路径无效")?;
        if url.origin() != self.base.origin() || !url.path().starts_with("/bridge/v1/") {
            return Err("桥路径超出调试转发范围".into());
        }
        let request = match arguments {
            Some(body) => {
                if url.path() != "/bridge/v1/invoke"
                    || !body["methodId"]
                        .as_str()
                        .is_some_and(|id| READ_METHODS.contains(&id))
                {
                    return Err("调试转发只接受已登记的只读方法".into());
                }
                self.client.post(url).json(body)
            }
            None if metadata_path(url.path()) => self.client.get(url),
            None => return Err("桥路径超出调试转发范围".into()),
        };
        let response = request
            .bearer_auth(&self.token)
            .send()
            .map_err(|_| "实际桥读取失败")?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        response
            .take(MAX_BODY + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "实际桥响应不可读")?;
        if bytes.len() as u64 > MAX_BODY {
            return Err("实际桥响应过大".into());
        }
        Ok((
            status,
            serde_json::from_slice(&bytes).map_err(|_| "实际桥未返回 JSON")?,
        ))
    }
}

type Pause = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub(super) struct Relay {
    pub(super) listen: String,
    events: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Relay {
    pub(super) fn start(
        live: Arc<LiveBridge>,
        token: String,
        pause: Option<Pause>,
    ) -> Result<Self, String> {
        let server = Server::http("127.0.0.1:0").map_err(|_| "无法监听调试回环端口")?;
        let listen = server
            .server_addr()
            .to_ip()
            .ok_or("缺少调试监听地址")?
            .to_string();
        let events = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let captured = events.clone();
        let stopping = stop.clone();
        let worker = thread::Builder::new()
            .name("bgi-launch-relay".into())
            .spawn(move || {
                let mut launches = HashMap::new();
                while !stopping.load(Ordering::Acquire) {
                    match server.recv_timeout(Duration::from_millis(100)) {
                        Ok(Some(mut request)) => {
                            let mut handler = Handler {
                                live: &live,
                                token: &token,
                                pause: pause.as_deref(),
                                launches: &mut launches,
                                events: &captured,
                            };
                            let (status, body) = handler.handle(&mut request);
                            let response = Response::from_string(body.to_string())
                                .with_status_code(StatusCode(status))
                                .with_header(
                                    Header::from_bytes("Content-Type", "application/json").unwrap(),
                                );
                            let _ = request.respond(response);
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            })
            .map_err(|_| "无法启动桥调试线程")?;
        Ok(Self {
            listen,
            events,
            stop,
            worker: Some(worker),
        })
    }

    pub(super) fn events(&self) -> Vec<Value> {
        self.events.lock().unwrap().clone()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Handler<'a> {
    live: &'a LiveBridge,
    token: &'a str,
    pause: Option<&'a (dyn Fn(&str) -> bool + Send + Sync)>,
    launches: &'a mut HashMap<String, String>,
    events: &'a Mutex<Vec<Value>>,
}

impl Handler<'_> {
    fn handle(&mut self, request: &mut Request) -> (u16, Value) {
        if !request.headers().iter().any(|header| {
            header.field.equiv("Authorization")
                && header.value.as_str().strip_prefix("Bearer ") == Some(self.token)
        }) {
            return error(401, "UNAUTHORIZED", "调试桥需要鉴权");
        }
        let url = request.url().to_owned();
        let path = url.split('?').next().unwrap_or_default();
        if *request.method() == Method::Get {
            if let Some(id) = path.strip_prefix("/bridge/v1/jobs/") {
                return if self.launches.values().any(|job| job == id) {
                    (200, launch_job(id))
                } else {
                    error(404, "NOT_FOUND", "没有这个模拟 Job")
                };
            }
            if metadata_path(path) {
                return self.read(&url, None, path);
            }
        }
        if *request.method() != Method::Post || path != "/bridge/v1/invoke" {
            return error(404, "NOT_FOUND", "当前调试入口没有这个路由");
        }
        let mut bytes = Vec::new();
        if request
            .as_reader()
            .take(MAX_BODY + 1)
            .read_to_end(&mut bytes)
            .is_err()
            || bytes.len() as u64 > MAX_BODY
        {
            return error(400, "INVALID_ARGUMENT", "调试命令请求过大或不可读");
        }
        let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
            return error(400, "INVALID_ARGUMENT", "调试命令须为 JSON");
        };
        let method = body["methodId"].as_str().unwrap_or_default();
        if method == LAUNCH {
            return self.launch(&body);
        }
        if READ_METHODS.contains(&method) {
            return self.read(path, Some(&body), method);
        }
        self.record("blocked", method, 403);
        error(
            403,
            "DEBUG_BLOCKED",
            "调试会话仅转发允许的只读调用；此命令未执行。",
        )
    }

    fn read(&self, path: &str, arguments: Option<&Value>, method: &str) -> (u16, Value) {
        let result = self
            .live
            .read(path, arguments)
            .unwrap_or_else(|reason| error(502, "BRIDGE_READ_FAILED", &reason));
        self.record("realRead", method, result.0);
        result
    }

    fn launch(&mut self, body: &Value) -> (u16, Value) {
        if body["instanceId"] != self.live.info["instanceId"]
            || body["catalogVersion"] != self.live.info["catalogVersion"]
        {
            return error(409, "CATALOG_MISMATCH", "请重新读取当前桥目录");
        }
        if !body["arguments"]
            .as_object()
            .is_some_and(|values| values.is_empty())
        {
            return error(400, "INVALID_ARGUMENT", "启动原神没有参数");
        }
        let Some(key) = body["requestId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
        else {
            return error(400, "INVALID_ARGUMENT", "缺少有效的 requestId");
        };
        if let Some(job) = self.launches.get(key) {
            return (
                202,
                json!({"requestId":key,"jobId":job,"state":"completed","replayed":true}),
            );
        }
        if self.pause.is_some_and(|ask| !ask(LAUNCH)) {
            self.record("blocked", LAUNCH, 403);
            return error(403, "DEBUG_REJECTED", "启动在桥断点被拒绝");
        }
        let job = format!("debug-{}", uuid::Uuid::new_v4().simple());
        self.launches.insert(key.to_owned(), job.clone());
        self.record("simulatedLaunch", LAUNCH, 202);
        (
            202,
            json!({"requestId":key,"jobId":job,"state":"completed","replayed":false}),
        )
    }

    fn record(&self, route: &str, method: &str, status: u16) {
        self.events
            .lock()
            .unwrap()
            .push(json!({"stage":"bridge","route":route,"method":method,"status":status}));
    }
}

fn launch_job(id: &str) -> Value {
    json!({
        "jobId":id, "methodId":LAUNCH, "state":"completed", "verified":true, "simulated":true,
        "result":{
            "started":true,"alreadyRunning":false,"ready":false,"stillLoading":false,"elapsedMs":0,
            "note":"调试回执模拟已启动；真实原神未打开。", "runtime":{"simulated":true},
            "foregroundFocused":false,"verified":true,"verificationScope":"simulatedLaunch",
            "verificationReason":"在桥执行入口拦截并生成模拟回执。", "simulated":true
        }
    })
}

fn error(status: u16, code: &str, message: &str) -> (u16, Value) {
    (status, json!({"code":code,"message":message}))
}
