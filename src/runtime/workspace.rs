//! 通用本机文件与命令工具：路径、读取、搜索与 PowerShell 执行。
//! 文件逻辑在 `workspace_io`，这里负责工具注册、shell 与环境信息。

#[path = "workspace_io.rs"]
mod workspace_io;
pub use workspace_io::{resolve, search_excluding};

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::{
    error::{Error, Result},
    extension::{
        FunctionTool, RiskLevel, ScopeKind, Tool, ToolDefinition, ToolEffect, ToolExecution,
        ToolRegistry,
    },
};

const WRITE_LIMIT: usize = 2 * 1024 * 1024;
const COMMAND_LIMIT: usize = 32 * 1024;
const MAX_TIMEOUT_MS: u64 = 3_600_000;
const DEFAULT_OUTPUT_LIMIT: usize = 256 * 1024;
const MAX_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// 产品主目录：`user/config.json` 的上两级，也就是安装目录或数据根。
pub fn software_root(config_path: &Path) -> PathBuf {
    let Some(parent) = config_path.parent() else {
        return PathBuf::from(".");
    };
    if parent.file_name().is_some_and(|name| name == "user") {
        parent.parent().unwrap_or(parent).to_path_buf()
    } else {
        parent.to_path_buf()
    }
}

#[derive(Clone)]
pub struct Workspace {
    root: PathBuf,
    config_path: PathBuf,
}

impl Workspace {
    pub fn from_config(config_path: &Path) -> Self {
        Self {
            root: software_root(config_path),
            config_path: std::path::absolute(config_path)
                .unwrap_or_else(|_| config_path.to_path_buf()),
        }
    }

    fn check_business_path(&self, raw: &str) -> Result<()> {
        let path = workspace_io::resolve(&self.root, raw)?;
        let protected = self
            .config_path
            .canonicalize()
            .unwrap_or_else(|_| self.config_path.clone());
        let same = if cfg!(windows) {
            path.to_string_lossy()
                .eq_ignore_ascii_case(&protected.to_string_lossy())
        } else {
            path == protected
        };
        if same {
            return Err(Error::Tool("本软件配置含连接凭据，请通过设置页管理；快捷任务请使用查找和读取入口的工具，不读取或覆盖内部配置文件。".into()));
        }
        Ok(())
    }

    fn write(&self, arguments: &Value) -> Result<Value> {
        self.check_business_path(arguments["path"].as_str().unwrap_or_default())?;
        let content = arguments["content"].as_str().unwrap_or("");
        if content.len() > WRITE_LIMIT {
            return Err(Error::Tool("写入内容超过 2 MiB 上限".into()));
        }
        let raw = arguments["path"].as_str().unwrap_or("");
        let path = workspace_io::resolve(&self.root, raw)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let expected = arguments["expectedSha256"].as_str();
        if path.exists() {
            let current = fs::read(&path)?;
            let actual = sha256(&current);
            let expected = expected.ok_or_else(|| {
                Error::Tool("目标已存在；必须先读取并提交 expectedSha256，未写入".into())
            })?;
            if actual != expected {
                return Err(Error::Stale(
                    "目标文件在读取后发生变化；未覆盖较新的内容，请重新读取".into(),
                ));
            }
        } else if expected.is_some() {
            return Err(Error::Stale(
                "目标文件已不存在；未按替换请求重新创建".into(),
            ));
        }
        let parent = path
            .parent()
            .ok_or_else(|| Error::Tool("写入路径无效".into()))?;
        let temporary = parent.join(format!(
            ".{}.{}.pudding-tmp",
            path.file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_default(),
            uuid::Uuid::new_v4()
        ));
        {
            use std::io::Write as _;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
        }
        if path.exists() {
            fs::remove_file(&path)?;
        }
        fs::rename(&temporary, &path)?;
        Ok(json!({
            "path": display_path(&self.root, &path),
            "absolutePath": path.to_string_lossy(),
            "sha256": sha256(content.as_bytes()),
            "bytes": content.len(),
        }))
    }

