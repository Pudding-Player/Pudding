import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import {
  compareVersions,
  parseVersion,
  validateChannel,
} from "../cloudflare/version.mjs";

const githubRepo = "Pudding-Player/Pudding";
const cnbRepo = "pudding-player/Pudding";
const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
const cnbToken = process.env.CNB_RELEASE_TOKEN;
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const tagVersion = (tag) => {
  if (!tag?.startsWith("v")) throw Error("版本标签必须以 v 开头");
  const version = tag.slice(1);
  parseVersion(version);
  return version;
};

async function request(url, options = {}, optional = false) {
  const response = await fetch(url, {
    ...options,
    headers: { "Cache-Control": "no-cache", ...options.headers },
    signal: AbortSignal.timeout(180000),
  });
  if (optional && response.status === 404) return null;
  if (!response.ok)
    throw Error(
      `发布接口请求失败（HTTP ${response.status}，${new URL(url).hostname}）`,
    );
  return response;
}
async function github(path, method = "GET", body, optional = false) {
  const response = await request(
    `https://api.github.com/repos/${githubRepo}${path}`,
    {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: "application/vnd.github+json",
        "User-Agent": "Pudding-Publication",
        ...(body ? { "Content-Type": "application/json" } : {}),
      },
      ...(body ? { body: JSON.stringify(body) } : {}),
    },
    optional,
  );
  return response ? (response.status === 204 ? null : response.json()) : null;
}
async function cnb(path, method = "GET", body, optional = false) {
  const url = path.startsWith("https:")
    ? path
    : `https://api.cnb.cool/${cnbRepo}/-${path}`;
  if (new URL(url).hostname !== "api.cnb.cool")
    throw Error("CNB 验证地址不属于 CNB OpenAPI");
  const response = await request(
    url,
    {
      method,
      headers: {
        Authorization: `Bearer ${cnbToken}`,
        Accept: "application/vnd.cnb.api+json",
        ...(body ? { "Content-Type": "application/json" } : {}),
      },
      ...(body ? { body: JSON.stringify(body) } : {}),
    },
    optional,
  );
  if (!response || response.status === 204) return null;
  const text = await response.text();
  return text ? JSON.parse(text) : {};
}
async function bytes(url, maximum = 256 * 1024 * 1024) {
  const response = await request(url);
  const chunks = [];
  let size = 0;
  for await (const chunk of response.body) {
    size += chunk.length;
    if (size > maximum) throw Error("发布附件超过允许大小");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}
function fresh(url) {
  const target = new URL(url);
  target.searchParams.set("publication", String(Date.now()));
  return target.href;
}
async function verifyPublic(url, content) {
  let failure;
  for (let attempt = 0; attempt < 4; attempt++) {
    try {
      if (
        sha(await bytes(fresh(url), Math.max(content.length, 128 * 1024))) !==
        sha(content)
      )
        throw Error("公开文件校验值不一致");
      return;
    } catch (error) {
      failure = error;
      if (attempt < 3)
        await new Promise((resolve) =>
          setTimeout(resolve, 1000 * (attempt + 1)),
        );
    }
  }
  throw failure;
}

async function releaseFiles(release) {
  if (release.draft) throw Error("不能同步草稿发布");
  const version = tagVersion(release.tag_name);
  const names = [
    `Pudding-${version}-setup.exe`,
    `Pudding-${version}-setup.exe.sha256`,
    `Pudding-${version}-release.json`,
  ];
  const files = [];
  for (const name of names) {
    const asset = release.assets.find((asset) => asset.name === name);
    if (!asset || asset.size <= 0 || asset.size > 256 * 1024 * 1024)
      throw Error(`缺少有效发布附件：${name}`);
    const content = await bytes(
      asset.browser_download_url,
      name.endsWith(".exe") ? 256 * 1024 * 1024 : 128 * 1024,
    );
    if (content.length !== asset.size)
      throw Error(`发布附件大小不一致：${name}`);
    files.push({ name, content });
  }
  const metadata = JSON.parse(files[2].content.toString("utf8"));
  validateChannel(version, metadata.channel);
  const digest = sha(files[0].content);
  if (
    metadata.version !== version ||
    metadata.size !== files[0].content.length ||
    metadata.sha256?.toLowerCase() !== digest ||
    files[1].content.toString("utf8").trim().split(/\s+/)[0]?.toLowerCase() !==
      digest
  )
    throw Error("安装包、校验文件和发布清单不一致");
  if (release.prerelease !== (metadata.channel === "test"))
    throw Error("GitHub 发布标记与更新通道不一致");
  return {
    release,
    files,
    manifest: {
      version,
      channel: metadata.channel,
      size: files[0].content.length,
      sha256: digest,
      notes: release.body || "",
      publishedAt: release.published_at,
    },
  };
}

function canPromote(previous, manifest) {
  if (!previous) return true;
  const order = compareVersions(manifest.version, previous.version);
  if (order < 0) return false;
  if (
    order === 0 &&
    previous.sha256 !== manifest.sha256 &&
    process.env.ALLOW_UPDATE_MANIFEST_REVISION !== "1"
  )
    throw Error("同版不同内容必须由明确的热修复流程同步");
  return true;
}

async function githubManifest(manifest) {
  const path = `.github/updates/${manifest.channel}.json`;
  const content = Buffer.from(
    JSON.stringify(
      {
        ...manifest,
        url: `https://github.com/${githubRepo}/releases/download/v${manifest.version}/Pudding-${manifest.version}-setup.exe`,
      },
      null,
      2,
    ) + "\n",
  );
  if (content.length > 128 * 1024) throw Error("更新清单超过客户端允许的大小");
  const current = await github(
    `/contents/${path}?ref=main`,
    "GET",
    undefined,
    true,
  );
  const previous = current ? Buffer.from(current.content, "base64") : null;
  if (
    !canPromote(
      previous ? JSON.parse(previous.toString("utf8")) : null,
      manifest,
    )
  )
    return;
  if (!previous || !content.equals(previous)) {
    await github(`/contents/${path}`, "PUT", {
      message: `Update ${manifest.channel} release manifest to ${manifest.version}`,
      branch: "main",
      content: content.toString("base64"),
      ...(current ? { sha: current.sha } : {}),
    });
  }
  await verifyPublic(
    `https://raw.githubusercontent.com/${githubRepo}/main/${path}`,
    content,
  );
}

function pushReferences(tag, promote = false) {
  if (promote)
    execFileSync(
      "git",
      [
        "fetch",
        "--no-tags",
        `https://github.com/${githubRepo}.git`,
        "refs/heads/main:refs/remotes/origin/main",
      ],
      {
        env: {
          ...process.env,
          GIT_TERMINAL_PROMPT: "0",
          GCM_INTERACTIVE: "Never",
        },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
  const auth = Buffer.from(`cnb:${cnbToken}`).toString("base64");
  if (process.env.GITHUB_ACTIONS) console.log(`::add-mask::${auth}`);
  execFileSync(
    "git",
    [
      "push",
      `https://cnb.cool/${cnbRepo}.git`,
      ...(promote ? ["refs/remotes/origin/main:refs/heads/main"] : []),
      `refs/tags/${tag}:refs/tags/${tag}`,
    ],
    {
      env: {
        ...process.env,
        GIT_TERMINAL_PROMPT: "0",
        GIT_CONFIG_COUNT: "1",
        GIT_CONFIG_KEY_0: "http.extraHeader",
        GIT_CONFIG_VALUE_0: `Authorization: Basic ${auth}`,
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
}
async function cnbAsset(id, file) {
  let failure;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const upload = await cnb(`/releases/${id}/asset-upload-url`, "POST", {
        asset_name: file.name,
        size: file.content.length,
        overwrite: true,
        ttl: 0,
      });
      const url = new URL(upload.upload_url);
      if (
        url.protocol !== "https:" ||
        !(
          url.hostname === "cnb.cool" ||
          url.hostname.endsWith(".cnb.cool") ||
          url.hostname.endsWith(".myqcloud.com")
        )
      )
        throw Error("CNB 上传地址不属于受信存储");
      await request(url.href, {
        method: "PUT",
        headers: { "Content-Type": "application/octet-stream" },
        body: file.content,
      });
      await cnb(upload.verify_url, "POST");
      return;
    } catch (error) {
      failure = error;
    }
  }
  throw failure;
}
async function mirrorCnb({ release, files, manifest }) {
  pushReferences(release.tag_name);
  let mirrored = await cnb(
    `/releases/tags/${release.tag_name}`,
    "GET",
    undefined,
    true,
  );
  if (!mirrored)
    mirrored = await cnb("/releases", "POST", {
      tag_name: release.tag_name,
      name: release.name || release.tag_name,
      body: release.body || "",
      prerelease: release.prerelease,
      make_latest: "false",
    });
  else
    await cnb(`/releases/${mirrored.id}`, "PATCH", {
      body: release.body || "",
    });
  for (const file of files) {
    await cnbAsset(mirrored.id, file);
    await verifyPublic(
      `https://cnb.cool/${cnbRepo}/-/releases/download/${release.tag_name}/${file.name}`,
      file.content,
    );
  }
  const path = `.github/updates/${manifest.channel}.json`;
  const authoritativeContent = await bytes(
    fresh(`https://raw.githubusercontent.com/${githubRepo}/main/${path}`),
    128 * 1024,
  );
  const authoritative = JSON.parse(authoritativeContent.toString("utf8"));
  if (compareVersions(manifest.version, authoritative.version) < 0) return;
  if (authoritative.sha256 !== manifest.sha256)
    throw Error("当前 GitHub 通道已更新，本轮旧附件不能覆盖 CNB 通道");
  // 先校验版本附件，再同步包含清单的主分支，避免客户端看到未上传完成的安装包。
  pushReferences(release.tag_name, true);
  await verifyPublic(
    `https://cnb.cool/${cnbRepo}/-/git/raw/main/${path}`,
    authoritativeContent,
  );
  if (manifest.channel === "stable")
    await cnb(`/releases/${mirrored.id}`, "PATCH", { make_latest: "true" });
}

// 只清理仅含 latest.json 的通道发布；其它附件一律拒绝删除。
async function retireLegacyFeeds(mirror) {
  for (const channel of ["stable", "test"]) {
    const tag = `channel-${channel}`;
    const legacy = await github(
      `/releases/tags/${tag}`,
      "GET",
      undefined,
      true,
    );
    if (legacy) {
      if (
        legacy.tag_name !== tag ||
        legacy.assets.some((asset) => asset.name !== "latest.json")
      )
        throw Error("旧通道发布包含未知附件，拒绝删除");
      await github(`/releases/${legacy.id}`, "DELETE");
    }
    if (await github(`/git/ref/tags/${tag}`, "GET", undefined, true)) {
      await github(`/git/refs/tags/${tag}`, "DELETE");
    }
    if (mirror) {
      const mirrored = await cnb(
        `/releases/tags/${tag}`,
        "GET",
        undefined,
        true,
      );
      if (mirrored) {
        if (
          mirrored.tag_name !== tag ||
          (mirrored.assets || []).some((asset) => asset.name !== "latest.json")
        )
          throw Error("CNB 旧通道发布包含未知附件，拒绝删除");
        await cnb(`/releases/${mirrored.id}`, "DELETE");
      }
      if (await cnb(`/git/tags/${tag}`, "GET", undefined, true)) {
        await cnb(`/git/tags/${tag}`, "DELETE");
      }
    }
  }
}

async function main() {
  if (!token) throw Error("缺少 GitHub 发布凭据");
  let releases;
  if (process.env.UPDATE_TAG)
    releases = [await github(`/releases/tags/${process.env.UPDATE_TAG}`)];
  else {
    const published = (await github("/releases?per_page=100")).filter(
      (release) => !release.draft && release.tag_name.startsWith("v"),
    );
    releases = [false, true]
      .map(
        (prerelease) =>
          published
            .filter((release) => release.prerelease === prerelease)
            .sort((a, b) =>
              compareVersions(tagVersion(b.tag_name), tagVersion(a.tag_name)),
            )[0],
      )
      .filter(Boolean);
  }
  if (!releases.length) throw Error("没有已发布的 Pudding 软件版本");
  for (const release of releases) {
    const verified = await releaseFiles(release);
    await githubManifest(verified.manifest);
    if (process.argv.includes("--mirror")) {
      if (!cnbToken) throw Error("缺少当前 CNB 仓库的发布凭据");
      await mirrorCnb(verified);
    }
    console.log(
      JSON.stringify({
        version: verified.manifest.version,
        channel: verified.manifest.channel,
        githubVerified: true,
        cnbVerified: process.argv.includes("--mirror"),
      }),
    );
  }
  await retireLegacyFeeds(process.argv.includes("--mirror"));
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  await main();
