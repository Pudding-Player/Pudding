import { createHash } from "node:crypto";
import { request as httpsRequest } from "node:https";
import { cnbRepo, githubRepo, syncMain, syncTag } from "./sync-cnb.mjs";
import { pathToFileURL } from "node:url";
import {
  compareVersions,
  parseVersion,
  validateChannel,
} from "../cloudflare/version.mjs";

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
    signal: options.signal ?? AbortSignal.timeout(180000),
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
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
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
  const response = await request(url, {
    signal: AbortSignal.timeout(maximum >= 8 * 1024 * 1024 ? 1200000 : 180000),
  });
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
  // 下载网关只接受发布清单里的原始路径。
  if (target.hostname === "sleepy-doll-download.restless-nh3.com") return url;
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
  if (release.draft || !release.published_at) throw Error("不能同步未发布版本");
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
      fresh(asset.browser_download_url),
      name.endsWith(".exe") ? 256 * 1024 * 1024 : 128 * 1024,
    );
    if (
      content.length !== asset.size ||
      (asset.digest && asset.digest !== `sha256:${sha(content)}`)
    )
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
    files[1].content.toString("utf8").trim().replace(/\s+/, " ") !==
      `${digest} ${names[0]}`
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

function checkPromotion(previous, manifest) {
  if (!previous) return;
  if (previous.channel !== manifest.channel)
    throw Error("已有索引与目标通道不一致");
  const order = compareVersions(manifest.version, previous.version);
  if (order < 0) throw Error("更新索引已有更高版本，拒绝回退");
  if (
    order === 0 &&
    previous.sha256 !== manifest.sha256 &&
    previous.sha256 !== process.env.PREVIOUS_SHA256
  )
    throw Error("同版不同内容必须由明确的热修复流程同步");
}

function indexBytes(manifest) {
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
  return content;
}

async function githubManifest(manifest, content) {
  const path = `.github/updates/${manifest.channel}.json`;
  const current = await github(
    `/contents/${path}?ref=main`,
    "GET",
    undefined,
    true,
  );
  const previous = current ? Buffer.from(current.content, "base64") : null;
  checkPromotion(
    previous ? JSON.parse(previous.toString("utf8")) : null,
    manifest,
  );
  if (!previous || !content.equals(previous)) {
    await github(`/contents/${path}`, "PUT", {
      message: `Update ${manifest.channel} release manifest to ${manifest.version}`,
      branch: "main",
      content: content.toString("base64"),
      ...(current ? { sha: current.sha } : {}),
    });
  }
  await verifyPublic(githubIndex(manifest.channel), content);
}

// 跨区上传按无进展时长超时，避免把持续发送中的大附件按 3 分钟总时限切断。
function putPluginAsset(url, data, name) {
  return new Promise((resolve, reject) => {
    const upload = httpsRequest(
      url,
      {
        method: "PUT",
        headers: {
          "Content-Length": data.length,
          "Content-Type": "application/octet-stream",
        },
        signal: AbortSignal.timeout(30 * 60 * 1000),
      },
      (response) => {
        response.on("error", reject);
        response.on("end", () => {
          if (response.statusCode >= 200 && response.statusCode < 300)
            resolve();
          else reject(Error("CNB 存储返回 HTTP " + response.statusCode));
        });
        response.resume();
      },
    );
    upload.on("error", reject);
    upload.setTimeout(300000, () =>
      upload.destroy(Error("CNB 传输长时间无响应")),
    );
    // 大缓冲区一次写入时 TLS 层可能长时间没有写完成通知，按背压逐块提交。
    let offset = 0;
    const block = 64 * 1024;
    function writeNext(error) {
      if (error || upload.destroyed) return;
      if (offset === data.length) return upload.end();
      const end = Math.min(offset + block, data.length);
      const part = data.subarray(offset, end);
      offset = end;
      upload.write(part, (err) => {
        if (!err && offset % (128 * block) === 0)
          console.log(name + " 已发送 " + offset + " / " + data.length);
        writeNext(err);
      });
    }
    writeNext();
  });
}