    fn delete(&self, arguments: &Value) -> Result<Value> {
        self.check_business_path(arguments["path"].as_str().unwrap_or_default())?;
        let path = workspace_io::resolve(&self.root, arguments["path"].as_str().unwrap_or(""))?;
        if path.parent().is_none_or(|parent| parent == path) {
            return Err(Error::Tool("拒绝删除盘符根目录".into()));
        }
        if !path.exists() {
            return Err(Error::Tool("目标不存在".into()));
        }
        let directory = path.is_dir();
        if directory {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
        Ok(json!({
            "path": display_path(&self.root, &path),
            "absolutePath": path.to_string_lossy(),
            "deleted": true,
            "directory": directory,
        }))
    }

    fn inspect_file(&self, arguments: &Value) -> Result<Value> {
        let raw = arguments["path"].as_str().unwrap_or_default();
        self.check_business_path(raw)?;
        let path = workspace_io::resolve(&self.root, raw)?;
        let meta = fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(Error::Tool("需要一个文件路径。".into()));
        }
        let mut result = json!({"path":display_path(&self.root,&path),"absolutePath":path,"bytes":meta.len(),
            "modifiedUnix":meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|time|time.as_secs())});
        #[cfg(windows)]
        if let Some(version) = file_version(&path) {
            result["fileVersion"] = json!(version);
        }
        if arguments["sha256"] == true {
            let mut file = fs::File::open(&path)?;
            let mut digest = Sha256::new();
            let mut buffer = [0; 65536];
            let mut remaining = meta.len();
            loop {
                let wanted = remaining.min(buffer.len() as u64) as usize;
                if wanted == 0 {
                    break;
                }
                let count = file.read(&mut buffer[..wanted])?;
                if count == 0 {
                    break;
                }
                digest.update(&buffer[..count]);
                remaining -= count as u64;
            }
            let observed = file.metadata()?;
            if remaining != 0
                || observed.modified()? != meta.modified()?
                || observed.len() != meta.len()
            {
                return Err(Error::Stale("文件在读取时发生变化，请重新检查。".into()));
            }
            result["sha256"] = json!(format!("{:x}", digest.finalize()));
        }
        Ok(result)
    }

    fn read_json(&self, arguments: &Value) -> Result<Value> {
        let raw = arguments["path"].as_str().unwrap_or_default();
        self.check_business_path(raw)?;
        workspace_io::read_json(&self.root, arguments)
    }

    fn shell_sync(&self, arguments: &Value) -> Result<Value> {
        crate::runtime::executor().block_on(self.shell(arguments, CancellationToken::new()))
    }

    async fn shell(&self, arguments: &Value, cancel: CancellationToken) -> Result<Value> {
        let command = arguments["command"].as_str().unwrap_or("").trim();
        if command.is_empty() {
            return Err(Error::Tool("PowerShell 命令为空".into()));
        }
        if command.len() > COMMAND_LIMIT {
            return Err(Error::Tool("PowerShell 命令超过 32 KiB 上限".into()));
        }
        let timeout_ms = arguments["timeoutMs"]
            .as_u64()
            .map(|ms| ms.clamp(1_000, MAX_TIMEOUT_MS));
        let output_limit = arguments["maxOutputChars"]
            .as_u64()
            .unwrap_or(DEFAULT_OUTPUT_LIMIT as u64)
            .clamp(1024, MAX_OUTPUT_LIMIT as u64) as usize;
        let cwd = match arguments["cwd"]
            .as_str()
            .filter(|cwd| !cwd.trim().is_empty())
        {
            Some(raw) => {
                let resolved = workspace_io::resolve(&self.root, raw)?;
                if !resolved.is_dir() {
                    return Err(Error::Tool(format!(
                        "cwd 不是有效目录：{}",
                        resolved.to_string_lossy()
                    )));
                }
                resolved
            }
            None => self.root.clone(),
        };

        let exe = powershell_executable()?;
        #[cfg(test)]
        eprintln!("workspace.shell runtime: {}", exe.display());
        let byte_limit = output_limit.saturating_mul(4);
        let payload = json!({
            "workspace": cwd.to_string_lossy(),
            "command": command,
        });
        let script = host_script(&STANDARD.encode(payload.to_string()));

        let mut process = tokio::process::Command::new(&exe);
        process
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                // 包装器保持 ASCII 单行；命令本体在 base64 JSON 中保留
                // 引号、中文与换行，避免 Windows 命令行再解析多行包装器。
                "-Command",
                &script,
            ])
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        crate::runtime::host::process::isolate_environment(&mut process);
        restore_common_environment(&mut process, &self.root)?;
        crate::runtime::host::process::hide_console(&mut process);
        let mut child = process.spawn()?;
        let mut observed = super::trace::current().map(|trace| {
            trace.handoff("workspace-tools", "exec-other", "启动 PowerShell", None);
            trace.activity("exec-other", "PowerShell · workspace.shell")
        });
        let constraint = crate::runtime::host::process::constrain_workspace_process(&child)?;
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let stdout_task = tokio::spawn(drain_bounded(stdout.take(), byte_limit));
        let stderr_task = tokio::spawn(drain_bounded(stderr.take(), byte_limit));

        // 先丢 Job 让它连带终止所有派生进程，再收 PowerShell 本体；派生进程若仍
        // 持有 stdout 句柄，reader 会等到管道关闭才退出。
        let wait = async {
            tokio::select! {
                _ = cancel.cancelled() => Err(Error::Cancelled),
                status = child.wait() => status.map_err(Error::from),
            }
        };
        let outcome = match timeout_ms {
            Some(ms) => tokio::time::timeout(Duration::from_millis(ms), wait)
                .await
                .unwrap_or_else(|_| {
                    Err(Error::Timeout(format!(
                        "PowerShell 已达到本次指定的执行时限（{ms} ms）"
                    )))
                }),
            None => wait.await,
        };
        let status = match outcome {
            Ok(status) => status,
            Err(error) => {
                drop(constraint);
                let _ = child.kill().await;
                let _ = child.wait().await;
                if let Some(span) = &mut observed {
                    let outcome = match &error {
                        Error::Cancelled => "cancelled",
                        Error::Timeout(_) => "timeout",
                        _ => "failed",
                    };
                    span.finish(outcome, Value::Null);
                }
                let _ = stdout_task.await;
                let _ = stderr_task.await;
                return Err(error);
            }
        };
        if let Some(span) = &mut observed {
            span.finish(
                if status.success() { "ok" } else { "failed" },
                json!({"exitCode":status.code()}),
            );
        }
        drop(constraint);
        let (stdout_bytes, stdout_overflow) = stdout_task.await.unwrap_or_default();
        let (stderr_bytes, stderr_overflow) = stderr_task.await.unwrap_or_default();
        let (stdout, stdout_cut) = truncate_output(&stdout_bytes, output_limit);
        let (stderr, stderr_cut) = truncate_output(&stderr_bytes, output_limit);
        Ok(json!({
            "cwd": cwd.to_string_lossy(),
            "exitCode": status.code().unwrap_or(-1),
            "verification": {
                "status": if status.success() { "succeeded" } else { "failed" },
                "scope": "process",
                "reason": if status.success() { "PowerShell 正常退出".to_owned() } else { format!("PowerShell 退出码 {}",status.code().unwrap_or(-1)) }
            },
            "stdout": stdout,
            "stdoutTruncated": stdout_overflow || stdout_cut,
            "stderr": stderr,
            "stderrTruncated": stderr_overflow || stderr_cut,
        }))
    }
}

