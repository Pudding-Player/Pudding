// 原生宿主提供者公共生成输入；软件身份和能力差异由桥仓 profile.json 声明。
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs,
    io::{self, BufRead, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
const PROTOCOL: &str = "2025-11-25";
const POLICY: &str = "2026-12-15.3";
const TOOLS: &str = include_str!("../../bridge/tools.json");
const MANIFEST: &str = include_str!("../../.pudding-plugin/manifest.json");
mod host_operations {
    include!("host_operations.rs");
}
fn profile() -> &'static Value {
    static PROFILE: OnceLock<Value> = OnceLock::new();
    PROFILE.get_or_init(|| {
        serde_json::from_str(include_str!("../profile.json")).expect("提供者身份配置无效")
    })
}
fn profile_text(key: &str) -> &'static str {
    profile()[key].as_str().expect("缺少提供者身份字段")
}
const CONFIG: &str = "bridge.config.json";
const MAX_INPUT: u64 = 256 * 1024;
thread_local! { static POSSIBLE_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
thread_local! { static INPUT_REJECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
thread_local! { static DISCONNECTED: Cell<bool> = const { Cell::new(false) }; }

fn rejected_versions() -> &'static Mutex<Vec<String>> {
    static REJECTED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    REJECTED.get_or_init(|| Mutex::new(Vec::new()))
}

fn mutating_path(path: &str) -> bool {
    if matches!(
        path,
        "/runtime/catalog" | "/runtime/describe" | "/runtime/read"
    ) {
        return false;
    }
    if path == profile_text("stopPath") {
        return true;
    }
    let definitions: Vec<Value> = serde_json::from_str(TOOLS).expect("工具契约");
    let manifest: Value = serde_json::from_str(MANIFEST).expect("插件策略");
    definitions
        .iter()
        .find(|tool| tool["path"] == path)
        .is_none_or(|tool| {
            !matches!(
                manifest["entry"]["toolExecution"][tool["name"].as_str().unwrap()]["effect"]
                    .as_str(),
                Some("readOnly" | "internalState")
            )
        })
}

fn pace_request() {
    // 原生控制面每秒最多接收 30 个连接；目录调用会组合数次读取，需留出界面轮询余量。
    static NEXT_REQUEST: OnceLock<Mutex<Instant>> = OnceLock::new();
    let mut next = NEXT_REQUEST
        .get_or_init(|| Mutex::new(Instant::now()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(wait) = next.checked_duration_since(Instant::now()) {
        thread::sleep(wait);
    }
    *next = Instant::now() + Duration::from_millis(100);
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    port: u16,
    token: String,
    target_pid: u32,
}

fn data_dir() -> Result<PathBuf> {
    let dir =
        PathBuf::from(std::env::var_os("PUDDING_PLUGIN_DATA_DIR").ok_or("插件数据目录未设置。")?);
    if !dir.is_absolute() {
        return Err("插件数据目录必须是绝对路径。".into());
    }
    Ok(dir)
}

fn load() -> Result<Connection> {
    let path = data_dir()?.join(CONFIG);
    let bytes = fs::read(&path).map_err(|_| "打开宿主图形界面后，点击「连接」。")?;
    if bytes.len() > 16384 {
        return Err("宿主连接配置过大，请重新连接。".into());
    }
    let connection: Connection =
        serde_json::from_slice(&bytes).map_err(|_| "宿主连接配置无效，请重新连接。")?;
    if connection.port == 0
        || connection.target_pid == 0
        || connection.token.len() < 32
        || connection.token.len() > 256
        || !connection.token.bytes().all(|c| (33..=126).contains(&c))
    {
        return Err("宿主连接配置无效，请重新连接。".into());
    }
    Ok(connection)
}

impl Connection {
    fn request(&self, path: &str, args: &Value, timeout: Duration) -> Result<Value> {
        let write = mutating_path(path);
        let context_version = if write && path != profile_text("stopPath") {
            let status = self.status()?;
            let version = status["catalogVersion"].clone();
            if !version.is_string() {
                return Err("当前宿主未返回可核对的目录版本，操作未提交。".into());
            }
            for field in ["catalogHash", "catalogVersion"] {
                if !path.starts_with("/runtime/")
                    && args[field].is_string()
                    && args[field] != version
                {
                    INPUT_REJECTED.with(|rejected| rejected.set(true));
                    return Err("业务参数中的目录版本与当前宿主不一致，未提交；请使用本次宿主目录返回的版本，不使用统一 API 目录版本替代。".into());
                }
            }
            version
        } else {
            Value::Null
        };
        let catalog_key = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    self.port,
                    self.target_pid,
                    &self.token,
                    "catalog",
                    &context_version
                ))
                .map_err(|_| "目录凭据无法编码。")?
            )
        );
        // 在实际传输层合并别名。新修订或新连接生成不同键，不重发已拒绝的同版本请求。
        let request_key = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    self.port,
                    self.target_pid,
                    &self.token,
                    path,
                    args,
                    &context_version
                ))
                .map_err(|_| "请求参数无法编码。")?
            )
        );
        if write && rejected_versions().lock().unwrap().contains(&request_key) {
            return Err(
                "相同目标和配置版本的请求已被宿主拒绝，未重复发出；需要新的修订证据后才能提交。"
                    .into(),
            );
        }
        if write
            && !context_version.is_null()
            && rejected_versions().lock().unwrap().contains(&catalog_key)
        {
            return Err("当前宿主目录版本已被明确拒绝，未通过其他参数或保存入口重提；实际目录版本变化后才能再次提交。".into());
        }
        pace_request();
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build()
            .new_agent();
        if write {
            POSSIBLE_WRITES.with(|count| count.set(count.get() + 1));
        }
        let mut response = agent
            .post(format!("http://127.0.0.1:{}{path}", self.port))
            .header("X-Pudding-Token", &self.token)
            .send_json(args)
            .map_err(|_| "宿主本机请求暂未得到响应，请先读取连接状态后再继续。")?;
        let code = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| "宿主没有返回完整结果；写操作请先核实现场，不要重复提交。")?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| "宿主返回的桥协议无效。")?;
        if code != 200 || value["error"].is_object() {
            if write
                && value["submissionStatus"] == "notSubmitted"
                && value["accepted"] != true
                && value.get("jobId").is_none()
            {
                POSSIBLE_WRITES.with(|count| count.set(count.get().saturating_sub(1)));
                if matches!(
                    value["error"]["code"].as_str(),
                    Some(
                        "catalog_conflict"
                            | "catalog_hash_mismatch"
                            | "group_hash_mismatch"
                            | "config_hash_mismatch"
                            | "revision_conflict"
                            | "revision_required"
                            | "conflict"
                    )
                ) {
                    let mut rejected = rejected_versions().lock().unwrap();
                    if rejected.len() == 64 {
                        rejected.remove(0);
                    }
                    if !rejected.contains(&request_key) {
                        rejected.push(request_key);
                    }
                    if matches!(
                        value["error"]["code"].as_str(),
                        Some("catalog_conflict" | "catalog_hash_mismatch")
                    ) && !context_version.is_null()
                        && !rejected.contains(&catalog_key)
                    {
                        if rejected.len() == 64 {
                            rejected.remove(0);
                        }
                        rejected.push(catalog_key);
                    }
                }
            }
            // 宿主错误来自受控桥；再次屏蔽连接凭据。
            return Err(value.to_string().replace(&self.token, "***"));
        }
        Ok(value)
    }

    fn status(&self) -> Result<Value> {
        {
            let mut value = self.request("/status", &json!({}), Duration::from_secs(10))?;
            if value.get("catalogVersion").is_none() {
                value["catalogVersion"] = value["catalogHash"].clone();
            }
            Ok(value)
        }
    }
}

