use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};

use super::{
    ToolExecution,
    native::{NativeLibraryManifest, library_path},
    plugins::{McpServerManifest, McpTransport, default_timeout},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginEntryManifest {
    run: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    headers: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    settings: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    tool_execution: HashMap<String, ToolExecution>,
    /// 服务端原始工具名到旧完整工具名；别名只换名，参数原样转发。
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    tool_aliases: HashMap<String, String>,
}

pub(crate) enum PluginEntry {
    Native(NativeLibraryManifest),
    Service {
        server: McpServerManifest,
        packaged: bool,
    },
}

pub(super) fn tool_prefix(plugin: &str) -> String {
    format!("plugin.{plugin}")
}

impl PluginEntryManifest {
    /// 在握手前即可识别独立软件插件的连接方式，不读取标头和环境变量。
    pub(super) fn reports_http_status(&self) -> bool {
        self.run.contains("://")
            && self.tool_execution.get("status").is_some_and(|policy| {
                policy.effect == super::ToolEffect::ReadOnly
                    && !policy.effect_is_dynamic
                    && policy.model_usage == super::ModelUsage::None
            })
    }

    pub(crate) fn tool_aliases(&self) -> &HashMap<String, String> {
        &self.tool_aliases
    }

    pub(crate) fn resolve(&self) -> Result<PluginEntry> {
        if self.run.trim().is_empty() || self.run.contains('\0') {
            return Err(Error::Config("插件运行入口无效".into()));
        }

        let target = Path::new(&self.run);
        let (transport, command, url, server, packaged) =
            if let Some(service) = self.run.strip_prefix("builtin:") {
                (McpTransport::InProcess, "", None, Some(service), false)
            } else if self.run.contains("://") {
                (
                    McpTransport::StreamableHttp,
                    "",
                    Some(self.run.as_str()),
                    None,
                    false,
                )
            } else if target
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
            {
                if !self.args.is_empty()
                    || !self.headers.is_empty()
                    || self.timeout_ms.is_some()
                    || !self.tool_execution.is_empty()
                    || !self.tool_aliases.is_empty()
                {
                    return Err(Error::Config(
                        "DLL 入口的附加配置应在 settings 中提供".into(),
                    ));
                }
                return Ok(PluginEntry::Native(NativeLibraryManifest {
                    path: target.to_owned(),
                    settings: self.settings.clone(),
                }));
            } else {
                let packaged = !target.is_absolute() && !is_command_name(target);
                (McpTransport::Stdio, self.run.as_str(), None, None, packaged)
            };

        if !self.settings.is_null() {
            return Err(Error::Config("当前入口类型不接收 settings".into()));
        }
        let server = McpServerManifest {
            id: "entry".into(),
            transport,
            command: command.into(),
            args: self.args.clone(),
            url: url.map(str::to_owned),
            headers: self.headers.clone(),
            server: server.map(str::to_owned),
            timeout_ms: self.timeout_ms.unwrap_or_else(default_timeout),
            tool_execution: self.tool_execution.clone(),
        };
        server.validate()?;
        for execution in server.tool_execution.values() {
            execution.validate()?;
        }
        Ok(PluginEntry::Service { server, packaged })
    }
}

impl PluginEntry {
    pub(crate) fn packaged_file(&self, directory: &Path) -> Result<Option<PathBuf>> {
        match self {
            Self::Native(library) => library_path(directory, &library.path).map(Some),
            Self::Service {
                server,
                packaged: true,
            } => bundled_file(directory, Path::new(&server.command)).map(Some),
            Self::Service { .. } => Ok(None),
        }
    }
}

fn is_command_name(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

pub(super) fn bundled_file(directory: &Path, entry: &Path) -> Result<PathBuf> {
    if !entry.components().all(|component| match component {
        Component::CurDir => true,
        Component::Normal(name) => !name.to_string_lossy().contains(':'),
        _ => false,
    }) {
        return Err(Error::Config("插件入口必须是插件目录内的相对路径".into()));
    }
    let root = directory.canonicalize()?;
    let path = root
        .join(entry)
        .canonicalize()
        .map_err(|error| Error::Config(format!("找不到插件入口 {}（{error}）", entry.display())))?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err(Error::Config("插件入口必须是插件目录内的文件".into()));
    }
    Ok(path)
}