/// 有界读取：最多保留 keep_bytes 字节，超量继续读完管道但丢弃，避免
/// read_to_end 对海量输出无限缓冲；返回 (保留字节, 是否溢出)。
async fn drain_bounded<R>(mut pipe: Option<R>, keep_bytes: usize) -> (Vec<u8>, bool)
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut kept = Vec::new();
    let mut overflow = false;
    let Some(pipe) = pipe.as_mut() else {
        return (kept, overflow);
    };
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if kept.len() < keep_bytes {
                    let room = keep_bytes - kept.len();
                    let keep = read.min(room);
                    kept.extend_from_slice(&chunk[..keep]);
                    if keep < read {
                        overflow = true;
                    }
                } else {
                    overflow = true;
                }
            }
        }
    }
    (kept, overflow)
}

pub fn register_tools(registry: &mut ToolRegistry, workspace: Arc<Workspace>) -> Result<()> {
    let read = ToolExecution {
        deferred: false,
        always_load: true,
        max_result_chars: 32_000,
        search_hint: Some("读取文件".into()),
        ..ToolExecution::read_only()
    };
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.read_json",
            "查看本地 JSON 的指定字段，不安装解释器。JSON Pointer 如 /items/0；省略 paths 时列出对象键或数组长度。选中的大型节点也只返回结构，继续定位到子字段。",
            json!({"type":"object","properties":{"path":{"type":"string","minLength":1},"paths":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"string"}}},"required":["path"],"additionalProperties":false}),
            "core:workspace",
            move |arguments| files.read_json(arguments),
        )
        .with_label("读取 JSON 字段")
        .with_execution(ToolExecution {search_hint: Some("查看本地 JSON 数据、配置、字段".into()),..read.clone()}),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.inspect_file",
            "查看文件大小、修改时间和可用的 Windows 文件版本，可选择计算 SHA-256。不运行文件。",
            json!({"type":"object","properties":{"path":{"type":"string","minLength":1},"sha256":{"type":"boolean"}},"required":["path"],"additionalProperties":false}),
            "core:workspace",
            move |arguments| files.inspect_file(arguments),
        )
        .with_label("检查文件与校验值")
        .with_execution(ToolExecution {search_hint: Some("文件大小、版本、校验、哈希".into()),..read.clone()}),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.list",
            "列出指定目录的文件和目录，可选递归与通配筛选。path 支持绝对路径或相对默认目录，空为默认根。",
            json!({"type":"object","properties":{
                "path":{"type":"string","description":"绝对或相对路径；空字符串表示默认根目录"},
                "recursive":{"type":"boolean","description":"是否递归列出子目录，默认 false"},
                "include":{"type":["string","array"],"description":"文件名通配筛选，如 *.log，可多个"},
                "limit":{"type":"integer","description":"最多返回条数"}
            },"additionalProperties":false}),
            "core:workspace",
            move |arguments| workspace_io::list(&files.root, arguments),
        )
        .with_label("查看目录")
        .with_execution(read.clone()),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.read",
            "读取文本文件，支持 startLine/startColumn、maxLines、tailLines。maxChars控制本页字符量；截断后把nextCursor完整传给cursor继续，无需加大预算，超长单行也可读完。游标绑定文件sha256，文件变化时须重新读。旧nextLine仅是行定位，半行续读须用cursor。全文件统计优先workspace.search。",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "startLine":{"type":"integer","minimum":1,"description":"从第几行开始，1 起算"},
                "startColumn":{"type":"integer","minimum":1,"description":"首行从第几个Unicode字符开始，1起算；不是字节或UTF-16偏移"},
                "cursor":{"type":"object","description":"上次nextCursor原样传入，优先于startLine/startColumn/tailLines；文件版本变化会拒绝续读","properties":{"startLine":{"type":"integer","minimum":1},"startColumn":{"type":"integer","minimum":1},"sha256":{"type":"string","minLength":1}},"required":["startLine","startColumn","sha256"],"additionalProperties":false},
                "maxLines":{"type":"integer","minimum":1},
                "tailLines":{"type":"integer","minimum":1,"description":"只读末尾 N 行，优先于 startLine"},
                "maxChars":{"type":"integer","minimum":1,"maximum":8388608,"description":"文本字符上限，默认 16384，最大 8388608"}
            },"required":["path"],"additionalProperties":false}),
            "core:workspace",
            move |arguments| {
                files.check_business_path(arguments["path"].as_str().unwrap_or_default())?;
                workspace_io::read(&files.root, arguments)
            },
        )
        .with_label("读取文件")
        .with_execution(read.clone()),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.read_many",
            "批量读取最多 64 个文本文件，单次总文本默认 32768 字符、最大 8388608；单个文件失败只记录错误，不影响其余文件。按截断标记继续定向读取。",
            json!({"type":"object","properties":{
                "paths":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":64},
                "maxChars":{"type":"integer","minimum":1,"maximum":8388608,"description":"单文件文本字符上限"},
                "textBudget":{"type":"integer","minimum":1,"maximum":8388608,"description":"单次批量总文本字符预算，默认 32768，最大 8388608"}
            },"required":["paths"],"additionalProperties":false}),
            "core:workspace",
            move |arguments| {
                if let Some(paths)=arguments["paths"].as_array() {
                    for path in paths {files.check_business_path(path.as_str().unwrap_or_default())?;}
                }
                workspace_io::read_many(&files.root, arguments)
            },
        )
        .with_label("批量读取文件")
        .with_execution(ToolExecution {
            exposure: crate::extension::ToolExposure::AfterRead,
            ..read.clone()
        }),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.search",
            "在文件或目录中做正则搜索与统计：pattern或patterns至少其一。支持include、recursive、caseSensitive、capture、sumCapture、sampleLimit。全文件扫描计数，样本才受sampleLimit限制；样本column是匹配起点的Unicode字符列，可传给workspace.read的startColumn，textTruncated仅说明样本文字是节选。",
            json!({"type":"object","properties":{
                "path":{"type":"string","description":"单个文件或目录，与 paths 至少提供其一"},
                "paths":{"type":"array","items":{"type":"string"},"minItems":1,"description":"文件或目录列表，与 path 至少提供其一"},
                "include":{"type":["string","array"],"items":{"type":"string"},"description":"文件名通配筛选，目录递归时生效"},
                "recursive":{"type":"boolean","description":"目录是否递归，默认 true"},
                "pattern":{"type":"string","description":"单个正则"},
                "patterns":{"type":"array","maxItems":64,"items":{"type":"object","properties":{
                    "name":{"type":"string"},
                    "pattern":{"type":"string"}
                },"required":["name","pattern"],"additionalProperties":false}},
                "caseSensitive":{"type":"boolean","description":"默认 false"},
                "capture":{"type":"string","description":"按该命名捕获的值分组计数"},
                "sumCapture":{"type":"string","description":"对该命名捕获的数字求和"},
                "sampleLimit":{"type":"integer","minimum":0,"maximum":2000}
            },"allOf":[
                {"anyOf":[{"required":["path"]},{"required":["paths"]}]},
                {"anyOf":[{"required":["pattern"]},{"required":["patterns"]}]}
            ],"additionalProperties":false}),
            "core:workspace",
            move |arguments| workspace_io::search_excluding(&files.root, arguments, std::slice::from_ref(&files.config_path)),
        )
        .with_label("搜索文件内容")
        .with_execution(ToolExecution {search_provider:true,..read}),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.write",
            "创建或替换一个文本文件。已有文件必须提交本轮 workspace.read 返回的 sha256；校验不一致会以版本冲突返回，重新读取后再改。",
            json!({"type":"object","properties":{
                "path":{"type":"string"},
                "content":{"type":"string"},
                "expectedSha256":{"type":"string","pattern":"^[0-9a-f]{64}$"}
            },"required":["path","content"],"additionalProperties":false}),
            "core:workspace",
            move |arguments| files.write(arguments),
        )
        .with_label("写入文件")
        .with_execution(ToolExecution {
            effect: ToolEffect::LocalWrite,
            exposure: crate::extension::ToolExposure::AfterRead,
            risk: RiskLevel::Standard,
            concurrency_safe: false,
            deferred: false,
            always_load: true,
            search_hint: Some("修改文件".into()),
            scope: ScopeKind::Fields,
            scope_target: Some("path".into()),
            scope_reader: Some("workspace.read".into()),
            model_usage: crate::extension::ModelUsage::None,
            ..ToolExecution::default()
        }),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.delete",
            "删除文件或目录。拒绝删除盘符根目录。",
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
            "core:workspace",
            move |arguments| files.delete(arguments),
        )
        .with_label("删除文件")
        .with_execution(ToolExecution {
            effect: ToolEffect::LocalWrite,
            exposure: crate::extension::ToolExposure::AfterRead,
            risk: RiskLevel::High,
            concurrency_safe: false,
            deferred: false,
            always_load: true,
            search_hint: Some("删除文件".into()),
            scope: ScopeKind::Delete,
            scope_target: Some("path".into()),
            model_usage: crate::extension::ModelUsage::None,
            ..ToolExecution::default()
        }),
    )?;
    let files = workspace.clone();
    registry.register(
        FunctionTool::new(
            "workspace.environment",
            "只读环境信息：默认工作目录、软件根目录、PATH 上可用的常用可执行文件（PowerShell/node/python/py/git/jq 等）。插件自己的目录由插件提供的工具说明。",
            json!({"type":"object","properties":{},"additionalProperties":false}),
            "core:workspace",
            move |_| {
                Ok(json!({
                    "defaultCwd": files.root.to_string_lossy(),
                    "softwareRoot": files.root.to_string_lossy(),
                    "userDirectory": user_directory(),
                    "executables": common_executables(),
                    "builtInTools": ["workspace.list","workspace.search","workspace.read","workspace.read_many","workspace.read_json","workspace.inspect_file"],
                }))
            },
        )
        .with_label("查看环境信息")
        .with_execution(ToolExecution {
            deferred: false,
            always_load: true,
            max_result_chars: 16_000,
            search_hint: Some("查看环境信息".into()),
            ..ToolExecution::read_only()
        }),
    )?;
    registry.register_shared(Arc::new(WorkspaceShellTool { workspace }))?;
    Ok(())
}