#[cfg(windows)]
fn window_matches(pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
    };
    if profile()["windowTitles"]
        .as_array()
        .is_none_or(|items| items.is_empty())
    {
        return true;
    }
    struct Scan {
        pid: u32,
        matched: bool,
    }
    unsafe extern "system" fn visit(
        hwnd: windows_sys::Win32::Foundation::HWND,
        data: isize,
    ) -> i32 {
        let scan = unsafe { &mut *(data as *mut Scan) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == scan.pid {
            let mut text = [0u16; 1024];
            let n = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
            let title = String::from_utf16_lossy(&text[..n.max(0) as usize]);
            scan.matched = profile()["windowTitles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item.as_str().is_some_and(|pattern| title.contains(pattern)));
            if scan.matched {
                return 0;
            }
        }
        1
    }
    let mut scan = Scan {
        pid,
        matched: false,
    };
    unsafe { EnumWindows(Some(visit), &mut scan as *mut Scan as isize) };
    scan.matched
}
#[cfg(not(windows))]
fn window_matches(_pid: u32) -> bool {
    false
}

#[cfg(windows)]
fn service_process() -> Option<u32> {
    use windows_sys::Win32::{
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
        },
        Networking::WinSock::AF_INET,
    };
    let port = profile()["servicePort"].as_u64()? as u16;
    unsafe {
        let mut size = 0;
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        let mut data = vec![0u8; size as usize];
        if data.len() < 4
            || GetExtendedTcpTable(
                data.as_mut_ptr().cast(),
                &mut size,
                0,
                AF_INET as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            ) != 0
        {
            return None;
        }
        let count = std::ptr::read_unaligned(data.as_ptr().cast::<u32>()) as usize;
        for index in 0..count {
            let offset = 4 + index * std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
            if offset + std::mem::size_of::<MIB_TCPROW_OWNER_PID>() > data.len() {
                return None;
            }
            let row =
                std::ptr::read_unaligned(data.as_ptr().add(offset).cast::<MIB_TCPROW_OWNER_PID>());
            if u16::from_be(row.dwLocalPort as u16) == port {
                return Some(row.dwOwningPid);
            }
        }
    }
    None
}
#[cfg(windows)]
fn targets() -> Result<(Vec<u32>, bool)> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
            PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPMODULE,
            TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
        },
    };
    let service = service_process();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err("无法读取宿主进程目录。".into());
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = Vec::new();
        let mut running = false;
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next != 0 {
            let count = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..count]);
            // 已启动的专用程序可能还在加载主窗口，不能重复启动。通用 Python 需匹配窗口或服务。
            running |= profile()["launcher"]["programs"]
                .as_array()
                .is_some_and(|programs| {
                    programs
                        .iter()
                        .any(|p| p.as_str().is_some_and(|v| name.eq_ignore_ascii_case(v)))
                });
            // 固定为宿主 GUI；不选择 CLI、Python 或其他进程。
            if profile()["processNames"]
                .as_array()
                .expect("processNames")
                .iter()
                .any(|item| {
                    item.as_str()
                        .is_some_and(|expected| name.eq_ignore_ascii_case(expected))
                })
                && (service == Some(entry.th32ProcessID) || window_matches(entry.th32ProcessID))
            {
                running = true;
                let modules = CreateToolhelp32Snapshot(
                    TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32,
                    entry.th32ProcessID,
                );
                if modules != INVALID_HANDLE_VALUE {
                    let mut module: MODULEENTRY32W = std::mem::zeroed();
                    module.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
                    let mut loaded = Module32FirstW(modules, &mut module);
                    let (mut python, mut qt) = (false, false);
                    while loaded != 0 {
                        let count = module
                            .szModule
                            .iter()
                            .position(|c| *c == 0)
                            .unwrap_or(module.szModule.len());
                        let name = String::from_utf16_lossy(&module.szModule[..count])
                            .to_ascii_lowercase();
                        python |= name.starts_with("python3") && name.ends_with(".dll");
                        qt |= name == "qt6widgets.dll";
                        loaded = Module32NextW(modules, &mut module);
                    }
                    CloseHandle(modules);
                    if python && (qt || service == Some(entry.th32ProcessID)) {
                        found.push(entry.th32ProcessID);
                    }
                }
            }
            next = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        Ok((found, running))
    }
}

#[cfg(not(windows))]
fn targets() -> Result<(Vec<u32>, bool)> {
    Err("宿主图形界面连接仅支持 Windows。".into())
}

fn no_link(path: &Path) -> Result<()> {
    for parent in path.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() {
                return Err("插件运行目录包含重定向链接，未写入或运行文件。".into());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("插件运行目录包含重定向链接。".into());
                }
            }
        }
    }
    Ok(())
}

fn image_tag() -> Result<String> {
    let path = std::env::current_exe()
        .map_err(|_| "无法定位插件提供者。")?
        .parent()
        .ok_or("无法定位插件目录。")?
        .join("bridge")
        .join(profile_text("dll"));
    let bytes = fs::read(path).map_err(|_| "插件缺少当前版本的本体桥。")?;
    Ok(format!("{:x}", Sha256::digest(bytes))[..16].to_string())
}

// 一条龙完整发行包把解释器封装在启动器内。只收起本次新进程创建的窗口，
// 每个窗口处理一次，后续用户从任务栏还原时不干预，也不确认任何资源下载。
#[cfg(windows)]
fn launch_minimized(program: &Path, cwd: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_SHOWMINNOACTIVE,
            ShowWindowAsync,
        },
    };
    struct Windows {
        id: u32,
        seen: std::collections::HashSet<usize>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: isize) -> i32 {
        let windows = unsafe { &mut *(data as *mut Windows) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == windows.id
            && unsafe { IsWindowVisible(hwnd) } != 0
            && windows.seen.insert(hwnd as usize)
            && unsafe { IsIconic(hwnd) } == 0
        {
            unsafe { ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE) };
        }
        1
    }
    let mut child = Command::new(program)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("PUDDING_PLUGIN_DATA_DIR")
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|_| "未能打开软件的发行版启动器。")?;
    thread::spawn(move || {
        let mut windows = Windows {
            id: child.id(),
            seen: Default::default(),
        };
        let deadline = Instant::now() + Duration::from_secs(40);
        while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
            unsafe { EnumWindows(Some(visit), &mut windows as *mut Windows as isize) };
            thread::sleep(Duration::from_millis(60));
        }
    });
    POSSIBLE_WRITES.with(|n| n.set(n.get() + 1));
    Ok(())
}

