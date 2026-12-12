//! 工具来源由插件注册记录确定。打包和仓库锁定不参与运行时装载。
use std::collections::HashSet;

pub const WEB_PROVIDER: &str = "web-search";
pub const WEB_TOOL_SOURCE: &str = "plugin:web-search:native";

pub fn is_web_source(source: &str) -> bool {
    source == WEB_TOOL_SOURCE || source == "core:web"
}

/// 内置服务由程序提供。外部插件的来源由配置目录和已安装清单判定。
pub fn is_builtin_plugin(id: &str) -> bool {
    matches!(id, crate::scheduler::model::PLUGIN_ID | WEB_PROVIDER)
}

pub fn plugin_enabled(id: &str, enabled: &[String], disabled: &[String]) -> bool {
    !disabled.iter().any(|entry| entry == id)
        && (id == WEB_PROVIDER || enabled.iter().any(|entry| entry == id))
}

/// 从工具名或注册来源推断提供方，Core 工具没有提供方。
pub fn provider_of_tool(name: &str, source: &str) -> Option<String> {
    if is_web_source(source) || name.starts_with("web.") {
        return Some(WEB_PROVIDER.into());
    }
    if let Some(id) = source.strip_prefix("plugin:").and_then(plugin_source_id) {
        return Some(id);
    }
    None
}

fn plugin_source_id(rest: &str) -> Option<String> {
    rest.split(':')
        .next()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// 工具尚未登记时，仅从标准插件命名空间推断提供方。
pub fn infer_provider(name: &str) -> Option<String> {
    let (id, _) = name.strip_prefix("plugin.")?.split_once('.')?;
    (!id.is_empty()).then(|| id.to_owned())
}

pub fn skill_unavailable_reason(requires_providers: &[String], online: &[&str]) -> String {
    if requires_providers.is_empty()
        || requires_providers
            .iter()
            .all(|provider| online.iter().any(|item| *item == provider))
    {
        String::new()
    } else {
        "需要先启用对应插件".into()
    }
}

/// 快捷任务缺依赖时的用户文案，不列出内部工具名。
pub fn missing_plugin_issue(tool_names: &[String], introduced: &HashSet<String>) -> String {
    if tool_names.is_empty() {
        return String::new();
    }
    if tool_names
        .iter()
        .any(|name| infer_provider(name).is_some_and(|provider| !introduced.contains(&provider)))
    {
        "需要先启用对应插件。".into()
    } else {
        "需要先连接工具才能运行。".into()
    }
}