/// 只返回下一步能直接传给 read 的仓库相对路径。
fn source_relative_paths(root: &Path, result: &mut Value) {
    let Some(object) = result.as_object_mut() else {
        return;
    };
    object.remove("root");
    object.remove("absolutePath");
    if let Some(Value::Array(skipped)) = object.remove("skipped") {
        object.insert("skippedCount".into(), json!(skipped.len()));
    }
    for (key, value) in object.iter_mut() {
        let Some(items) = value.as_array_mut() else {
            continue;
        };
        for item in items {
            if key == "patterns" {
                source_relative_paths(root, item);
                continue;
            }
            let Some(fields) = item.as_object_mut() else {
                continue;
            };
            for name in ["absolutePath", "file", "path"] {
                if let Some(Value::String(raw)) = fields.remove(name)
                    && let Ok(relative) = Path::new(&raw).strip_prefix(root)
                {
                    fields.insert(
                        "path".into(),
                        json!(relative.to_string_lossy().replace('\\', "/")),
                    );
                    break;
                }
            }
        }
    }
}

pub(crate) fn register_software_sources(
    registry: &mut ToolRegistry,
    support: Arc<crate::software_support::Support>,
    plugins: Arc<crate::extension::plugins::PluginManager>,
) -> Result<()> {
    // 入参枚举只收启用中的提供方标识，且必须能安全拼进本机路径。
    let mut apps: Vec<String> = plugins
        .source_plugins
        .keys()
        .filter(|app| crate::software_support::Support::validate_app(app).is_ok())
        .cloned()
        .collect();
    apps.sort();
    if apps.is_empty() {
        return Ok(());
    }
    let schema = |extra: Value, required: &[&str]| {
        let mut fields =
            json!({"app":{"enum":&apps},"path":{"type":"string","description":"仓库相对路径"}});
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
    };
    for (name, label, description, schema) in [
        (
            "software_source.list",
            "浏览软件源码",
            "列出用户下载的软件源码，可按文件名通配符递归定位入口。",
            schema(
                json!({"include":{"type":"string"},"recursive":{"type":"boolean"}}),
                &["app"],
            ),
        ),
        (
            "software_source.search",
            "搜索软件源码",
            "按界面文字、功能、方法、参数或报错正则搜索已下载的源码，返回可直接读取的相对路径和行号。",
            schema(
                json!({"pattern":{"type":"string"},"include":{"type":"string","description":"文件名通配符，如 *.py"}}),
                &["app", "pattern"],
            ),
        ),
        (
            "software_source.read",
            "阅读软件源码",
            "按相对路径和行号查阅功能实现与接口用法。源码只作参考，实际调用须核对插件开放的接口。",
            schema(
                json!({"startLine":{"type":"integer","minimum":1},"maxLines":{"type":"integer","minimum":1,"maximum":400},
                "cursor":{"type":"object","properties":{"startLine":{"type":"integer"},"startColumn":{"type":"integer"},"sha256":{"type":"string"}},
                "required":["startLine","startColumn","sha256"],"additionalProperties":false}}),
                &["app", "path"],
            ),
        ),
    ] {
        let support = support.clone();
        let plugins = plugins.clone();
        registry.register(
            FunctionTool::new(
                name,
                description,
                schema,
                "core:software-source",
                move |arguments| {
                    let app = arguments["app"].as_str().unwrap_or_default();
                    let (connection, source) = plugins
                        .source_plugins
                        .get(app)
                        .ok_or_else(|| Error::Tool("请先启用对应的软件插件。".into()))?;
                    // 仅有精确构建候选时查询连接。离线查阅不启动或连接软件。
                    let build = || {
                        let reply = plugins
                            .control(app, "status")
                            .and_then(|(registry, name)| registry.tool(&name))?
                            .call(&json!({}))
                            .ok()?;
                        let status = &reply["value"];
                        status["buildIdentity"]
                            .as_str()
                            .filter(|id| {
                                !id.trim().is_empty()
                                    && status["connected"] == true
                                    && reply["ok"] == true
                            })
                            .map(str::to_owned)
                    };
                    let (root, metadata) =
                        support.active_source(app, connection, build, source.as_ref())?;
                    let root = root.canonicalize()?;
                    let raw = arguments["path"].as_str().unwrap_or_default();
                    if !crate::software_support::safe_relative(Path::new(raw.trim())) {
                        return Err(Error::Tool("请输入相对源码目录的路径。".into()));
                    }
                    let resolved = workspace_io::resolve(&root, raw)?;
                    if !resolved.starts_with(&root) {
                        return Err(Error::Tool("路径超出源码目录。".into()));
                    }
                    // 仅转交已验证的相对路径，通用搜索的其他路径参数不能进入此作用域。
                    let mut args =
                        json!({"path":resolved.strip_prefix(&root).expect("scoped path")});
                    for key in [
                        "include",
                        "pattern",
                        "startLine",
                        "maxLines",
                        "cursor",
                        "recursive",
                    ] {
                        if let Some(value) = arguments.get(key) {
                            args[key] = value.clone();
                        }
                    }
                    let mut result = match name {
                        "software_source.list" => {
                            args["limit"] = json!(120);
                            workspace_io::list(&root, &args)?
                        }
                        "software_source.search" => {
                            workspace_io::search_excluding(&root, &args, &[])?
                        }
                        _ => workspace_io::read(&root, &args)?,
                    };
                    source_relative_paths(&root, &mut result);
                    result["source"] = metadata;
                    result["source"]["authority"] = json!("externalReferenceOnly");
                    Ok(result)
                },
            )
            .with_label(label)
            .with_execution(ToolExecution {
                exposure: crate::extension::ToolExposure::OnDemand,
                max_result_chars: 32_000,
                ..ToolExecution::read_only()
            }),
        )?;
    }
    Ok(())
}

