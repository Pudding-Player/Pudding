// 只使用宿主当前返回的业务注册表。源码说明不决定操作是否存在，也不授予执行能力。
use super::*;

pub(super) fn documents() -> &'static Value {
    static INDEX: OnceLock<Value> = OnceLock::new();
    INDEX.get_or_init(|| {
        serde_json::from_str(include_str!("host-guides.json")).expect("本体说明索引")
    })
}

pub(super) fn supplement(item: &mut Value, entry: &Value, detail: bool) {
    if !entry["at"].is_string() {
        return;
    }
    let summary = item["summary"].as_str().unwrap_or_default();
    if (summary.is_empty()
        || item["hasHostDocumentation"] == false
        || summary.contains("宿主当前已加载对象"))
        && item["transport"] != "business"
        && item["fieldOperation"] != "set"
        && let Some(purpose) = entry["purpose"].as_str().filter(|s| !s.is_empty())
    {
        item["summary"] = json!(purpose);
    }
    if detail {
        item["sourceGuide"] = entry.clone();
        item["sourceRevision"] = documents()["revision"].clone();
    }
}

pub(super) fn enabled() -> bool {
    profile()["operationRegistry"] == true
}

#[cfg(windows)]
fn port(connection: &Connection) -> Option<u16> {
    let port = u16::try_from(profile()["servicePort"].as_u64()?).ok()?;
    (enabled() && service_process() == Some(connection.target_pid)).then_some(port)
}
#[cfg(not(windows))]
fn port(_: &Connection) -> Option<u16> {
    None
}

pub(super) fn available(connection: &Connection) -> bool {
    port(connection).is_some()
}

// 后台接口与桥的令牌、端口分离。不向服务转发插件凭据，不跟随跳转。
fn request(connection: &Connection, path: &str, body: Option<&Value>) -> Result<Value> {
    let port = port(connection).ok_or("当前连接不是一条龙的运行后台，无法读取其操作注册表。")?;
    let url = format!("http://127.0.0.1:{port}{path}");
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut response = if let Some(args) = body {
        POSSIBLE_WRITES.with(|n| n.set(n.get() + 1));
        agent.post(url).send_json(args)
    } else {
        agent.get(url).call()
    }
    .map_err(|_| "操作服务未返回完整回执，写入结果待核对，不要重发。")?;
    if response.status().as_u16() != 200 {
        return Err(format!(
            "操作服务返回 HTTP {}。",
            response.status().as_u16()
        ));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_vec()
        .map_err(|_| "操作服务响应不完整。")?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "操作服务没有返回 JSON。")?;
    if body.is_none() && !value["error"].is_null() {
        return Err("宿主无法提供当前操作的反射结果。".into());
    }
    Ok(value)
}

fn param_schema(param: &Value) -> Option<Value> {
    if param["coercible"] == true {
        return Some(json!({"type":"object"}));
    }
    if param["json_serializable"] != true {
        return None;
    }
    let annotation = param["annotation"].as_str().unwrap_or("");
    let ty = annotation.trim_start_matches("typing.").split('[').next()?;
    Some(match ty {
        "str" => json!({"type":"string"}),
        "int" => json!({"type":"integer"}),
        "float" => json!({"type":"number"}),
        "bool" => json!({"type":"boolean"}),
        "tuple" | "list" | "List" | "Tuple" => json!({"type":"array"}),
        "dict" | "Dict" => json!({"type":"object"}),
        _ => json!({}),
    })
}

