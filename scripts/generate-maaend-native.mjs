// 只读宿主源码，生成插件侧命令元数据；不改造、编译或启动宿主。
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";
const own = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(own, "..");
const source = path.resolve(
  process.argv[2] ||
    process.env.PUDDING_MXU_SOURCE ||
    path.resolve(repo, "test/local-adapters/maaend/mxu-source"),
);
const output = path.join(
  repo,
  "bridges/maaend/plugins/maaend/direct/generated",
);
const sourceLib = fs.readFileSync(
  path.join(source, "src-tauri/src/lib.rs"),
  "utf8",
);
const registered = sourceLib.match(
  /invoke_handler\(tauri::generate_handler!\[([\s\S]*?)\]\)/,
)?.[1];
if (!registered) throw Error("没有找到宿主的真实命令注册表");
const names = [
  ...registered.matchAll(/commands::([a-z_]+)::([a-z0-9_]+)/g),
].map((m) => ({ module: m[1], name: m[2] }));
const guides = JSON.parse(
  fs.readFileSync(path.join(output, "../command-guides.json"), "utf8"),
);
const expected = new Set(names.map((entry) => entry.name));
if (
  !expected.size ||
  expected.size !== names.length ||
  expected.size !== Object.keys(guides).length ||
  names.some(({ name }) => !guides[name]?.trim())
) {
  throw Error("MXU 命令和业务说明必须逐项对应，请检查 command-guides.json");
}
// 仅登记能够通过当前宿主正式服务完成的语义，原始命令名不作为请求地址。
const connected = new Set([
  "maa_load_resource",
  "maa_post_click",
  "maa_get_cached_image",
  "maa_screenshot_subscribe",
  "maa_screenshot_unsubscribe",
  "get_os",
  "get_exe_dir",
  "get_data_dir",
  "pending_focus",
  "get_all_logs",
  "maa_connect_controller",
  "acknowledge_focus",
  "maa_get_version",
  "is_elevated",
  "get_web_server_port",
  "maa_get_all_states",
  "maa_get_instance_state",
  "maa_is_running",
  "maa_get_connection_status",
  "maa_is_resource_loaded",
  "maa_get_task_status",
  "maa_get_cached_adb_devices",
  "maa_get_cached_win32_windows",
  "maa_get_cached_wlroots_sockets",
  "maa_get_cached_gamescope_instances",
  "maa_find_adb_devices",
  "maa_find_ios_devices",
  "maa_find_win32_windows",
  "maa_find_wlroots_sockets",
  "maa_find_gamescope_instances",
  "get_config_snapshot",
  "get_run_history",
  "maa_stop_task",
  "maa_create_instance",
  "maa_destroy_instance",
  "maa_stop_agent",
  "clear_instance_logs",
  "clear_run_history",
  "register_log_secrets",
  "maa_override_pipeline",
  "push_log",
  "run_pretask",
  "set_pre_action_stop",
  "restart_as_admin",
]);
const equivalents = {
  maa_run_task: "tool.invoke",
  maa_start_tasks: "tool.queue.run",
  save_config_snapshot: "tool.config.update",
  get_run_history: "tool.task.history",
  get_config_snapshot: "tool.config.read",
  maa_stop_task: "tool.task.stop",
};
const tools = JSON.parse(
  fs.readFileSync(path.join(output, "../../bridge/tools.json"), "utf8"),
);
for (const name of connected) {
  if (!expected.has(name)) throw Error("本机服务映射对应的命令已移除：" + name);
}
function params(text) {
  const out = [];
  let depth = 0,
    start = 0;
  for (let i = 0; i < text.length; i++) {
    if ("<([".includes(text[i])) depth++;
    if (">)]".includes(text[i])) depth--;
    if (text[i] === "," && depth === 0) {
      out.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  out.push(text.slice(start).trim());
  return out.filter(Boolean);
}
const camel = (s) => s.replace(/_([a-z])/g, (_, c) => c.toUpperCase());
function schema(type) {
  const base = type.replace(/\s/g, "");
  if (base.startsWith("Option<"))
    return { anyOf: [schema(base.slice(7, -1)), { type: "null" }] };
  if (base === "String" || base === "&str") return { type: "string" };
  if (base === "bool") return { type: "boolean" };
  if (/^[ui](8|16|32|64|128|size)$/.test(base)) return { type: "integer" };
  if (/^f(32|64)$/.test(base)) return { type: "number" };
  if (base.startsWith("Vec<"))
    return { type: "array", items: schema(base.slice(4, -1)) };
  return { "x-rust-type": type };
}
const readOnly = new Set([
  "maa_get_cached_image",
  "get_config_snapshot",
  "maa_get_all_states",
  "maa_get_instance_state",
  "get_all_logs",
  "get_run_history",
  "maa_get_version",
  "maa_is_running",
  "maa_is_resource_loaded",
  "maa_get_resource_hash",
  "maa_get_connection_status",
  "pending_focus",
  "get_cwd",
  "get_exe_dir",
  "get_data_dir",
  "get_os",
  "get_arch",
  "get_system_info",
  "get_web_server_port",
  "get_local_lan_ip",
  "is_elevated",
  "is_workstation_locked",
  "is_process_running",
  "maa_get_task_status",
  "maa_get_cached_adb_devices",
  "maa_get_cached_win32_windows",
  "maa_get_cached_wlroots_sockets",
  "maa_get_cached_gamescope_instances",
  "get_minimize_to_tray",
  "is_autostart",
  "autostart_is_enabled",
  "get_start_instance",
  "has_quit_after_run_flag",
  "should_skip_startup_tasks",
  "get_webview2_dir",
  "read_local_file",
  "read_local_file_base64",
  "local_file_exists",
]);
const methods = [];
for (const command of names) {
  const relative = `src-tauri/src/commands/${command.module}.rs`,
    text = fs.readFileSync(path.join(source, relative), "utf8");
  const match = new RegExp(
    `pub\\s+(async\\s+)?fn\\s+${command.name}\\s*\\(`,
  ).exec(text);
  if (!match) throw Error("命令定义缺失：" + command.name);
  let end = match.index + match[0].length,
    depth = 1;
  for (; end < text.length && depth; end++) {
    if (text[end] === "(") depth++;
    if (text[end] === ")") depth--;
  }
  const signature = text.slice(match.index + match[0].length, end - 1),
    returns = text.slice(end, text.indexOf("{", end)).trim();
  const fields = {},
    required = [];
  for (const field of params(signature)) {
    const split = field.indexOf(":");
    if (split < 0) throw Error("无法读取 Rust 参数：" + field);
    const name = field
        .slice(0, split)
        .trim()
        .replace(/^mut\s+/, ""),
      type = field.slice(split + 1).trim();
    if (/\b(?:State\s*<|AppHandle\b|WebviewWindow\b|Window\b)/.test(type))
      continue;
    const key = camel(name);
    fields[key] = schema(type);
    if (!/^Option\s*</.test(type)) required.push(key);
  }
  const id = "native." + command.name;
  const original = {
    type: "object",
    properties: fields,
    required,
    additionalProperties: false,
  };
  const scan = command.name.startsWith("maa_find_");
  const plan = command.name === "maa_connect_controller";
  const logs = command.name === "get_all_logs";
  const load = command.name === "maa_load_resource";
  const pushLog = command.name === "push_log";
  const adapted = pushLog
    ? {
        type: "object",
        additionalProperties: false,
        required: ["instanceId", "entry"],
        properties: {
          instanceId: { type: "string", pattern: "^[A-Za-z0-9_-]{1,128}$" },
          entry: {
            type: "object",
            additionalProperties: false,
            required: ["id", "timestamp", "type", "message"],
            properties: {
              id: { type: "string", maxLength: 512 },
              timestamp: { type: "string", maxLength: 128 },
              type: { type: "string", maxLength: 64 },
              message: { type: "string", maxLength: 200000 },
              html: {
                anyOf: [
                  { type: "string", maxLength: 200000 },
                  { type: "null" },
                ],
              },
            },
          },
        },
      }
    : load
      ? {
          type: "object",
          additionalProperties: false,
          required: ["instanceId"],
          properties: {
            instanceId: { type: "string", pattern: "^[A-Za-z0-9_-]{1,128}$" },
          },
        }
      : plan
        ? {
            type: "object",
            required: ["planId"],
            additionalProperties: false,
            properties: {
              planId: {
                type: "string",
                minLength: 16,
                maxLength: 128,
                description:
                  "host.prepare 核对现有空闲实例和窗口缓存后签发的控制器连接计划，仅使用一次",
              },
            },
          }
        : logs
          ? {
              type: "object",
              additionalProperties: false,
              properties: {
                instanceId: {
                  type: "string",
                  pattern: "^[A-Za-z0-9_-]{1,128}$",
                  description: "仅查询某个实例，省略时按实例分组",
                },
                limit: {
                  type: "integer",
                  minimum: 1,
                  maximum: 100,
                  description: "每个实例取最近多少条，默认 20",
                },
              },
            }
          : undefined;
  const equivalent = equivalents[command.name];
  const target =
    equivalent && tools.find((tool) => "tool." + tool.name === equivalent);
  if (equivalent && !target) throw Error("映射的业务工具不存在：" + equivalent);
  if (fields.instanceId?.type === "string") {
    fields.instanceId.description = "当前目标实例编号，来自实例状态或配置快照";
    fields.instanceId.pattern = "^[A-Za-z0-9_-]{1,128}$";
  }
  if (fields.taskId?.type === "integer") {
    fields.taskId.description =
      "本次提交返回的 MaaFramework 任务编号，与选中条目 ID 分开";
    fields.taskId.minimum = 1;
    fields.taskId.maximum = Number.MAX_SAFE_INTEGER;
  }
  if (fields.requestId)
    fields.requestId.description =
      "从 pending_focus 返回的当前请求中选择已获用户同意的一项";
  if (fields.subscriberId)
    Object.assign(fields.subscriberId, {
      minLength: 1,
      maxLength: 96,
      pattern: "^[A-Za-z0-9_-]+$",
    });
  if (fields.intervalMs)
    Object.assign(fields.intervalMs, { minimum: 100, maximum: 60000 });
  for (const key of ["x", "y"])
    if (fields[key])
      Object.assign(fields[key], { minimum: 0, maximum: 2147483647 });
  methods.push({
    methodId: id,
    displayName: command.name,
    group: command.module,
    effect: readOnly.has(command.name) ? "readOnly" : "hostCommand",
    summary: target
      ? target.description
      : guides[command.name] +
        (load
          ? " 本机入口从实例已选资源与控制器声明计算路径，不接受调用方替换路径。"
          : "") +
        (command.name === "maa_get_cached_image"
          ? " 本机入口使用宿主截图端点，缓存为空时由宿主补拍；返回 PNG Base64，不保证截图晚于前一次操作。"
          : "") +
        (scan
          ? " 本机入口使用宿主默认扫描条件，只返回设备摘要。"
          : plan
            ? " 使用 host.inspect 和 host.prepare 核对 Win32 目标后仅传 planId。"
            : logs
              ? " 本机入口只返回时间、类型和日志编号，省略可能含隐私的正文及 HTML。"
              : ""),
    callable: connected.has(command.name) || Boolean(target),
    relatedMethod: equivalent,
    hostSummary: target ? guides[command.name] : undefined,
    hostInputSchema: target || scan || adapted ? original : undefined,
    source: relative + ":" + text.slice(0, match.index).split("\n").length,
    inputSchema: target
      ? target.inputSchema
      : scan
        ? { type: "object", properties: {}, additionalProperties: false }
        : (adapted ?? original),
    returnType: returns,
  });
}
for (const method of methods) {
  if (!method.callable) method.bridgeRuntime = true;
}
const hostMethods = methods
  .filter((method) => method.bridgeRuntime)
  .map((method) => ({
    methodId: method.methodId,
    name: method.displayName,
    displayName: method.displayName,
    group: method.group,
    effect: method.effect,
    summary: method.summary,
    inputSchema: method.inputSchema,
    returnType: method.returnType,
    source: method.source,
    bridgeRuntime: true,
  }));
const version = crypto
  .createHash("sha256")
  .update(JSON.stringify(methods))
  .digest("hex");
const catalog = JSON.stringify(methods);
fs.mkdirSync(output, { recursive: true });
const data = {
  repository: "https://github.com/MaaXYZ/MXU",
  sourceCommit: execFileSync("git", ["-C", source, "rev-parse", "HEAD"], {
    encoding: "utf8",
  }).trim(),
  catalogVersion: version,
  methods,
};
fs.writeFileSync(
  path.join(output, "native-commands.json"),
  JSON.stringify(data, null, 2) + "\n",
);
const chars = Array.from(catalog),
  chunks = [];
for (let i = 0; i < chars.length; i += 3000)
  chunks.push('R"MXU(' + chars.slice(i, i + 3000).join("") + ')MXU"');
fs.writeFileSync(
  path.join(output, "native_commands.hpp"),
  "// 由 MXU 桌面命令注册表与插件业务说明生成。\n#pragma once\ninline constexpr const char* kMaaNativeCommands=\n" +
    chunks.join("\n") +
    ';\ninline constexpr const char* kMaaNativeVersion="' +
    version +
    '";\n',
);
const hostVersion = crypto
  .createHash("sha256")
  .update(JSON.stringify(hostMethods))
  .digest("hex");
const hostChars = Array.from(JSON.stringify(hostMethods));
const hostChunks = [];
for (let i = 0; i < hostChars.length; i += 3000)
  hostChunks.push('R"HOST(' + hostChars.slice(i, i + 3000).join("") + ')HOST"');
const hostOutput = path.join(output, "../../bridge/generated");
fs.mkdirSync(hostOutput, { recursive: true });
fs.writeFileSync(
  path.join(hostOutput, "host_commands.hpp"),
  "// 由 MXU 桌面命令注册表生成，供宿主内注入桥适配未映射的本机命令。\n#pragma once\ninline constexpr const char* kMaaHostCommands=\n" +
    hostChunks.join("\n") +
    ';\ninline constexpr const char* kMaaHostCommandsVersion="' +
    hostVersion +
    '";\n',
);
console.log(
  JSON.stringify({
    commands: methods.length,
    hostCommands: hostMethods.length,
    catalogVersion: version,
    hostVersion,
    sourceUnchanged: true,
  }),
);
