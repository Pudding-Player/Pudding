import {
  createHash,
  createPrivateKey,
  createPublicKey,
  sign,
  verify,
} from "node:crypto";
import { spawnSync } from "node:child_process";
import { createReadStream } from "node:fs";
import {
  lstat,
  mkdir,
  open,
  readFile,
  rename,
  writeFile,
} from "node:fs/promises";
import { get } from "node:https";
import { isIP } from "node:net";
import { relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseVersion } from "../cloudflare/version.mjs";
import { pluginIconPath, pluginManifestFile } from "./plugin-manifest.mjs";

const [action, ...args] = process.argv.slice(2);
// Same rule as the runtime plugin ID; no software is named here.
function validAppId(appId) {
  return (
    typeof appId === "string" &&
    appId.length <= 64 &&
    /^[a-z0-9][a-z0-9_-]*$/.test(appId) &&
    !/^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$/.test(appId)
  );
}
const read = async (file) => JSON.parse(await readFile(file, "utf8"));
const sha = async (file) => {
  const hash = createHash("sha256");
  let bytes = 0;
  for await (const buffer of createReadStream(file)) {
    bytes += buffer.length;
    hash.update(buffer);
  }
  return { bytes, sha256: hash.digest("hex") };
};

function command(executable, argv) {
  const result = spawnSync(executable, argv, {
    encoding: "utf8",
    windowsHide: true,
    env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
  });
  if (result.error) throw result.error;
  if (result.status !== 0)
    throw new Error(
      result.stderr || `${executable} exited with ${result.status}`,
    );
  return result.stdout.trim();
}

async function sync([file, ...options]) {
  if (!file || options.some((option) => option !== "--dry-run"))
    throw new Error("sync <registry.json> [--dry-run]");
  const registry = await read(file);
  const seen = new Set();
  for (const {
    appId,
    directory,
    upstream,
    fork,
    branches,
    releaseTagPrefix,
  } of registry) {
    if (!validAppId(appId) || seen.has(appId))
      throw new Error("Invalid software source registry");
    seen.add(appId);
    if (
      resolve(
        command("git", ["-C", directory, "rev-parse", "--show-toplevel"]),
      ) !== resolve(directory)
    ) {
      throw new Error(`${appId}: expected the configured source checkout root`);
    }
    const origin = https(upstream);
    const destination = new URL(https(fork));
    if (
      destination.hostname !== "cnb.cool" ||
      destination.port ||
      destination.search ||
      !destination.pathname.endsWith(".git")
    ) {
      throw new Error(`${appId}: expected a CNB Fork URL`);
    }
    if (
      !Array.isArray(branches) ||
      !branches.length ||
      !releaseTagPrefix ||
      !/^[A-Za-z0-9_.-]+$/.test(releaseTagPrefix)
    ) {
      throw new Error(
        `${appId}: configure tracked branches and a release tag prefix`,
      );
    }
    for (const branch of branches)
      command("git", ["check-ref-format", `refs/heads/${branch}`]);
    const refs = branches.map((branch) => [
      `refs/heads/${branch}`,
      `refs/heads/upstream/${branch}`,
    ]);
    const tags = command("git", [
      "ls-remote",
      "--tags",
      "--refs",
      origin,
      `refs/tags/${releaseTagPrefix}*`,
    ]);
    for (const line of tags.split("\n").filter(Boolean)) {
      const tag = line.trim().split("\t")[1];
      if (!tag?.startsWith(`refs/tags/${releaseTagPrefix}`))
        throw new Error(`${appId}: unexpected upstream tag`);
      refs.push([tag, tag.replace("refs/tags/", "refs/tags/upstream/")]);
    }
    if (options.includes("--dry-run")) {
      console.log(`${appId}: ${refs.length} tracked refs`);
      continue;
    }
    const staged = refs.map(([source, target]) => [
      source,
      `refs/pudding-mirror/${appId}/${target.slice(5)}`,
      target,
    ]);
    command("git", [
      "-C",
      directory,
      "fetch",
      "--no-tags",
      origin,
      ...staged.map(([source, local]) => `+${source}:${local}`),
    ]);
    command("git", [
      "-C",
      directory,
      "push",
      "--atomic",
      destination.href,
      ...staged.map(([, local, target]) => `${local}:${target}`),
    ]);
    console.log(`${appId}: synchronized ${refs.length} refs`);
  }
}