fn operation(op: &Value, ready: bool, instance: &Value, pid: u32) -> Result<Value> {
    let id = op["op_id"].as_str().ok_or("操作声明缺少完整编号。")?;
    let class = op["class_name"].as_str().ok_or("操作声明缺少类型名。")?;
    let module = op["module"].as_str().ok_or("操作声明缺少模块。")?;
    if id != format!("{module}.{class}")
        || id.len() > 490
        || id
            .split('.')
            .any(|p| p.is_empty() || !p.chars().all(|c| c.is_alphanumeric() || c == '_'))
    {
        return Err("操作编号和声明类型不匹配。".into());
    }
    let info = &documents()["entries"][id];
    let mut properties = json!({});
    let mut required = Vec::new();
    let mut unsupported = Vec::new();
    let mut names = std::collections::HashSet::new();
    for param in op["params"].as_array().ok_or("宿主缺少操作参数声明。")? {
        let name = param["name"].as_str().ok_or("操作参数没有名称。")?;
        if matches!(name, "" | "self" | "ctx") || !names.insert(name) {
            return Err("操作参数名称冲突。".into());
        }
        let needed = param["required"].as_bool().ok_or("操作缺少必填标记。")?;
        let Some(mut schema) = param_schema(param) else {
            if needed {
                unsupported.push(name)
            }
            continue;
        };
        if needed {
            required.push(name)
        }
        if let Some(note) = info["parameters"][name].as_str() {
            schema["description"] = json!(note)
        }
        properties[name] = schema;
    }
    let version = format!(
        "{:x}",
        Sha256::digest(json!([pid, instance, id, op["params"]]).to_string())
    );
    let purpose = info["purpose"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!("按当前实例运行宿主登记的 {class} 操作，执行前检查单项说明与参数。")
        });
    let reason = if !unsupported.is_empty() {
        json!(format!(
            "必填参数 {} 需要宿主内部对象，无法用 JSON 提供。",
            unsupported.join("、")
        ))
    } else if !ready {
        json!("当前实例的应用上下文尚未就绪。")
    } else {
        Value::Null
    };
    Ok(
        json!({"methodId":format!("operation.{id}"),"displayName":class,"summary":purpose,
        "group":"operations","effect":"gameWrite","source":"runtime:operation_registry.scan_operations",
        "executionMode":"api.invoke","catalogVersion":version,"instanceIdx":instance,
        "callable":reason.is_null(),"unavailableReason":reason,"parameters":op["params"],
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}),
    )
}

pub(super) fn list(connection: &Connection) -> Result<(Vec<Value>, usize)> {
    let health = request(connection, "/health", None)?;
    if health["server"] != "zzz_od" || health["ok"] != true {
        return Err("当前进程没有返回一条龙后台身份。".into());
    }
    let snapshot = connection.status()?;
    let instance = &snapshot["host"]["currentInstanceIdx"];
    let ready = health["ready"] == true && instance.as_u64().is_some();
    let result = request(connection, "/game/operations", None)?;
    let failed = result["failures"]
        .as_array()
        .ok_or("操作目录没有返回扫描状态。")?
        .len();
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for op in result["operations"]
        .as_array()
        .ok_or("宿主没有返回操作目录。")?
    {
        let item = operation(op, ready, instance, connection.target_pid)?;
        if !seen.insert(item["methodId"].as_str().unwrap().to_owned()) {
            return Err("操作注册表存在重名。".into());
        }
        items.push(item);
    }
    Ok((items, failed))
}