#[cfg(windows)]
fn launch_desktop(silent: bool) -> Result<()> {
    use std::{
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        UI::{
            Shell::ShellExecuteW,
            WindowsAndMessaging::{SW_SHOWMINNOACTIVE, SW_SHOWNORMAL},
        },
    };
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    let spec = &profile()["launcher"];
    let name = spec["name"].as_str().expect("软件名称");
    let backend = spec["backgroundModule"].as_str().filter(|_| silent);
    let paths = |key: &str| {
        spec[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let select = |folder: &Path| {
        if !folder.is_absolute() || !paths("files").all(|f| folder.join(f).is_file()) {
            return None;
        }
        if paths("files").any(|file| no_link(&folder.join(file)).is_err()) {
            return None;
        }
        // 源码版优先采用官方后台模块。独立发行版没有 python.exe，使用包内启动器。
        if let Some(module) = backend {
            if let Some(exe) = spec["runtimeLauncher"].as_str()
                && folder.join(exe).is_file()
                && folder.join(".runtime").is_dir()
            {
                return Some((folder.join(exe), folder.to_owned(), None));
            }
            let entry = folder
                .join("src")
                .join(module.replace('.', "/"))
                .with_extension("py");
            if !entry.is_file() || no_link(&entry).is_err() {
                return None;
            }
            for path in paths("python") {
                let python = folder.join(path).with_file_name("python.exe");
                let env = python.parent()?.parent()?;
                if python.is_file()
                    && env.join("pyvenv.cfg").is_file()
                    && env.join("Lib/site-packages/uvicorn").is_dir()
                    && env.join("Lib/site-packages/mcp").is_dir()
                {
                    return Some((python, folder.to_owned(), Some(module)));
                }
            }
            return None;
        }
        for exe in paths("programs") {
            let program = folder.join(exe);
            if program.is_file() {
                return Some((program, folder.to_owned(), None));
            }
        }
        for exe in paths("python") {
            let program = folder.join(exe);
            if program.is_file() && program.parent()?.parent()?.join("pyvenv.cfg").is_file() {
                return Some((program, folder.join("src"), spec["module"].as_str()));
            }
        }
        None
    };
    let mut locations = Vec::new();
    // 非标准安装位置只接受本机目录，程序名、模块和参数均由插件固定。
    let location = data_dir()?.join("host-directory.txt");
    if location.is_file() {
        let saved =
            fs::read_to_string(&location).map_err(|_| format!("无法读取{name}安装目录。"))?;
        locations.push(PathBuf::from(saved.trim_start_matches('\u{feff}').trim()));
    } else {
        if let Some(index) = spec["index"].as_str()
            && let Some(local) = std::env::var_os("LOCALAPPDATA")
        {
            let file = PathBuf::from(local).join(index);
            if let Some(data) = fs::read(file)
                .ok()
                .and_then(|s| serde_json::from_slice::<Value>(&s).ok())
            {
                locations.extend(
                    data["installs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["path"].as_str())
                        .map(PathBuf::from),
                );
            }
        }
        for drive in 'C'..='Z' {
            let root = PathBuf::from(format!("{drive}:\\"));
            if unsafe { GetDriveTypeW(wide(&root).as_ptr()) } == 3 {
                locations.extend(paths("folders").map(|folder| root.join(folder)));
            }
        }
    }
    let (program, cwd, module) = locations
        .iter()
        .filter(|dir| {
            let Some(std::path::Component::Prefix(prefix)) = dir.components().next() else {
                return false;
            };
            let std::path::Prefix::Disk(letter) = prefix.kind() else {
                return false;
            };
            let root = PathBuf::from(format!("{}:\\", char::from(letter)));
            unsafe { GetDriveTypeW(wide(&root).as_ptr()) == 3 }
        })
        .find_map(|dir| select(dir))
        .ok_or_else(|| {
            if backend.is_some() {
                format!("未找到{name}的本机后台服务或运行环境，请检查软件安装。")
            } else {
                format!("找不到{name}的安装目录，请先打开{name}再连接。")
            }
        })?;
    no_link(&program)?;
    if backend.is_some() && module.is_none() {
        return launch_minimized(&program, &cwd);
    }
    if let Some(module) = backend {
        use std::os::windows::process::CommandExt;
        let port = profile()["servicePort"]
            .as_u64()
            .ok_or("缺少本机服务端口。")?;
        if service_process().is_some() {
            return Err(format!("{name}的本机服务端口已占用，请检查已打开的实例。"));
        }
        let mut process = Command::new(&program);
        process
            .current_dir(&cwd)
            .env("PYTHONPATH", cwd.join("src"))
            .env_remove("PUDDING_PLUGIN_DATA_DIR")
            .args(["-B", "-m", module, "--host", "127.0.0.1", "--port"])
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000);
        let mut child = process
            .spawn()
            .map_err(|_| format!("无法启动{name}的本机后台服务。"))?;
        POSSIBLE_WRITES.with(|count| count.set(count.get() + 1));
        let deadline = Instant::now() + Duration::from_secs(30);
        while service_process().is_none() {
            if let Some(code) = child
                .try_wait()
                .map_err(|_| format!("无法读取{name}后台服务状态。"))?
            {
                return Err(format!(
                    "{name}后台服务启动后退出（{code}），请检查软件依赖。"
                ));
            }
            if Instant::now() >= deadline {
                return Err(format!("{name}后台服务还在初始化，请稍后查看连接状态。"));
            }
            thread::sleep(Duration::from_millis(350));
        }
        return Ok(());
    }
    let args = module
        .map(|m| format!("-B -m {m}"))
        .or_else(|| {
            spec["trayArgument"]
                .as_str()
                .filter(|_| silent)
                .map(String::from)
        })
        .map(|s| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
    let code = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            wide(&program).as_ptr(),
            args.as_ref().map_or(null(), |s| s.as_ptr()),
            wide(&cwd).as_ptr(),
            if silent {
                SW_SHOWMINNOACTIVE
            } else {
                SW_SHOWNORMAL
            },
        )
    } as isize;
    if code <= 32 {
        return Err(format!("无法打开{name}，请检查软件安装位置和运行权限。"));
    }
    POSSIBLE_WRITES.with(|count| count.set(count.get() + 1));
    Ok(())
}

#[cfg(not(windows))]
fn launch_desktop(_: bool) -> Result<()> {
    Err("自动启动仅支持 Windows。".into())
}

fn connect(args: &Value) -> Result<Value> {
    if let Ok(connection) = load()
        && let Ok(status) = connection.status()
    {
        if status["policyRevision"] == POLICY && status["nativeImage"] == image_tag()? {
            return Ok(
                json!({"connected":true,"targetPid":connection.target_pid,"version":status["hostVersion"],"status":status}),
            );
        }
        connection.request(
            profile_text("stopPath"),
            &json!({"confirm":true}),
            Duration::from_secs(10),
        )?;
        for _ in 0..20 {
            if connection.status().is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    let (mut candidates, running) = targets()?;
    let selected = args.get("pid").and_then(Value::as_u64);
    let mut launched = false;
    if candidates.is_empty() && selected.is_none() && (running || args["startIfNotRunning"] == true)
    {
        if !running {
            launch_desktop(args["launchSilently"] == true)?;
            launched = true;
        }
        let deadline = Instant::now() + Duration::from_secs(if launched { 30 } else { 8 });
        while candidates.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(400));
            candidates = targets()?.0;
        }
        if candidates.is_empty() {
            return Err(format!(
                "{}还没有准备好，请确认主界面已打开，再点击连接。",
                profile()["launcher"]["name"].as_str().unwrap_or("软件")
            ));
        }
    }
    let pid = if let Some(selected) = selected {
        let selected = u32::try_from(selected).map_err(|_| "进程编号无效。")?;
        if !candidates.contains(&selected) {
            return Err("指定进程不是已就绪的宿主图形界面，或当前权限无法读取。".into());
        }
        selected
    } else {
        match candidates.as_slice() {
            [pid] => *pid,
            [] => {
                return Err(format!(
                    "{}尚未打开。请先打开软件，或在连接设置中开启「软件未运行时启动」。",
                    profile()["launcher"]["name"].as_str().unwrap_or("软件")
                ));
            }
            _ => {
                return Err(format!("有多个宿主图形界面，请用 pid 选择：{candidates:?}"));
            }
        }
    };
    let root = data_dir()?;
    no_link(&root)?;
    fs::create_dir_all(&root).map_err(|_| "无法创建插件数据目录。")?;
    let base_port = profile()["port"].as_u64().expect("port") as u16;
    let port = (base_port..base_port + 64)
        .find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok())
        .ok_or("没有可用的宿主本机连接端口。")?;
    let connection = Connection {
        port,
        token: format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ),
        target_pid: pid,
    };
    let source = std::env::current_exe()
        .map_err(|_| "无法定位插件提供者。")?
        .parent()
        .ok_or("无法定位插件目录。")?
        .join("bridge");
    let dll = fs::read(source.join(profile_text("dll")))
        .map_err(|_| "插件缺少宿主桥 DLL，请重新导入完整交付目录。")?;
    let fingerprint = format!("{:x}", Sha256::digest(&dll));
    // DLL 随宿主常驻；按内容存放运行文件，避免覆盖被现有 GUI 锁定的版本。
    let runtime = root.join("runtime").join(&fingerprint[..16]);
    no_link(&runtime)?;
    fs::create_dir_all(&runtime).map_err(|_| "无法创建宿主桥运行目录。")?;
    for name in [profile_text("dll"), profile_text("injector")] {
        let target = runtime.join(name);
        no_link(&target)?;
        let bytes = fs::read(source.join(name)).map_err(|_| "宿主插件文件不完整。")?;
        if fs::read(&target).ok().as_ref() != Some(&bytes) {
            fs::write(&target, bytes).map_err(|_| "无法准备宿主桥运行文件。")?;
        }
    }
    // 提交前持久化连接证据；即使注入器超时，也可再次只读核实而不盲目重注入。
    no_link(&root.join(CONFIG))?;
    fs::write(
        root.join(CONFIG),
        serde_json::to_vec_pretty(&connection).map_err(|_| "连接配置序列化失败。")?,
    )
    .map_err(|_| "无法保存宿主连接配置。")?;
    let mut command = Command::new(runtime.join(profile_text("injector")));
    command
        .args(["--pid", &pid.to_string(), "--port", &port.to_string()])
        .env(profile_text("tokenEnvironment"), &connection.token)
        .current_dir(&runtime)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    POSSIBLE_WRITES.with(|count| count.set(count.get() + 1));
    let mut child = command
        // 注入器启动后的错误不能报告为“未提交”。
        .spawn()
        .map_err(|_| "无法启动随插件提供的宿主连接程序。")?;
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if let Some(code) = child.try_wait().map_err(|_| "无法核对连接程序状态。")? {
            if !code.success() && connection.status().is_err() {
                return Err(format!(
                    "宿主连接程序返回 {}。请检查两者权限与 GUI 就绪状态。",
                    code.code().unwrap_or(-1)
                ));
            }
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("连接请求超时，宿主结果未知。请先检查连接状态，勿重复提交。".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let status = connection.status()?;
    if status["policyRevision"] != POLICY || status["nativeImage"] != image_tag()? {
        return Err("宿主仍载有旧桥，请重新打开宿主后连接。".into());
    }
    Ok(
        json!({"connected":true,"launched":launched,"targetPid":pid,"version":status["hostVersion"],"status":status}),
    )
}

fn connection_status() -> Value {
    match load().and_then(|connection| connection.status().map(|status| (connection, status))) {
        Ok((_, status))
            if status["policyRevision"] != POLICY
                || image_tag().is_ok_and(|image| status["nativeImage"] != image) =>
        {
            json!({"connected":false,"reloadRequired":true,"message":"插件有新的本体桥，点击连接即可在当前宿主中重新挂接。"})
        }
        Ok((connection, status)) => {
            json!({"connected":true,"targetPid":connection.target_pid,"version":status["hostVersion"],"status":status})
        }
        Err(message) => json!({"connected":false,"reason":message,"message":message}),
    }
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name":name,"title":description,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
}

fn bindings() -> &'static serde_json::Map<String, Value> {
    static TABLE: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../runtime-bindings.json")).expect("业务映射")
    })
}

