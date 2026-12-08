mod network;

use std::{
    borrow::Cow,
    io::{self, Cursor, Read},
    net::{IpAddr, Ipv4Addr, SocketAddrV4, TcpListener},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tiny_http::{Header, Method, Request, Response, Server};
use uuid::Uuid;

use super::AppController;
use crate::{Error, Result, config::atomic_write};
use network::Network;

const DEFAULT_PORT: u16 = 47180;
const PORT_COUNT: u16 = 32;
const MAX_ACTIVE_REQUESTS: usize = 24;
const SESSION_COOKIE: &str = "pudding_lan";
const MAX_IPC_BYTES: u64 = 4 * 1024 * 1024;

type AssetLoader = fn(&str) -> Option<Cow<'static, [u8]>>;
type HttpResponse = Response<Cursor<Vec<u8>>>;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Preferences {
    enabled: bool,
    address: Option<Ipv4Addr>,
    port: u16,
    requested_endpoint: Option<SocketAddrV4>,
    access_key: Option<Uuid>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: false,
            address: None,
            port: DEFAULT_PORT,
            requested_endpoint: None,
            access_key: None,
        }
    }
}

struct State {
    preferences: Preferences,
    running: Option<Running>,
    problem: Option<String>,
    closed: bool,
}

/// 桌面窗口拥有开关与访问链接；监听器只复用同一个应用控制器处理已授权的请求。
pub struct LanControl {
    file: PathBuf,
    state: Mutex<State>,
    changed: Condvar,
    app: Arc<AppController>,
    assets: AssetLoader,
    bridge_changed: Arc<dyn Fn(bool) + Send + Sync>,
}

