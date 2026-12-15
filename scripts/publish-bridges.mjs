import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { resolve } from "node:path";
import { compareVersions, validateChannel } from "../cloudflare/version.mjs";
import { cnbRepo, githubRepo, syncMain, syncPluginTag } from "./sync-cnb.mjs";
import {
  bytes,
  cnb,
  cnbAsset,
  github,
  sha,
  verifyPublic,
} from "./update-publication.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const staging = resolve(root, "target/.tmp/bridge-distribution");
const lock = JSON.parse(
  readFileSync(resolve(root, "scripts/bridges.lock.json")),
);
const base = "https://cnb.cool/" + cnbRepo + "/-/";
const encode = (value) => Buffer.from(JSON.stringify(value, null, 2) + "\n");
const indexPath = (id) => ".github/updates/plugins/" + id + ".json";
const selected = process.env.PLUGIN_ID || "all";
const sourceOnly = process.argv[2] === "--sources";
const publishing = process.argv[2] === "--publish" || sourceOnly;
if (!publishing && process.argv[2] !== "--check")
  throw Error("请选择 --check、--publish 或 --sources");
if (
  publishing &&
  (process.env.GITHUB_ACTIONS !== "true" ||
    process.env.GITHUB_EVENT_NAME !== "workflow_dispatch" ||
    process.env.GITHUB_REPOSITORY !== githubRepo ||
    process.env.GITHUB_REF !== "refs/heads/main" ||
    !process.env.CNB_RELEASE_TOKEN ||
    !process.env.GH_TOKEN)
)
  throw Error("发布限主仓 main 手动触发，请核对 CNB 和 Actions 权限");

function prepare(bridge) {
  const { id, revision } = bridge;
  if (!/^[a-z][a-z0-9_-]*$/.test(id)) throw Error("插件 ID 无效");
  const meta = JSON.parse(readFileSync(resolve(staging, id + ".json")));
  const { version, officialSource: source } = meta;
  validateChannel(version, "stable");
  const stem = id + "-" + version;
  const tag = id + "-v" + version;
  const folder = base + "releases/download/" + tag + "/";
  const zip = stem + "-win-x64.zip";
  const tar = stem + "-source.tar.gz";
  const content = readFileSync(resolve(staging, zip));
  if (
    meta.id !== id ||
    meta.revision !== revision ||
    meta.bundled !== bridge.bundled ||
    meta.platform !== "win-x64" ||
    meta.size !== content.length ||
    meta.sha256 !== sha(content) ||
    meta.versionUrl !== base + "git/raw/main/" + indexPath(id) ||
    meta.releaseUrl !== base + "releases/tag/" + tag ||
    meta.downloadUrl !== folder + zip ||
    source.urls[0] !== folder + tar ||
    !/^[\w.-]+\/[\w.-]+$/.test(source.repository) ||
    !/^[0-9a-f]{40}$/.test(source.revision) ||
    !Number.isSafeInteger(source.bytes) ||
    source.bytes < 1 ||
    source.bytes > 256 * 1024 * 1024 ||
    !/^[a-f0-9]{64}$/.test(source.sha256) ||
    source.urls[1] !==
      "https://codeload.github.com/" +
        source.repository +
        "/tar.gz/" +
        source.revision ||
    !Array.isArray(meta.notes) ||
    !meta.notes.length
  )
    throw Error(id + " 的版本、锁定提交、来源或附件不一致");
  console.log(tag, revision, meta.sha256);
  return { meta, tag, folder, zip, tar, content };
}

async function sourceArchive(source) {
  let error;
  for (const url of source.urls.slice(0, 2)) {
    try {
      const data = await bytes(url, source.bytes);
      if (data.length !== source.bytes || sha(data) !== source.sha256)
        throw Error("源码摘要不一致");
      return data;
    } catch (failure) {
      error = failure;
    }
  }
  throw error;
}

function description(meta) {
  const lines = [
    "## " + meta.name + " 连接插件 " + meta.version,
    "",
    ...meta.notes.map((note) => "- " + note),
    "",
    "### 安装与更新",
    "",
    "下载 [Windows x64 插件包](" +
      meta.downloadUrl +
      ")，核对同名校验文件后解压。",
  ];
  if (meta.bundled)
    lines.push(
      "适用于使用独立提供程序的 Pudding。退出 Pudding 和目标软件，将解压的 " +
        meta.id +
        " 文件夹合并到安装目录的 plugins 下，再重新启动。旧版 Pudding 0.3.0 需先升级主程序。",
    );
  else
    lines.push(
      "更新前停用旧插件。在 Pudding 的「工具与扩展 → 插件」导入解压后的 " +
        meta.id +
        " 目录，按随包 README 连接后启用。",
    );
  const source = meta.officialSource;
  lines.push(
    "",
    "对应 [上游源码 " +
      source.version +
      "](https://github.com/" +
      source.repository +
      "/tree/" +
      source.revision +
      ")。源码附件仅供查阅，安装插件无需另行下载。",
  );
  return lines.join("\n");
}

async function currentIndex(id) {
  const response = await github(
    "/contents/" + indexPath(id) + "?ref=main",
    "GET",
    undefined,
    true,
  );
  return response ? JSON.parse(Buffer.from(response.content, "base64")) : null;
}