function https(raw) {
  const url = new URL(raw);
  if (url.protocol !== "https:" || url.username || url.password || url.hash)
    throw new Error("Expected a public HTTPS URL");
  return url.href;
}

// pnpm exec node scripts/software-support-release.mjs plugin-source <插件目录> target/.tmp/plugin-source/publish
// 手动发布前仅准备原始源码、摘要与来源记录。调用方负责上传及镜像回读。
const root = fileURLToPath(new URL("../", import.meta.url));
const stageRoot = resolve(root, "target/.tmp/plugin-source");
const ciRoot = resolve(root, "target/release/plugin-source");
const ciWorkspace =
  process.env.GITHUB_ACTIONS === "true" &&
  process.env.GITHUB_WORKSPACE &&
  resolve(process.env.GITHUB_WORKSPACE) === resolve(root);

async function outputDirectory(path) {
  const target = resolve(root, path);
  if (
    ![stageRoot, ...(ciWorkspace ? [ciRoot] : [])].some(
      (base) => target === base || target.startsWith(base + sep),
    )
  )
    throw Error("Use target/.tmp/plugin-source/ for plugin source artifacts");
  let current = root;
  for (const part of relative(root, target).split(sep)) {
    current = resolve(current, part);
    await mkdir(current).catch((error) => {
      if (error.code !== "EEXIST") throw error;
    });
    if (!(await lstat(current)).isDirectory())
      throw Error("Plugin source output cannot cross a link or file");
  }
  return target;
}

function sourceUrl(value, previous, origin) {
  if (
    typeof value !== "string" ||
    !value ||
    value.includes("#") ||
    (!previous && Buffer.byteLength(value) > 2048)
  )
    throw Error("Expected a public HTTPS source URL");
  const url = new URL(value, previous);
  const host = url.hostname.replace(/\.+$/, "");
  if (
    url.protocol !== "https:" ||
    url.username ||
    url.password ||
    !host.includes(".") ||
    host.endsWith(".local") ||
    host.endsWith(".localhost") ||
    isIP(host) ||
    host.startsWith("[")
  )
    throw Error("Expected a public HTTPS source hostname");
  if (origin && url.hostname !== origin) {
    const cdn =
      (origin === "github.com" &&
        url.hostname.endsWith(".githubusercontent.com")) ||
      (origin === "cnb.cool" &&
        (url.hostname.endsWith(".cnb.cool") ||
          url.hostname.endsWith(".myqcloud.com")));
    if (!cdn) throw Error("Unexpected source redirect");
  }
  return url;
}

// node:https preserves the exact response bytes, including gzip headers.
async function sourceResponse(initial) {
  const signal = AbortSignal.timeout(300_000);
  let url = initial;
  for (let hops = 0; ; hops++) {
    const response = await new Promise((accept, reject) => {
      get(
        url,
        {
          signal,
          headers: {
            "Accept-Encoding": "identity",
            "User-Agent": "Pudding-source-release",
          },
        },
        accept,
      ).on("error", reject);
    });
    if (response.statusCode === 200) return response;
    response.destroy();
    if (
      hops === 5 ||
      ![301, 302, 303, 307, 308].includes(response.statusCode) ||
      !response.headers.location
    )
      throw Error("Source request returned HTTP " + response.statusCode);
    url = sourceUrl(response.headers.location, url, initial.hostname);
  }
}