async function cnbAsset(id, file, overwrite = true) {
  let failure;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const upload = await cnb(`/releases/${id}/asset-upload-url`, "POST", {
        asset_name: file.name,
        size: file.content.length,
        overwrite,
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
      if (!overwrite) await putPluginAsset(url, file.content, file.name);
      else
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
async function mirrorCnb({ release, files }) {
  syncTag(release.tag_name, process.env.PREVIOUS_TAG);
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
  else {
    if (
      mirrored.tag_name !== release.tag_name ||
      Boolean(mirrored.prerelease) !== release.prerelease
    )
      throw Error("CNB 已有版本的标签或通道与 GitHub 不一致");
    await cnb(`/releases/${mirrored.id}`, "PATCH", {
      name: release.name || release.tag_name,
      body: release.body || "",
    });
  }
  for (const file of files) {
    await cnbAsset(mirrored.id, file);
    await verifyPublic(cnbAssetUrl(release.tag_name, file.name), file.content);
  }
  return mirrored.id;
}

const githubIndex = (channel) =>
  `https://raw.githubusercontent.com/${githubRepo}/main/.github/updates/${channel}.json`;
const cnbIndex = (channel) =>
  `https://cnb.cool/${cnbRepo}/-/git/raw/main/.github/updates/${channel}.json`;
const cnbAssetUrl = (tag, name) =>
  `https://cnb.cool/${cnbRepo}/-/releases/download/${tag}/${name}`;

async function channelManifest(channel) {
  const response = await request(
    fresh(`https://pudding.restless-nh3.com/api/releases/${channel}`),
    {},
    true,
  );
  if (!response) return null;
  const manifest = await response.json();
  if (manifest.channel !== channel) throw Error("公开更新通道不匹配");
  validateChannel(manifest.version, channel);
  return manifest;
}

// 只同步正式发布流程已经切换的版本。发布失败留下的 Release 不得抢先进入索引。
async function published(channel, explicitTag) {
  const active = await channelManifest(channel);
  if (
    !active ||
    active.url?.endsWith(`/Sleepy-Doll-${active.version}-setup.exe`)
  ) {
    if (explicitTag) throw Error(`${channel} 没有对应的 Pudding 发布`);
    for (const url of [githubIndex(channel), cnbIndex(channel)]) {
      if (await request(fresh(url), {}, true))
        throw Error(`${channel} 更新索引缺少对应的通道发布`);
    }
    console.log(`${channel} 暂无 Pudding 发布，保留历史数据`);
    return null;
  }
  const tag = explicitTag || `v${active.version}`;
  const order = compareVersions(tagVersion(tag), active.version);
  if (order > 0) throw Error("指定标签尚未切换到公开更新通道");
  const release = await github(`/releases/tags/${encodeURIComponent(tag)}`);
  if (release.tag_name !== tag) throw Error("GitHub 版本标签不匹配");
  const item = await releaseFiles(release);
  if (item.manifest.channel !== channel) throw Error("标签与所选通道不匹配");
  if (order < 0) return { ...item, historical: true };
  if (
    item.manifest.sha256 !== active.sha256 ||
    item.manifest.size !== active.size
  )
    throw Error(`${channel} 的 GitHub 附件与已发布通道不一致`);
  const installer = item.files[0];
  if (
    active.url !==
    `https://sleepy-doll-download.restless-nh3.com/releases/${active.version}/${installer.name}`
  )
    throw Error("通道中的公开下载地址与发布版本不匹配");
  await verifyPublic(active.url, installer.content);
  return item;
}

async function main() {
  const verify = process.argv.includes("--verify");
  const mirror = process.argv.includes("--mirror");
  if (mirror === verify) throw Error("必须选择 --verify 或 --mirror");
  if (
    mirror &&
    (!token ||
      !cnbToken ||
      process.env.GITHUB_REPOSITORY !== githubRepo ||
      process.env.GITHUB_ACTIONS !== "true")
  )
    throw Error(
      "发布同步必须在主仓 Actions 中运行，并配置 GitHub 和 CNB 发布凭据",
    );
  let channel = process.env.UPDATE_CHANNEL || "all";
  const tag = process.env.UPDATE_TAG?.trim();
  if (!["all", "stable", "test"].includes(channel)) throw Error("更新通道无效");
  if (tag) {
    tagVersion(tag);
    if (channel === "all") {
      const release = await github(`/releases/tags/${encodeURIComponent(tag)}`);
      channel = release.prerelease ? "test" : "stable";
    }
  }
  if (
    (process.env.PREVIOUS_TAG || process.env.PREVIOUS_SHA256) &&
    (!tag ||
      channel !== "stable" ||
      !/^[0-9a-f]{40}$/.test(process.env.PREVIOUS_TAG) ||
      !/^[0-9a-f]{64}$/.test(process.env.PREVIOUS_SHA256))
  )
    throw Error("同版热修复必须明确原标签和安装包摘要");
  const indexes = new Map();
  let latest;
  for (const selected of channel === "all" ? ["stable", "test"] : [channel]) {
    const item = await published(selected, tag);
    if (!item) continue;
    const { manifest, release, files } = item;
    const content = indexBytes(manifest);
    if (verify) {
      if (!item.historical) {
        await verifyPublic(githubIndex(selected), content);
        await verifyPublic(cnbIndex(selected), content);
      }
      for (const file of files)
        await verifyPublic(
          cnbAssetUrl(release.tag_name, file.name),
          file.content,
        );
    } else {
      const id = await mirrorCnb(item);
      if (!item.historical) {
        if (selected === "stable") latest = id;
        await githubManifest(manifest, content);
      }
    }
    if (!item.historical) indexes.set(selected, content);
    console.log(`${selected} ${manifest.version} SHA-256 ${manifest.sha256}`);
  }
  if (mirror && indexes.size) {
    syncMain(indexes);
    for (const [name, content] of indexes)
      await verifyPublic(cnbIndex(name), content);
    if (latest)
      await cnb(`/releases/${latest}`, "PATCH", { make_latest: "true" });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  await main();

export { bytes, cnb, cnbAsset, github, sha, verifyPublic };