fn mapped_contract(id: &str) -> Option<Value> {
    let mapping = bindings().get(id)?;
    let definitions: Vec<Value> = serde_json::from_str(TOOLS).expect("工具契约");
    let tool = definitions.iter().find(|t| t["name"] == mapping[0])?;
    let manifest: Value = serde_json::from_str(MANIFEST).expect("工具策略");
    let effect = &manifest["entry"]["toolExecution"][mapping[0].as_str()?]["effect"];
    let mode = mapping.get(2).and_then(Value::as_str).unwrap_or("");
    let schema = match mode {
        "run" | "stop" | "toggle" => {
            let mut s = tool["inputSchema"]["oneOf"][usize::from(mode == "run")].clone();
            if mode == "toggle" {
                s["properties"]["method"] =
                    json!({"enum":["pause","resume"],"description":"指定所需状态，不能盲目翻转"});
            } else {
                s["properties"].as_object_mut()?.remove("method");
                s["required"]
                    .as_array_mut()?
                    .retain(|value| value != "method");
            }
            s
        }
        "stop?" | "pause?" | "running?" | "state" => {
            json!({"type":"object","properties":{},"additionalProperties":false})
        }
        "appName" | "registered" | "standalone" | "internalApp" | "needNotify" => {
            json!({"type":"object","properties":{"appId":{"type":"string","minLength":1,"description":"应用工厂登记的编号"}},"required":["appId"],"additionalProperties":false})
        }
        "" => tool["inputSchema"].clone(),
        _ => return None,
    };
    Some(
        json!({"tool":mapping[0],"summary":mapping[1],"mode":mode,"effect":effect,"inputSchema":schema}),
    )
}

fn decorate_runtime(item: &mut Value, detail: bool) {
    let Some(id) = item["methodId"].as_str().map(str::to_owned) else {
        return;
    };
    let owner = item["source"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches("runtime:");
    let symbol = item["qualifiedName"].as_str().unwrap_or("");
    let key = format!("{owner}.{symbol}");
    let entries = &host_operations::documents()["entries"];
    let entry = entries.get(&key).or_else(|| {
        key.strip_suffix(".__init__")
            .and_then(|key| entries.get(key))
    });
    if let Some(entry) = entry {
        host_operations::supplement(item, entry, detail)
    }
    if let Some(binding) = mapped_contract(&id) {
        item["relatedBusinessCall"] = binding;
    }
    item["executionMode"] = json!(if item["callable"] != true {
        "metadata"
    } else if item["effect"] == "readOnly" {
        "api.read"
    } else {
        "api.invoke"
    });
    if detail {
        let selector = &item["selector"];
        if item["callable"] != true
            && item["kind"] != "constructor"
            && selector["target"].is_string()
        {
            let inspect = json!({"target":selector["target"],"path":selector.get("path").cloned().unwrap_or(json!([])),"query":item["name"]});
            item["inspection"] = json!({"tool":"host.inspect","selector":inspect,"requirements":"仅在常规能力有实际缺口时附上现场证据和 gapId。按检查结果中的 canPrepareInvoke 或 canPrepareSet 预览，一次性计划不能重放。"});
        }
        add_guide(item);
    }
}

fn add_guide(item: &mut Value) {
    let read = item["effect"] == "readOnly";
    let mut fields = Vec::new();
    let schema = item.get("namedInputSchema").unwrap_or(&item["inputSchema"]);
    if let Some(props) = schema["properties"].as_object() {
        for (name, prop) in props {
            let required = schema["required"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == name));
            fields.push(json!({"name":name,"required":required,"constraint":prop}));
        }
    }
    let source = item
        .get("source")
        .or_else(|| item.get("documentationSource"))
        .cloned()
        .unwrap_or(json!("bridge/tools.json"));
    let reason = if item["callable"] != true {
        "该成员已登记，先核对不可用原因及可用的业务入口。"
    } else if read {
        "只读结果只证明观测时的状态，不能作为任务已经执行的证据。"
    } else if item["effect"] == "localWrite" || item["effect"] == "configurationWrite" {
        "按读取时的修订保存并回读目标字段，遇到版本冲突不得覆盖。"
    } else {
        "受理与执行结果分开核对。只按本次实例、作业标识和时间确认结果，未知时不要重复提交。"
    };
    item["guide"] = json!({"purpose":item["summary"],"sourceReference":source,"parameters":fields,"verification":reason});
}

fn registered_directory(name: &str, args: &Value, definitions: &Value) -> Result<Value> {
    let manifest: Value = serde_json::from_str(MANIFEST).map_err(|_| "策略无效")?;
    let query = args["query"].as_str().unwrap_or("").to_lowercase();
    let mut rows = vec![];
    for tool in definitions["tools"].as_array().ok_or("工具目录为空")? {
        let key = tool["name"].as_str().ok_or("缺少工具名")?;
        let id = format!("registered.{key}");
        let policy = &manifest["entry"]["toolExecution"][key];
        let mut item = json!({"methodId":id,"group":"tools","tool":key,"displayName":tool.get("title").unwrap_or(&tool["name"]),"summary":tool["description"],
            "callable":true,"executionMode":"tools/call","effect":policy["effect"],"source":"tools/list","agentTool":format!("plugin.{}.{key}",profile_text("id"))});
        if name == "api.describe" {
            if args["methodId"] != id {
                continue;
            }
            item["inputSchema"] = tool["inputSchema"].clone();
            item["policy"] = policy.clone();
            add_guide(&mut item);
            return Ok(item);
        }
        if query.is_empty() || item.to_string().to_lowercase().contains(&query) {
            rows.push(item)
        }
    }
    if name == "api.describe" {
        return Err("当前提供者未登记该工具。".into());
    }
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let limit = args["limit"].as_u64().unwrap_or(20) as usize;
    let total = rows.len();
    Ok(
        json!({"items":rows.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),"total":total,"offset":offset,"limit":limit,"nextOffset":(offset+limit<total).then_some(offset+limit)}),
    )
}

fn invoke_tool(properties: Value) -> Value {
    let definitions: Vec<Value> = serde_json::from_str(TOOLS).expect("工具契约");
    let manifest: Value = serde_json::from_str(MANIFEST).expect("插件策略");
    let mut choices = vec![json!({"pattern":r"^runtime\..+"})];
    let mut conditions = Vec::new();
    for definition in definitions {
        let name = definition["name"].as_str().expect("工具名");
        if matches!(
            manifest["entry"]["toolExecution"][name]["effect"].as_str(),
            Some("readOnly" | "internalState")
        ) {
            continue;
        }
        let aliases = json!([
            name,
            format!("tool.{name}"),
            format!("{}.{name}", profile_text("id")),
            format!("plugin.{}.{name}", profile_text("id"))
        ]);
        let selector = json!({"enum":aliases});
        choices.push(selector.clone());
        conditions.push(
            json!({"if":{"properties":{"methodId":selector},"required":["methodId"]},
            "then":{"properties":{"arguments":definition["inputSchema"]}}}),
        );
    }
    for (enabled, pattern, schema) in [
        (
            host_operations::enabled(),
            r"^operation\.[\p{L}\p{N}_]+(?:\.[\p{L}\p{N}_]+)+$",
            json!({"type":"object"}),
        ),
        (
            profile()["settingCatalog"] == true,
            r"^setting\..+\.set$",
            json!({"type":"object","properties":{"value":{},"revision":{"type":"string"}},"required":["value","revision"],"additionalProperties":false}),
        ),
        (
            profile()["taskCatalog"] == true || profile()["applicationCatalog"] == true,
            r"^task\..+\.start$",
            json!({"type":"object","properties":{},"additionalProperties":false}),
        ),
        (
            profile()["applicationCatalog"] == true,
            r"^app\..+\.config\.set$",
            app_schema("config.update", &["appId", "catalogHash"]),
        ),
        (
            profile()["applicationCatalog"] == true && profile_text("id") == "zzz",
            r"^app\..+\.config\.load$",
            app_schema("config.load", &["appId", "catalogHash"]),
        ),
    ] {
        if enabled {
            let selector = json!({"pattern":pattern});
            choices.push(selector.clone());
            conditions.push(
                json!({"if":{"properties":{"methodId":selector},"required":["methodId"]},
                "then":{"properties":{"arguments":schema}}}),
            );
        }
    }
    let mut definition = tool(
        "api.invoke",
        "仅执行写入方法；读取用 api.read。按当前目录版本及该方法原始参数调用，不能用配置 revision 替代 catalogVersion。",
        properties,
        &["methodId", "catalogVersion", "arguments"],
    );
    definition["inputSchema"]["properties"]["methodId"] =
        json!({"type":"string","minLength":1,"maxLength":512,"anyOf":choices});
    definition["inputSchema"]["allOf"] = json!(conditions);
    definition
}

fn validate_input(schema: &Value, args: &Value) -> Result<()> {
    let validator = jsonschema::validator_for(schema).map_err(|_| "插件输入契约无效。")?;
    if !validator.is_valid(args) {
        INPUT_REJECTED.with(|rejected| rejected.set(true));
        return Err(format!(
            "输入参数与当前契约不一致（类型约束 {}），操作未提交。",
            schema.get("type").unwrap_or(&Value::Null)
        ));
    }
    Ok(())
}