async function downloadSource(out, source, urls) {
  try {
    for (const url of urls) {
      await out.truncate(0);
      try {
        const response = await sourceResponse(url);
        const size = response.headers["content-length"];
        if (size !== undefined && Number(size) !== source.bytes) {
          response.destroy();
          throw Error("Unexpected archive size");
        }
        let bytes = 0;
        const hash = createHash("sha256");
        for await (const chunk of response) {
          if (bytes + chunk.length > source.bytes)
            throw Error("Archive too large");
          hash.update(chunk);
          for (let offset = 0; offset < chunk.length;) {
            const { bytesWritten } = await out.write(
              chunk,
              offset,
              chunk.length - offset,
              bytes,
            );
            if (!bytesWritten) throw Error("Could not write archive");
            bytes += bytesWritten;
            offset += bytesWritten;
          }
        }
        if (bytes !== source.bytes || hash.digest("hex") !== source.sha256)
          throw Error("Source size or SHA-256 mismatch");
        await out.sync();
        console.log("Verified source from " + url.hostname);
        return;
      } catch (error) {
        console.warn(url.hostname + " — " + (error.code || error.message));
      }
    }
    throw Error("No source matched the plugin manifest");
  } finally {
    await out.close();
  }
}

async function pluginSource([directory, dest, ...extra]) {
  if (!directory || !dest || extra.length)
    throw Error("plugin-source <plugin-directory> <output-directory>");
  const {
    id: pluginId,
    version: pluginVersion,
    officialSource: source,
  } = await read(pluginManifestFile(resolve(root, directory)));
  parseVersion(pluginVersion);
  if (
    !validAppId(pluginId) ||
    !source ||
    typeof source.version !== "string" ||
    !source.version.trim() ||
    Buffer.byteLength(source.version) > 128 ||
    /\p{Cc}/u.test(source.version) ||
    typeof source.revision !== "string" ||
    typeof source.sha256 !== "string" ||
    !/^[0-9a-f]{40}$/.test(source.revision) ||
    !/^[0-9a-f]{64}$/.test(source.sha256) ||
    !Number.isSafeInteger(source.bytes) ||
    source.bytes < 1 ||
    source.bytes > 1024 ** 3 ||
    typeof source.publishedAt !== "string" ||
    !/^\d{4}-\d{2}-\d{2}$/.test(source.publishedAt) ||
    Number.isNaN(Date.parse(source.publishedAt)) ||
    new Date(source.publishedAt).toISOString().slice(0, 10) !==
      source.publishedAt ||
    !Array.isArray(source.urls) ||
    !source.urls.length ||
    source.urls.length > 6 ||
    new Set(source.urls).size !== source.urls.length
  )
    throw Error("Invalid plugin source metadata");
  const urls = source.urls.map((url) => sourceUrl(url));
  const folder = await outputDirectory(dest);
  const name = pluginId + "-" + pluginVersion + "-source";
  const asset = name + ".tar.gz";
  const archive = resolve(folder, asset);
  const record = {
    pluginId,
    pluginVersion,
    version: source.version,
    revision: source.revision,
    publishedAt: source.publishedAt,
    sha256: source.sha256,
    bytes: source.bytes,
    asset,
  };
  const sidecars = [
    [archive + ".sha256", source.sha256 + "  " + asset + "\n"],
    [resolve(folder, name + ".json"), JSON.stringify(record, null, 2) + "\n"],
  ];
  const existing = async (path) => {
    const stat = await lstat(path).catch((error) => {
      if (error.code !== "ENOENT") throw error;
    });
    if (stat && !stat.isFile()) throw Error("Expected a regular file: " + path);
    return !!stat;
  };
  for (const [file, content] of sidecars)
    if ((await existing(file)) && (await readFile(file, "utf8")) !== content)
      throw Error("Source metadata conflict: " + file);
  if (await existing(archive)) {
    const local = await sha(archive);
    if (local.bytes !== source.bytes || local.sha256 !== source.sha256)
      throw Error("Source archive conflict: " + archive);
  } else {
    const staging =
      folder === ciRoot || folder.startsWith(ciRoot + sep)
        ? await outputDirectory(stageRoot)
        : folder;
    const partial = resolve(staging, "." + asset + ".part");
    // Only a successful exclusive open gives this run ownership of the staging file.
    const handle = await open(partial, "wx");
    try {
      await downloadSource(handle, source, urls);
      await rename(partial, archive);
    } catch (error) {
      if (await existing(partial)) {
        command(process.platform === "win32" ? "powershell.exe" : "pwsh", [
          "-NoProfile",
          "-ExecutionPolicy",
          "Bypass",
          "-File",
          resolve(root, "scripts/remove-build-output.ps1"),
          "-Path",
          partial,
        ]);
      }
      throw error;
    }
  }
  for (const [file, content] of sidecars)
    if (!(await existing(file))) await writeFile(file, content, { flag: "wx" });
  console.log(JSON.stringify(record));
}