impl LanControl {
    pub fn load(
        user_directory: &Path,
        app: Arc<AppController>,
        assets: AssetLoader,
        bridge_changed: impl Fn(bool) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let file = crate::data_directory::path(user_directory).join("lan-control.json");
        let preferences = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                log::warn!("读取局域网控制设置失败：{error}");
                Preferences::default()
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Preferences::default(),
            Err(error) => {
                log::warn!("读取局域网控制设置失败：{error}");
                Preferences::default()
            }
        };
        let control = Arc::new(Self {
            file,
            state: Mutex::new(State {
                preferences,
                running: None,
                problem: None,
                closed: false,
            }),
            changed: Condvar::new(),
            app,
            assets,
            bridge_changed: Arc::new(bridge_changed),
        });
        // 已开启的设置在每次启动时恢复，随后只在地址失效时重选。
        let watcher = control.clone();
        thread::spawn(move || watcher.watch());
        control
    }

    pub fn status(&self) -> Value {
        snapshot(&self.state.lock().unwrap())
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<Value> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(Error::Conflict("Pudding 正在退出".into()));
        }
        if enabled {
            let networks = network::available()?;
            if !state
                .running
                .as_ref()
                .is_some_and(|running| running.available(&networks))
            {
                state.running.take();
                let mut next = state.preferences.clone();
                next.enabled = true;
                self.start(&mut state, next, &networks)?;
            }
        } else if state.preferences.enabled {
            let mut next = state.preferences.clone();
            next.enabled = false;
            self.save(&next)?;
            state.preferences = next;
            state.running.take();
            state.problem = None;
        }
        self.changed.notify_one();
        Ok(snapshot(&state))
    }

    pub fn set_address(&self, address: &str) -> Result<Value> {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return Err(Error::Conflict("Pudding 正在退出".into()));
        }
        if !state.preferences.enabled {
            return Err(Error::Conflict("请先开启局域网控制".into()));
        }
        let mut next = state.preferences.clone();
        let current_endpoint = state.running.as_ref().map(|running| running.endpoint);
        let port = current_endpoint
            .or(next.requested_endpoint)
            .map_or(next.port, |endpoint| endpoint.port());
        next.requested_endpoint = parse_address(address, port)?;
        let networks = network::available()?;
        self.start(&mut state, next, &networks)?;
        self.changed.notify_one();
        Ok(snapshot(&state))
    }

    pub fn shutdown(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.running.take();
        self.changed.notify_one();
    }

    fn save(&self, preferences: &Preferences) -> Result<()> {
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        atomic_write(&self.file, &serde_json::to_value(preferences)?)
    }

    fn watch(&self) {
        let mut state = self.state.lock().unwrap();
        while !state.closed {
            if !state.preferences.enabled {
                state = self.changed.wait(state).unwrap();
                continue;
            }
            match network::available() {
                Ok(networks)
                    if !state
                        .running
                        .as_ref()
                        .is_some_and(|running| running.available(&networks)) =>
                {
                    state.running.take();
                    let next = state.preferences.clone();
                    if let Err(error) = self.start(&mut state, next, &networks) {
                        state.problem = Some(error.user_message());
                    }
                }
                Err(error) if state.running.is_none() => state.problem = Some(error.to_string()),
                _ => {}
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_secs(5))
                .unwrap()
                .0;
        }
    }

    fn start(&self, state: &mut State, mut next: Preferences, networks: &[Network]) -> Result<()> {
        let requested = next.requested_endpoint;
        let network = if let Some(endpoint) = requested {
            networks
                .iter()
                .find(|network| network.address == *endpoint.ip())
                .ok_or_else(|| Error::Config("请输入本机当前可用的局域网 IPv4 地址".into()))?
        } else {
            networks
                .iter()
                .find(|network| Some(network.address) == next.address)
                .or_else(|| networks.first())
                .ok_or_else(|| {
                    Error::Config("未找到可用的局域网 IPv4 地址，请检查电脑的网络连接".into())
                })?
        };
        let preferred = SocketAddrV4::new(
            network.address,
            requested.map_or(next.port, |endpoint| endpoint.port()),
        );
        if state.running.as_ref().is_some_and(|running| {
            running.endpoint == preferred
                && running.host.network == *network
                && running.available(networks)
        }) {
            if requested.is_none() {
                next.address = Some(network.address);
            }
            if next != state.preferences {
                self.save(&next)?;
                state.preferences = next;
            }
            state.problem = None;
            return Ok(());
        }
        // 先绑定新地址，再替换旧监听。地址不可用或写入失败时，当前访问链接仍有效。
        let (listener, port) = if requested.is_some() {
            let listener = TcpListener::bind(preferred)
                .map_err(|error| Error::Config(format!("无法监听 {preferred}：{error}")))?;
            (listener, preferred.port())
        } else {
            let (listener, port) = bind(network.address, next.port)?;
            next.address = Some(network.address);
            next.port = port;
            (listener, port)
        };
        let key = next
            .access_key
            .get_or_insert_with(Uuid::new_v4)
            .simple()
            .to_string();
        let endpoint = SocketAddrV4::new(network.address, port);
        let server = Arc::new(
            Server::from_listener(listener, None)
                .map_err(|error| Error::Config(format!("无法启动局域网网页：{error}")))?,
        );
        if next != state.preferences {
            self.save(&next)?;
        }
        let authority = authority(endpoint);
        let handler = Arc::new(WebHost {
            network: *network,
            origin: format!("http://{authority}"),
            authority,
            session: format!("{:x}", Sha256::digest(format!("{endpoint}/{key}"))),
            key,
            app: self.app.clone(),
            assets: self.assets,
            bridge_changed: self.bridge_changed.clone(),
            accepting: AtomicBool::new(true),
        });
        state.running = Some(Running::start(server, handler, endpoint));
        state.preferences = next;
        state.problem = None;
        Ok(())
    }
}

fn parse_address(value: &str, port: u16) -> Result<Option<SocketAddrV4>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let (endpoint, port) = match value.split_once("://") {
        Some((scheme, endpoint)) if scheme.eq_ignore_ascii_case("http") => (endpoint, 80),
        _ => (value, port),
    };
    let endpoint = endpoint.strip_suffix('/').unwrap_or(endpoint);
    let parsed = endpoint.parse::<SocketAddrV4>().or_else(|_| {
        endpoint
            .parse::<Ipv4Addr>()
            .map(|ip| SocketAddrV4::new(ip, port))
    });
    match parsed {
        Ok(endpoint) if endpoint.port() != 0 => Ok(Some(endpoint)),
        _ => Err(Error::Config(
            "请输入本机局域网 IPv4 地址和有效端口，例如 192.168.1.20:47180".into(),
        )),
    }
}

