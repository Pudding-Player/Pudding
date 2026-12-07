use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};

use super::{ToolRegistry, plugins::PluginManifest};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLibraryManifest {
    pub path: PathBuf,
    #[serde(default)]
    pub settings: Value,
}

pub(crate) fn library_path(directory: &Path, entry: &Path) -> Result<PathBuf> {
    if !entry
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
    {
        return Err(Error::Config(
            "插件入口必须是插件目录内的 DLL 相对路径".into(),
        ));
    }
    super::plugin_entry::bundled_file(directory, entry)
}

#[cfg(not(windows))]
pub(super) fn register(
    _directory: &Path,
    _library: &NativeLibraryManifest,
    _plugin: &PluginManifest,
    _tools: &mut ToolRegistry,
) -> Result<()> {
    Err(Error::Config("此插件需要 Windows".into()))
}

#[cfg(windows)]
pub(super) use windows::register;

#[cfg(windows)]
mod windows {
    use std::{
        collections::HashMap,
        future::Future,
        os::windows::ffi::OsStrExt,
        pin::Pin,
        ptr,
        sync::{Arc, LazyLock, Mutex, Weak},
    };

    use serde_json::json;
    use tokio_util::sync::CancellationToken;
    use windows_sys::Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
    };

    use super::*;
    use crate::extension::{CancellationMode, Tool, ToolDefinition, ToolExecution, valid_name};

    const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
    type Entry = unsafe extern "C" fn(*const u8, usize, *mut u8, usize, *mut usize) -> i32;

    struct Module(HMODULE);

    // Win32 模块句柄可以跨线程释放。调用时持有本模块的锁和引用。
    unsafe impl Send for Module {}

    impl Drop for Module {
        fn drop(&mut self) {
            unsafe { FreeLibrary(self.0) };
        }
    }

    struct Library {
        module: Mutex<Module>,
        entry: Entry,
    }

    // 重新装载扩展时旧工具可能仍在执行。同一路径共享句柄和调用锁。
    static LIBRARIES: LazyLock<Mutex<HashMap<PathBuf, Weak<Library>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    impl Library {
        fn open(path: PathBuf) -> Result<Arc<Self>> {
            let mut libraries = LIBRARIES.lock().expect("插件 DLL 注册表锁损坏");
            if let Some(library) = libraries.get(&path).and_then(Weak::upgrade) {
                return Ok(library);
            }
            libraries.retain(|_, library| library.strong_count() > 0);

            let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let handle = unsafe {
                LoadLibraryExW(
                    name.as_ptr(),
                    ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if handle.is_null() {
                return Err(Error::Config(format!(
                    "无法加载插件 DLL：{}",
                    std::io::Error::last_os_error()
                )));
            }
            let module = Module(handle);
            let symbol = unsafe { GetProcAddress(module.0, c"pudding_plugin_v1".as_ptr().cast()) }
                .ok_or_else(|| Error::Config("插件 DLL 缺少 Pudding v1 入口".into()))?;
            // 此导出名对应 native-plugin.h 中的 C 调用约定和参数类型。
            let entry = unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, Entry>(symbol)
            };
            let library = Arc::new(Self {
                module: Mutex::new(module),
                entry,
            });
            libraries.insert(path, Arc::downgrade(&library));
            Ok(library)
        }

        fn request(&self, request: Value, cancel: Option<&CancellationToken>) -> Result<Value> {
            let request = serde_json::to_vec(&request)?;
            if request.len() > MAX_MESSAGE_BYTES {
                return Err(Error::Tool("插件请求超过大小限制".into()));
            }
            let mut output = vec![0u8; MAX_MESSAGE_BYTES];
            let mut written = 0;
            let status = {
                let _module = self.module.lock().expect("插件 DLL 调用锁损坏");
                if cancel.is_some_and(CancellationToken::is_cancelled) {
                    return Err(Error::Cancelled);
                }
                // DLL 必须在返回前用完缓冲区，且不得把异常传播到宿主。
                unsafe {
                    (self.entry)(
                        request.as_ptr(),
                        request.len(),
                        output.as_mut_ptr(),
                        output.len(),
                        &mut written,
                    )
                }
            };
            let bytes = output
                .get(..written)
                .ok_or_else(|| Error::Tool("插件 DLL 返回了无效的响应长度".into()))?;
            if status != 0 {
                let message: String = String::from_utf8_lossy(bytes).chars().take(512).collect();
                return Err(Error::Tool(format!("插件执行失败（{status}）{message}")));
            }
            serde_json::from_slice(bytes)
                .map_err(|error| Error::Tool(format!("插件 DLL 返回了无效的 JSON：{error}")))
        }
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct ToolSpec {
        name: String,
        #[serde(default)]
        title: String,
        description: String,
        input_schema: Value,
        output_schema: Option<Value>,
        #[serde(default)]
        execution: ToolExecution,
    }

    struct NativeTool {
        definition: ToolDefinition,
        name: String,
        library: Arc<Library>,
        settings: Arc<Value>,
    }

    impl NativeTool {
        fn invoke(&self, arguments: &Value, cancel: Option<&CancellationToken>) -> Result<Value> {
            self.library.request(
                json!({
                    "operation":"invoke",
                    "tool":self.name,
                    "arguments":arguments,
                    "settings":self.settings.as_ref(),
                }),
                cancel,
            )
        }
    }

    impl Tool for NativeTool {
        fn definition(&self) -> ToolDefinition {
            self.definition.clone()
        }

        fn call(&self, arguments: &Value) -> Result<Value> {
            self.invoke(arguments, None)
        }

        fn call_async(
            self: Arc<Self>,
            arguments: Value,
            cancel: CancellationToken,
        ) -> Pin<Box<dyn Future<Output = Result<Value>> + Send>> {
            Box::pin(async move {
                let call_cancel = cancel.clone();
                let work = tokio::task::spawn_blocking(move || {
                    self.invoke(&arguments, Some(&call_cancel))
                });
                tokio::select! {
                    biased;
                    result = work => result.map_err(|_| Error::Tool("插件调用异常结束".into()))?,
                    _ = cancel.cancelled() => Err(Error::Conflict("插件调用的停止状态尚未确认".into())),
                }
            })
        }
    }

    pub(in crate::extension) fn register(
        directory: &Path,
        definition: &NativeLibraryManifest,
        plugin: &PluginManifest,
        tools: &mut ToolRegistry,
    ) -> Result<()> {
        let library = Library::open(library_path(directory, &definition.path)?)?;
        let settings = Arc::new(definition.settings.clone());
        let catalog = library.request(
            json!({"operation":"describe","settings":settings.as_ref()}),
            None,
        )?;
        let catalog: Vec<ToolSpec> = serde_json::from_value(catalog)
            .map_err(|error| Error::Config(format!("插件 DLL 的工具清单无效：{error}")))?;
        let (prefix, source) = if plugin.entry.is_some() {
            (
                crate::extension::plugin_entry::tool_prefix(&plugin.id),
                format!("plugin:{}:entry", plugin.id),
            )
        } else {
            (
                format!("{}.native", plugin.id),
                format!("plugin:{}:native", plugin.id),
            )
        };

        for tool in catalog {
            if !valid_name(&tool.name) {
                return Err(Error::Config(format!(
                    "插件 DLL 的工具名称无效：{}",
                    tool.name
                )));
            }
            let execution = ToolExecution {
                // v1 同步调用无法强制取消，收到取消请求后仍须等待 DLL 返回。
                cancellation: CancellationMode::Unconfirmed,
                concurrency_safe: false,
                ..tool.execution
            };
            tools.register(NativeTool {
                definition: ToolDefinition {
                    name: format!("{prefix}.{}", tool.name),
                    label: tool.title,
                    description: tool.description,
                    input_schema: tool.input_schema,
                    output_schema: tool.output_schema,
                    source: source.clone(),
                    provider_version: Some(plugin.version.clone()),
                    execution,
                },
                name: tool.name,
                library: library.clone(),
                settings: settings.clone(),
            })?;
        }
        Ok(())
    }
}