async function packageArtifact([
  recordFile,
  directory,
  archiveFile,
  url,
  output,
]) {
  if (!output)
    throw new Error(
      "pack <release.json> <directory> <archive.tar.gz> <https-url> <entry.json>",
    );
  const release = await read(recordFile);
  if (
    !validAppId(release.appId) ||
    !["source", "connection"].includes(release.kind)
  )
    throw new Error("Invalid release identity");
  const archive = resolve(archiveFile);
  if (release.kind === "source") {
    if (
      !/^[a-f0-9]{40}$/.test(release.sourceRevision) ||
      !release.buildIdentity
    )
      throw new Error("A verified build-to-commit mapping is required");
    command("git", [
      "-C",
      directory,
      "cat-file",
      "-e",
      release.sourceRevision + "^{commit}",
    ]);
    command("git", [
      "-C",
      directory,
      "archive",
      "--format=tar.gz",
      "--output=" + archive,
      release.sourceRevision,
    ]);
  } else {
    const manifest = await read(pluginManifestFile(directory));
    if (
      manifest.id !== release.appId ||
      manifest.version !== release.connectionVersion ||
      !manifest.skills?.length
    )
      throw new Error("Connection manifest does not match the release");
    const required = await packedEntries(directory, !!release.resources);
    const icon = pluginIconPath(directory, manifest);
    if (icon && !required.includes(icon.split("/")[0])) required.push(icon);
    command("tar", [
      "-czf",
      archive,
      "-C",
      directory,
      "--",
      ...required,
      ...(await localEntry(manifest, directory, required)),
    ]);
  }
  const { appId, kind, resources, ...metadata } = release;
  const entry = {
    appId,
    kind,
    release: {
      ...metadata,
      artifact: { url: https(url), ...(await sha(archive)) },
    },
  };
  await writeFile(output, JSON.stringify(entry, null, 2) + "\n");
}

// Every packed item is an ordinary directory directly under the plugin; bridge is optional,
// resources is packed only when declared.
async function packedEntries(directory, resources) {
  const entries = [];
  for (const name of [
    ".pudding-plugin",
    "skills",
    "bridge",
    ...(resources ? ["resources"] : []),
  ]) {
    const stat = await lstat(resolve(directory, name)).catch((error) => {
      if (name === "bridge" && error.code === "ENOENT") return null;
      throw error;
    });
    if (!stat) continue;
    if (!stat.isDirectory())
      throw new Error(`${name} must be an ordinary directory`);
    entries.push(name);
  }
  return entries;
}

// entry.run must be a plain relative path: one leading "./" is allowed; URLs, absolute paths,
// "..", backslashes, empty segments and links are rejected. The target must be a regular file.
// An entry below an already packed item is not listed twice.
async function localEntry(manifest, directory, required) {
  if (manifest.schemaVersion !== 2 || manifest.entry?.run === undefined)
    return [];
  const run = manifest.entry.run;
  const path =
    typeof run === "string" && run.startsWith("./") ? run.slice(2) : run;
  const segments = typeof path === "string" ? path.split("/") : [];
  if (
    !segments.length ||
    segments.some((segment) => !/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(segment))
  )
    throw new Error("entry.run must name a relative file inside the plugin");
  let target = directory;
  let stat;
  for (const segment of segments) {
    target = resolve(target, segment);
    stat = await lstat(target).catch(() => {
      throw new Error(`entry.run file is missing: ${run}`);
    });
    if (stat.isSymbolicLink())
      throw new Error(`entry.run must not cross a link: ${run}`);
  }
  if (!stat.isFile())
    throw new Error(`entry.run is not a regular file: ${run}`);
  return required.includes(segments[0]) ? [] : [segments.join("/")];
}

