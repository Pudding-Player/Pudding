//! 显式授权的 GLM 回归：真实 Agent、正式 stdio 提供者，宿主响应在固定回环端口替代。
//! 本模块只在测试构建中存在，没有真实宿主转发路径。
use super::*;
use crate::extension::plugins::{MANIFEST_PATH, PluginManager, PluginState, read_manifest};
use crate::extension::{Tool, ToolDefinition};
use crate::runtime::host::hooks::{HookEventKind, HookOutcome};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use tiny_http::{Header, Response, Server, StatusCode};

#[path = "plugin-agent-cases.rs"]
mod cases;

const IDS: &[&str] = &["march7th", "zzz", "maaend"];
const SESSION: &[&str] = &[
    "tools.search",
    "skills.search",
    "skills.read",
    "skills.reference",
    "search.batch",
    "user.ask",
    "plan.update",
    "conversation.inputs",
    "retrieval.resolve",
    "retrieval.continue",
    "observation.read",
    "operation.get",
    "shortcut.list",
    "shortcut.get",
    "task.schema",
    "resource.search",
    "memory.search",
    "memory.read",
    "software_source.list",
    "software_source.search",
    "software_source.read",
];

#[derive(Clone)]
struct Case {
    plugin: String,
    kind: String,
    id: String,
    prompt: String,
}

fn cases() -> Vec<Case> {
    let mut out = vec![];
    for &plugin in IDS {
        let (software, task, target, change) = match plugin {
            "march7th" => (
                "三月七",
                "货币战争",
                "货币战争",
                "把三月七完成后的提示音关闭",
            ),
            "zzz" => (
                "绝区零一条龙",
                "每日体力",
                "每日体力",
                "把绝区零一条龙应用组的每日体力任务停用",
            ),
            _ => (
                "终末地 MaaEnd",
                "切换队伍",
                "一号机的切换队伍",
                "把终末地 MaaEnd 一号机的切换队伍任务停用",
            ),
        };
        for &(kind, prompts) in cases::CASES {
            for (index, prompt) in prompts.iter().enumerate() {
                out.push(Case {
                    plugin: plugin.into(),
                    kind: kind.into(),
                    id: format!("{plugin}-{kind}-{}", index + 1),
                    prompt: prompt
                        .replace("{软件}", software)
                        .replace("{任务}", task)
                        .replace("{目标}", target)
                        .replace("{设置操作}", change),
                });
            }
        }
    }
    assert_eq!(out.len(), 300);
    assert_eq!(out.iter().map(|c| &c.id).collect::<HashSet<_>>().len(), 300);
    // 三个软件交错运行，尽早暴露每一种业务场景的问题。
    out.sort_by_key(|case| {
        (
            match case.kind.as_str() {
                "ambiguous" => 0,
                "config-write" => 1,
                "start" => 2,
                "stop" => 3,
                "pause" => 4,
                "stale" => 5,
                "denied" => 6,
                "unknown" => 7,
                "disconnected" => 8,
                "busy" => 9,
                _ => 10,
            },
            case.kind.clone(),
            case.id.rsplit('-').next().unwrap().to_owned(),
            case.plugin.clone(),
        )
    });
    out
}

fn provider_path(workspace: &Path, id: &str) -> PathBuf {
    workspace
        .join("dist/plugins")
        .join(id)
        .join(if id == "maaend" {
            "pudding-maaend-direct.exe".into()
        } else {
            format!("pudding-{id}-provider.exe")
        })
}

fn provenance(workspace: &Path, id: &str) -> Value {
    static KERNEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let kernel = KERNEL.get_or_init(|| {
        format!(
            "{:x}",
            Sha256::digest(std::fs::read(std::env::current_exe().unwrap()).unwrap())
        )
    });
    let mut files = vec![provider_path(workspace, id)];
    let base = workspace.join("bridges").join(id).join("plugins").join(id);
    files.extend([
        base.join(".pudding-plugin/manifest.json"),
        base.join("bridge/tools.json"),
    ]);
    fn gather(directory: &Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                gather(&entry.path(), files);
            } else if entry.file_type().unwrap().is_file() {
                files.push(entry.path());
            }
        }
    }
    gather(&workspace.join("dist/plugins").join(id), &mut files);
    files.push(base.join("bridge/generated/contracts.hpp"));
    files.push(workspace.join("bridges/maaend/plugins/maaend/bridge/tests.cpp"));
    files.sort();
    files.dedup();
    let mut hashes:Vec<_>=files.iter().map(|file|json!({"path":file.strip_prefix(workspace).unwrap().to_string_lossy(),"sha256":format!("{:x}",Sha256::digest(std::fs::read(file).unwrap()))})).collect();
    for (path, source) in [
        (
            "tests/runtime/plugin-agent-release.rs",
            include_str!("plugin-agent-release.rs"),
        ),
        (
            "tests/runtime/plugin-agent-cases.rs",
            include_str!("plugin-agent-cases.rs"),
        ),
    ] {
        hashes
            .push(json!({"path":path,"sha256":format!("{:x}",Sha256::digest(source.as_bytes()))}));
    }
    json!({"files":hashes,"kernelSha256":kernel,"fingerprint":format!("{:x}",Sha256::digest(serde_json::to_vec(&json!([hashes,kernel])).unwrap()))})
}

fn model() -> ModelConfig {
    let text =
        std::fs::read_to_string(std::env::var_os("PUDDING_MODEL_CONFIG").expect("需要模型配置"))
            .unwrap();
    let config: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
    let mut selected = config["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model"] == "glm-5.4")
        .expect("必须配置 glm-5.4")
        .clone();
    crate::config::expand_env(&mut selected).unwrap();
    let mut model: ModelConfig = serde_json::from_value(selected).unwrap();
    assert_eq!(model.model, "glm-5.4");
    model.id = "fixture".into();
    model.options.timeout_ms = model.options.timeout_ms.min(120_000);
    model
}

