//! MCP 服务器与领域适配器共用的子进程隔离。
use crate::error::Result;
use tokio::process::{Child, Command};

/// 插件子进程保留的环境变量，其余全部丢弃。本进程环境里有模型密钥与桥 token。
const ALLOWED_ENVIRONMENT: [&str; 5] = ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP"];

/// 清空继承的环境变量，只恢复子进程运行所需的部分。
pub fn isolate_environment(command: &mut Command) {
    command.env_clear();
    for key in ALLOWED_ENVIRONMENT {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

/// Windows 桌面运行库会以这些目录展开已知文件夹和用户配置路径。
/// 仍按名称筛选，不转发模型、代理或其他应用的凭据。
#[cfg(windows)]
pub(crate) fn desktop_directories(command: &mut Command) {
    for key in [
        "SystemDrive",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "HOMEDRIVE",
        "HOMEPATH",
        "PUBLIC",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
}

/// 防止后台子进程打开控制台窗口。
pub fn hide_console(command: &mut Command) {
    #[cfg(target_os = "windows")]
    command.creation_flags(0x08000000);
    #[cfg(not(target_os = "windows"))]
    let _ = command;
}

/// 持有子进程运行期间的约束。
pub struct ProcessConstraint {
    // 先停观察器，避免关闭仍在使用的 Job 句柄。
    #[cfg(target_os = "windows")]
    _observer: Option<observed::JobObserver>,
    #[cfg(target_os = "windows")]
    _job: std::os::windows::io::OwnedHandle,
}

/// 把子进程放进 Job 对象：限制内存占用，本进程退出时连同它派生的进程一起终止。
#[cfg(target_os = "windows")]
pub fn constrain_process(child: &Child) -> Result<ProcessConstraint> {
    constrain(child, None, false)
}

/// 桌面软件和它的图形、推理库会继承提供者的单进程额度。
pub(crate) fn constrain_provider(
    child: &Child,
    bundled_desktop: bool,
) -> Result<ProcessConstraint> {
    #[cfg(windows)]
    if bundled_desktop {
        return constrain(child, None, true);
    }
    #[cfg(not(windows))]
    let _ = bundled_desktop;
    constrain_process(child)
}

#[cfg(target_os = "windows")]
pub(in crate::runtime) fn constrain_workspace_process(child: &Child) -> Result<ProcessConstraint> {
    constrain(child, crate::runtime::trace::current(), false)
}

#[cfg(target_os = "windows")]
fn constrain(
    child: &Child,
    trace: Option<crate::runtime::trace::Trace>,
    bundled_desktop: bool,
) -> Result<ProcessConstraint> {
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    let process = child
        .raw_handle()
        .ok_or_else(|| crate::error::Error::Tool("子进程句柄不可用".into()))?;
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    let owned = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(job as RawHandle) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    limits.ProcessMemoryLimit = if bundled_desktop {
        4096usize.saturating_mul(1024 * 1024)
    } else {
        512 * 1024 * 1024
    };
    let configured = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if configured == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let observer =
        trace.and_then(|trace| observed::JobObserver::attach(job, child.id().unwrap_or(0), trace));
    if unsafe { AssignProcessToJobObject(job, process as _) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(ProcessConstraint {
        _observer: observer,
        _job: owned,
    })
}

#[cfg(not(target_os = "windows"))]
pub fn constrain_process(_child: &Child) -> Result<ProcessConstraint> {
    Ok(ProcessConstraint {})
}

#[cfg(not(target_os = "windows"))]
pub(in crate::runtime) fn constrain_workspace_process(child: &Child) -> Result<ProcessConstraint> {
    constrain_process(child)
}

#[cfg(target_os = "windows")]
mod observed {
    use super::super::super::trace::{Span, Trace};
    use serde_json::json;
    use std::{
        collections::HashMap,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::null_mut,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread::{self, JoinHandle},
    };
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    use windows_sys::Win32::{
        Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            IO::{CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus},
            JobObjects::{
                IsProcessInJob, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
                JobObjectAssociateCompletionPortInformation, SetInformationJobObject,
            },
            SystemServices::{
                JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS, JOB_OBJECT_MSG_EXIT_PROCESS,
                JOB_OBJECT_MSG_NEW_PROCESS,
            },
            Threading::{
                GetExitCodeProcess, GetProcessTimes, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
                WaitForSingleObject,
            },
        },
    };

    pub(super) struct JobObserver {
        port: OwnedHandle,
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl JobObserver {
        // 只观察本次 workspace.shell 的 Job，不查询其它进程的命令行。
        pub(super) fn attach(job: HANDLE, root_pid: u32, trace: Trace) -> Option<Self> {
            let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1) };
            if port.is_null() {
                return None;
            }
            let owned = unsafe { OwnedHandle::from_raw_handle(port) };
            let association = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
                CompletionKey: std::ptr::without_provenance_mut(1),
                CompletionPort: port,
            };
            if unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectAssociateCompletionPortInformation,
                    std::ptr::from_ref(&association).cast(),
                    std::mem::size_of_val(&association) as u32,
                )
            } == 0
            {
                return None;
            }
            let stop = Arc::new(AtomicBool::new(false));
            let stop_signal = stop.clone();
            let (job_addr, port_addr) = (job as usize, port as usize);
            let worker = thread::Builder::new()
                .name("workspace-process-observer".into())
                .spawn(move || {
                    observe(
                        job_addr as HANDLE,
                        port_addr as HANDLE,
                        root_pid,
                        trace,
                        stop_signal,
                    )
                })
                .ok()?;
            Some(Self {
                port: owned,
                stop,
                worker: Some(worker),
            })
        }
    }

    impl Drop for JobObserver {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            unsafe { PostQueuedCompletionStatus(self.port.as_raw_handle(), 0, 0, null_mut()) };
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn process_time(filetime: FILETIME) -> Option<String> {
        let ticks = (u64::from(filetime.dwHighDateTime) << 32) | u64::from(filetime.dwLowDateTime);
        if ticks == 0 {
            return None;
        }
        let nanos = (i128::from(ticks) - 116_444_736_000_000_000) * 100;
        OffsetDateTime::from_unix_timestamp_nanos(nanos)
            .ok()?
            .format(&Rfc3339)
            .ok()
    }

    fn times(process: HANDLE) -> Option<(FILETIME, FILETIME)> {
        let mut created = unsafe { std::mem::zeroed() };
        let mut finished = unsafe { std::mem::zeroed() };
        let mut kernel = unsafe { std::mem::zeroed() };
        let mut user = unsafe { std::mem::zeroed() };
        (unsafe { GetProcessTimes(process, &mut created, &mut finished, &mut kernel, &mut user) }
            != 0)
            .then_some((created, finished))
    }

    fn classify(name: &str) -> &'static str {
        match name.to_ascii_lowercase().trim_end_matches(".exe") {
            "node" => "exec-nodejs",
            "python" | "pythonw" | "python3" | "py" | "pypy" => "exec-python",
            "git" | "git-lfs" | "svn" | "hg" => "exec-vcs",
            "cargo" | "rustc" | "dotnet" | "msbuild" | "cmake" | "ninja" | "cl" => "exec-build",
            "rg" | "findstr" | "robocopy" | "xcopy" | "sort" | "tar" | "7z" => "exec-files",
            "sc" | "schtasks" | "tasklist" | "taskkill" | "net" | "netsh" => "exec-system",
            _ => "exec-other",
        }
    }

    fn parent_pid(pid: u32) -> Option<u32> {
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return None;
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while found {
            if entry.th32ProcessID == pid {
                return Some(entry.th32ParentProcessID);
            }
            found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        None
    }

    fn start(job: HANDLE, pid: u32, root_pid: u32, trace: &Trace) -> Option<(OwnedHandle, Span)> {
        let process = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if process.is_null() {
            return None;
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(process) };
        let mut in_job = 0;
        if unsafe { IsProcessInJob(process, job, &mut in_job) } == 0 || in_job == 0 {
            return None;
        }
        let started_at = process_time(times(process)?.0)?;
        let mut image = vec![0u16; 1024];
        let mut size = image.len() as u32;
        if unsafe { QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut size) } == 0 {
            return None;
        }
        let image = String::from_utf16_lossy(&image[..size as usize]);
        let name = std::path::Path::new(&image).file_name()?.to_str()?;
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "conhost.exe" | "openconsole.exe"
        ) {
            return None;
        }
        let node = classify(name);
        if node != "exec-other" && parent_pid(pid) == Some(root_pid) {
            trace.handoff(
                "exec-other",
                node,
                "PowerShell 启动子进程",
                Some(&started_at),
            );
        }
        Some((handle, trace.activity_at(node, name, Some(&started_at))))
    }

    fn finish_if_exited((handle, span): &mut (OwnedHandle, Span)) -> bool {
        let process = handle.as_raw_handle();
        if unsafe { WaitForSingleObject(process, 0) } != WAIT_OBJECT_0 {
            return false;
        }
        let Some(ended) = times(process).and_then(|(_, exit)| process_time(exit)) else {
            return false;
        };
        let mut code = 0;
        let known = unsafe { GetExitCodeProcess(process, &mut code) } != 0;
        let outcome = if !known {
            "ended"
        } else if code == 0 {
            "ok"
        } else {
            "failed"
        };
        span.finish_at(
            outcome,
            json!({"exitCode": known.then_some(code)}),
            Some(&ended),
        );
        true
    }

    fn observe(job: HANDLE, port: HANDLE, root_pid: u32, trace: Trace, stop: Arc<AtomicBool>) {
        let mut children = HashMap::new();
        loop {
            let mut event = 0;
            let mut key = 0;
            let mut pid = null_mut();
            let timeout = if stop.load(Ordering::Acquire) { 0 } else { 100 };
            if unsafe { GetQueuedCompletionStatus(port, &mut event, &mut key, &mut pid, timeout) }
                == 0
            {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                children.retain(|_, observed| !finish_if_exited(observed));
                continue;
            }
            let pid = pid as usize as u32;
            if pid == 0 || pid == root_pid {
                continue;
            }
            match event {
                JOB_OBJECT_MSG_NEW_PROCESS => {
                    if let std::collections::hash_map::Entry::Vacant(entry) = children.entry(pid)
                        && let Some(observed) = start(job, pid, root_pid, &trace)
                    {
                        entry.insert(observed);
                    }
                }
                // EXIT 通知可能先于进程句柄变为有信号，稍后用句柄重查。
                JOB_OBJECT_MSG_EXIT_PROCESS | JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS
                    if children.get_mut(&pid).is_some_and(finish_if_exited) =>
                {
                    children.remove(&pid);
                }
                _ => {}
            }
        }
        for mut observed in children.into_values() {
            if !finish_if_exited(&mut observed) {
                observed.1.leave_unfinished();
            }
        }
    }
}