async function verifyArtifact(artifact) {
  const response = await fetch(https(artifact.url), {
    redirect: "error",
    signal: AbortSignal.timeout(300_000),
  });
  if (!response.ok || !response.body)
    throw new Error("Public artifact read-back failed: " + response.status);
  const hash = createHash("sha256");
  let bytes = 0;
  for await (const buffer of response.body) {
    bytes += buffer.length;
    if (bytes > artifact.bytes)
      throw new Error("Public artifact exceeds declared size");
    hash.update(buffer);
  }
  if (bytes !== artifact.bytes || hash.digest("hex") !== artifact.sha256)
    throw new Error("Public artifact digest mismatch");
}

async function catalog([previousFile, sequenceText, output, ...entryPaths]) {
  const sequence = Number(sequenceText);
  if (
    !output ||
    !entryPaths.length ||
    !Number.isSafeInteger(sequence) ||
    sequence < 1
  )
    throw new Error(
      "catalog <previous-payload.json> <sequence> <signed-output.json> <entry.json...>",
    );
  const pem = process.env.PUDDING_SUPPORT_SIGNING_KEY;
  if (!pem) throw new Error("Missing PUDDING_SUPPORT_SIGNING_KEY");
  const key = createPrivateKey(pem);
  if (key.asymmetricKeyType !== "ed25519")
    throw new Error("Expected an Ed25519 private key");
  let previous = await read(previousFile);
  if (previous.payload && previous.signature) {
    const bytes = Buffer.from(previous.payload, "base64");
    if (
      !verify(
        null,
        bytes,
        createPublicKey(key),
        Buffer.from(previous.signature, "base64"),
      )
    ) {
      throw new Error(
        "Previous catalog signature does not match the release key",
      );
    }
    previous = JSON.parse(bytes);
  } else if (
    previous.sequence !== 0 ||
    Object.keys(previous.apps ?? {}).length
  ) {
    throw new Error("Only an empty initial catalog may be unsigned");
  }
  if (
    previous.schemaVersion !== 1 ||
    !Number.isSafeInteger(previous.sequence) ||
    sequence <= previous.sequence
  )
    throw new Error("Catalog sequence must advance");
  const next = { ...previous, sequence };
  for (const entryPath of entryPaths) {
    const { appId, kind, release } = await read(entryPath);
    if (!validAppId(appId) || !["source", "connection"].includes(kind))
      throw new Error("Invalid release entry");
    await verifyArtifact(release.artifact);
    // A valid ID may still collide with an Object member name, so presence is checked explicitly.
    const app = Object.hasOwn(next.apps, appId)
      ? next.apps[appId]
      : (next.apps[appId] = { sources: [], connections: [] });
    const items = kind === "source" ? app.sources : app.connections;
    const existing = items.find((item) =>
      kind === "source"
        ? item.buildIdentity === release.buildIdentity &&
          item.attachmentRevision === release.attachmentRevision
        : item.connectionVersion === release.connectionVersion &&
          item.platform === release.platform,
    );
    if (existing && JSON.stringify(existing) !== JSON.stringify(release))
      throw new Error("Release already points at different content");
    if (!existing) items.push(release);
  }
  const payload = Buffer.from(JSON.stringify(next));
  await writeFile(
    output,
    JSON.stringify({
      payload: payload.toString("base64"),
      signature: sign(null, payload, key).toString("base64"),
    }) + "\n",
  );
}

if (action === "pack") await packageArtifact(args);
else if (action === "plugin-source") await pluginSource(args);
else if (action === "catalog") await catalog(args);
else if (action === "sync") await sync(args);
else throw new Error("Expected sync, pack, plugin-source or catalog");
