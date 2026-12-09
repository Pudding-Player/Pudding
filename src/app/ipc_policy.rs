//! IPC 方法的局域网准入与配置写锁范围，定义与前端时限共用同一份 JSON。
use std::{collections::HashMap, sync::OnceLock};

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule {
    #[cfg(feature = "desktop")]
    #[serde(default)]
    lan: bool,
    #[serde(default)]
    serial_config: bool,
}

fn rules() -> &'static HashMap<String, Rule> {
    static RULES: OnceLock<HashMap<String, Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        serde_json::from_str(include_str!("../../web/src/ipc/method-policy.json"))
            .expect("IPC 方法策略定义有效")
    })
}

fn rule(method: &str) -> Option<&'static Rule> {
    rules().get(method)
}

/// 判断局域网请求是否准入，插件操作由插件管理器按清单解析。
#[cfg(feature = "desktop")]
pub fn lan(method: &str, params: &serde_json::Value) -> bool {
    if !rule(method).is_some_and(|rule| rule.lan) {
        return false;
    }
    if method != "plugins.control" {
        return true;
    }
    match params["action"].as_str() {
        Some("status" | "connect" | "disconnect") => params.get("arguments").is_none_or(|args| {
            args.is_null() || args.as_object().is_some_and(|args| args.is_empty())
        }),
        Some(action) => !action.trim().is_empty(),
        None => false,
    }
}

/// 表外方法与未标 serialConfig 的方法不取配置写锁。
pub fn serial_config(method: &str) -> bool {
    rule(method).is_some_and(|rule| rule.serial_config)
}