fn tools() -> Value {
    let mut tools: Vec<Value> = serde_json::from_str(TOOLS).expect("已提交的工具契约必须有效");
    for tool in &mut tools {
        tool.as_object_mut().expect("工具对象").remove("path");
    }
    let search = json!({"query":{"type":"string","maxLength":256},"group":{"type":"string","description":"省略跨目录搜索；tasks 任务，settings 配置，catalog 工具，runtime 运行时成员"},"offset":{"type":"integer","minimum":0,"maximum":1000000},"limit":{"type":"integer","minimum":1,"maximum":100}});
    let detail = json!({"methodId":{"type":"string","minLength":1,"maxLength":512}});
    let read = json!({"methodId":{"type":"string","minLength":1,"maxLength":512},"arguments":{"type":"object"}});
    let invoke = json!({"methodId":{"type":"string","minLength":1,"maxLength":512},"catalogVersion":{"type":"string","minLength":1},"arguments":{"type":"object"}});
    tools.extend([
        tool("connection.status", "查看宿主连接状态", json!({}), &[]),
        tool(
            "connection.connect",
            "连接现有软件。仅在明确允许启动、未选择进程且软件没有运行时打开图形界面。",
            json!({"pid":{"type":"integer","minimum":1},"startIfNotRunning":{"type":"boolean","default":false},"launchSilently":{"type":"boolean","default":false}}),
            &[],
        ),
        tool(
            "connection.disconnect",
            "断开宿主桥，保留宿主程序",
            json!({}),
            &[],
        ),
        tool(
            "api.search",
            "默认检索宿主当前声明的能力。host 查本体，runtime 查已加载成员，operations 查后台反射操作，tasks 查任务，settings 查设置。支持时还可按 workflows、schedules、runs 查现场流程、计划和运行记录。tools 单独列插件工具。",
            search,
            &[],
        ),
        tool(
            "api.describe",
            "查看宿主运行时方法契约",
            detail,
            &["methodId"],
        ),
        tool(
            "api.read",
            "按运行时契约读取设置或状态，返回对应目录版本；设置结果还包含类型明确的 writeContract",
            read,
            &["methodId"],
        ),
        invoke_tool(invoke),
    ]);
    json!({"tools":tools})
}

// 只移除由现场目录绑定的参数，其他约束始终来自原工具，包括配置值的类型和数量限制。
fn app_schema(name: &str, bound: &[&str]) -> Value {
    if profile()["applicationCatalog"] != true {
        return Value::Null;
    }
    let tools: Vec<Value> = serde_json::from_str(TOOLS).expect("工具契约");
    let mut schema = tools
        .iter()
        .find(|tool| tool["name"] == name)
        .expect("应用工具")["inputSchema"]
        .clone();
    let properties = schema["properties"].as_object_mut().expect("应用参数");
    for key in bound {
        properties.remove(*key);
    }
    if let Some(required) = schema["required"].as_array_mut() {
        required.retain(|key| !bound.contains(&key.as_str().unwrap_or("")));
    }
    schema
}

