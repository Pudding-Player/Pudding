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
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const [id, executable] = process.argv.slice(2);
const json = (file) => JSON.parse(readFileSync(file, "utf8"));
const bridge = json(join(root, "scripts/bridges.lock.json")).bridges.find(
  (entry) => entry.id === id && entry.bundled === false,
);
if (!bridge) throw new Error("需要指定独立插件 ID");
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
const args = [];
if (profile.executableArgument) {
  if (
    !executable ||
    !isAbsolute(executable) ||
    basename(executable).toLowerCase() !==
      profile.executableArgument.toLowerCase() ||
    !statSync(executable).isFile()
  )
    throw new Error("需要传入已安装软件的命令行绝对路径");
  args.push(resolve(executable));
} else if (executable) throw new Error("该插件无需额外路径");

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
manifest.controls = {};
for (const [action, name] of Object.entries(controls)) {
  manifest.controls[action] = "plugin." + id + "." + name;
  policy[name] = status;
}
manifest.description = profile.description;
manifest.entry = {
  run: "./" + basename(binary),
  args,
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
