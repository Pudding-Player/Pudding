//! 隔离验收入口。通过标准输入输出驱动真实控制器和定时队列，系统登记保存在本进程。
use pudding::{
    Error, Result,
    app::AppController,
    extension::{Tool, ToolDefinition, ToolEffect, ToolRegistry, providers::WEB_PROVIDER},
    runtime::workspace,
    scheduler::{digest, model::Schedule, system::TaskBackend},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct IsolatedTasks {
    registrations: Mutex<HashMap<String, String>>,
}

impl TaskBackend for IsolatedTasks {
    fn ensure_available(&self) -> Result<()> {
        Ok(())
    }

    fn desktop_available(&self) -> bool {
        true
    }

    fn apply(&self, schedule: &Schedule) -> Result<String> {
        let mut registrations = self.registrations.lock().unwrap();
        if registrations.get(&schedule.id) != schedule.system_hash.as_ref() {
            return Err(Error::Conflict("隔离登记已改变".into()));
        }
        let hash = digest(&(
            &schedule.id,
            schedule.revision,
            schedule.enabled,
            &schedule.trigger,
        ))?;
        registrations.insert(schedule.id.clone(), hash.clone());
        Ok(hash)
    }

    fn delete(&self, schedule: &Schedule) -> Result<()> {
        self.verify(schedule)?;
        self.registrations.lock().unwrap().remove(&schedule.id);
        Ok(())
    }

    fn verify(&self, schedule: &Schedule) -> Result<()> {
        let registered = self.registrations.lock().unwrap();
        if schedule.system_hash.is_some()
            && registered.get(&schedule.id) == schedule.system_hash.as_ref()
        {
            Ok(())
        } else {
            Err(Error::Conflict("未找到匹配的隔离登记".into()))
        }
    }
}

struct IsolatedRead {
    tool: Arc<dyn Tool>,
    root: PathBuf,
    config: PathBuf,
}

impl IsolatedRead {
    fn validate(&self, raw: &str, list_only: bool) -> Result<()> {
        let path = workspace::resolve(&self.root, raw)?.canonicalize()?;
        if !path.starts_with(&self.root)
            || path == self.config
            || path.starts_with(self.root.join("data"))
            || (!list_only && path == self.root)
        {
            return Err(Error::Tool("只允许读取隔离业务资料".into()));
        }
        Ok(())
    }
}

impl Tool for IsolatedRead {
    fn definition(&self) -> ToolDefinition {
        self.tool.definition()
    }

    fn call(&self, arguments: &Value) -> Result<Value> {
        let name = self.definition().name;
        if let Some(path) = arguments["path"].as_str() {
            self.validate(path, name == "workspace.list")?;
        }
        if matches!(name.as_str(), "workspace.read_many" | "workspace.search")
            && let Some(paths) = arguments["paths"].as_array()
        {
            for path in paths {
                self.validate(path.as_str().unwrap_or_default(), false)?;
            }
        }
        if name == "workspace.list" && arguments.get("path").is_none() {
            self.validate("", true)?;
        }
        self.tool.call(arguments)
    }
}

fn isolated_tools(tools: ToolRegistry, config: &Path) -> Result<ToolRegistry> {
    let mut selected = ToolRegistry::default();
    let root = workspace::software_root(config).canonicalize()?;
    for definition in tools.definitions() {
        let name = &definition.name;
        let Some(tool) = tools.tool(name) else {
            continue;
        };
        if name.starts_with("workspace.") {
            if definition.execution.effect == ToolEffect::ReadOnly
                && name != "workspace.environment"
            {
                selected.register(IsolatedRead {
                    tool,
                    root: root.clone(),
                    config: config.to_path_buf(),
                })?;
            }
        } else if !name.starts_with("software_source.") {
            selected.register_shared(tool)?;
        }
    }
    Ok(selected)
}

#[derive(Deserialize)]
struct Request {
    op: String,
    #[serde(default)]
    params: Value,
}

fn dispatch(controller: &Arc<AppController>, request: Request) -> Result<Value> {
    let Request { op, params } = request;
    match op.as_str() {
        "audit.due" => {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| Error::Config("缺少定时任务 id".into()))?;
            return controller.enqueue_due_schedule(id);
        }
        "bootstrap"
        | "app.identity"
        | "run.submit"
        | "run.get"
        | "run.cancel"
        | "run.usage"
        | "run.input"
        | "run.question.answer"
        | "run.confirmExternalEnd"
        | "approval.respond"
        | "conversation.get"
        | "conversation.setModel"
        | "events.read"
        | "shortcut.save"
        | "shortcut.accept"
        | "shortcut.configure"
        | "workflow.get"
        | "workflow.list"
        | "workflow.run"
        | "workflow.validate" => {}
        "plugins.control"
            if matches!(
                params["action"].as_str(),
                Some("status" | "catalog" | "describe")
            ) => {}
        method if method.starts_with("scheduler.") => {}
        _ => return Err(Error::Config("隔离宿主未开放此操作".into())),
    }
    let mut response = controller.handle(&op, params, Arc::new(|_, _| {}))?;
    if op == "bootstrap"
        && let Some(models) = response["models"].as_array_mut()
    {
        for model in models {
            if let Some(fields) = model.as_object_mut() {
                fields.remove("apiKey");
            }
        }
    }
    Ok(response)
}

fn run(controller: &Arc<AppController>) -> Result<()> {
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let request = serde_json::from_str::<Request>(&line?);
        let finish = request.as_ref().is_ok_and(|request| request.op == "finish");
        let result = if finish {
            Ok(Value::Null)
        } else {
            request
                .map_err(Error::from)
                .and_then(|request| dispatch(controller, request))
        };
        let message = match result {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(error) => json!({"ok":false,"error":error.user_message()}),
        };
        writeln!(stdout, "{message}")?;
        stdout.flush()?;
        if finish {
            break;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let path = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| Error::Config("需要隔离 config.json 路径".into()))?,
    )
    .canonicalize()?;
    let audit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/.tmp")
        .canonicalize()?;
    let directory = path
        .parent()
        .ok_or_else(|| Error::Config("配置路径无效".into()))?;
    if !directory.starts_with(&audit_root) || directory == audit_root {
        return Err(Error::Config(
            "隔离配置必须位于 target/.tmp 的任务目录内".into(),
        ));
    }
    let raw: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let db = Path::new(raw["storage"]["database"].as_str().unwrap_or_default());
    if db.as_os_str().is_empty()
        || db
            .components()
            .any(|part| !matches!(part, Component::CurDir | Component::Normal(_)))
        || db.to_string_lossy().contains('$')
    {
        return Err(Error::Config(
            "验收数据库必须使用配置目录内的相对路径".into(),
        ));
    }
    for existing in directory
        .join(db)
        .ancestors()
        .take_while(|p| *p != directory)
    {
        if existing.try_exists()? && !existing.canonicalize()?.starts_with(directory) {
            return Err(Error::Config("验收数据库路径超出隔离目录".into()));
        }
    }
    if !raw["plugins"]["disabled"]
        .as_array()
        .is_some_and(|ids| ids.iter().any(|id| id == WEB_PROVIDER))
    {
        return Err(Error::Config("验收配置必须停用网络搜索".into()));
    }
    // 进程尚未启动后台线程，后续插件和系统工具同样使用此隔离目录。
    unsafe {
        pudding::data_directory::configure_process_temp(directory)?;
    }
    let controller = Arc::new(AppController::load_with_task_backend(
        &path,
        Arc::new(IsolatedTasks::default()),
        |tools| isolated_tools(tools, &path),
    )?);
    let result = run(&controller);
    controller.shutdown();
    result
}