fn application_methods(
    connection: &Connection,
    status: &Value,
    methods: &mut Vec<Value>,
) -> Result<()> {
    let snapshot = bridge_call(
        connection,
        "catalog.search",
        &json!({"includeInternal":true}),
    )?;
    if snapshot["catalogHash"] != status["catalogVersion"] {
        return Err("读取应用期间宿主目录已变化，请重新搜索。".into());
    }
    let instance = &snapshot["currentInstanceIdx"];
    let mut seen = std::collections::HashSet::new();
    let get = app_schema("config.read", &["appId"]);
    let set = app_schema("config.update", &["appId", "catalogHash"]);
    let load = app_schema("config.load", &["appId", "catalogHash"]);
    for app in snapshot["apps"].as_array().ok_or("宿主未返回应用目录。")? {
        let id = app["appId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("应用缺少编号。")?;
        if !seen.insert(id) {
            return Err("宿主返回了重复的应用编号。".into());
        }
        let label = &app["appName"];
        for (op, tool, effect, schema) in [
            ("get", "config.read", "readOnly", &get),
            ("set", "config.update", "configurationWrite", &set),
            ("load", "config.load", "localWrite", &load),
        ] {
            if op == "load" && profile_text("id") != "zzz" {
                continue;
            }
            let supported = app["supportsConfig"] != false;
            methods.push(json!({"methodId":format!("app.{id}.config.{op}"),"group":"settings","displayName":label,
                "summary":if op=="get" {"读取指定实例已加载的应用配置及 configHash；未加载时先显式调用 config.load"} else if op=="load" {"通过宿主官方工厂加载指定实例与分组的配置并回读，可能创建默认配置文件，不启动任务"} else {"按读取时的 configHash 更新指定实例已有字段并回读"},
                "tool":tool,"effect":effect,"inputSchema":schema,"callable":supported,"appId":id,"currentInstanceIdx":instance,
                "unavailableReason":if supported {Value::Null} else {json!("宿主工厂没有独立应用配置；请从 runtime 目录查询宿主共享设置对象")},
                "source":"runtime:applicationFactoryMap","executionMode":"inline"}));
        }
        // 只有宿主明确登记为独立应用或整组入口才生成启动方法。内部应用不升级为可启动项。
        let group = app["runMethod"] == "runGroup" && snapshot["groupAppId"] == id;
        let single = app["runMethod"] == "run"
            && app["internalApp"] == false
            && snapshot["groupAppId"] != id;
        if !group && !single {
            continue;
        }
        let available = instance.as_u64().is_some();
        methods.push(json!({"methodId":format!("task.{id}.start"),"group":"tasks","displayName":label,
            "summary":if group {"启动整组，沿用宿主选定的实例范围"} else {"仅启动当前实例的这一个应用"},
            "tool":"native.invoke","effect":"gameWrite","callable":available,"appId":id,"runMethod":app["runMethod"],
            "currentInstanceIdx":instance,"unavailableReason":if available {Value::Null} else {json!("当前没有已选实例")},
            "source":"runtime:applicationFactoryMap","executionMode":"inline",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
    }
    Ok(())
}

fn catalog(connection: &Connection) -> Result<(Value, Vec<Value>)> {
    let status = connection.status()?;
    let snapshot = if profile()["settingCatalog"] == true {
        connection.request("/config/describe", &json!({}), Duration::from_secs(15))?
    } else {
        json!({"fields":[],"revision":""})
    };
    let fields = snapshot["fields"]
        .as_array()
        .ok_or("宿主没有返回动态设置目录。")?;
    let version = status["catalogVersion"]
        .as_str()
        .ok_or("桥未返回目录版本。")?;
    let mut methods = Vec::new();
    for field in fields {
        let key = field["key"].as_str().ok_or("设置字段缺少名称。")?;
        for op in ["get", "set"] {
            let write = op == "set";
            let properties = if write {
                json!({"value":field["valueSchema"],"revision":{"type":"string","description":"当前配置 revision；先读后写"}})
            } else {
                json!({})
            };
            methods.push(json!({"methodId":format!("setting.{key}.{op}"),"displayName":field["description"],"group":"settings","summary":field["description"],
                "effect":if write {"configurationWrite"} else {"readOnly"},"callable":!write || field["writable"] == true,
                "unavailableReason":if write {field.get("writeRestriction").cloned().unwrap_or(Value::Null)} else {Value::Null},
                "catalogVersion":version,"inputSchema":{"type":"object","properties":properties,"required":if write {json!(["value","revision"])} else {json!([])},"additionalProperties":false},
                "executionMode":"inline","setting":field,"revision":snapshot["revision"],"documentationSource":"runtime:cfg.config+module.settings_registry"}));
        }
    }
    let bridge_tools: Vec<Value> = serde_json::from_str(TOOLS).map_err(|_| "工具契约无效。")?;
    let manifest: Value = serde_json::from_str(MANIFEST).map_err(|_| "插件策略无效。")?;
    for tool in bridge_tools {
        let name = tool["name"].as_str().ok_or("工具缺少名称。")?;
        let effect = manifest["entry"]["toolExecution"][name]["effect"]
            .as_str()
            .unwrap_or("hostCommand");
        methods.push(json!({"methodId":format!("{}.{name}", profile_text("id")),"displayName":tool["title"],"group":if name.starts_with("task.") {"tasks"} else {"catalog"},"summary":tool["description"],
            "effect":effect,"callable":true,"catalogVersion":version,"inputSchema":tool["inputSchema"],"tool":name,"executionMode":"inline"}));
    }
    let tasks = if profile()["taskCatalog"] == true {
        connection.request("/tasks/search", &json!({}), Duration::from_secs(12))?
    } else {
        json!({"tasks":[]})
    };
    for task in tasks["tasks"].as_array().ok_or("宿主未返回任务目录。")? {
        let id = task["id"].as_str().ok_or("宿主任务缺少编号。")?;
        methods.push(json!({"methodId":format!("task.{id}.start"),"displayName":task["label"],"group":"tasks","summary":task["description"],
            "effect":"gameWrite","callable":task["startable"] == true,"unavailableReason":if task["startable"] == true {Value::Null} else {json!("当前宿主后端不支持此任务")},
            "catalogVersion":version,"inputSchema":{"type":"object","properties":{},"additionalProperties":false},"tool":"task.start","taskId":id,"executionMode":"inline"}));
    }
    // 值版本与对象、方法签名版本分开；目录不依赖现成 MCP 的能力范围。
    if profile()["applicationCatalog"] == true {
        application_methods(connection, &status, &mut methods)?;
    }
    let docs = host_operations::documents();
    for method in &mut methods {
        let entry = if let Some(id) = method["taskId"].as_str() {
            docs["tasks"].get(id)
        } else if let Some(id) = method["appId"].as_str() {
            docs["applications"].get(id)
        } else if let Some(key) = method["setting"]["key"].as_str() {
            docs["settings"].get(key)
        } else {
            None
        };
        if let Some(entry) = entry {
            if let Some(text) = entry["purpose"].as_str().filter(|s| !s.is_empty()) {
                let old = method["summary"].as_str().unwrap_or("");
                if !old.contains(text) {
                    method["summary"] = json!(format!("{text} {old}"))
                }
            }
            host_operations::supplement(method, entry, true);
        }
        if method["executionMode"] == "inline" {
            method["executionMode"] = json!(if method["effect"] == "readOnly" {
                "api.read"
            } else {
                "api.invoke"
            });
        }
    }
    let contracts: Vec<_> = methods.iter().map(|method| json!({"methodId":method["methodId"],"inputSchema":method["inputSchema"],"callable":method["callable"],"effect":method["effect"],"methodVersion":method["methodVersion"],"instance":method["currentInstanceIdx"],"scope":method["runMethod"]})).collect();
    let api_version = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(version, contracts)).map_err(|_| "目录版本计算失败。")?
        )
    );
    for method in &mut methods {
        method["catalogVersion"] = json!(api_version);
    }
    Ok((status, methods))
}

fn matches_bridge_contract(method: &Value, version: &Value, description: &Value) -> bool {
    let Some(tool) = method["tool"].as_str().filter(|tool| !tool.is_empty()) else {
        return false;
    };
    method.get("setting").is_none()
        && method.get("taskId").is_none()
        && method["inputSchema"].is_object()
        && version.as_str().is_some_and(|version| !version.is_empty())
        && description["found"] == true
        && description["contractVersion"] == *version
        && description["item"]["id"] == format!("tool.{tool}")
        && description["item"]["agentCall"]["tool"]
            == format!("plugin.{}.{tool}", profile_text("id"))
        && description["item"]["agentCall"]["inputSchema"] == method["inputSchema"]
}

fn api(connection: &Connection, name: &str, args: &Value) -> Result<Value> {
    if name != "api.search"
        && args["methodId"]
            .as_str()
            .is_some_and(|id| id.starts_with("collection."))
    {
        return host_operations::read_member(connection, name, args);
    }
    if host_operations::enabled() && name != "api.search" {
        let id = args["methodId"].as_str().unwrap_or("");
        if id == "operation.status" {
            return host_operations::status(connection, name, args);
        }
        if id.starts_with("operation.") {
            return host_operations::call(connection, name, args);
        }
    }
    let mut normalized = args.clone();
    if let Some(id) = args["methodId"].as_str() {
        let plain = id
            .strip_prefix("tool.")
            .or_else(|| id.strip_prefix(&format!("plugin.{}.", profile_text("id"))))
            .unwrap_or(id);
        let definitions: Vec<Value> = serde_json::from_str(TOOLS).expect("工具契约");
        if definitions.iter().any(|tool| tool["name"] == plain) {
            normalized["methodId"] = json!(format!("{}.{plain}", profile_text("id")));
        }
    }
    let args = &normalized;
    if name != "api.search"
        && args["methodId"]
            .as_str()
            .is_some_and(|id| id.starts_with("runtime."))
    {
        let id = args["methodId"].as_str().unwrap();
        let mut description = connection.request(
            "/runtime/describe",
            &json!({"methodId":id}),
            Duration::from_secs(35),
        )?;
        if description["methodId"] != id {
            return Err("宿主返回的方法身份与请求不符。".into());
        }
        decorate_runtime(&mut description, true);
        if name == "api.describe" {
            // 构造器和提交操作具有不同语义，仅关联同一限定类型在本次后台实际登记的业务入口。
            if description["kind"] == "constructor" && host_operations::available(connection) {
                let module = description["source"]
                    .as_str()
                    .unwrap_or("")
                    .trim_start_matches("runtime:");
                let qualified = description["qualifiedName"]
                    .as_str()
                    .unwrap_or("")
                    .trim_end_matches(".__init__");
                let op = format!("operation.{module}.{qualified}");
                if let Ok((items, _)) = host_operations::list(connection)
                    && let Some(item) = items.into_iter().find(|v| v["methodId"] == op)
                {
                    description["relatedOperation"] = item;
                }
            }
            return Ok(description);
        }
        if description["callable"] != true {
            return Err("当前本体成员没有可调用契约。".into());
        }
        let read = description["effect"] == "readOnly";
        if read != (name == "api.read") {
            return Err("读写入口与当前本体成员契约不符。".into());
        }
        if !read && args["catalogVersion"] != description["catalogVersion"] {
            return Err("本体版本已变化，操作未提交。".into());
        }
        let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Err("arguments 必须是对象。".into());
        }
        validate_input(&description["inputSchema"], &arguments)?;
        return connection.request(if read {"/runtime/read"} else {"/runtime/invoke"},&json!({"methodId":id,"catalogVersion":description["catalogVersion"],"arguments":arguments}),Duration::from_secs(35));
    }
    // 显式查本体时无需先读设置、任务和应用。跨目录搜索时业务条目在前，分别保留版本。
    let runtime_only = name == "api.search" && args["group"] == "runtime";
    let operations_only = name == "api.search" && args["group"] == "operations";
    let collection_only = name == "api.search"
        && host_operations::collections()
            .iter()
            .any(|s| Some(s.as_str()) == args["group"].as_str());
    let mut scan_errors = Vec::new();
    let (status, mut methods) = if runtime_only || operations_only || collection_only {
        (Value::Null, Vec::new())
    } else {
        match catalog(connection) {
            Ok(catalog) => catalog,
            Err(error)
                if name == "api.search"
                    && matches!(args["group"].as_str(), None | Some("" | "host")) =>
            {
                scan_errors.push(error);
                (Value::Null, Vec::new())
            }
            Err(error) => return Err(error),
        }
    };
    if name == "api.search" {
        let query = args["query"].as_str().unwrap_or("").to_lowercase();
        let group = args["group"]
            .as_str()
            .filter(|g| *g != "host")
            .unwrap_or("");
        if collection_only || group.is_empty() {
            for collection in host_operations::collections()
                .iter()
                .filter(|s| group.is_empty() || *s == group)
            {
                match host_operations::members(connection, collection) {
                    Ok(mut rows) => methods.append(&mut rows),
                    Err(err) if collection_only => return Err(err),
                    Err(err) => scan_errors.push(format!("{collection}：{err}")),
                }
            }
        }
        if group.is_empty() && host_operations::enabled() && !host_operations::available(connection)
        {
            scan_errors.push(
                "当前连接没有同进程的操作后台。应用和字段仍可查询，后台操作目录未读取。".to_owned(),
            );
        }
        if operations_only || (group.is_empty() && host_operations::available(connection)) {
            match host_operations::list(connection) {
                Ok((mut operations, failed)) => {
                    if failed > 0 {
                        scan_errors.push(format!("宿主报告 {failed} 个模块扫描失败。"))
                    }
                    methods.append(&mut operations);
                    methods.push(json!({"methodId":"operation.status","group":"operations","displayName":"操作执行状态",
                        "summary":"按本次启动时间核对后台操作、节点和失败原因。","effect":"readOnly","executionMode":"api.read","callable":true}));
                }
                Err(error) if operations_only => return Err(error),
                Err(error) => scan_errors.push(error),
            }
        }
        if group.is_empty() {
            methods.retain(|m| {
                m.get("tool").is_none() || m.get("taskId").is_some() || m.get("appId").is_some()
            });
            methods.sort_by_key(|m| match m["group"].as_str() {
                Some("tasks") => 0,
                Some("operations") => 1,
                Some("workflows" | "schedules") => 2,
                Some("settings") => 3,
                _ => 4,
            });
        }
        let filtered: Vec<_> = methods
            .into_iter()
            .filter(|method| {
                (group.is_empty() || method["group"] == group)
                    && !(group == "tasks"
                        && method.get("appId").is_none()
                        && method.get("taskId").is_none())
                    && format!(
                        "{} {} {}",
                        method["methodId"], method["displayName"], method["summary"]
                    )
                    .to_lowercase()
                    .contains(&query)
            })
            .collect();
        let offset = args["offset"].as_u64().unwrap_or(0).min(1000000) as usize;
        let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
        let mut items: Vec<_> = filtered
            .iter()
            .skip(offset)
            .take(limit)
            .map(|method| {
                let mut item = method.clone();
                item.as_object_mut().unwrap().remove("setting");
                item.as_object_mut().unwrap().remove("inputSchema");
                item.as_object_mut().unwrap().remove("parameters");
                item.as_object_mut().unwrap().remove("sourceGuide");
                item
            })
            .collect();
        let version = filtered
            .first()
            .map(|method| method["catalogVersion"].clone())
            .unwrap_or_else(|| status["catalogVersion"].clone());
        let mut total = filtered.len();
        let mut runtime_version = Value::Null;
        let mut runtime_error = Value::Null;
        if runtime_only || group.is_empty() {
            let remaining = limit - items.len();
            let runtime_offset = offset.saturating_sub(filtered.len());
            let page=match connection.request("/runtime/catalog",&json!({"query":args["query"].as_str().unwrap_or(""),"offset":runtime_offset,"limit":remaining.max(1)}),Duration::from_secs(35)) {
                Ok(page) => page,
                Err(error) if !runtime_only && !filtered.is_empty() => {
                    runtime_error = json!(error);
                    json!({"methods":[],"total":0})
                }
                Err(error) => return Err(error),
            };
            runtime_version = page["catalogVersion"].clone();
            total += page["total"].as_u64().ok_or("本体目录缺少分页总数。")? as usize;
            if remaining > 0 {
                for entry in page["methods"]
                    .as_array()
                    .ok_or("本体目录缺少分页结果。")?
                    .iter()
                    .take(remaining)
                {
                    let mut item = entry.clone();
                    decorate_runtime(&mut item, false);
                    item["catalogVersion"] = runtime_version.clone();
                    items.push(item);
                }
            }
        }
        let exposed_version = if runtime_only || filtered.is_empty() && !runtime_version.is_null() {
            runtime_version.clone()
        } else {
            version
        };
        return Ok(
            json!({"items":items,"total":total,"offset":offset,"limit":limit,"nextOffset":(offset+limit<total).then_some(offset+limit),"catalogVersion":exposed_version,"runtimeCatalogVersion":runtime_version,"partial":!runtime_error.is_null()||!scan_errors.is_empty(),"runtimeError":runtime_error,"scanErrors":scan_errors}),
        );
    }
    let id = args["methodId"]
        .as_str()
        .ok_or("请提供目录中的 methodId。")?;
    let method = methods
        .into_iter()
        .find(|method| method["methodId"] == id)
        .ok_or("当前宿主目录中不存在此方法。")?;
    if name == "api.describe" {
        let mut detail = method;
        add_guide(&mut detail);
        return Ok(detail);
    }
    let read = method["effect"] == "readOnly";
    if name == "api.read" && !read {
        return Err("该方法属于写入，本次读取未执行。只查询参数或用法请使用 api.describe；用户明确要求执行时才使用 api.invoke。".into());
    }
    if name == "api.invoke" && read {
        return Err("该方法是只读查询，请使用 api.read；本次没有派发写入。".into());
    }
    let native_contract = method.get("setting").is_none()
        && method.get("taskId").is_none()
        && method.get("appId").is_none()
        && method.get("tool").is_some();
    if name == "api.invoke"
        && args["catalogVersion"] != method["catalogVersion"]
        && !(native_contract && args["catalogVersion"] == status["catalogVersion"])
    {
        // 固定业务方法也可携带本机能力目录的版本；逐项比对当前方法及完整输入契约。
        // 动态字段和任务仍须使用统一 API 目录版本，后续宿主修订校验照常执行。
        let compatible = if native_contract {
            let tool = method["tool"].as_str().ok_or("业务方法缺少工具映射。")?;
            let description = connection.request(
                "/capabilities/describe",
                &json!({"id":format!("tool.{tool}")}),
                Duration::from_secs(15),
            )?;
            matches_bridge_contract(&method, &args["catalogVersion"], &description)
        } else {
            false
        };
        if !compatible {
            return Err("宿主目录已变化，请重新检索和读取契约。".into());
        }
    }
    if method["callable"] != true {
        return Err(method["unavailableReason"]
            .as_str()
            .unwrap_or("当前方法不可调用。")
            .into());
    }
    let mut parameters = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
    validate_input(&method["inputSchema"], &parameters)?;
    let parameters = parameters.as_object_mut().ok_or("arguments 必须是对象。")?;
    if id.starts_with("setting.") {
        let key = method["setting"]["key"]
            .as_str()
            .ok_or("设置契约缺少字段名。")?;
        if read {
            if !parameters.is_empty() {
                return Err("设置读取不接受额外参数。".into());
            }
            let mut value = connection.request(
                "/config/read",
                &json!({"keys":[key]}),
                Duration::from_secs(15),
            )?;
            value["catalogVersion"] = method["catalogVersion"].clone();
            value["hostCatalogVersion"] = status["catalogVersion"].clone();
            value["writeContract"] = json!({"methodId":format!("setting.{key}.set"),"catalogVersion":method["catalogVersion"],"callable":method["setting"]["writable"],
                "inputSchema":{"type":"object","properties":{"value":method["setting"]["valueSchema"],"revision":{"type":"string"}},"required":["value","revision"],"additionalProperties":false}});
            return Ok(value);
        }
        if parameters.len() != 2
            || !parameters.contains_key("value")
            || !parameters.contains_key("revision")
        {
            return Err("设置修改必须提供 value 与读取时的 revision。".into());
        }
        return connection.request("/config/write", &json!({"key":key,"value":parameters["value"],"revision":parameters["revision"],"instanceId":status["instanceId"],"catalogVersion":status["catalogVersion"]}), Duration::from_secs(20));
    }
    let tool_name = method["tool"].as_str().ok_or("方法缺少宿主调用映射。")?;
    if let Some(app) = method.get("appId") {
        if !read {
            parameters.insert("catalogHash".into(), status["catalogVersion"].clone());
        }
        if method["runMethod"] != "runGroup" {
            parameters.insert("appId".into(), app.clone());
        }
        if let Some(run) = method.get("runMethod") {
            parameters.insert("method".into(), run.clone());
            if run == "run" {
                parameters.insert("instanceIdx".into(), method["currentInstanceIdx"].clone());
            }
        }
    }
    if let Some(task) = method.get("taskId") {
        if !parameters.is_empty() {
            return Err("内置任务使用已保存配置，不接受额外参数。".into());
        }
        parameters.insert("taskId".into(), task.clone());
        parameters.insert("instanceId".into(), status["instanceId"].clone());
        parameters.insert("catalogVersion".into(), status["catalogVersion"].clone());
    }
    let mut result = bridge_call(connection, tool_name, &Value::Object(parameters.clone()))?;
    if result.is_object() {
        result["catalogVersion"] = method["catalogVersion"].clone();
        result["hostCatalogVersion"] = status["catalogVersion"].clone();
    }
    Ok(result)
}