pub(super) fn call(connection: &Connection, name: &str, args: &Value) -> Result<Value> {
    if name == "api.read" {
        return Err("该操作会改变游戏状态。查看说明请用 api.describe。".into());
    }
    let (items, _) = list(connection)?;
    let mut item = items
        .into_iter()
        .find(|m| m["methodId"] == args["methodId"])
        .ok_or("本次反射目录中没有该操作，未执行。")?;
    let id = item["methodId"]
        .as_str()
        .and_then(|s| s.strip_prefix("operation."))
        .unwrap()
        .to_owned();
    let encoded = id
        .bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_') {
                char::from(c).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect::<String>();
    let detail = request(
        connection,
        &format!("/game/operations/describe?op_id={encoded}"),
        None,
    )?;
    if detail["op_id"] != id || detail["params"] != item["parameters"] {
        return Err("操作签名与当前目录不一致，未提交，请重新查询。".into());
    }
    if detail["debuggable"] != true {
        item["callable"] = json!(false);
        item["unavailableReason"] = json!("宿主未确认本操作能按 JSON 参数执行。");
    }
    if name == "api.describe" {
        if let Some(text) = detail["description"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
        {
            item["summary"] = json!(text);
        }
        supplement(&mut item, &documents()["entries"][&id], true);
        add_guide(&mut item);
        item["guide"]["preconditions"] = json!([
            "已连接同一后台进程，实例保持不变且处于空闲状态",
            "按用户要求选择操作，不能将内部步骤当作完整日常流程"
        ]);
        item["guide"]["resultMeaning"] = json!(
            "started=true 仅表示宿主接纳。使用本次 started_at 关联 operation.status，不能引用上一次的同名结果。"
        );
        return Ok(item);
    }
    if name != "api.invoke"
        || item["callable"] != true
        || args["catalogVersion"] != item["catalogVersion"]
    {
        return Err("操作不可执行或所属实例、签名已变化，未提交。".into());
    }
    validate_input(&item["inputSchema"], &args["arguments"])?;
    let status = request(connection, "/game/status", None)?;
    let now = connection.status()?;
    if !matches!(
        status["state"].as_str(),
        Some("idle" | "success" | "failed" | "stopped")
    ) || now["host"]["contextState"] != "stop"
        || now["host"]["readyForApplication"] != true
        || now["host"]["currentInstanceIdx"] != item["instanceIdx"]
    {
        return Err("后台有任务占用、状态未知或实例已切换，未启动。".into());
    }
    let reply = request(
        connection,
        &format!("/game/run/operation?op_id={encoded}&block=false"),
        Some(&args["arguments"]),
    )?;
    if reply["started"] == false {
        POSSIBLE_WRITES.with(|n| n.set(n.get().saturating_sub(1)));
        return Err("宿主拒绝接纳本次操作，请检查运行状态和所选参数。".into());
    }
    if reply["started"] != true
        || reply["op_id"] != id
        || reply["started_at"].as_str().is_none_or(str::is_empty)
    {
        return Err("未取得可关联的启动回执，请读取 operation.status 核对，不要重发。".into());
    }
    Ok(
        json!({"accepted":true,"operationId":id,"started_at":reply["started_at"],"instanceIdx":item["instanceIdx"],
        "verification":{"status":"succeeded","scope":"submission"},"next":"读取 operation.status 核对同一时间的运行结果。"}),
    )
}

pub(super) fn status(connection: &Connection, name: &str, args: &Value) -> Result<Value> {
    let schema = json!({"type":"object","properties":{},"additionalProperties":false});
    if name == "api.describe" {
        return Ok(
            json!({"methodId":"operation.status","effect":"readOnly","callable":true,"executionMode":"api.read",
            "inputSchema":schema,"summary":"读取后台当前或最近一次调度状态，先匹配启动时间，再核对最终结果。"}),
        );
    }
    if name != "api.read" {
        return Err("请通过 api.read 读取操作状态。".into());
    }
    validate_input(
        &schema,
        &args.get("arguments").cloned().unwrap_or(json!({})),
    )?;
    let health = request(connection, "/health", None)?;
    if health["server"] != "zzz_od" || health["ok"] != true {
        return Err("当前后台身份无法核实，未读取运行记录。".into());
    }
    request(connection, "/game/status", None)
}

// 软件的分页列表按同一条声明反射。成员身份始终取自当前列表，名称、编号不从调用参数拼装。
pub(super) fn collections() -> &'static Vec<String> {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let tools: Vec<Value> = serde_json::from_str(TOOLS).expect("工具契约");
        let manifest: Value = serde_json::from_str(MANIFEST).expect("工具策略");
        tools
            .iter()
            .filter_map(|t| {
                let name = t["name"].as_str()?;
                let schema = &t["inputSchema"];
                if manifest["entry"]["toolExecution"][name]["effect"] != "readOnly"
                    || schema["properties"].as_object()?.len() != 2
                    || !schema["properties"]["offset"].is_object()
                    || !schema["properties"]["limit"].is_object()
                {
                    return None;
                }
                name.strip_suffix(".list").map(str::to_owned)
            })
            .collect()
    })
}