struct WorkspaceShellTool {
    workspace: Arc<Workspace>,
}

impl Tool for WorkspaceShellTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "workspace.shell".into(),
            label: "执行 PowerShell".into(),
            description: "执行一段 PowerShell；此工具可写入和启动进程，按高风险操作核对目标范围。只读文件定位优先用 workspace.list/search/read，应用资源优先用其专用接口；必要时才在已确认的相关目录执行命令，不为查应用配置递归扫描整个用户目录或磁盘。可选 cwd（默认软件目录）与 maxOutputChars（默认 262144，最大 8388608）。timeoutMs 仅在显式指定执行时限时生效，省略时等待命令退出或用户停止。".into(),
            input_schema: json!({"type":"object","properties":{
                "command":{"type":"string","description":"一段 PowerShell 脚本"},
                "cwd":{"type":"string","description":"工作目录，绝对或相对路径，默认软件目录"},
                "timeoutMs":{"type":"integer","minimum":1000,"maximum":3600000},
                "maxOutputChars":{"type":"integer","minimum":1024,"maximum":8388608}
            },"required":["command"],"additionalProperties":false}),
            output_schema: None,
            source: "core:workspace".into(),
            provider_version: None,
            execution: ToolExecution {
                effect: ToolEffect::LocalWrite,
                exposure: crate::extension::ToolExposure::OnDemand,
                risk: RiskLevel::High,
                concurrency_safe: false,
                deferred: false,
                always_load: true,
                max_result_chars: 32_000,
                search_hint: Some("执行 PowerShell".into()),
                cancellation: crate::extension::CancellationMode::Reliable,
                verification: crate::extension::VerificationMode::None,
                compensation: crate::extension::CompensationMode::None,
                model_usage: crate::extension::ModelUsage::None,
                ..ToolExecution::default()
            },
        }
    }

    fn call(&self, arguments: &Value) -> Result<Value> {
        self.workspace.shell_sync(arguments)
    }

    fn call_async(
        self: Arc<Self>,
        arguments: Value,
        cancel: CancellationToken,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>>
    where
        Self: 'static,
    {
        let workspace = self.workspace.clone();
        Box::pin(async move { workspace.shell(&arguments, cancel).await })
    }
}