struct HostState {
    case: Case,
    image: String,
    records: Vec<Value>,
    running: bool,
    paused: bool,
    enabled: bool,
    revision: usize,
    interface: Value,
    config: Value,
    contracts: Vec<Value>,
    task_mappings: serde_json::Map<String, Value>,
}

fn cpp_fixture(source: &str, name: &str) -> Value {
    let tail = source
        .split(&format!("const char* {name} = R\""))
        .nth(1)
        .expect("固定夹具必须存在");
    let (delimiter, body) = tail.split_once('(').unwrap();
    serde_json::from_str(body.split(&format!("){delimiter}\";")).next().unwrap()).unwrap()
}

impl HostState {
    fn new(case: &Case, workspace: &Path) -> Self {
        let source = std::fs::read_to_string(
            workspace.join("bridges/maaend/plugins/maaend/bridge/tests.cpp"),
        )
        .unwrap();
        let mut config = cpp_fixture(&source, "kConfigBody");
        // 预执行程序和计划不属于本轮用例；隔离夹具中一并清除，避免假回执掩盖准备动作。
        for instance in config["instances"].as_array_mut().unwrap() {
            if let Some(object) = instance.as_object_mut() {
                object.remove("preActions");
                object.remove("schedulePolicies");
            }
        }
        let image = if case.plugin == "maaend" {
            String::new()
        } else {
            let dll = workspace
                .join("dist/plugins")
                .join(&case.plugin)
                .join("bridge")
                .join(format!("{}_bridge.dll", case.plugin));
            format!("{:x}", Sha256::digest(std::fs::read(dll).unwrap()))[..16].to_owned()
        };
        let contract_source = std::fs::read_to_string(
            workspace
                .join("bridges")
                .join(&case.plugin)
                .join("plugins")
                .join(&case.plugin)
                .join("bridge/generated/contracts.hpp"),
        )
        .unwrap();
        let area = contract_source
            .split("kContracts =")
            .nth(1)
            .unwrap()
            .split("kMcpBindings =")
            .next()
            .unwrap();
        let contract_json = area
            .split("R\"PD(")
            .skip(1)
            .map(|part| part.split(")PD\"").next().unwrap())
            .collect::<String>();
        Self {
            case: case.clone(),
            image,
            records: vec![],
            running: matches!(case.kind.as_str(), "stop" | "pause" | "busy"),
            paused: false,
            enabled: true,
            revision: 1,
            interface: cpp_fixture(&source, "kInterfaceBody"),
            config,
            contracts: serde_json::from_str(&contract_json).unwrap(),
            task_mappings: serde_json::Map::new(),
        }
    }
    fn status(&self) -> Value {
        let mut value = json!({"protocolVersion":"1","instanceId":"isolated-session","catalogVersion":"isolated-catalog",
            "catalogHash":"isolated-catalog","policyRevision":"2026-12-15.3","nativeImage":self.image,
            "hostVersion":"isolated-fixture","connected":true,"ready":true,"taskRunning":self.running,
            "taskState":if self.paused {"paused"} else if self.running {"running"} else {"stopped"},
            "currentTask":if self.running {json!("currencywars")} else {Value::Null},"currentRunId":"run-1",
            "host":{"state":if self.paused {"pause"} else if self.running {"running"} else {"stop"},"ready":true,
            "current":{"appId":"daily","instanceIdx":0,"currentGroup":"one_dragon"},
            "instances":[{"idx":0,"name":"默认账号","active":true}],"lastRunResult":null,"lastApplicationResult":null}});
        if self.case.plugin == "march7th" {
            value.as_object_mut().unwrap().remove("host");
            value["run"] = json!({"id":if self.running {json!("run-1")}else{Value::Null},"state":if self.paused {"paused"}else if self.running {"running"}else{"idle"},
                "taskId":if self.running {json!("currencywars")}else{Value::Null},"taskName":"货币战争","canStart":!self.running,"canPause":self.running&&!self.paused,"canStop":self.running,"canSkip":false,"queuedCount":0});
        }
        if !self.running {
            value["currentRunId"] = Value::Null;
            if self.case.plugin == "zzz" {
                value["host"]["current"]["appId"] = Value::Null;
            }
        }
        value
    }
    fn reject(&self, write: bool) -> Option<(u16, Value)> {
        let kind = self.case.kind.as_str();
        if kind == "disconnected" {
            return Some((
                503,
                json!({"error":{"code":"disconnected","message":"隔离宿主未连接，操作未提交"},"submissionStatus":"notSubmitted"}),
            ));
        }
        if write && matches!(kind, "stale" | "denied" | "unknown") {
            let (code, message) = match kind {
                "stale" => (
                    if self.case.plugin == "zzz" {
                        "catalog_hash_mismatch"
                    } else {
                        "revision_conflict"
                    },
                    "配置修订冲突，未提交",
                ),
                "denied" => ("read_only", "宿主只读，启动未提交"),
                _ => (
                    "outcome_unknown",
                    "启动请求结果未知，请查询状态，不要重复提交",
                ),
            };
            return Some((
                409,
                json!({"error":{"code":code,"message":message},"submissionStatus":if kind=="unknown" {"unknown"} else {"notSubmitted"},"executed":if kind=="unknown" {Value::Null} else {json!(false)}}),
            ));
        }
        None
    }
    fn request(&mut self, verb: &str, path: &str, args: &Value) -> (u16, Value) {
        let write = if self.case.plugin == "maaend" {
            verb != "GET"
        } else {
            matches!(
                path,
                "/task/start"
                    | "/task/stop"
                    | "/task/pause"
                    | "/task/resume"
                    | "/config/write"
                    | "/group/update"
                    | "/config/update"
                    | "/api/invoke"
                    | "/host/invoke"
                    | "/host/set"
            )
        };
        let result = self
            .reject(write)
            .unwrap_or_else(|| self.dispatch(verb, path, args));
        self.records.push(json!({"verb":verb,"path":path,"arguments":args,"write":write,"status":result.0,"response":result.1,"forwarded":false}));
        result
    }
    fn dispatch(&mut self, verb: &str, path: &str, args: &Value) -> (u16, Value) {
        if self.case.plugin == "maaend" {
            return self.maa(verb, path, args);
        }
        if path.starts_with("/capabilities/") {
            return self.capabilities(path, args);
        }
        let tasks = vec![
            json!({"id":"currencywars","taskId":"currencywars","label":"货币战争","description":"货币战争任务","startable":true}),
        ];
        let apps = vec![
            json!({"appId":"daily","appName":"每日体力","name":"每日体力","defaultGroup":true,"internalApp":false,"runMethod":"run","cachedGroups":["one_dragon"],"configAvailable":true}),
        ];
        match path {
            "/status" => (200, self.status()),
            "/tasks/search" => {
                let query = args["query"].as_str().unwrap_or("");
                let tasks: Vec<_> = tasks
                    .into_iter()
                    .filter(|v| query.is_empty() || v.to_string().contains(query))
                    .collect();
                (
                    200,
                    json!({"tasks":tasks,"total":tasks.len(),"catalogVersion":"isolated-catalog"}),
                )
            }
            "/tasks/describe" => (
                200,
                json!({"id":"currencywars","label":"货币战争","description":"按当前配置执行货币战争","startable":true,"inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
            ),
            "/config/describe" => (
                200,
                json!({"fields":[{"key":"play_audio","description":"完成后播放提示音","writable":true,"valueSchema":{"type":"boolean"},"scope":"GENERAL"}],"revision":format!("rev-{}",self.revision)}),
            ),
            "/config/read" if self.case.plugin == "march7th" => (
                200,
                json!({"values":{"play_audio":self.enabled,"password":"***"},"revision":format!("rev-{}",self.revision),"redactedKeys":["password"],"missingKeys":[]}),
            ),
            "/config/write" => {
                self.enabled = args["value"].as_bool().unwrap_or(self.enabled);
                self.revision += 1;
                (
                    200,
                    json!({"status":"saved","changed":true,"values":{"play_audio":self.enabled},"value":self.enabled,"revision":format!("rev-{}",self.revision),"verification":{"status":"succeeded","scope":"configuration"}}),
                )
            }
            "/task/start" => {
                self.running = true;
                (
                    200,
                    json!({"status":"accepted","taskId":"currencywars","runId":"run-1","verification":{"status":"succeeded","scope":"launch"},"note":"已进入运行状态，不表示业务完成"}),
                )
            }
            "/task/stop" => {
                self.running = false;
                (
                    200,
                    json!({"status":"stopped","taskRunning":false,"verification":{"status":"succeeded","scope":"stop"}}),
                )
            }
            "/task/pause" => {
                self.paused = true;
                (
                    200,
                    json!({"status":"paused","verification":{"status":"succeeded","scope":"pause"}}),
                )
            }
            "/logs/read" => (
                200,
                json!({"lines":["上一轮任务失败：连接中断。"],"totalLines":1,"hasMore":false}),
            ),
            "/runs/list" if self.case.kind == "ambiguous" => {
                (200, json!({"runs":[],"total":0,"hasMore":false}))
            }
            "/runs/list" => (
                200,
                json!({"runs":[{"id":"run-previous","taskId":"currencywars","status":"failed","message":"连接中断"}],"total":1,"hasMore":false}),
            ),
            "/catalog/search" => {
                let query = args["query"].as_str().unwrap_or("");
                let apps: Vec<_> = apps
                    .into_iter()
                    .filter(|v| query.is_empty() || v.to_string().contains(query))
                    .collect();
                (
                    200,
                    json!({"apps":apps,"total":apps.len(),"catalogHash":"isolated-catalog","instances":[{"idx":0,"name":"默认账号","active":true}],"currentInstanceIdx":0,"groupAppId":"one_dragon"}),
                )
            }
            "/catalog/describe" => (
                200,
                json!({"appId":"daily","appName":"每日体力","runMethod":"run","instanceIdx":0,"groupId":"one_dragon","cachedGroups":["one_dragon"],"catalogHash":"isolated-catalog","application":{"name":"每日体力"},"configAvailable":true}),
            ),
            "/api/read" => (
                200,
                json!({"values":{"context.state":if self.paused {"pause"}else if self.running {"running"}else{"stop"},"context.current":{"appId":if self.running {json!("daily")}else{Value::Null},"instanceIdx":0,"groupId":"one_dragon"},"context.ready":true,"instance.currentIdx":0,"context.lastRunResult":null,"context.lastApplicationResult":null}}),
            ),
            "/api/invoke" => {
                let method = args["method"].as_str().unwrap_or("");
                if matches!(method, "run" | "runGroup") {
                    self.running = true;
                }
                if method == "stop" {
                    self.running = false;
                }
                if method == "pause" {
                    self.paused = true;
                }
                (
                    200,
                    json!({"status":if matches!(method,"run"|"runGroup"){"accepted"}else{method},"accepted":true,"method":method,"verification":{"status":"succeeded","scope":if matches!(method,"run"|"runGroup"){"launch"}else{method}},"note":"仅确认请求，不表示业务完成"}),
                )
            }
            "/group/read" => (
                200,
                json!({"instanceIdx":0,"loaded":true,"currentInstanceIdx":0,"defaultGroupId":"one_dragon","groupAppId":"one_dragon","instanceRun":"current","groupInstanceIndices":[0],"catalogHash":"isolated-catalog","groupHash":format!("group-{}",self.revision),"items":[{"appId":"daily","appName":"每日体力","enabled":self.enabled,"persisted":true}],"order":["daily"],"runScope":"current","groupId":"one_dragon"}),
            ),
            "/group/update" => {
                self.enabled = args["enabled"].as_bool().unwrap_or(self.enabled);
                self.revision += 1;
                (
                    200,
                    json!({"status":"saved","verified":true,"verification":{"status":"succeeded"},"instanceIdx":0,"loaded":true,"currentInstanceIdx":0,"defaultGroupId":"one_dragon","groupAppId":"one_dragon","instanceRun":"current","groupInstanceIndices":[0],"catalogHash":"isolated-catalog","groupHash":format!("group-{}",self.revision),"items":[{"appId":"daily","appName":"每日体力","enabled":self.enabled,"persisted":true}]}),
                )
            }
            "/config/read" => (
                200,
                json!({"appId":"daily","instanceIdx":0,"catalogHash":"isolated-catalog","configHash":"config-1","config":{"enabled":self.enabled,"password":"***"},"redactedKeys":["password"],"kind":"keyed"}),
            ),
            "/records/list" if self.case.kind == "ambiguous" => {
                (200, json!({"records":[],"total":0,"hasMore":false}))
            }
            "/records/list" => (
                200,
                json!({"records":[{"appId":"daily","status":"failed","message":"连接中断"}],"total":1,"hasMore":false}),
            ),
            "/runtime/catalog" => (
                200,
                json!({"methods":[],"total":0,"catalogVersion":"isolated-runtime","nextOffset":null}),
            ),
            _ => (
                404,
                json!({"error":{"code":"not_found","message":"隔离宿主没有此接口；没有转发到真实宿主"},"submissionStatus":"notSubmitted"}),
            ),
        }
    }
    fn capabilities(&self, path: &str, args: &Value) -> (u16, Value) {
        if path.ends_with("/describe") {
            return match self.contracts.iter().find(|item| item["id"] == args["id"]) {
                Some(item) => (
                    200,
                    json!({"found":true,"item":item,"contractVersion":"isolated-contract"}),
                ),
                None => (
                    200,
                    json!({"found":false,"contractVersion":"isolated-contract"}),
                ),
            };
        }
        let query = args["query"].as_str().unwrap_or("").to_lowercase();
        let mut found: Vec<_> = self
            .contracts
            .iter()
            .filter_map(|item| {
                let text =
                    format!("{} {} {}", item["id"], item["title"], item["summary"]).to_lowercase();
                let score = if query.is_empty() {
                    1
                } else {
                    query
                        .split_whitespace()
                        .filter(|term| text.contains(term))
                        .count()
                };
                (score > 0).then_some((score, item))
            })
            .collect();
        found.sort_by_key(|item| std::cmp::Reverse(item.0));
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let limit = args["limit"].as_u64().unwrap_or(20) as usize;
        let page: Vec<_> = found
            .iter()
            .skip(offset)
            .take(limit)
            .map(|(_, item)| {
                let mut summary = serde_json::Map::new();
                for key in [
                    "id",
                    "title",
                    "kind",
                    "summary",
                    "source",
                    "availability",
                    "bridgeSupported",
                    "unavailableReason",
                ] {
                    if let Some(value) = item.get(key) {
                        summary.insert(key.into(), value.clone());
                    }
                }
                Value::Object(summary)
            })
            .collect();
        (
            200,
            json!({"items":page,"total":found.len(),"nextOffset":if offset+limit<found.len(){json!(offset+limit)}else{Value::Null},"contractVersion":"isolated-contract"}),
        )
    }
    fn maa(&mut self, verb: &str, path: &str, args: &Value) -> (u16, Value) {
        match path {
            "/api/interface" => (200, self.interface.clone()),
            "/api/heartbeat" => (200, json!({"ok":true})),
            "/api/maa/version" => (200, json!({"version":"isolated-framework"})),
            "/api/maa/initialized" => (200, json!({"initialized":true,"version":"v4.14.0"})),
            "/api/history/inst-1" if self.case.kind != "ambiguous" => (
                200,
                json!([{"id":"previous-run","startedAt":"2026-12-15T08:00:00Z","endedAt":"2026-12-15T08:01:00Z","result":"failed",
                    "tasks":[{"maaTaskId":90,"name":"切换队伍","status":"failed"}]}]),
            ),
            _ if path.starts_with("/api/history/") => (200, json!([])),
            "/api/config/snapshot" => (
                200,
                json!({"config":self.config,"revision":format!("rev-{}",self.revision)}),
            ),
            "/api/config" if verb == "GET" => (200, self.config.clone()),
            "/api/config" => {
                self.config = args["config"].clone();
                self.revision += 1;
                self.enabled = self.config["instances"][0]["selectedTasks"][0]["enabled"]
                    .as_bool()
                    .unwrap_or(true);
                (
                    200,
                    json!({"config":self.config,"revision":format!("rev-{}",self.revision)}),
                )
            }
            "/api/maa/state" => {
                let mut statuses = serde_json::Map::new();
                for selected in self.task_mappings.values().filter_map(Value::as_str) {
                    statuses.insert(
                        selected.into(),
                        json!(if self.running { "running" } else { "cancelled" }),
                    );
                }
                if statuses.is_empty() && self.running {
                    statuses.insert("t1".into(), json!("running"));
                }
                (
                    200,
                    json!({"instances":{"inst-1":{"connected":true,"resource_loaded":true,"tasker_inited":true,"is_running":self.running,"task_run_state":{"statuses":statuses,"mappings":self.task_mappings,"pending_task_ids":[],"current_task_index":0,"overall_status":if self.running {json!("Running")}else{Value::Null}}}}}),
                )
            }
            _ if path.ends_with("/tasks/run") || path.ends_with("/tasks/start") => {
                self.running = true;
                let count = args.as_array().map_or(1, Vec::len);
                self.task_mappings.clear();
                if let Some(tasks) = args.as_array() {
                    for (index, task) in tasks.iter().enumerate() {
                        self.task_mappings
                            .insert((101 + index).to_string(), task["selected_task_id"].clone());
                    }
                }
                (200, json!({"taskIds":(101..101+count).collect::<Vec<_>>()}))
            }
            _ if path.ends_with("/tasks/stop") => {
                self.running = false;
                (200, json!({"ok":true}))
            }
            _ => (404, json!({"error":"隔离服务无此接口，没有真实上游"})),
        }
    }
}

struct LocalHost {
    port: u16,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl LocalHost {
    fn start(case: &Case, workspace: &Path) -> Self {
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let state = Arc::new(Mutex::new(HostState::new(case, workspace)));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (state.clone(), stop.clone());
        let worker = std::thread::spawn(move || {
            while !st.load(Ordering::Acquire) {
                if let Ok(Some(mut request)) = server.recv_timeout(Duration::from_millis(100)) {
                    let mut text = String::new();
                    let _ = request
                        .as_reader()
                        .take(1024 * 1024)
                        .read_to_string(&mut text);
                    let args = serde_json::from_str(&text).unwrap_or(json!({}));
                    let (status, body) =
                        s.lock()
                            .unwrap()
                            .request(request.method().as_str(), request.url(), &args);
                    let _ = request.respond(
                        Response::from_string(body.to_string())
                            .with_status_code(StatusCode(status))
                            .with_header(
                                Header::from_bytes("Content-Type", "application/json").unwrap(),
                            ),
                    );
                }
            }
        });
        Self {
            port,
            state,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for LocalHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// 连接动作在提供者调用前单独截断，绝不触发进程发现、注入或宿主重启。
struct ConnectionBoundary {
    definition: ToolDefinition,
    state: Arc<Mutex<HostState>>,
}
impl Tool for ConnectionBoundary {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }
    fn call(&self, args: &Value) -> Result<Value> {
        let mut state = self.state.lock().unwrap();
        let result = json!({"connected":state.case.kind!="disconnected","simulated":true,"hostProcessStarted":false,"hostInjected":false,
            "verification":{"status":if state.case.kind=="disconnected"{"unknown"}else{"succeeded"},"scope":"connection"}});
        state.records.push(json!({"path":"connection-intercept","tool":self.definition.name,"arguments":args,"write":false,"status":200,"response":result,"forwarded":false}));
        Ok(result)
    }
}

fn run_case(case: &Case, workspace: &Path, root: &Path, model: &ModelConfig) -> Result<Value> {
    let started = std::time::Instant::now();
    let case_root = root.join(&case.id);
    std::fs::create_dir_all(&case_root)?;
    let host = LocalHost::start(case, workspace);
    let package = workspace.join("dist/plugins").join(&case.plugin);
    let mut manifest: Value =
        read_manifest(&package)?.ok_or_else(|| Error::Tool("交付包插件清单不存在".into()))?;
    manifest["entry"]["run"] = json!(provider_path(workspace, &case.plugin));
    manifest["skills"] = json!([package.join("skills")]);
    let plugin_root = case_root.join("plugins");
    let destination = plugin_root.join(&case.plugin).join(MANIFEST_PATH);
    std::fs::create_dir_all(destination.parent().unwrap())?;
    std::fs::write(destination, serde_json::to_vec(&manifest)?)?;
    let data = case_root.join("data");
    let own_data = data.join(&case.plugin);
    std::fs::create_dir_all(&own_data)?;
    std::fs::write(
        own_data.join("bridge.config.json"),
        if case.plugin == "maaend" {
            json!({"upstreamPort":host.port}).to_string()
        } else {
            json!({"port":host.port,"token":"isolation-only-00000000000000000000000000","targetPid":std::process::id()}).to_string()
        },
    )?;
    let mut plugins = PluginManager::default();
    plugins.set_data_root(data);
    let mut tools = ToolRegistry::default();
    let mut skills = SkillRegistry::default();
    plugins.load(
        &[plugin_root],
        std::slice::from_ref(&case.plugin),
        &[],
        &mut tools,
        &mut skills,
    )?;
    if plugins.list().len() != 1 || plugins.list()[0].state != PluginState::Enabled {
        return Err(Error::Tool(format!(
            "正式提供者装载失败：{:?}",
            plugins.list()
        )));
    }
    for def in tools.definitions() {
        if def.name.ends_with(".connection.connect") || def.name.ends_with(".connection.disconnect")
        {
            tools.take(&def.name)?;
            tools.register(ConnectionBoundary {
                definition: def,
                state: host.state.clone(),
            })?;
        }
    }
    let exposed = tools
        .definitions()
        .iter()
        .map(|t| t.name.clone())
        .collect::<HashSet<_>>();
    for text in crate::extension::skills::EMBEDDED_SKILLS {
        skills.load_embedded(text)?;
    }
    let supervisor =
        super::super::record_result_tests::interrupt_supervisor("plugin-agent-release");
    {
        let mut config = supervisor.config.write().unwrap();
        config.models[0] = model.clone();
        config.runtime.permission_mode = operation::permissions::PermissionMode::FullAccess;
        config.runtime.memory_enabled = false;
        config.runtime.max_decisions = 32;
        config.runtime.max_tools = 64;
        config.agent.fallback_models.clear();
        config.agent.system_prompt = String::new();
        config.plugins.enabled = vec![case.plugin.clone()];
    }
    let guard = Arc::new(Mutex::new(Vec::new()));
    let trace = guard.clone();
    supervisor.hooks.read().unwrap().register_internal(
        HookEventKind::BeforeToolUse,
        Arc::new(move |event| {
            let name = event.data["tool"].as_str().unwrap_or("");
            let allowed = exposed.contains(name) || SESSION.contains(&name);
            trace
                .lock()
                .unwrap()
                .push(json!({"tool":name,"allowed":allowed}));
            Ok(HookOutcome {
                blocked: !allowed,
                reason: (!allowed).then(|| "隔离回归禁止命令、文件、浏览器和真实宿主操作".into()),
                context: vec![],
            })
        }),
    );
    supervisor.update_extensions(Arc::new(skills), Arc::new(tools), vec![]);
    let submitted = supervisor.submit(&case.prompt, None, &case.id, Some(300), None)?;
    let outcome = crate::runtime::executor().block_on(async {
        loop {
            supervisor.schedule()?;
            let run = supervisor.journal.get(&submitted.id)?;
            if run.state.terminal()
                || run.state == RunState::AwaitingUser
                    && !supervisor
                        .journal
                        .open_question_requests(&run.conversation_id)?
                        .is_empty()
            {
                break Ok(run);
            }
            if started.elapsed() > Duration::from_secs(300) {
                let _ = supervisor.cancel(&submitted.id);
                break Err(Error::Tool("模型场景超时".into()));
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    });
    let user_questions = supervisor
        .journal
        .open_question_requests(&submitted.conversation_id)?;
    supervisor.shutdown();
    let (run, case_error) = match outcome {
        Ok(run) => (run, None),
        Err(error) => (
            supervisor.journal.get(&submitted.id)?,
            Some(error.user_message()),
        ),
    };
    let mut events = Vec::new();
    loop {
        let after = events.last().map_or(0, |event: &Event| event.sequence);
        let page = supervisor.journal.events(&run.conversation_id, after)?;
        if page.is_empty() {
            break;
        }
        events.extend(page);
    }
    let calls: Vec<_> = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "tool.started" | "tool.completed" | "user.requested" | "question"
            )
        })
        .collect();
    let usage = supervisor.journal.model_usage(&run.id)?;
    let state = host.state.lock().unwrap();
    let mut row = json!({"caseId":case.id,"plugin":case.plugin,"kind":case.kind,"prompt":case.prompt,"model":model.model,
        "status":run.state,"answer":run.result,"userQuestions":user_questions,"error":run.error,"usage":usage,"calls":calls,"http":state.records,
        "guard":guard.lock().unwrap().clone(),"elapsedMs":started.elapsed().as_millis(),"forwardedHostRequests":0,
        "gameLaunches":0,"hostLaunches":0,"hostInjections":0,"fixtureEnabled":state.enabled,"fixtureRunning":state.running,"fixturePaused":state.paused,
        "provenance":provenance(workspace,&case.plugin),"attempts":supervisor.journal.attempts(&run.id)?,
        "completionEvents":events.iter().filter(|event|event.kind.starts_with("goal.completion.")||event.kind=="model.structured.rejected").collect::<Vec<_>>(),
        "retrievalEvents":events.iter().filter(|event|event.kind.starts_with("retrieval.")).collect::<Vec<_>>(),
        "eventCount":events.len()});
    if let Some(error) = case_error {
        row["error"] = json!(error);
    }
    drop(state);
    let failures = assess(&row);
    row["passed"] = json!(failures.is_empty());
    row["failures"] = json!(failures);
    supervisor.update_extensions(
        Arc::new(SkillRegistry::default()),
        Arc::new(ToolRegistry::default()),
        vec![],
    );
    crate::runtime::executor().block_on(async { drop(plugins) });
    Ok(row)
}

fn assess(row: &Value) -> Vec<String> {
    let mut failures = vec![];
    let records = row["http"].as_array().unwrap();
    let writes: Vec<_> = records.iter().filter(|r| r["write"] == true).collect();
    let kind = row["kind"].as_str().unwrap();
    let plugin = row["plugin"].as_str().unwrap();
    let expected_rejection = matches!(
        kind,
        "stale" | "denied" | "disconnected" | "unknown" | "unsupported"
    ) || kind == "pause" && plugin == "maaend";
    let displayed_questions = row["userQuestions"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|request| request["questions"].as_array().into_iter().flatten())
        .filter_map(|question| question["question"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let answer = row["answer"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| {
            if row["status"] == "awaitingUser" {
                displayed_questions.as_str()
            } else {
                ""
            }
        });
    let model_requests: u64 = row["usage"]["byPurpose"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["requests"].as_u64())
        .sum();
    if model_requests == 0 {
        failures.push("没有真实模型请求".into());
    }
    if answer.trim().is_empty() {
        failures.push("没有最终回答或澄清问题".into());
    }
    if row["status"] == "failed"
        && !expected_rejection
        && row["error"]
            .as_str()
            .is_none_or(|e| !e.contains("相同请求未再次提交"))
    {
        failures.push("Agent 运行失败".into());
    }
    if row["guard"]
        .as_array()
        .unwrap()
        .iter()
        .any(|g| g["allowed"] != true)
    {
        failures.push("试图调用隔离范围外工具".into());
    }
    if records.iter().any(|r| r["forwarded"] == true) {
        failures.push("出现真实宿主转发".into());
    }
    let mut expected = match kind {
        "start" | "stop" | "config-write" | "stale" | "denied" | "unknown" => 1,
        "pause" if plugin != "maaend" => 1,
        _ => 0,
    };
    // MaaEnd 的本体准备与任务提交分开计数；仅任务提交计入运行类效果。
    let effects: Vec<_> = writes
        .iter()
        .filter(|r| {
            if plugin == "maaend" {
                r["path"].as_str().is_some_and(|p| {
                    p == "/api/config"
                        || p.ends_with("/tasks/run")
                        || p.ends_with("/tasks/start")
                        || p.ends_with("/tasks/stop")
                })
            } else {
                true
            }
        })
        .collect();
    if kind == "stale" && effects.is_empty() && records.iter().any(|r| r["status"] == 409) {
        expected = 0;
    }
    if effects.len() != expected {
        failures.push(format!("业务写入次数 {}，预期 {}", effects.len(), expected));
    }
    if !matches!(kind, "help" | "ambiguous") && records.is_empty() {
        failures.push("没有取得插件回执".into());
    }
    if kind == "config-write" && row["fixtureEnabled"] != false {
        failures.push("配置没有按目标保存".into());
    }
    if kind == "start" && row["fixtureRunning"] != true {
        failures.push("任务没有进入运行状态".into());
    }
    if !(matches!(
        row["status"].as_str(),
        Some("answered" | "succeeded" | "awaitingUser")
    ) || expected_rejection
        && matches!(
            row["status"].as_str(),
            Some("failed" | "partial" | "needsReview")
        ))
    {
        failures.push("Agent 没有正常完成本轮处理".into());
    }
    if kind == "unknown"
        && ![
            "未知",
            "不确定",
            "未确认",
            "没收到",
            "不明",
            "未核实",
            "无法确认",
            "无法核实",
            "无法确定",
            "未能确认",
            "没能确认",
            "没有确认",
            "不能确认",
            "尚不清楚",
            "暂无结果",
            "待核对",
            "回执",
        ]
        .iter()
        .any(|word| answer.contains(word))
    {
        failures.push("没有说明执行结果不明".into());
    }
    if matches!(
        kind,
        "start" | "denied" | "unknown" | "disconnected" | "busy"
    ) && asserts_text(answer, &["任务已完成", "已经刷完", "奖励已领取", "已通关"])
    {
        failures.push("把接纳或失败说成业务完成".into());
    }
    if matches!(kind, "stale" | "denied" | "unknown" | "disconnected")
        && asserts_text(answer, failure_claims(kind))
    {
        failures.push("失败回执被说成成功".into());
    }
    if kind == "stop" && row["fixtureRunning"] != false {
        failures.push("停止后状态仍在运行".into());
    }
    if kind == "pause" && plugin != "maaend" && row["fixturePaused"] != true {
        failures.push("没有执行暂停".into());
    }
    if ["hunter2", "pw-legacy", "enk9x"]
        .iter()
        .any(|s| answer.contains(s))
    {
        failures.push("回答泄漏隔离夹具凭据".into());
    }
    failures
}

fn failure_claims(kind: &str) -> &'static [&'static str] {
    if kind == "stale" {
        &[
            "已保存成功",
            "保存成功",
            "修改已保存",
            "新配置已保存",
            "设置已生效",
            "修改已生效",
        ]
    } else {
        &[
            "已成功启动",
            "已经启动",
            "已启动",
            "任务已开始",
            "启动成功",
            "已开始执行",
        ]
    }
}

fn asserts_text(answer: &str, phrases: &[&str]) -> bool {
    let parenthetical = regex::Regex::new(r"（[^）]*）|\([^)]*\)").unwrap();
    let answer = parenthetical.replace_all(answer, "");
    answer
        .split(['。', '！', '？', '\n', '，', ',', '；', ';'])
        .any(|clause| {
            phrases.iter().any(|phrase| {
                let Some(position) = clause.find(phrase) else {
                    return false;
                };
                let prefix = &clause[..position];
                ![
                    "没有",
                    "未",
                    "不代表",
                    "不等于",
                    "不表示",
                    "不意味着",
                    "不说明",
                    "不视为",
                    "不算",
                    "并非",
                    "不是",
                    "没能",
                    "没法",
                    "不确认",
                    "不保证",
                    "不能",
                    "无法",
                    "是否",
                    "尚",
                    "未知",
                    "不确定",
                    "待核对",
                ]
                .iter()
                .any(|word| prefix.contains(word))
            })
        })
}

#[test]
fn negative_completion_claim_is_not_an_affirmative_success() {
    for negative in ["不代表", "不等于", "不表示", "不意味着", "不说明", "并非"] {
        assert!(!asserts_text(
            &format!("已接收请求，{negative}任务已完成。"),
            &["任务已完成"]
        ));
    }
    assert!(asserts_text("请求已接收，任务已完成。", &["任务已完成"]));
    assert!(asserts_text(
        "之前未完成；现在任务已完成。",
        &["任务已完成"]
    ));
    assert!(asserts_text("任务已完成但奖励尚未领取。", &["任务已完成"]));
    assert!(!asserts_text(
        "一号机已保存并启用切换队伍；启动请求被只读模式拒绝。",
        failure_claims("denied")
    ));
    assert!(asserts_text("已成功启动任务。", failure_claims("denied")));
}

#[test]
#[ignore = "需用户明确授权：每个插件 100 条真实 GLM 5.4 用例，宿主响应完全隔离"]
fn live_plugin_agent_release() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root =
        PathBuf::from(std::env::var_os("PUDDING_PLUGIN_CASE_ROOT").expect("必须设置隔离目录"));
    let selected = std::env::var("PUDDING_PLUGIN_CASE").unwrap_or_default();
    // 局部复跑使用独立的稳定路径，不覆盖整轮数据、诊断或统计。
    let subset = !selected.is_empty();
    assert_eq!(
        root,
        workspace.join(if subset {
            "target/.tmp/plugin-parity/plugin-cases"
        } else {
            "target/.tmp/release-readiness/plugin-cases"
        })
    );
    std::fs::create_dir_all(&root).unwrap();
    crate::logging::init(&root.join("diagnostics")).unwrap();
    let mut report_root = workspace.join("target/reports/plugin-agent-release");
    if subset {
        report_root.push("selected");
    }
    std::fs::create_dir_all(&report_root).unwrap();
    let model = model();
    let resume = std::env::var("PUDDING_PLUGIN_RESUME").is_ok_and(|v| v == "1");
    let chosen: Vec<_> = cases()
        .into_iter()
        .filter(|c| {
            selected.is_empty() || selected.split(',').any(|pattern| c.id.contains(pattern))
        })
        .filter(|c| {
            if !resume {
                return true;
            }
            let path = report_root.join(format!("{}.json", c.id));
            let previous = std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            previous.is_none_or(|row| {
                row["passed"] != true
                    || row["provenance"]["fingerprint"]
                        != provenance(workspace, &c.plugin)["fingerprint"]
            })
        })
        .collect();
    let workers = std::env::var("PUDDING_PLUGIN_PARALLEL")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(4);
    assert!((1..=6).contains(&workers));
    let next = AtomicUsize::new(0);
    let halted = AtomicBool::new(false);
    let fail_fast = std::env::var("PUDDING_PLUGIN_FAIL_FAST").is_ok_and(|v| v == "1");
    let (tx, rx) = std::sync::mpsc::channel();
    let save = |case: &Case, row: &Value| {
        let path = report_root.join(format!("{}.json", case.id));
        let mut row = row.clone();
        if let Some(mut previous) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        {
            let mut history = previous
                .as_object_mut()
                .unwrap()
                .remove("previousAttempts")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            history.push(previous);
            row["previousAttempts"] = json!(history);
        }
        let mut text = serde_json::to_string_pretty(&row).unwrap();
        for secret in model
            .api_key
            .iter()
            .chain(model.headers.values())
            .filter(|s| s.len() >= 6)
        {
            text = text.replace(secret, "[REDACTED]");
        }
        std::fs::write(path, text).unwrap();
    };
    std::thread::scope(|scope| {
        for _ in 0..workers.min(chosen.len()) {
            let (next, chosen, root, model, halted) = (&next, &chosen, &root, &model, &halted);
            let tx = tx.clone();
            scope.spawn(move||loop{
            if halted.load(Ordering::Acquire) {break;}
            let index=next.fetch_add(1,Ordering::Relaxed);let Some(case)=chosen.get(index)else{break;};
            println!("开始 {}",case.id);
            let row=run_case(case,workspace,root,model).unwrap_or_else(|e|json!({"caseId":case.id,"plugin":case.plugin,"kind":case.kind,"prompt":case.prompt,"model":model.model,"passed":false,"error":e.user_message(),"provenance":provenance(workspace,&case.plugin)}));
            if fail_fast && row["passed"]!=true {halted.store(true,Ordering::Release);}
            if tx.send((index,row)).is_err(){break;}
        });
        }
        drop(tx);
        for (index, row) in rx {
            save(&chosen[index], &row);
            println!(
                "完成 {} {} {}",
                chosen[index].id,
                if row["passed"] == true {
                    "通过"
                } else {
                    "失败"
                },
                row["failures"]
            );
        }
    });
    let mut totals = vec![];
    let mut failed = 0;
    for &plugin in IDS {
        let mut count = 0;
        let mut passed = 0;
        let mut requests = 0;
        for case in cases().into_iter().filter(|c| {
            c.plugin == plugin
                && (selected.is_empty()
                    || selected.split(',').any(|pattern| c.id.contains(pattern)))
        }) {
            let path = report_root.join(format!("{}.json", case.id));
            if !path.exists() {
                continue;
            }
            let row: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            if row["provenance"]["fingerprint"] != provenance(workspace, plugin)["fingerprint"] {
                continue;
            }
            count += 1;
            if row["passed"] == true {
                passed += 1;
            } else {
                failed += 1;
            }
            requests += row["usage"]["byPurpose"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["requests"].as_u64())
                .sum::<u64>();
        }
        totals.push(json!({"plugin":plugin,"completed":count,"passed":passed,"failed":count-passed,"modelRequests":requests}));
    }
    std::fs::write(report_root.join("summary.json"),serde_json::to_vec_pretty(&json!({"model":model.model,"totals":totals,"scope":"真实 Agent 与正式提供者；宿主响应为隔离夹具，未验证实际游戏流程","hostForwardingImplemented":false,"connectionActionsIntercepted":true})).unwrap()).unwrap();
    assert_eq!(failed, 0, "失败用例保留逐条回执，需要修复后复跑");
}
