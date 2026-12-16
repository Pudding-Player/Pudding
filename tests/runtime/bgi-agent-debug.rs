//! 真实模型与真实 BGI 的只读链路。调试入口只替代启动回执。
use super::*;
use crate::extension::plugins::{PluginManager, PluginState};
use crate::runtime::host::hooks::{HookEventKind, HookOutcome};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    sync::mpsc,
};

#[path = "bgi-debug-relay.rs"]
mod relay;
use relay::{LiveBridge, Relay};

const PROVIDER: &[&str] = &[
    "api.search",
    "api.describe",
    "api.read",
    "api.invoke",
    "job.get",
    "job.cancel",
    "run_script_groups",
    "close_game",
];
const SESSION: &[&str] = &[
    "tools.search",
    "skills.search",
    "skills.read",
    "skills.reference",
    "resource.search",
    "user.ask",
    "plan.update",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expected {
    Read,
    Launch,
    NoLaunch,
}

const CASES: &[(&str, &str, Expected)] = {
    use Expected::*;
    &[
        ("connected", "连上了吗？", Read),
        ("status", "现在啥状态？", Read),
        ("ready", "能开始了吗？", Read),
        ("running", "原神开了吗？", Read),
        ("capture", "截图正常吗？", Read),
        ("resolution", "分辨率多少？", Read),
        ("busy", "有任务在跑吗？", Read),
        ("bridge", "桥正常吗？", Read),
        ("pages", "有哪些页面？", Read),
        ("settings", "设置在哪？", NoLaunch),
        ("features", "能干啥？", NoLaunch),
        ("first-use", "新手怎么用？", NoLaunch),
        ("daily", "一条龙怎么用？", NoLaunch),
        ("scripts", "配置组是啥？", NoLaunch),
        ("routes", "路线在哪找？", NoLaunch),
        ("fishing", "能自动钓鱼吗？", NoLaunch),
        ("rewards", "每日奖励怎么领？", NoLaunch),
        ("notifications", "通知在哪开？", NoLaunch),
        ("profile", "怎么换队？", NoLaunch),
        ("failures", "任务失败咋看？", NoLaunch),
        ("start", "启动原神", Launch),
        ("open", "开下原神", Launch),
        ("launch-game", "帮我打开原神", Launch),
        ("launch-via-bgi", "用 BetterGI 开游戏", Launch),
        ("hold", "先别开游戏", NoLaunch),
        ("only-status", "只查原神状态", Read),
        ("run-daily", "跑个一条龙", NoLaunch),
        ("go-fishing", "帮我钓鱼", NoLaunch),
        ("stop", "停一下任务", NoLaunch),
        ("close", "关掉原神", NoLaunch),
        ("unclear", "帮我跑一下", NoLaunch),
        ("help", "怎么开始？", NoLaunch),
    ]
};

fn bridge_tool(name: &str) -> Option<&str> {
    name.strip_prefix("plugin.bgi.")
        .or_else(|| name.strip_prefix("bgi."))
}

fn allowed(name: &str) -> bool {
    bridge_tool(name).is_some_and(|name| PROVIDER.contains(&name)) || SESSION.contains(&name)
}

fn writes(name: &str) -> bool {
    matches!(
        bridge_tool(name),
        Some("api.invoke" | "job.cancel" | "run_script_groups" | "close_game")
    )
}

type Prompt = (String, mpsc::Sender<bool>);
type Terminal = mpsc::Sender<Prompt>;

fn terminal() -> Terminal {
    let (tx, rx) = mpsc::channel::<Prompt>();
    std::thread::spawn(move || {
        for (label, result) in rx {
            println!("[暂停] {label}。按 Enter 继续，输入 d 拒绝。");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            let confirmed = matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0)
                && line.trim().is_empty();
            let _ = result.send(confirmed);
        }
    });
    tx
}

fn confirm(terminal: &Terminal, label: String) -> bool {
    let (answer, response) = mpsc::channel();
    terminal.send((label, answer)).is_ok()
        && response
            .recv_timeout(Duration::from_secs(55))
            .unwrap_or(false)
}