/// isolate_environment 只保留 PATH/SystemRoot/WINDIR/TEMP/TMP，这里补回常用
/// 系统变量，并把 TEMP/TMP 固定到软件标准缓存目录，避免落系统 Temp。
fn restore_common_environment(process: &mut tokio::process::Command, root: &Path) -> Result<()> {
    for key in [
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "COMSPEC",
        "PATHEXT",
        "HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "USERNAME",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "PSModulePath",
    ] {
        if let Some(value) = std::env::var_os(key) {
            process.env(key, value);
        }
    }
    let cache = root.join(".cache").join("shell");
    fs::create_dir_all(&cache).map_err(|error| {
        Error::Tool(format!(
            "创建执行缓存目录失败（{}）：{error}；不会回退到系统 Temp",
            cache.to_string_lossy()
        ))
    })?;
    process.env("TEMP", &cache);
    process.env("TMP", &cache);
    Ok(())
}

fn user_directory() -> String {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(windows)]
fn file_version(path: &Path) -> Option<String> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    if !path
        .extension()
        .and_then(|part| part.to_str())
        .is_some_and(|part| part.eq_ignore_ascii_case("exe") || part.eq_ignore_ascii_case("dll"))
    {
        return None;
    }
    let filename = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut unused = 0;
    let size = unsafe { GetFileVersionInfoSizeW(filename.as_ptr(), &mut unused) };
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    let mut value = ptr::null_mut();
    let mut length = 0;
    let root = [b'\\' as u16, 0];
    // Windows returns a pointer inside the caller-owned version buffer.
    let valid = unsafe {
        GetFileVersionInfoW(filename.as_ptr(), 0, size, data.as_mut_ptr().cast()) != 0
            && VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut value, &mut length) != 0
    };
    if !valid || length < std::mem::size_of::<VS_FIXEDFILEINFO>() as u32 || value.is_null() {
        return None;
    }
    let info = unsafe { value.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    (info.dwSignature == 0xFEEF04BD).then(|| {
        format!(
            "{}.{}.{}.{}",
            info.dwFileVersionMS >> 16,
            info.dwFileVersionMS & 0xffff,
            info.dwFileVersionLS >> 16,
            info.dwFileVersionLS & 0xffff
        )
    })
}

fn common_executables() -> Value {
    let mut executables = json!({});
    for name in [
        "powershell",
        "node",
        "npm",
        "python",
        "py",
        "git",
        "jq",
        "cmd",
    ] {
        if let Some(path) = find_in_path(name) {
            executables[name] = json!(path);
        }
    }
    executables
}