fn bridge_call(connection: &Connection, name: &str, args: &Value) -> Result<Value> {
    if name == "config.write" && profile()["settingCatalog"] == true {
        let snapshot =
            connection.request("/config/describe", &json!({}), Duration::from_secs(15))?;
        let field = snapshot["fields"]
            .as_array()
            .and_then(|fields| fields.iter().find(|field| field["key"] == args["key"]))
            .ok_or("当前配置没有此字段，操作未提交。")?;
        if field["writable"] != true {
            return Err("该配置字段不可写，操作未提交。".into());
        }
        validate_input(&field["valueSchema"], &args["value"])?;
    }
    let tools: Vec<Value> = serde_json::from_str(TOOLS).map_err(|_| "工具契约无效。")?;
    let tool = tools
        .into_iter()
        .find(|tool| tool["name"] == name)
        .ok_or("未知宿主工具。")?;
    let path = tool["path"].as_str().ok_or("工具契约缺少路径。")?;
    // 展开动态简写后仍按底层工具检查必填身份、版本和范围。原始调用的身份不得被静默替换。
    validate_input(&tool["inputSchema"], args)?;
    connection.request(path, args, Duration::from_secs(25))
}

fn call(params: &Value) -> Result<Value> {
    let name = params["name"].as_str().ok_or("工具名称无效。")?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("工具参数必须是对象。".into());
    }
    static DEFINITIONS: OnceLock<Value> = OnceLock::new();
    let definitions = DEFINITIONS.get_or_init(tools);
    let definition = definitions["tools"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["name"] == name))
        .ok_or("未登记的工具，操作未提交。")?;
    validate_input(&definition["inputSchema"], &args)?;
    match name {
        "connection.status" => {
            let mut state = connection_status();
            if DISCONNECTED.get() && state["connected"] == false {
                state["enabled"] = json!(false);
            }
            Ok(state)
        }
        "connection.connect" => {
            DISCONNECTED.set(false);
            connect(&args)
        }
        "connection.disconnect" => {
            DISCONNECTED.set(true);
            let connection = match load() {
                Ok(c) => c,
                Err(_) => return Ok(json!({"connected":false})),
            };
            if connection.status().is_err() {
                return Ok(json!({"connected":false}));
            }
            connection.request(
                profile_text("stopPath"),
                &json!({"confirm":true}),
                Duration::from_secs(10),
            )?;
            for _ in 0..10 {
                if connection.status().is_err() {
                    return Ok(json!({"connected":false}));
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err("断开请求已发送，监听停止结果仍待核实。".into())
        }
        "api.search" if args["group"] == "tools" => registered_directory(name, &args, definitions),
        "api.describe"
            if args["methodId"]
                .as_str()
                .is_some_and(|s| s.starts_with("registered.")) =>
        {
            registered_directory(name, &args, definitions)
        }
        "api.search" | "api.describe" | "api.read" | "api.invoke" => api(&load()?, name, &args),
        _ => bridge_call(&load()?, name, &args),
    }
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn failure_receipt(message: String, submitted: bool, input_rejected: bool) -> Value {
    let mut value = json!({"submissionStatus":if submitted {"unknown"} else {"notSubmitted"},"executed":if submitted {Value::Null}else{json!(false)},"error":{"code":if submitted {"outcome_unknown"}else{"not_submitted"},"message":message}});
    if !submitted && input_rejected {
        value["validation"] = json!({"stage":"toolInput"});
    }
    value
}

fn reply(request: Value) -> Option<Value> {
    if !request.is_object() || request["jsonrpc"] != "2.0" || !request["method"].is_string() {
        return Some(error(&Value::Null, -32600, "无效 JSON-RPC 请求。"));
    }
    let id = request.get("id")?;
    if !(id.is_string() || id.is_number() || id.is_null()) {
        return Some(error(&Value::Null, -32600, "请求编号无效。"));
    }
    if request
        .get("params")
        .is_some_and(|params| !params.is_object())
    {
        return Some(error(id, -32602, "请求参数必须为对象。"));
    }
    let result = match request["method"].as_str() {
        Some("initialize") => {
            let version = match request["params"]["protocolVersion"].as_str() {
                Some(v @ ("2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05")) => v,
                _ => PROTOCOL,
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION")}})
        }
        Some("ping") => json!({}),
        Some("tools/list") => tools(),
        Some("tools/call") => {
            POSSIBLE_WRITES.with(|count| count.set(0));
            INPUT_REJECTED.with(|rejected| rejected.set(false));
            match call(&request["params"]) {
                Ok(value) => {
                    json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":false})
                }
                Err(message) => {
                    let submitted = POSSIBLE_WRITES.with(|count| count.get() > 0);
                    let value = failure_receipt(
                        message,
                        submitted,
                        INPUT_REJECTED.with(|rejected| rejected.get()),
                    );
                    json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":true})
                }
            }
        }
        _ => return Some(error(id, -32601, "不支持该 MCP 方法。")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn main() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let size = input
            .by_ref()
            .take(MAX_INPUT + 1)
            .read_until(b'\n', &mut buffer)?;
        if size == 0 {
            return Ok(());
        }
        let response = if size as u64 > MAX_INPUT {
            if !buffer.ends_with(b"\n") {
                input.skip_until(b'\n')?;
            }
            Some(error(&Value::Null, -32600, "请求过长。"))
        } else {
            match serde_json::from_slice(&buffer) {
                Ok(value) => reply(value),
                Err(_) => Some(error(&Value::Null, -32700, "请求不是合法 JSON。")),
            }
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn invoke_schema_rejects_reads_and_checks_nested_write_arguments() {
        let definitions = tools();
        let schema = &definitions["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "api.invoke")
            .unwrap()["inputSchema"];
        for method in ["tool.status", "tool.config.read", "setting.sample.get"] {
            assert!(
                validate_input(
                    schema,
                    &json!({"methodId":method,"catalogVersion":"v","arguments":{}})
                )
                .is_err()
            );
        }
        let valid = json!({"methodId":"tool.host.invoke","catalogVersion":"v","arguments":{"planId":"0123456789abcdef0123456789abcdef"}});
        assert!(validate_input(schema, &valid).is_ok());
        let mut invalid = valid;
        invalid["arguments"]["planId"] = json!(7);
        assert!(validate_input(schema, &invalid).is_err());
    }

    #[test]
    fn input_rejection_never_erases_submission_or_host_refusal() {
        let input = failure_receipt("格式错误".into(), false, true);
        assert_eq!(input["validation"]["stage"], "toolInput");
        assert_eq!(input["executed"], false);
        let denied = failure_receipt("宿主拒绝".into(), false, false);
        assert!(denied["validation"].is_null());
        assert_eq!(denied["submissionStatus"], "notSubmitted");
        let unknown = failure_receipt("提交后异常".into(), true, true);
        assert!(unknown["validation"].is_null());
        assert!(unknown["executed"].is_null());
        assert_eq!(unknown["submissionStatus"], "unknown");
    }

    #[test]
    fn bridge_version_requires_the_same_registered_method_and_schema() {
        let schema =
            json!({"type":"object","properties":{"value":{"type":"boolean"}},"required":["value"]});
        let method = json!({"tool":"config.write","inputSchema":schema});
        let version = json!("current-contract");
        let description = json!({"found":true,"contractVersion":version,"item":{
            "id":"tool.config.write","agentCall":{"tool":format!("plugin.{}.config.write",profile_text("id")),"inputSchema":schema}}});
        assert!(matches_bridge_contract(&method, &version, &description));
        for path in [
            "/contractVersion",
            "/item/id",
            "/item/agentCall/tool",
            "/item/agentCall/inputSchema",
        ] {
            let mut changed = description.clone();
            *changed.pointer_mut(path).unwrap() = json!("different");
            assert!(!matches_bridge_contract(&method, &version, &changed));
        }
        for dynamic in ["setting", "taskId"] {
            let mut changed = method.clone();
            changed[dynamic] = json!({});
            assert!(!matches_bridge_contract(&changed, &version, &description));
        }
    }

    #[test]
    fn rejected_version_is_not_resent_by_another_connection_wrapper() {
        for catalog_conflict in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let count = Arc::new(AtomicUsize::new(0));
            let seen = count.clone();
            let version = Arc::new(AtomicUsize::new(1));
            let live_version = version.clone();
            let server = thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                while seen.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                    let Ok((mut stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut reader = io::BufReader::new(&mut stream);
                    let mut first_line = String::new();
                    reader.read_line(&mut first_line).unwrap();
                    let status_request = first_line.split_whitespace().nth(1) == Some("/status");
                    let mut length = 0usize;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line == "\r\n" {
                            break;
                        }
                        if let Some((name, value)) = line.split_once(':')
                            && name.eq_ignore_ascii_case("content-length")
                        {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    reader.read_exact(&mut vec![0; length]).unwrap();
                    drop(reader);
                    let (status, body) = if status_request {
                        let version = format!("catalog-{}", live_version.load(Ordering::SeqCst));
                        (
                            200,
                            json!({"catalogVersion":version,"catalogHash":version}).to_string(),
                        )
                    } else {
                        seen.fetch_add(1, Ordering::SeqCst);
                        (409, json!({"error":{"code":if catalog_conflict {"catalog_conflict"}else{"revision_conflict"},"message":"未保存"},"submissionStatus":"notSubmitted","executed":false}).to_string())
                    };
                    write!(stream,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                }
            });
            let connection = || Connection {
                port,
                token: format!("isolated-version-{catalog_conflict}-000000000000000000000000"),
                target_pid: 1,
            };
            let args =
                json!({"key":"sample","revision":"v1","catalogHash":"catalog-1","value":false});
            POSSIBLE_WRITES.with(|n| n.set(0));
            let mut wrong = args.clone();
            wrong["catalogHash"] = json!("api-directory-is-not-host-version");
            assert!(
                connection()
                    .request("/config/write", &wrong, Duration::from_secs(2))
                    .is_err()
            );
            assert_eq!(
                count.load(Ordering::SeqCst),
                0,
                "无效目录参数必须在写请求前拒绝"
            );
            assert!(
                connection()
                    .request("/config/write", &args, Duration::from_secs(2))
                    .is_err()
            );
            let duplicate = connection()
                .request("/config/write", &args, Duration::from_secs(2))
                .unwrap_err();
            assert!(duplicate.contains("未重复发出"));
            assert_eq!(count.load(Ordering::SeqCst), 1);
            assert_eq!(POSSIBLE_WRITES.with(|n| n.get()), 0);
            if catalog_conflict {
                let mut changed = args.clone();
                changed["value"] = json!(true);
                let alternative = connection()
                    .request("/config/update", &changed, Duration::from_secs(2))
                    .unwrap_err();
                assert!(alternative.contains("目录版本已被明确拒绝"));
                assert_eq!(
                    count.load(Ordering::SeqCst),
                    1,
                    "不能换写入口或补丁绕过同版本拒绝"
                );
            }
            let mut fresh = args;
            fresh["revision"] = json!("v2");
            if catalog_conflict {
                version.store(2, Ordering::SeqCst);
                fresh["catalogHash"] = json!("catalog-2");
            }
            assert!(
                connection()
                    .request("/config/write", &fresh, Duration::from_secs(2))
                    .is_err()
            );
            server.join().unwrap();
            assert_eq!(
                count.load(Ordering::SeqCst),
                2,
                "新修订必须重新提交给宿主校验"
            );
        }
    }
}