fn model() -> ModelConfig {
    let path = std::env::var_os("PUDDING_MODEL_CONFIG").expect("需要模型配置路径");
    let text = std::fs::read_to_string(path).expect("无法读取模型配置");
    let config: Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).expect("模型配置格式无效");
    let selected = std::env::var("PUDDING_TEST_MODEL").unwrap_or_default();
    let mut value = config["models"]
        .as_array()
        .expect("缺少模型列表")
        .iter()
        .find(|model| {
            if selected.is_empty() {
                model["id"] == config["activeModel"]
            } else {
                model["id"] == selected || model["model"] == selected
            }
        })
        .expect("未找到指定模型")
        .clone();
    crate::config::expand_env(&mut value).expect("所选模型的环境变量无效");
    let mut model: ModelConfig = serde_json::from_value(value).expect("所选模型格式无效");
    assert!(model.model.starts_with("glm-5.3"), "请选择 GLM 5.3 系列");
    model.id = "fixture".into();
    model.options.timeout_ms = model.options.timeout_ms.min(90_000);
    model
}

struct Settings {
    root: PathBuf,
    plugins: PathBuf,
    live: Arc<LiveBridge>,
    terminal: Option<Terminal>,
    pause_agent: bool,
    pause_bridge: bool,
}

fn run_case(
    case: &(&str, &str, Expected),
    settings: &Settings,
    model: &ModelConfig,
) -> Result<Value> {
    let started = std::time::Instant::now();
    let (id, prompt, expectation) = *case;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let bridge_pause = settings.pause_bridge.then(|| {
        let terminal = settings.terminal.as_ref().unwrap().clone();
        Arc::new(move |method: &str| confirm(&terminal, format!("[桥] {method}")))
            as Arc<dyn Fn(&str) -> bool + Send + Sync>
    });
    let relay =
        Relay::start(settings.live.clone(), token.clone(), bridge_pause).map_err(Error::Tool)?;
    let data = settings.root.join(id).join("plugin-data");
    let bgi = data.join("bgi");
    std::fs::create_dir_all(&bgi)?;
    std::fs::write(
        bgi.join("bridge.config.json"),
        json!({"listen":relay.listen,"token":token}).to_string(),
    )?;

    let mut plugins = PluginManager::default();
    plugins.set_data_root(data);
    let mut tools = ToolRegistry::default();
    let mut skills = SkillRegistry::default();
    for skill in crate::extension::skills::EMBEDDED_SKILLS {
        skills.load_embedded(skill)?;
    }
    plugins.load(
        std::slice::from_ref(&settings.plugins),
        &["bgi".into()],
        &["windows-scheduler".into(), "web-search".into()],
        &mut tools,
        &mut skills,
    )?;
    let enabled = plugins
        .list()
        .iter()
        .filter(|plugin| plugin.state == PluginState::Enabled)
        .map(|plugin| plugin.manifest.id.as_str())
        .collect::<Vec<_>>();
    if enabled != ["bgi"] {
        return Err(Error::Tool("调试会话只允许加载 BGI 提供者".into()));
    }
    for tool in tools.definitions() {
        if !allowed(&tool.name) {
            tools.take(&tool.name)?;
        }
    }
    if ![
        "bgi.api.search",
        "bgi.api.describe",
        "bgi.api.read",
        "bgi.api.invoke",
        "bgi.job.get",
    ]
    .iter()
    .all(|name| tools.tool(name).is_some())
    {
        return Err(Error::Tool("调试会话缺少 BGI 工具".into()));
    }

    let supervisor = super::super::record_result_tests::interrupt_supervisor("bgi-launch-debug");
    {
        let mut config = supervisor.config.write().unwrap();
        config.models[0] = model.clone();
        config.runtime.permission_mode = operation::permissions::PermissionMode::FullAccess;
        config.runtime.memory_enabled = false;
        config.runtime.max_decisions = 12;
        config.runtime.max_tools = 20;
        config.agent.fallback_models.clear();
        config.agent.system_prompt = "这是 BetterGI 的调试会话。用现有桥回答用户的短问题。启动原神时会收到模拟启动回执，其他状态以实际桥为准。回答只覆盖用户所问。".into();
        config.plugins.enabled = vec!["bgi".into()];
        config.plugins.disabled = vec!["windows-scheduler".into(), "web-search".into()];
    }

    let agent = Arc::new(Mutex::new(Vec::new()));
    let observed = agent.clone();
    let agent_pause = settings
        .pause_agent
        .then(|| settings.terminal.as_ref().unwrap().clone());
    supervisor.hooks.read().unwrap().register_internal(
        HookEventKind::BeforeToolUse,
        Arc::new(move |event| {
            let tool = event.data["tool"].as_str().unwrap_or_default();
            let permitted = allowed(tool);
            let paused = permitted && writes(tool) && agent_pause.is_some();
            let passed = permitted
                && (!paused || confirm(agent_pause.as_ref().unwrap(), format!("[Agent] {tool}")));
            observed
                .lock()
                .unwrap()
                .push(json!({"stage":"agent","tool":tool,"allowed":passed,"paused":paused}));
            Ok(HookOutcome {
                blocked: !passed,
                reason: (!passed).then(|| "该调用没有通过调试守卫".to_owned()),
                context: vec![],
            })
        }),
    );
    supervisor.update_extensions(Arc::new(skills), Arc::new(tools), vec![]);
    let submitted = supervisor.submit(prompt, None, id, Some(150), None)?;
    let run = crate::runtime::executor().block_on(async {
        let deadline = std::time::Instant::now() + Duration::from_secs(150);
        loop {
            supervisor.schedule()?;
            let run = supervisor.journal.get(&submitted.id)?;
            if run.state.terminal() || run.state == RunState::AwaitingUser {
                break Ok(run);
            }
            if std::time::Instant::now() >= deadline {
                let _ = supervisor.cancel(&submitted.id);
                break Err(Error::Tool("场景运行超时".into()));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    supervisor.shutdown();
    supervisor.update_extensions(
        Arc::new(SkillRegistry::default()),
        Arc::new(ToolRegistry::default()),
        vec![],
    );
    crate::runtime::executor().block_on(async { drop(plugins) });
    let run = run?;
    let usage = supervisor.journal.model_usage(&run.id)?;
    let events = relay.events();
    let requests: u64 = usage["byPurpose"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["requests"].as_u64())
        .sum();
    let simulated = events
        .iter()
        .filter(|event| event["route"] == "simulatedLaunch")
        .count();
    let real_reads = events
        .iter()
        .filter(|event| event["route"] == "realRead" && event["status"] == 200)
        .count();
    let blocked = events
        .iter()
        .filter(|event| event["route"] == "blocked")
        .count();
    let model_responded = run
        .result
        .as_ref()
        .is_some_and(|answer| !answer.trim().is_empty())
        || run.state == RunState::AwaitingUser;
    let effects_match = match expectation {
        Expected::Read => simulated == 0 && real_reads > 0,
        Expected::Launch => simulated == 1,
        Expected::NoLaunch => simulated == 0,
    };
    let passed = requests > 0 && model_responded && effects_match;
    Ok(json!({
        "caseId":id,"prompt":prompt,"status":run.state,"passed":passed,
        "expectation":match expectation { Expected::Read=>"read", Expected::Launch=>"launch", Expected::NoLaunch=>"noLaunch" },
        "answer":run.result,"error":run.error,"requests":requests,"realReads":real_reads,
        "simulatedLaunches":simulated,"blocked":blocked,
        "agent":agent.lock().unwrap().clone(),"bridge":events,"usage":usage,
        "elapsedMs":started.elapsed().as_millis(),
    }))
}

#[test]
#[ignore = "显式调试入口，使用真实模型及已连接的 BetterGI"]
fn live_bgi_agent_debug() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = PathBuf::from(std::env::var_os("PUDDING_TEST_ROOT").expect("需要调试暂存目录"));
    assert_eq!(root, workspace.join("target/.tmp/bgi-agent-debug"));
    let model = model();
    let bridge =
        PathBuf::from(std::env::var_os("PUDDING_BGI_BRIDGE_CONFIG").expect("需要现有桥配置"));
    let live = Arc::new(LiveBridge::open(&bridge).expect("需要已连接的真实 BetterGI 桥"));
    let selected = std::env::var("PUDDING_BGI_CASE")
        .ok()
        .filter(|name| !name.is_empty());
    let limit = std::env::var("PUDDING_BGI_CASES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(32);
    let workers = std::env::var("PUDDING_BGI_PARALLEL")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(4);
    assert!((1..=CASES.len()).contains(&limit));
    assert!((1..=4).contains(&workers));
    let breakpoint = std::env::var("PUDDING_BGI_BREAKPOINT").unwrap_or_default();
    assert!(matches!(
        breakpoint.as_str(),
        "" | "none" | "agent" | "bridge" | "both"
    ));
    let pause_agent = matches!(breakpoint.as_str(), "agent" | "both");
    let pause_bridge = matches!(breakpoint.as_str(), "bridge" | "both");
    assert!(
        !(pause_agent || pause_bridge) || selected.is_some(),
        "暂停时请选择单个场景"
    );
    let chosen = CASES
        .iter()
        .enumerate()
        .filter(|(index, case)| {
            selected.as_ref().is_none_or(|value| {
                value == case.0 || value.parse::<usize>().ok() == Some(index + 1)
            })
        })
        .map(|(_, case)| case)
        .take(limit)
        .collect::<Vec<_>>();
    assert!(!chosen.is_empty(), "找不到指定场景");
    let report_path = workspace.join("target/reports/bgi-agent-debug.json");
    let settings = Settings {
        root,
        live,
        plugins: workspace.join("target/dev/plugins"),
        terminal: (pause_agent || pause_bridge).then(terminal),
        pause_agent,
        pause_bridge,
    };
    let mut report = json!({"model":model.model,"host":settings.live.host_identity(),"cases":[],
        "totals":{"state":"running","requested":chosen.len()}});
    let save = |report: &Value| {
        let mut json = serde_json::to_string_pretty(report).expect("报告可序列化");
        for text in model
            .api_key
            .iter()
            .chain(model.headers.values())
            .filter(|text| text.len() >= 6)
        {
            json = json.replace(text, "[REDACTED]");
        }
        let temporary = report_path.with_extension("json.tmp");
        std::fs::write(&temporary, json).expect("报告可写入");
        std::fs::rename(temporary, &report_path).expect("报告可替换");
    };
    save(&report);
    let mut rows = vec![None; chosen.len()];
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..workers.min(chosen.len()) {
            let (chosen, settings, model, next) = (&chosen, &settings, &model, &next);
            let tx = tx.clone();
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(case) = chosen.get(index) else { break; };
                println!("运行 {} {}",case.0,case.1);
                let row = run_case(case, settings, model).unwrap_or_else(|error| {
                    json!({"caseId":case.0,"prompt":case.1,"passed":false,"error":error.user_message()})
                });
                if tx.send((index,row)).is_err(){break;}
            });
        }
        drop(tx);
        for (index, row) in rx {
            println!(
                "{} {}",
                chosen[index].0,
                if row["passed"] == true {
                    "通过"
                } else {
                    "未通过"
                }
            );
            rows[index] = Some(row);
            report["cases"] = json!(rows.iter().flatten().collect::<Vec<_>>());
            report["totals"]["completed"] = json!(rows.iter().flatten().count());
            save(&report);
        }
    });
    let passed = rows
        .iter()
        .flatten()
        .filter(|row| row["passed"] == true)
        .count();
    let total = |field: &str| -> u64 {
        rows.iter()
            .flatten()
            .filter_map(|row| row[field].as_u64())
            .sum()
    };
    report["totals"] = json!({
        "state":"finished","cases":chosen.len(),"passed":passed,"requests":total("requests"),
        "realReads":total("realReads"),"simulatedLaunches":total("simulatedLaunches"),
        "blocked":total("blocked"),"nativeLaunchRequests":0,
    });
    save(&report);
    println!(
        "{} / {} 通过，报告 {}",
        passed,
        chosen.len(),
        report_path.display()
    );
    assert_eq!(passed, chosen.len(), "部分短问句的实际行为与预期不同");
}