fn find_in_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = std::env::var("PATHEXT")
        .map(|value| {
            value
                .split(';')
                .filter(|item| !item.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_else(|_| vec![".exe".into()]);
    for directory in std::env::split_paths(&path) {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let direct = directory.join(name);
        if direct.is_file() {
            return Some(direct.to_string_lossy().into_owned());
        }
        for extension in &extensions {
            let candidate = directory.join(format!("{name}{extension}"));
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn display_path(root: &Path, path: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        relative.to_string_lossy().replace('\\', "/")
    } else {
        path.to_string_lossy().replace('\\', "/")
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn truncate_output(bytes: &[u8], limit: usize) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes);
    if text.chars().count() <= limit {
        (text.into_owned(), false)
    } else {
        (text.chars().take(limit).collect::<String>(), true)
    }
}

fn powershell_executable() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        // Prefer the installed PowerShell 7 runtime. Actions runs its Windows
        // steps with it as well; Windows PowerShell remains the fallback.
        for key in ["ProgramFiles", "ProgramW6432"] {
            if let Some(root) = std::env::var_os(key) {
                let exe = PathBuf::from(root)
                    .join("PowerShell")
                    .join("7")
                    .join("pwsh.exe");
                if exe.is_file() {
                    return Ok(exe);
                }
            }
        }
        if let Some(exe) = find_in_path("pwsh") {
            let exe = PathBuf::from(exe);
            if exe
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
            {
                return Ok(exe);
            }
        }
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let exe = PathBuf::from(system_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if exe.is_file() {
            return Ok(exe);
        }
        Err(Error::Tool("未找到 Windows PowerShell".into()))
    }
    #[cfg(not(windows))]
    {
        Err(Error::Tool("PowerShell 仅在 Windows 上可用".into()))
    }
}

fn host_script(payload_b64: &str) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'; \
         [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); \
         $OutputEncoding = [Text.UTF8Encoding]::new($false); \
         $ctx = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{payload_b64}')) | ConvertFrom-Json; \
         Set-Location -LiteralPath $ctx.workspace; \
         $LASTEXITCODE = $null; \
         & ([scriptblock]::Create($ctx.command)); \
         $commandSucceeded = $?; \
         if ($null -ne $LASTEXITCODE) {{ exit $LASTEXITCODE }}; \
         if (-not $commandSucceeded) {{ exit 1 }}; exit 0"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试夹具统一放 target/.tmp/general-tools；测试内不做任何清理，
    /// 由 root 结束时统一走 Remove-Directory.ps1 专用通道删除。
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = crate::test_root(name);
            fs::create_dir_all(dir.join("user")).expect("创建夹具目录");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    fn registry(root: &Path) -> ToolRegistry {
        let mut registry = ToolRegistry::default();
        let workspace = Workspace::from_config(&root.join("user/config.json"));
        register_tools(&mut registry, Arc::new(workspace)).expect("注册 workspace 工具");
        registry
    }

    #[test]
    fn own_credentials_config_is_not_a_business_file_or_search_result() {
        let scratch = Scratch::new("workspace-own-config");
        let path = scratch.path().join("user/config.json");
        let original = r#"{"models":[{"apiKey":"private-fixture-value"}]}"#;
        fs::write(&path, original).unwrap();
        fs::write(scratch.path().join("note.txt"), "ordinary business data").unwrap();
        let registry = registry(scratch.path());
        for (tool, args) in [
            ("workspace.read", json!({"path":"user/config.json"})),
            (
                "workspace.read_many",
                json!({"paths":["note.txt","user/config.json"]}),
            ),
            (
                "workspace.write",
                json!({"path":"user/config.json","content":"{}","expectedSha256":"anything"}),
            ),
            ("workspace.delete", json!({"path":"user/config.json"})),
        ] {
            let result = call(&registry, tool, args);
            assert_eq!(result["ok"], false, "{result}");
            assert!(!result.to_string().contains("private-fixture-value"));
        }
        let result = call(
            &registry,
            "workspace.search",
            json!({"path":".","pattern":"private-fixture-value","recursive":true}),
        );
        assert_eq!(result["ok"], true, "{result}");
        assert!(
            !result["value"]["patterns"][0]["samples"]
                .to_string()
                .contains("private-fixture-value")
        );
        assert_eq!(result["value"]["patterns"][0]["totalMatches"], 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(
            call(&registry, "workspace.read", json!({"path":"note.txt"}))["ok"],
            true
        );
    }

    fn call(registry: &ToolRegistry, name: &str, arguments: Value) -> Value {
        registry.call(name, &arguments)
    }

    #[test]
    fn write_requires_expected_sha_for_existing_target() {
        let scratch = Scratch::new("write-hash");
        let registry = registry(scratch.path());
        let target = scratch.path().join("notes.txt");

        let created = call(
            &registry,
            "workspace.write",
            json!({"path": target.to_string_lossy(), "content": "第一版"}),
        );
        assert!(created["ok"].as_bool().unwrap(), "{created}");

        let missing = call(
            &registry,
            "workspace.write",
            json!({"path": target.to_string_lossy(), "content": "第二版"}),
        );
        assert!(!missing["ok"].as_bool().unwrap(), "{missing}");

        let stale = call(
            &registry,
            "workspace.write",
            json!({"path": target.to_string_lossy(), "content": "第二版",
                   "expectedSha256": "0".repeat(64)}),
        );
        assert!(!stale["ok"].as_bool().unwrap(), "{stale}");
        assert!(
            stale["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("读取后发生变化")),
            "{stale}"
        );
    }

    #[test]
    fn delete_rejects_drive_root() {
        let scratch = Scratch::new("delete-root");
        let registry = registry(scratch.path());

        let rejected = call(&registry, "workspace.delete", json!({"path": "C:\\"}));
        assert!(!rejected["ok"].as_bool().unwrap(), "{rejected}");
        assert!(
            rejected["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("盘符根")),
            "{rejected}"
        );

        let file = scratch.path().join("temp.txt");
        fs::write(&file, "x").expect("写入夹具");
        let removed = call(
            &registry,
            "workspace.delete",
            json!({"path": file.to_string_lossy()}),
        );
        assert!(removed["ok"].as_bool().unwrap(), "{removed}");
        assert!(!file.exists());
    }

    #[test]
    fn search_schema_requires_target_and_pattern() {
        let scratch = Scratch::new("search-schema");
        let registry = registry(scratch.path());

        let no_target = call(&registry, "workspace.search", json!({"pattern": "abc"}));
        assert!(!no_target["ok"].as_bool().unwrap(), "{no_target}");

        let no_pattern = call(
            &registry,
            "workspace.search",
            json!({"path": scratch.path().to_string_lossy()}),
        );
        assert!(!no_pattern["ok"].as_bool().unwrap(), "{no_pattern}");

        let nameless = call(
            &registry,
            "workspace.search",
            json!({"path": scratch.path().to_string_lossy(),
                   "patterns": [{"pattern": "abc"}]}),
        );
        assert!(!nameless["ok"].as_bool().unwrap(), "{nameless}");
    }

    #[test]
    fn environment_reports_roots_without_host_directories() {
        let scratch = Scratch::new("environment");
        let registry = registry(scratch.path());
        let result = call(&registry, "workspace.environment", json!({}));
        assert!(result["ok"].as_bool().unwrap(), "{result}");
        let value = &result["value"];
        assert_eq!(
            value["softwareRoot"]
                .as_str()
                .map(|root| root.replace('\\', "/")),
            Some(scratch.path().to_string_lossy().replace('\\', "/")),
            "{result}"
        );
        assert!(value["executables"].is_object());
        assert!(value.get("hostDirectories").is_none(), "{result}");
    }

    #[cfg(windows)]
    #[test]
    fn shell_runs_in_requested_cwd_and_captures_exit_code() {
        let scratch = Scratch::new("shell-cwd");
        let working = scratch.path().join("work");
        fs::create_dir_all(&working).expect("创建工作目录");
        let registry = registry(scratch.path());

        let ok = call(
            &registry,
            "workspace.shell",
            json!({
                "command": "Write-Output 'hello'; $PWD.Path",
                "cwd": working.to_string_lossy(),
                "timeoutMs": 20000,
                "maxOutputChars": 4096
            }),
        );
        assert!(ok["ok"].as_bool().unwrap(), "{ok}");
        let value = &ok["value"];
        assert_eq!(value["exitCode"].as_i64(), Some(0));
        assert_eq!(value["verification"]["status"], "succeeded");
        assert_eq!(value["verification"]["scope"], "process");
        let stdout = value["stdout"].as_str().unwrap_or_default();
        assert!(stdout.contains("hello"), "{stdout}");
        assert!(stdout.contains("work"), "{stdout}");
        assert_eq!(value["stdoutTruncated"].as_bool(), Some(false));

        let failure = call(
            &registry,
            "workspace.shell",
            json!({"command": "exit 3", "timeoutMs": 20000}),
        );
        assert!(failure["ok"].as_bool().unwrap(), "{failure}");
        assert_eq!(failure["value"]["exitCode"].as_i64(), Some(3));
        assert_eq!(failure["value"]["verification"]["status"], "failed");

        let native_failure = call(
            &registry,
            "workspace.shell",
            json!({"command": "cmd.exe /d /c exit 7", "timeoutMs": 20000}),
        );
        assert!(native_failure["ok"].as_bool().unwrap(), "{native_failure}");
        assert_eq!(native_failure["value"]["exitCode"].as_i64(), Some(7));
        assert_eq!(native_failure["value"]["verification"]["status"], "failed");
    }

    #[cfg(windows)]
    #[test]
    fn shell_output_is_bounded_and_marked_truncated() {
        let scratch = Scratch::new("shell-bounded");
        let registry = registry(scratch.path());
        let result = call(
            &registry,
            "workspace.shell",
            json!({
                "command": "foreach ($i in 1..64) { 'x' * 1024 }",
                "timeoutMs": 20000,
                "maxOutputChars": 2048
            }),
        );
        assert!(result["ok"].as_bool().unwrap(), "{result}");
        let value = &result["value"];
        assert_eq!(value["stdoutTruncated"].as_bool(), Some(true));
        let stdout = value["stdout"].as_str().unwrap_or_default();
        assert!(stdout.chars().count() <= 2048, "{}", stdout.chars().count());
    }

    // The live Windows probe deliberately uses only local interpreters with no filesystem writes.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires local Node.js and Python executables"]
    fn shell_trace_separates_observed_code_processes() {
        let scratch = Scratch::new("workspace-trace");
        let journal = Arc::new(
            crate::runtime::store::journal::Journal::open(&scratch.path().join("trace.sqlite"))
                .unwrap(),
        );
        let run = journal
            .create("local tracing verification", "verify", "one", 60, None)
            .unwrap();
        let registry = registry(scratch.path());
        let command =
            "node -e \"setTimeout(() => {}, 550)\"\npython -B -c \"import time; time.sleep(0.55)\"";
        let args = json!({"command":command,"timeoutMs":20000});
        let trace = crate::runtime::trace::Trace::new(&journal, &run).with_call("verify-call");
        let result = crate::runtime::executor()
            .block_on(trace.scoped(registry.call_async(
                "workspace.shell",
                &args,
                CancellationToken::new(),
            )))
            .unwrap();
        assert_eq!(result["exitCode"], 0, "{result}");
        let events = journal.events(&run.conversation_id, 0).unwrap();
        for node in ["exec-other", "exec-nodejs", "exec-python"] {
            let start = events
                .iter()
                .find(|e| e.kind == "trace.activity.started" && e.data["nodeId"] == node)
                .unwrap_or_else(|| panic!("missing start for {node}"));
            let end = events
                .iter()
                .find(|e| {
                    e.kind == "trace.activity.finished" && e.data["spanId"] == start.data["spanId"]
                })
                .unwrap_or_else(|| panic!("missing end for {node}"));
            let start_time = time::OffsetDateTime::parse(
                start.data["observedAt"].as_str().unwrap(),
                &time::format_description::well_known::Rfc3339,
            )
            .unwrap();
            let end_time = time::OffsetDateTime::parse(
                end.data["observedAt"].as_str().unwrap(),
                &time::format_description::well_known::Rfc3339,
            )
            .unwrap();
            assert!(end_time > start_time, "{node}");
            assert_eq!(end.data["exitCode"], 0);
        }
    }

    /// 真实命令参数含双引号、中文、多行与反引号时仍按原样执行。
    #[cfg(windows)]
    #[test]
    fn shell_preserves_quotes_chinese_and_multiline_commands() {
        let scratch = Scratch::new("shell-quoting");
        let registry = registry(scratch.path());
        let command =
            "$name = \"快捷任务\"\nWrite-Output \"创建$name`n第二行\"\nWrite-Output '原样\"引号\"'";
        let result = call(
            &registry,
            "workspace.shell",
            json!({
                "command": command,
                "timeoutMs": 20000,
                "maxOutputChars": 4096
            }),
        );
        assert!(result["ok"].as_bool().unwrap(), "{result}");
        let value = &result["value"];
        assert_eq!(value["exitCode"].as_i64(), Some(0));
        let stdout = value["stdout"].as_str().unwrap_or_default();
        assert!(stdout.contains("创建快捷任务"), "{stdout}");
        assert!(stdout.contains("第二行"), "{stdout}");
        assert!(stdout.contains("原样\"引号\""), "{stdout}");
    }
}