pub(super) fn members(connection: &Connection, group: &str) -> Result<Vec<Value>> {
    let tools: Vec<Value> = serde_json::from_str(TOOLS).map_err(|_| "工具契约无效")?;
    let manifest: Value = serde_json::from_str(MANIFEST).map_err(|_| "策略无效")?;
    let list_name = format!("{group}.list");
    let list = tools
        .iter()
        .find(|t| t["name"] == list_name)
        .ok_or("找不到对象列表")?;
    let describe = format!("{group}.describe");
    let detail = tools.iter().find(|t| {
        t["name"] == describe
            && manifest["entry"]["toolExecution"][&describe]["effect"] == "readOnly"
    });
    let key = detail
        .and_then(|t| t["inputSchema"]["required"].as_array())
        .and_then(|v| (v.len() == 1).then(|| v[0].as_str()).flatten());
    let mut schema = detail
        .map(|t| t["inputSchema"].clone())
        .unwrap_or_else(|| json!({"type":"object","properties":{},"additionalProperties":false}));
    if let Some(key) = key {
        schema["properties"]
            .as_object_mut()
            .ok_or("对象参数缺失")?
            .remove(key);
        schema["required"] = json!([]);
    } else if detail.is_some() {
        return Err("无法唯一绑定单项查询标识。".into());
    }
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut total = None;
    let started = Instant::now();
    loop {
        if started.elapsed() > Duration::from_secs(10) {
            return Err("分页目录读取超时，请使用原生分页工具。".into());
        }
        let page = bridge_call(
            connection,
            &list_name,
            &json!({"offset":found.len(),"limit":30}),
        )?;
        let rows = page["items"].as_array().ok_or("缺少当前列表。")?;
        let n = page["total"].as_u64().ok_or("列表缺少总数。")? as usize;
        if total.is_some_and(|previous| previous != n) || rows.len() + found.len() > n {
            return Err("列表在分页时发生变化。".into());
        }
        total = Some(n);
        for row in rows {
            let identity = key
                .and_then(|k| row[k].as_str())
                .or_else(|| row["id"].as_str())
                .filter(|s| !s.is_empty())
                .ok_or("列表条目缺少唯一标识。")?;
            if !seen.insert(identity.to_owned()) {
                return Err("列表中有重复标识，不能唯一定位。".into());
            }
            let id = format!("{:x}", Sha256::digest(identity.as_bytes()));
            let title = row["name"]
                .as_str()
                .or_else(|| row["taskName"].as_str())
                .unwrap_or(identity);
            let purpose = detail.unwrap_or(list)["description"].as_str().unwrap_or("");
            let summary = format!("「{title}」{purpose}");
            let version = format!(
                "{:x}",
                Sha256::digest(json!([connection.target_pid, row]).to_string())
            );
            found.push(json!({"methodId":format!("collection.{group}.{id}"),"displayName":title,"summary":summary,"group":group,
                "effect":"readOnly","callable":true,"executionMode":"api.read","catalogVersion":version,
                "source":list_name,"inputSchema":schema,"object":row,"identity":identity,"binding":key}));
        }
        if found.len() == n {
            break;
        }
        if rows.is_empty() {
            return Err("目录分页没有推进。".into());
        }
    }
    Ok(found)
}

pub(super) fn read_member(connection: &Connection, name: &str, args: &Value) -> Result<Value> {
    let id = args["methodId"].as_str().ok_or("请指定对象标识。")?;
    let group = id
        .split('.')
        .nth(1)
        .filter(|s| collections().iter().any(|g| g == s))
        .ok_or("没有该对象目录。")?;
    let mut item = members(connection, group)?
        .into_iter()
        .find(|v| v["methodId"] == id)
        .ok_or("该对象已移除或改名，请重新查询。")?;
    if name == "api.describe" {
        add_guide(&mut item);
        return Ok(item);
    }
    if name != "api.read" {
        return Err("对象详情只能读取。".into());
    }
    let mut params = args.get("arguments").cloned().unwrap_or(json!({}));
    validate_input(&item["inputSchema"], &params)?;
    if let Some(key) = item["binding"].as_str() {
        params[key] = item["identity"].clone();
        bridge_call(connection, &format!("{group}.describe"), &params)
    } else {
        Ok(item["object"].clone())
    }
}