fn authority(endpoint: SocketAddrV4) -> String {
    // 浏览器会省略 HTTP 的默认端口，Host 和 Origin 均按实际发送的格式校验。
    if endpoint.port() == 80 {
        endpoint.ip().to_string()
    } else {
        endpoint.to_string()
    }
}

fn snapshot(state: &State) -> Value {
    let address = state
        .running
        .as_ref()
        .map(|running| format!("{}/", running.host.origin))
        .or_else(|| {
            state
                .preferences
                .requested_endpoint
                .map(|endpoint| format!("http://{}/", authority(endpoint)))
        });
    let access_url = state
        .running
        .as_ref()
        .map(|running| format!("{}/#access={}", running.host.origin, running.host.key));
    json!({"enabled":state.preferences.enabled,"address":address,"accessUrl":access_url,"error":state.problem})
}

fn bind(address: Ipv4Addr, preferred: u16) -> Result<(TcpListener, u16)> {
    let ports = std::iter::once(preferred).chain(DEFAULT_PORT..DEFAULT_PORT + PORT_COUNT);
    for port in ports.filter(|port| *port != 0) {
        match TcpListener::bind((address, port)) {
            Ok(listener) => return Ok((listener, port)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::Conflict("局域网网页可用的端口已被占用".into()))
}

struct Running {
    server: Arc<Server>,
    host: Arc<WebHost>,
    endpoint: SocketAddrV4,
    receiver: Option<JoinHandle<()>>,
}

impl Running {
    fn start(server: Arc<Server>, host: Arc<WebHost>, endpoint: SocketAddrV4) -> Self {
        let receiver_server = server.clone();
        let receiver_host = host.clone();
        let receiver = thread::spawn(move || {
            let active = Arc::new(AtomicUsize::new(0));
            while receiver_host.accepting.load(Ordering::Acquire) {
                let request = match receiver_server.recv() {
                    Ok(request) => request,
                    Err(_) => break,
                };
                if active.fetch_add(1, Ordering::AcqRel) >= MAX_ACTIVE_REQUESTS {
                    active.fetch_sub(1, Ordering::AcqRel);
                    let _ = request.respond(Response::empty(503));
                    continue;
                }
                let permit = RequestPermit(active.clone());
                let host = receiver_host.clone();
                let _ = thread::Builder::new()
                    .name("pudding-lan".into())
                    .spawn(move || {
                        let _permit = permit;
                        host.respond(request);
                    });
            }
        });
        Self {
            server,
            host,
            endpoint,
            receiver: Some(receiver),
        }
    }

    fn available(&self, networks: &[Network]) -> bool {
        networks.contains(&self.host.network)
            && self
                .receiver
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.host.accepting.store(false, Ordering::Release);
        self.server.unblock();
        if let Some(receiver) = self.receiver.take() {
            let _ = receiver.join();
        }
    }
}

struct RequestPermit(Arc<AtomicUsize>);

impl Drop for RequestPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct WebHost {
    network: Network,
    authority: String,
    origin: String,
    key: String,
    session: String,
    app: Arc<AppController>,
    assets: AssetLoader,
    bridge_changed: Arc<dyn Fn(bool) + Send + Sync>,
    accepting: AtomicBool,
}

impl WebHost {
    fn respond(&self, mut request: Request) {
        let response = self
            .route(&mut request)
            .with_header(header("x-content-type-options", "nosniff"))
            .with_header(header("referrer-policy", "no-referrer"))
            .with_header(header("x-frame-options", "DENY"));
        let _ = request.respond(response);
    }

    fn route(&self, request: &mut Request) -> HttpResponse {
        if !self.accepting.load(Ordering::Acquire) {
            return empty(503);
        }
        // 只接受当前网段和直连 IP 的 Host，其他网页无法借这台电脑的局域网入口调用 IPC。
        if request_header(request, "Host") != Some(&self.authority)
            || !request.remote_addr().is_some_and(
                |address| matches!(address.ip(), IpAddr::V4(ip) if self.network.contains(ip)),
            )
            || request_header(request, "Origin").is_some_and(|origin| origin != self.origin)
        {
            return empty(403);
        }
        let method = request.method().clone();
        let path = request
            .url()
            .split('?')
            .next()
            .unwrap_or_default()
            .to_owned();
        if method == Method::Post {
            if request_header(request, "Origin") != Some(&self.origin) {
                return empty(403);
            }
            if !request_header(request, "Content-Type").is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
            }) {
                return empty(415);
            }
        }
        match (method, path.as_str()) {
            (Method::Get, "/lan/session") => {
                empty(if self.authorized(request) { 204 } else { 401 })
            }
            (Method::Post, "/lan/session") => self.open_session(request),
            (Method::Post, "/lan/ipc") if self.authorized(request) => self.ipc(request),
            (Method::Post, "/lan/ipc") => empty(401),
            (Method::Get | Method::Head, "/" | "/index.html") => self.index(),
            (Method::Get | Method::Head, path) if path.starts_with("/assets/") => {
                self.asset(path.trim_start_matches('/'))
            }
            _ => empty(404),
        }
    }

    fn authorized(&self, request: &Request) -> bool {
        request_header(request, "Cookie").is_some_and(|cookies| {
            cookies.split(';').any(|cookie| {
                cookie.trim().split_once('=').is_some_and(|(name, value)| {
                    name == SESSION_COOKIE && secrets_match(value, &self.session)
                })
            })
        })
    }

    fn open_session(&self, request: &mut Request) -> HttpResponse {
        #[derive(Deserialize)]
        struct Access {
            key: String,
        }
        let Ok(access) = read_json::<Access>(request, 512) else {
            return empty(400);
        };
        if !secrets_match(&access.key, &self.key) {
            return empty(401);
        }
        empty(204).with_header(header(
            "set-cookie",
            &format!(
                "{SESSION_COOKIE}={}; Path=/lan; HttpOnly; SameSite=Strict; Max-Age=2592000",
                self.session
            ),
        ))
    }

    fn ipc(&self, request: &mut Request) -> HttpResponse {
        #[derive(Deserialize)]
        struct Call {
            id: String,
            method: String,
            #[serde(default)]
            params: Value,
        }
        let Ok(call) = read_json::<Call>(request, MAX_IPC_BYTES) else {
            return json_response(
                400,
                json!({"ok":false,"error":{"message":"局域网请求无效"}}),
            );
        };
        if !remote_method(&call.method) {
            return json_response(
                403,
                json!({"id":call.id,"ok":false,"error":{"message":"请在 Pudding 桌面端执行此操作"}}),
            );
        }
        // 已关闭的监听可能还有正在读完的请求，实际执行前再次核对状态。
        if !self.accepting.load(Ordering::Acquire) {
            return empty(503);
        }
        let result = self.app.handle_lan(&call.method, call.params);
        match result {
            Ok(mut result) => {
                if call.method == "bootstrap" {
                    if let Some(models) = result["models"].as_array_mut() {
                        for model in models {
                            if let Some(model) = model.as_object_mut() {
                                model.remove("apiKey");
                            }
                        }
                    }
                    result["configPath"] = json!("lan");
                }
                if matches!(
                    call.method.as_str(),
                    "bridge.setEnabled" | "softwareSupport.connect"
                ) {
                    (self.bridge_changed)(self.app.bridge_enabled());
                }
                json_response(200, json!({"id":call.id,"ok":true,"result":result}))
            }
            Err(error) => json_response(
                200,
                json!({"id":call.id,"ok":false,"error":{"message":error.user_message()}}),
            ),
        }
    }

    fn index(&self) -> HttpResponse {
        let Some(asset) = (self.assets)("index.html") else {
            return empty(404);
        };
        let nonce = Uuid::new_v4().simple().to_string();
        let html = String::from_utf8_lossy(&asset)
            .replacen("<html", "<html data-pudding-lan", 1)
            .replace("<script>", &format!("<script nonce=\"{nonce}\">"));
        Response::from_string(html)
            .with_header(header("content-type", "text/html; charset=utf-8"))
            .with_header(header("cache-control", "no-store"))
            .with_header(header("content-security-policy", &format!(
                "default-src 'self'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: http: https:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
            )))
    }

    fn asset(&self, path: &str) -> HttpResponse {
        let Some(asset) = (self.assets)(path) else {
            return empty(404);
        };
        Response::from_data(asset.into_owned())
            .with_header(header(
                "content-type",
                mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .essence_str(),
            ))
            .with_header(header(
                "cache-control",
                "public, max-age=31536000, immutable",
            ))
    }
}

