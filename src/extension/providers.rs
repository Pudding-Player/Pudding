//! 技能、工具和快捷任务只认识提供方，不直连某个宿主产品。
//!
//! 连接走提供方自己的设置页。哪些桥随产品提供、哪些停用，只看 `scripts/bridges.lock.json`。

use std::collections::HashSet;

/// 懒解析一次的桥清单。
struct BridgeLock {
    /// `enabled == false` 的桥。
    disabled: HashSet<String>,
    /// 清单登记的全部桥。
    registered: HashSet<String>,
    /// `enabled != false` 且 `bundled == true`、随产品提供的宿主提供方。
    hosts: HashSet<String>,
}

fn bridge_lock() -> &'static BridgeLock {
    static LOCK: std::sync::OnceLock<BridgeLock> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| {
        let lock: serde_json::Value =
            serde_json::from_str(include_str!("../../scripts/bridges.lock.json"))
                .expect("invalid bridge lockfile");
        let mut parsed = BridgeLock {
            disabled: HashSet::new(),
            registered: HashSet::new(),
            hosts: HashSet::new(),
        };
        for bridge in lock["bridges"].as_array().expect("bridge list") {
            let Some(id) = bridge["id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            if !parsed.registered.insert(id.to_owned()) {
                continue;
            }
            if bridge["enabled"] == false {
                parsed.disabled.insert(id.to_owned());
            } else if bridge["bundled"] == true {
                parsed.hosts.insert(id.to_owned());
            }
        }
        parsed
    })
}

pub fn bridge_available(id: &str) -> bool {
    !bridge_lock().disabled.contains(id)
}

pub const WEB_PROVIDER: &str = "web-search";
pub const WEB_TOOL_SOURCE: &str = "plugin:web-search:native";

pub fn is_web_source(source: &str) -> bool {
    source == WEB_TOOL_SOURCE || source == "core:web"
}

pub fn is_default_enabled_plugin(id: &str) -> bool {
    is_host_provider(id) || id == WEB_PROVIDER
}

pub fn is_host_provider(id: &str) -> bool {
    bridge_lock().hosts.contains(id)
}

pub fn is_bundled_plugin(id: &str) -> bool {
    bridge_available(id)
        && (is_host_provider(id) || matches!(id, "windows-scheduler" | WEB_PROVIDER))
}

/// 宿主插件默认开启，全部写进 `plugins.disabled` 才算关掉。
pub fn host_plugin_enabled(disabled: &[String]) -> bool {
    bridge_lock().hosts.iter().any(|id| !disabled.contains(id))
}

/// 随产品提供的宿主和联网插件默认开启；其余插件须显式启用。
pub fn plugin_enabled(id: &str, enabled: &[String], disabled: &[String]) -> bool {
    if !bridge_available(id) {
        return false;
    }
    if is_default_enabled_plugin(id) {
        return !disabled.iter().any(|entry| entry == id);
    }
    enabled.iter().any(|entry| entry == id)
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

/// 工具尚未登记时，按通用 `plugin.<ID>.*` 或清单登记的桥 `<ID>.*` 命名约定推断提供方。
pub fn infer_provider(name: &str) -> Option<String> {
    if let Some(id) = name
        .strip_prefix("plugin.")
        .and_then(|rest| rest.split('.').next())
    {
        return Some(id.to_owned());
    }
    let lock = bridge_lock();
    lock.registered
        .iter()
        .find(|id| {
            name.strip_prefix(id.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
        })
        .cloned()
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
