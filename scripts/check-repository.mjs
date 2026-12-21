import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const allowedRoot = new Set([
  ".git",
  ".github",
  ".agents",
  ".codex-attachments",
  ".idea",
  ".vscode",
  ".cursor",
  ".zcode",
  ".code",
  ".gitignore",
  ".gitmodules",
  "pnpm-workspace.yaml",
  "pnpm-lock.yaml",
  ".gitattributes",
  ".npmrc",
  ".prettierignore",
  ".zcodeignore",
  "AGENTS.md",
  "README.md",
  "LICENSE",
  "Cargo.toml",
  "Cargo.lock",
  "build.rs",
  "package.json",
  "release-channel.json",
  "tsconfig.json",
  "vite.config.ts",
  "frame.config.ts",
  "pudding.config.example.json",
  "src",
  "web",
  "packages",
  "bridges",
  "plugins",
  "android",
  "frame",
  "cloudflare",
  "assets",
  "scripts",
  "tests",
  "test",
  "docs",
  "video",
  "target",
  "dist",
  "node_modules",
]);
const errors = [];
for (const name of readdirSync(root)) {
  if (!allowedRoot.has(name))
    errors.push(`Unexpected repository root item: ${name}`);
}
// 独立检出（桥仓与 UI 子模块）的文件清单：存在 .git 时并入主仓的扫描清单。
const listCheckout = (path) => {
  const directory = resolve(root, path);
  if (!existsSync(resolve(directory, ".git"))) return [];
  return execFileSync(
    "git",
    ["ls-files", "--cached", "--others", "--exclude-standard", "-z"],
    {
      cwd: directory,
      encoding: "utf8",
      windowsHide: true,
    },
  )
    .split("\0")
    .filter(Boolean)
    .map((file) => (path === "." ? file : `${path}/${file}`));
};
const listed = listCheckout(".");
if (listed.some((file) => file.startsWith(".codex-attachments/")))
  errors.push("本地对话附件不得提交到仓库。");
if (listed.includes(".zcodeignore"))
  errors.push(".zcodeignore is local editor state and must not be tracked.");
const bridgeLock = JSON.parse(
  readFileSync(resolve(root, "scripts/bridges.lock.json"), "utf8"),
);
// 已发布索引可能落后于待发布的锁定提交。按其自身版本检查来源和固定格式。
const indexDir = resolve(root, ".github/updates/plugins");
if (existsSync(indexDir)) {
  for (const file of readdirSync(indexDir)) {
    const content = readFileSync(resolve(indexDir, file), "utf8").replaceAll(
      "\r\n",
      "\n",
    );
    const record = JSON.parse(content);
    const { id, version } = record;
    const base = "https://cnb.cool/pudding-player/Pudding/-/";
    const tag = `${id}-v${version}`;
    if (
      file !== id + ".json" ||
      !bridgeLock.bridges.some((bridge) => bridge.id === id) ||
      !/^[a-f0-9]{40}$/.test(record.revision) ||
      !/^[a-f0-9]{64}$/.test(record.sha256) ||
      !Number.isSafeInteger(record.size) ||
      record.size < 1 ||
      record.versionUrl !==
        base + "git/raw/main/.github/updates/plugins/" + file ||
      record.releaseUrl !== base + "releases/tag/" + tag ||
      record.downloadUrl !==
        base + `releases/download/${tag}/${id}-${version}-win-x64.zip` ||
      content !== JSON.stringify(record, null, 2) + "\n"
    )
      errors.push("插件分发索引无效或与发布格式不符 " + file);
  }
}
const bridgeFiles = bridgeLock.bridges.flatMap((bridge) =>
  listCheckout(bridge.path),
);
const files = [
  ...new Set([...listed, ...bridgeFiles, ...listCheckout("packages/ui")]),
].filter((file) => existsSync(resolve(root, file)) && file !== "packages/ui");
const sensitive =
  /(?:^|\/)(?:user|node_modules|dist|target|test|\.pudding)\/|\.(?:db(?:-shm|-wal)?|log|pem|key|pfx|p12)$/i;
const credentials = [
  /-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----/,
  /\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})\b/,
  /\bsk-[A-Za-z0-9_-]{24,}\b/,
];
let markdown = 0;
for (const file of files) {
  if (sensitive.test(file))
    errors.push(`Runtime data or credential file in source list: ${file}`);
  const bytes = readFileSync(resolve(root, file));
  if (bytes.includes(0)) continue;
  const source = bytes.toString("utf8");
  for (const pattern of credentials) {
    const match = pattern.exec(source);
    if (match)
      errors.push(
        `Credential candidate: ${file}:${source.slice(0, match.index).split("\n").length}`,
      );
  }
  if (!file.endsWith(".md")) continue;
  markdown++;
  const prose = source.replace(/^(```|~~~)[\s\S]*?^\1[^\n]*$/gm, "");
  for (const match of prose.matchAll(
    /\[[^\]\n]*\]\(<?([^\s)>]+)>?(?:\s+"[^"]*")?\)/g,
  )) {
    const link = match[1];
    if (/^(?:[a-z][a-z\d+.-]*:|#|\/)/i.test(link)) continue;
    const path = decodeURIComponent(link.split(/[?#]/)[0]);
    if (!path) continue;
    const target = resolve(root, dirname(file), path);
    if (relative(root, target).startsWith("..") || !existsSync(target)) {
      errors.push(`Broken local link in ${file}: ${link}`);
    }
  }
}
if (errors.length) {
  for (const error of errors) console.error(error);
  process.exitCode = 1;
} else
  console.log(
    `Repository layout, ${markdown} Markdown files and ${files.length} source files checked; no credential-pattern candidates.`,
  );
