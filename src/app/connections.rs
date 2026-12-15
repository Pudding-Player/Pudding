//! Pudding 负责按插件 ID 汇总已连接的软件。状态查询不会连接或启动软件。
use std::{sync::Arc, time::Duration};

use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::{AppController, PluginState, ToolEffect};
use crate::{Error, Result, extension::ModelUsage};

impl AppController {
    /// 连接设置不依赖握手、状态探测、源码目录或下载服务。
    pub(super) fn connection_settings(
        &self,
        app: &str,
        managed: bool,
        external: bool,
    ) -> Result<Value> {
        let mut preferences = self.software_support.preferences(app, external)?;
        let options = managed.then(|| self.connection_options(app)).flatten();
        let launch = options.as_ref().is_some_and(|options| options.start);
        // 未加载或暂不支持后台启动时，也保留用户选项。已有记录优先于提供方的默认值。
        preferences
            .launch_silently
            .get_or_insert_with(|| options.and_then(|options| options.silent).unwrap_or(false));
        Ok(json!({
            "preferences":preferences,
            "managedConnection":managed,
            "supportsLaunch":launch,
            "supportsClose":launch && self.provider_declares(app,"disconnect")
        }))
    }

    /// 外部服务只重建目标插件。慢握手在锁外完成，期间停用、替换或取消重连均不会被覆盖。
    pub(super) fn reconnect_external(&self, app: &str, automatic: bool) -> Result<Value> {
        let (before, mut tools, mut skills) = {
            let ext = self.extensions.read().unwrap();
            (
                ext.plugins.clone(),
                (*ext.tools).clone(),
                (*ext.skills).clone(),
            )
        };
        let mut next = (*before).clone();
        next.reconnect_external(app, &mut tools, &mut skills)
            .map_err(|error| {
                log::debug!("独立插件 {app} 重新连接失败：{error}");
                Error::Tool("暂时无法连接，请确认软件和插件服务已打开。".into())
            })?;
        {
            let _guard = self.config_edit.lock().unwrap();
            if !Arc::ptr_eq(&before, &self.extensions.read().unwrap().plugins)
                || !self.config.lock().unwrap().plugin_enabled(app)
                || (automatic
                    && (!self.software_support.preferences(app, true)?.reconnect
                        || self.has_active_runs()))
            {
                return Err(Error::Conflict(
                    "连接条件已变化，请重新查看插件状态。".into(),
                ));
            }
            self.install_extensions(next, tools, skills)?;
        }
        Ok(self
            .connection_snapshots(Some(app))
            .remove(app)
            .unwrap_or_else(|| json!({"connected":false})))
    }

    pub(super) fn retry_external_connections(&self) -> Vec<(String, Result<Value>)> {
        let plugins = self.extensions.read().unwrap().plugins.clone();
        let mut results = Vec::new();
        for plugin in plugins.list() {
            let app = &plugin.manifest.id;
            if !matches!(plugin.state, PluginState::Enabled | PluginState::Failed)
                || !plugin.manifest.external_connection()
                || !self
                    .software_support
                    .preferences(app, true)
                    .is_ok_and(|p| p.reconnect)
            {
                continue;
            }
            // 服务仍能正常回应（包括离线目录）时无需重建 MCP 连接。
            if plugin.state == PluginState::Enabled
                && !self
                    .connection_snapshots(Some(app))
                    .get(app)
                    .is_some_and(|s| s["unreachable"] == true)
            {
                continue;
            }
            results.push((app.clone(), self.reconnect_external(app, true)));
        }
        results
    }

    /// 优先用插件声明的控制入口。独立软件插件也可以只提供无参只读 status，
    /// 保留在原工具表中，不产生新的启动、断开或局域网控制权限。
    pub(super) fn connection_snapshots(&self, only: Option<&str>) -> Map<String, Value> {
        let (plugins, tools) = {
            let ext = self.extensions.read().unwrap();
            (ext.plugins.clone(), ext.tools.clone())
        };
        let probes = plugins.list().iter().filter_map(|plugin| {
            let manifest = &plugin.manifest;
            let id = &manifest.id;
            if plugin.state != PluginState::Enabled || only.is_some_and(|key| key != id) {
                return None;
            }
            let (registry, name, external) =
                if let Some((controls, name)) = plugins.control(id, "status") {
                    (Arc::new(controls), name, false)
                } else {
                    if !manifest.external_connection()
                        && (manifest.official_source.is_none() || manifest.entry.is_none())
                    {
                        return None;
                    }
                    (tools.clone(), format!("plugin.{id}.status"), true)
                };
            let definition = registry.tool(&name)?.definition();
            let policy = &definition.execution;
            if policy.effect != ToolEffect::ReadOnly
                || policy.effect_is_dynamic
                || (external
                    && (definition.source != format!("plugin:{id}:entry")
                        || policy.model_usage != ModelUsage::None
                        || !crate::extension::validate(&json!({}), &definition.input_schema, "$")
                            .is_empty()))
            {
                return None;
            }
            Some(async move {
                let cancel = CancellationToken::new();
                let result = tokio::time::timeout(
                    Duration::from_millis(2400),
                    registry.call_async(&name, &json!({}), cancel.clone()),
                )
                .await;
                cancel.cancel();
                let status = match result {
                    Ok(Ok(value)) => connection_info(&value, external)
                        .unwrap_or_else(|| json!({"connected":false})),
                    _ => json!({"connected":false,"unreachable":true}),
                };
                (id.clone(), status)
            })
        });
        // 并行读取，单个慢插件只影响自己的槽位。所有调用都在扩展锁之外。
        crate::runtime::executor()
            .block_on(join_all(probes))
            .into_iter()
            .collect()
    }

    pub(super) fn connection_status(&self) -> Value {
        let mut connections = self.connection_snapshots(None);
        let mut connected = false;
        let mut base_url = None;
        for state in connections.values_mut() {
            connected |= state["connected"] == true;
            if let Some(fields) = state.as_object_mut() {
                fields.remove("unreachable");
                fields.remove("buildIdentity");
                let endpoint = fields.remove("endpoint");
                if base_url.is_none() {
                    base_url = endpoint;
                }
            }
        }
        json!({"enabled":!connections.is_empty(),"connected":connected,
            "baseUrl":base_url.unwrap_or_else(||json!("")),"error":null,"connections":connections})
    }
}

// 已发布的外部插件可能报告上游可达、已附着，或在成功读取后返回当前实例身份。
// 显式断开、离线目录及错误始终优先。仅保留界面和版本匹配需要的字段。
fn connection_info(value: &Value, external: bool) -> Option<Value> {
    if !value.is_object()
        || !value["error"].is_null()
        || value["offline"] == true
        || value["ok"] == false
    {
        return None;
    }
    let text = |s: &str| value[s].as_str().filter(|text| !text.trim().is_empty());
    let live = if let Some(flag) = value.get("connected") {
        flag == true
    } else if external {
        if let Some(upstream) = value.get("upstream") {
            upstream["reachable"] == true
        } else if let Some(host) = value.get("host") {
            host["attached"] == true
        } else {
            text("instanceId").is_some()
                && text("catalogVersion").is_some()
                && text("protocolVersion").is_some()
        }
    } else {
        false
    };
    if !live {
        return None;
    }
    let mut state = json!({"connected":true});
    if let Some(version) = text("version").or_else(|| text("hostVersion")) {
        state["version"] = json!(version);
    }
    if !external {
        for key in ["endpoint", "buildIdentity"] {
            if let Some(field) = text(key) {
                state[key] = json!(field);
            }
        }
    }
    Some(state)
}
