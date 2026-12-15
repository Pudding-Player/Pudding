// 为已经编译的本机提供者生成可导入目录，保留原插件 ID、图标、更新地址与源码声明。
// 不触碰正在使用的插件或发布目录。只读模式只能用现有的只读策略。
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const [id, ...extra] = process.argv.slice(2);
// 本机直连只组装现有的服务端接口，不接受外部命令或启动参数。
if (!["zzz", "maaend"].includes(id) || extra.length)
  throw new Error("仅支持 zzz 和 maaend 的本机服务直连，不接受附加参数");
const json = (file) => JSON.parse(readFileSync(file, "utf8"));
const bridge = json(join(root, "scripts/bridges.lock.json")).bridges.find(
  (entry) => entry.id === id && entry.bundled === false,
);
if (!bridge) throw new Error("需要指定独立插件 ID");
if (bridge.provider) {
  // 正式提供者使用唯一的组包清单，不再把连接及执行策略改写成只读。
  const powershell = join(
    process.env.SystemRoot || "C:\\Windows",
    "System32",
    "WindowsPowerShell",
    "v1.0",
    "powershell.exe",
  );
  const output = execFileSync(
    powershell,
    [
      "-NoProfile",
      "-ExecutionPolicy",
      "Bypass",
      "-File",
      join(root, "scripts/package-adapters.ps1"),
      "-Action",
      "Build",
      "-Plugin",
      id,
    ],
    { cwd: root, env: process.env, encoding: "utf8", windowsHide: true },
  );
  process.stdout.write(output);
  console.log(join(root, "dist/plugins", id));
  process.exit(0);
}
const repo = join(root, bridge.path);
const source = join(repo, "plugins", id);
const local = join(source, "direct");
const metadata = join(source, ".pudding-plugin");
const manifest = json(join(metadata, "manifest.json"));
const profile = json(join(local, "profile.json"));
if (
  manifest.id !== id ||
  !/^(?:release\/)?[a-z0-9-]+\.exe$/.test(profile.binary)
)
  throw new Error("插件 ID 或文件名不正确");
const binary = join(repo, "target", "direct", profile.binary);
if (!statSync(binary).isFile()) throw new Error("请先构建本机提供者");

const { toolExecution: policies, toolAliases: aliases = {} } = manifest.entry;
const status = policies.status;
if (
  status.effect !== "readOnly" ||
  status.effectIsDynamic ||
  status.modelUsage !== "none"
)
  throw new Error("缺少只读状态策略");
const controls = { status: "connection.status", connect: "connection.connect" };
const policy = profile.useBridgeContracts ? { ...policies } : {};
const toolAliases = profile.useBridgeContracts ? { ...aliases } : {};
if (!profile.useBridgeContracts) {
  for (const name of profile.tools) {
    const p = policies[name] ?? status;
    if (p.effect !== "readOnly" || p.effectIsDynamic || p.modelUsage !== "none")
      throw new Error("直连查询仅允许固定的只读策略");
    policy[name] = p;
    if (aliases[name]) toolAliases[name] = aliases[name];
  }
}
// 管理入口只给设置页用。模型的 API 工具独立登记，以便按契约发现和校验。
if (profile.catalog === true) {
  controls.catalog = "connection.catalog";
  controls.describe = "connection.describe";
  const hints = {
    "api.search": "搜索宿主公开的实时接口、方法和操作参数",
    "api.describe": "读取指定宿主方法的来源、参数契约和可调用条件",
    "api.read": "用方法 ID 和已核对的参数读取只读结果",
  };
  for (const [name, hint] of Object.entries(hints)) {
    const original = policies[name];
    if (
      original &&
      (original.effect !== "readOnly" || original.effectIsDynamic)
    )
      throw new Error("不能用查询入口替换有副作用的方法");
    policy[name] = {
      ...status,
      exposure: "onDemand",
      maxResultChars: 32000,
      searchHint: manifest.name + " " + hint,
      searchProvider: name === "api.search",
    };
    toolAliases[name] = id + "." + name;
  }
}
manifest.controls = {};
for (const [action, name] of Object.entries(controls)) {
  manifest.controls[action] = "plugin." + id + "." + name;
  policy[name] = status;
}
manifest.description = profile.description;
manifest.entry = {
  run: "./" + basename(binary),
  args: [],
  timeoutMs: manifest.entry.timeoutMs,
  toolAliases,
  toolExecution: policy,
};
manifest.skills = ["./skills"];
const out = join(
  root,
  "target",
  ".tmp",
  "software-connections",
  "packages",
  id,
);
if (existsSync(out)) throw new Error("导入目录已经存在，请先核对归属");
mkdirSync(join(out, ".pudding-plugin"), { recursive: true });
copyFileSync(
  join(metadata, "icon.png"),
  join(out, ".pudding-plugin", "icon.png"),
);
copyFileSync(binary, join(out, basename(binary)));
if (profile.useBridgeContracts) {
  cpSync(join(source, "skills"), join(out, "skills"), {
    recursive: true,
    errorOnExist: true,
    force: false,
  });
} else {
  mkdirSync(join(out, "skills", id), { recursive: true });
  copyFileSync(join(local, "SKILL.md"), join(out, "skills", id, "SKILL.md"));
}
writeFileSync(
  join(out, ".pudding-plugin", "manifest.json"),
  JSON.stringify(manifest, null, 2) + "\n",
  { flag: "wx" },
);
console.log(id, manifest.version, out);