fn request_header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv(name))
        .map(|header| header.value.as_str())
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("valid HTTP header")
}

fn empty(status: u16) -> HttpResponse {
    Response::from_data(Vec::<u8>::new())
        .with_status_code(status)
        .with_header(header("cache-control", "no-store"))
}

fn json_response(status: u16, body: Value) -> HttpResponse {
    Response::from_string(body.to_string())
        .with_status_code(status)
        .with_header(header("content-type", "application/json; charset=utf-8"))
        .with_header(header("cache-control", "no-store"))
}

fn read_json<T: serde::de::DeserializeOwned>(request: &mut Request, limit: u64) -> Result<T> {
    let mut body = Vec::new();
    request.as_reader().take(limit + 1).read_to_end(&mut body)?;
    if body.len() as u64 > limit {
        return Err(Error::Config("局域网请求超过大小限制".into()));
    }
    Ok(serde_json::from_slice(&body)?)
}

fn secrets_match(value: &str, expected: &str) -> bool {
    value.len() == expected.len()
        && value
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn remote_method(method: &str) -> bool {
    matches!(
        method,
        "bootstrap"
            | "approval.respond"
            | "events.read"
            | "conversation.get"
            | "conversation.list"
            | "conversation.rename"
            | "conversation.delete"
            | "conversation.groups.save"
            | "conversation.setModel"
            | "conversation.setPinned"
            | "task.submit"
            | "task.cancel"
            | "task.resume"
            | "task.get"
            | "task.list"
            | "run.input"
            | "run.question.answer"
            | "permission.get"
            | "permission.set"
            | "workflow.list"
            | "workflow.get"
            | "workflow.run"
            | "workflow.delete"
            | "workflow.copy"
            | "workflow.extract"
            | "workflow.pin"
            | "workflow.publish"
            | "workflow.rename"
            | "workflow.validate"
            | "strategy.extract"
            | "strategy.run"
            | "operation.execute"
            | "operation.rollback"
            | "scheduler.list"
            | "scheduler.create"
            | "scheduler.update"
            | "scheduler.delete"
            | "scheduler.actions.list"
            | "scheduler.preview"
            | "scheduler.history"
            | "scheduler.set_enabled"
            | "scheduler.run_now"
            | "scheduler.stop"
            | "memory.state"
            | "memory.setEnabled"
            | "memory.list"
            | "memory.update"
            | "memory.delete"
            | "model.list"
            | "model.use"
            | "model.save"
            | "model.delete"
            | "onboarding.completeAiSetup"
            | "onboarding.completeUsageGuide"
            | "bridge.status"
            | "bridge.state"
            | "bridge.catalog"
            | "bridge.describe"
            | "bridge.setEnabled"
            | "bridge.setLaunchBehavior"
            | "bridge.setLaunchSilently"
            | "bridge.recoveryList"
            | "bridge.recoveryPreview"
            | "bridge.recoveryStatus"
            | "bridge.restore"
            | "plugin.install"
            | "plugin.remove"
            | "plugin.setEnabled"
            | "skill.install"
            | "skill.setEnabled"
            | "extensions.reload"
            | "softwareSupport.status"
            | "softwareSupport.refresh"
            | "softwareSupport.download"
            | "softwareSupport.cancel"
            | "softwareSupport.connect"
            | "softwareSupport.installConnection"
            | "softwareSupport.savePreferences"
            | "release.state"
            | "release.check"
            | "release.configure"
            | "release.configureUpdates"
            | "release.download"
    )
}
