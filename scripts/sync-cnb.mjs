import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { parseVersion } from "../cloudflare/version.mjs";

export const githubRepo = "Pudding-Player/Pudding";
export const cnbRepo = "pudding-player/Pudding";
const github = `https://github.com/${githubRepo}.git`;
const cnb = `https://cnb.cool/${cnbRepo}.git`;
const main = "refs/heads/main";

function git(args, extra = {}) {
  return execFileSync("git", args, {
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_TERMINAL_PROMPT: "0",
      GCM_INTERACTIVE: "Never",
      ...extra,
    },
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  }).trim();
}

function remoteRef(repo, ref) {
  const result = git(["ls-remote", "--refs", repo, ref]);
  if (!result) return null;
  const [sha, name] = result.split(/\s+/);
  if (name !== ref || !/^[a-f0-9]{40}$/.test(sha))
    throw Error("远端 Git 引用无效");
  return sha;
}

function push(ref, sha, previousTag) {
  const token = process.env.CNB_RELEASE_TOKEN;
  if (!token) throw Error("缺少 CNB_RELEASE_TOKEN");
  const auth = Buffer.from(`cnb:${token}`).toString("base64");
  if (process.env.GITHUB_ACTIONS) console.log(`::add-mask::${auth}`);
  const lease = previousTag ? [`--force-with-lease=${ref}:${previousTag}`] : [];
  git(["push", "--no-follow-tags", ...lease, cnb, `${sha}:${ref}`], {
    GIT_CONFIG_COUNT: "1",
    GIT_CONFIG_KEY_0: "http.https://cnb.cool/.extraheader",
    GIT_CONFIG_VALUE_0: `Authorization: Basic ${auth}`,
  });
  if (remoteRef(cnb, ref) !== sha)
    throw Error(`CNB 未回读到 ${ref} 的目标提交`);
}

// 仅同版本热修复可凭替换前的标签对象移动该标签。普通同步只允许新建。
export function syncTag(tag, previousTag) {
  if (!tag.startsWith("v")) throw Error("版本标签必须以 v 开头");
  parseVersion(tag.slice(1));
  const ref = `refs/tags/${tag}`;
  const target = git(["rev-parse", "--verify", ref]);
  if (remoteRef(github, ref) !== target)
    throw Error(`GitHub 标签 ${tag} 已变化`);
  const current = remoteRef(cnb, ref);
  if (current === target) return;
  if (current && current !== previousTag)
    throw Error(`CNB 已有不同的 ${tag} 标签，拒绝覆盖`);
  push(ref, target, current);
}

// 插件标签归属于主仓中固定了该桥提交的版本，禁止移动已有标签。
export function syncPluginTag(id, version, revision) {
  if (!/^[a-z][a-z0-9_-]*$/.test(id)) throw Error("插件标识无效");
  parseVersion(version);
  const ref = `refs/tags/${id}-v${version}`;
  const current = remoteRef(cnb, ref);
  const target = current || git(["rev-parse", "HEAD"]);
  const locked = JSON.parse(
    git(["show", `${target}:scripts/bridges.lock.json`]),
  );
  if (locked.bridges.find((bridge) => bridge.id === id)?.revision !== revision)
    throw Error(`CNB 标签与桥提交不一致，拒绝覆盖 ${ref}`);
  if (!current) push(ref, target);
}

// GitHub 写入更新索引后，源分支可能已领先于当前工作流的检出。
export function syncMain(verifiedIndexes = new Map()) {
  git(["fetch", "--no-tags", github, main]);
  const target = git(["rev-parse", "--verify", "FETCH_HEAD"]);
  const current = remoteRef(cnb, main);
  if (current) git(["merge-base", "--is-ancestor", current, target]);
  for (const channel of ["stable", "test"]) {
    const path = `.github/updates/${channel}.json`;
    const before = current ? git(["ls-tree", current, "--", path]) : "";
    const after = git(["ls-tree", target, "--", path]);
    if (before === after) continue;
    // 代码镜像不能让客户端提前看到未校验的安装包。
    const expected = verifiedIndexes.get(channel);
    if (
      !expected ||
      !after ||
      git(["show", `${target}:${path}`]) !== expected.toString("utf8").trim()
    )
      throw Error(
        `${channel} 通道清单有差异，请先用 mirror-updates 核对并同步发布附件`,
      );
  }
  if (current !== target) push(main, target);
  console.log(`CNB main = ${target}`);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  if (
    process.env.GITHUB_REPOSITORY !== githubRepo ||
    process.env.GITHUB_REF !== main
  )
    throw Error("源码镜像只从 Pudding 主仓 main 运行");
  syncMain();
}