// 检查过的附件永不覆盖。中断后重跑失败任务时复用本次构建产物。
async function publish(item) {
  const { meta, tag, folder, zip, tar, content, source } = item;
  const { id, version, revision } = meta;
  syncPluginTag(id, version, revision);
  let release = await cnb("/releases/tags/" + tag, "GET", undefined, true);
  if (sourceOnly && !release) throw Error(tag + " 缺少已发布的插件");
  if (!release)
    release = await cnb("/releases", "POST", {
      tag_name: tag,
      name: meta.name + " 插件 " + version,
      body: description(meta),
      prerelease: false,
      make_latest: "false",
    });
  if (!release.id || release.tag_name !== tag || release.prerelease)
    throw Error(tag + " 发布记录异常");
  const existing = new Set(
    (Array.isArray(release.assets) ? release.assets : []).map((a) => a.name),
  );
  async function send(name, data) {
    console.log(name + " 核对附件 " + data.length + " 字节");
    if (!existing.has(name)) {
      try {
        await cnbAsset(release.id, { name, content: data }, false);
      } catch (error) {
        // 上传已成功、确认响应迟到时，以匿名回读相同字节为准。
        try {
          await verifyPublic(folder + name, data);
        } catch {
          throw error;
        }
        return;
      }
    }
    await verifyPublic(folder + name, data);
  }
  const [name, data] = sourceOnly ? [tar, source] : [zip, content];
  await send(name, data);
  await send(name + ".sha256", Buffer.from(sha(data) + "  " + name + "\n"));
  if (!sourceOnly) await send("version.json", encode(meta));
  console.log(tag + (sourceOnly ? " 源码镜像已回读" : " 插件附件已回读"));
}

// 四个清单共享一次快进提交，避免部分插件提前切换或覆盖并发提交。
async function promote(updates) {
  if (!updates.length) return;
  const head = await github("/git/ref/heads/main");
  const parent = await github("/git/commits/" + head.object.sha);
  const active = await github(
    "/contents/scripts/bridges.lock.json?ref=" + parent.sha,
  );
  const pinned = JSON.parse(Buffer.from(active.content, "base64"));
  const tree = [];
  for (const meta of updates) {
    if (
      pinned.bridges.find((b) => b.id === meta.id)?.revision !== meta.revision
    )
      throw Error("发布期间桥仓锁定提交变化，请核对 " + meta.id);
    const before = await currentIndex(meta.id);
    if (before && compareVersions(before.version, meta.version) >= 0)
      throw Error("插件索引已变化，拒绝覆盖 " + meta.id);
    tree.push({
      path: indexPath(meta.id),
      mode: "100644",
      type: "blob",
      content: encode(meta).toString(),
    });
  }
  const next = await github("/git/trees", "POST", {
    base_tree: parent.tree.sha,
    tree,
  });
  const commit = await github("/git/commits", "POST", {
    message:
      "同步 CNB 已校验的插件发布索引 " +
      updates.map((m) => m.id + " " + m.version).join("、"),
    tree: next.sha,
    parents: [parent.sha],
  });
  await github("/git/refs/heads/main", "PATCH", {
    sha: commit.sha,
    force: false,
  });
}

const packages = lock.bridges
  .filter(
    (b) => b.enabled !== false && (selected === "all" || selected === b.id),
  )
  .map(prepare);
if (!packages.length) throw Error("没有选中可分发的插件");
if (publishing) {
  const updates = [];
  for (const item of packages) {
    const { meta, folder, zip } = item;
    const prior = await currentIndex(meta.id);
    if (prior && compareVersions(prior.version, meta.version) > 0)
      throw Error("不能回退 " + meta.id + " 的已发布版本");
    if (prior?.version === meta.version) {
      if (
        prior.id !== meta.id ||
        prior.revision !== meta.revision ||
        prior.downloadUrl !== folder + zip ||
        prior.officialSource.sha256 !== meta.officialSource.sha256
      )
        throw Error("已有同版本的不同提交 " + meta.id);
      const data = await bytes(folder + zip, prior.size);
      if (data.length !== prior.size || sha(data) !== prior.sha256)
        throw Error("已发布文件与索引不一致");
      await verifyPublic(folder + "version.json", encode(prior));
      item.meta = prior;
      if (sourceOnly) {
        item.source = await sourceArchive(meta.officialSource);
        updates.push(item);
      }
      continue;
    }
    if (sourceOnly) throw Error(meta.id + " 尚无对应的插件更新索引");
    updates.push(item);
  }
  if (!sourceOnly) syncMain();
  const jobs = await Promise.allSettled(updates.map(publish));
  for (const [i, job] of jobs.entries()) {
    if (job.status === "rejected") {
      console.error(updates[i].tag + " 分发失败");
      throw job.reason;
    }
  }
  if (!sourceOnly) {
    await promote(updates.map((item) => item.meta));
    syncMain();
  }
  for (const { meta } of packages) {
    await verifyPublic(meta.versionUrl, encode(meta));
    console.log(meta.id + " " + meta.version + " " + meta.versionUrl);
  }
}
