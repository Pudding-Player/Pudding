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
    required = [],
    args = [];
  for (const field of params(signature)) {
    const split = field.indexOf(":");
    if (split < 0) throw Error("无法读取 Rust 参数：" + field);
    const name = field
        .slice(0, split)
        .trim()
        .replace(/^mut\s+/, ""),
      type = field.slice(split + 1).trim();
    if (/\bState\s*</.test(type)) {
      args.push("app.state()");
      continue;
    }
    if (/\bAppHandle\b/.test(type)) {
      args.push("app.clone()");
      continue;
    }
    if (/\bWebviewWindow\b/.test(type)) {
      args.push('app.get_webview_window("main").ok_or("宿主主窗口不存在")?');
      continue;
    }
    if (/\bWindow\b/.test(type)) {
      args.push('app.get_window("main").ok_or("宿主窗口不存在")?');
      continue;
    }
    const key = camel(name);
    fields[key] = schema(type);
    if (!/^Option\s*</.test(type)) required.push(key);
    args.push(
      `decode(&arguments,${JSON.stringify(key)},${JSON.stringify(name)})?`,
    );
  }
  const id = "native." + command.name,
    call = `crate::commands::${command.module}::${command.name}(${args.join(",")})${match[1] ? ".await" : ""}${/\bResult\s*</.test(returns) ? '.map_err(|error| format!("{error:?}"))?' : ""}`;
  methods.push({
    methodId: id,
    displayName: command.name,
    group: command.module,
    effect: readOnly.has(command.name) ? "readOnly" : "hostCommand",
    callable: true,
    source: relative + ":" + text.slice(0, match.index).split("\n").length,
    inputSchema: {
      type: "object",
      properties: fields,
      required,
      additionalProperties: false,
    },
    returnType: returns,
  });
}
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
  "// Generated from the actual Rust command registry; plugin-side metadata only.\n#pragma once\ninline constexpr const char* kMaaNativeCommands=\n" +
    chunks.join("\n") +
    ';\ninline constexpr const char* kMaaNativeVersion="' +
    version +
    '";\n',
);
console.log(
  JSON.stringify({
    commands: methods.length,
    catalogVersion: version,
    sourceUnchanged: true,
  }),
);
