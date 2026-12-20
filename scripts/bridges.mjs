import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import {
  PLUGIN_MANIFEST_PATH,
  pluginIconPath,
  pluginManifestFile,
} from "./plugin-manifest.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const lockPath = resolve(root, "scripts/bridges.lock.json");
const lock = JSON.parse(readFileSync(lockPath, "utf8"));
const [action = "status", ...options] = process.argv.slice(2);
const locked =
  options.includes("--locked") || process.env.GITHUB_ACTIONS === "true";
const temporary = resolve(
  process.env.PUDDING_BUILD_TMP || resolve(root, "target/tmp"),
);
const env = {
  ...process.env,
  TEMP: temporary,
  TMP: temporary,
  TMPDIR: temporary,
  NODE_DISABLE_COMPILE_CACHE: "1",
  GIT_TERMINAL_PROMPT: "0",
  GCM_INTERACTIVE: "never",
};
const statePath = resolve(root, "target/bridge/bridge-build.json");
const seenIds = new Set();
if (lock.schemaVersion !== 1 || !Array.isArray(lock.bridges))
  throw Error("Invalid bridge lockfile");
// Same rule as the runtime plugin ID, so every entry is one safe path component.
function validId(id) {
  return (
    typeof id === "string" &&
    id.length <= 64 &&
    /^[a-z0-9][a-z0-9_-]*$/.test(id) &&
    !/^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$/.test(id)
  );
}
for (const bridge of lock.bridges) {
  if (!validId(bridge.id) || seenIds.has(bridge.id))
    throw Error(`Invalid or duplicate bridge ID: ${bridge.id}`);
  seenIds.add(bridge.id);
  if (
    bridge.path !== `bridges/${bridge.id}` ||
    typeof bridge.repository !== "string" ||
    !/^https:\/\/github\.com\/Pudding-Player\/Pudding-[A-Za-z0-9-]+-Bridge\.git$/.test(
      bridge.repository,
    )
  )
    throw Error(`Invalid bridge repository mapping: ${bridge.id}`);
  if (
    (bridge.enabled !== undefined && typeof bridge.enabled !== "boolean") ||
    typeof bridge.bundled !== "boolean" ||
    !Array.isArray(bridge.binaries) ||
    !bridge.binaries.length ||
    new Set(bridge.binaries).size !== bridge.binaries.length ||
    bridge.binaries.some(
      (name) =>
        typeof name !== "string" ||
        !/^[A-Za-z0-9_.-]+$/.test(name) ||
        name === "." ||
        name === "..",
    )
  )
    throw Error(`Invalid bridge payload mapping: ${bridge.id}`);
}
// A relative script inside the bridge checkout; "." and ".." never name a segment.
function relativeScript(value) {
  const segments = typeof value === "string" ? value.split("/") : [];
  return (
    segments.length >= 2 &&
    segments.every((segment) => /^[A-Za-z0-9_.-]+$/.test(segment)) &&
    !segments.includes(".") &&
    !segments.includes("..") &&
    !value.startsWith(".git/") &&
    /\.cmd$/.test(value)
  );
}
// The production build entry is declared per bridge. A bridge without one keeps
// the legacy adapter default below.
for (const bridge of lock.bridges) {
  const args = bridge.buildArguments;
  if (
    (bridge.build !== undefined && !relativeScript(bridge.build)) ||
    (args !== undefined &&
      (bridge.build === undefined ||
        !Array.isArray(args) ||
        args.some(
          (token) =>
            typeof token !== "string" || !/^[A-Za-z0-9_.=:/\\-]+$/.test(token),
        )))
  )
    throw Error(`Invalid build mapping: ${bridge.id}`);
}
// The optional provider is described per bridge; nothing here is specific to one game.
for (const bridge of lock.bridges) {
  const provider = bridge.provider;
  if (provider === undefined) continue;
  const segments =
    typeof provider?.build === "string" ? provider.build.split("/") : [];
  const template =
    typeof provider?.template === "string" ? provider.template.split("/") : [];
  if (
    !provider ||
    typeof provider !== "object" ||
    Array.isArray(provider) ||
    Object.keys(provider).some(
      (key) => !["build", "executable", "template"].includes(key),
    ) ||
    segments.length < 2 ||
    segments.some((segment) => !/^[A-Za-z0-9_.-]+$/.test(segment)) ||
    segments.includes(".") ||
    segments.includes("..") ||
    template.length < 2 ||
    template.some((segment) => !/^[A-Za-z0-9_.-]+$/.test(segment)) ||
    template.includes(".") ||
    template.includes("..") ||
    !/\.example\.json$/.test(provider.template) ||
    provider.template.startsWith(".git/") ||
    !/\.cmd$/.test(provider.build) ||
    provider.build.startsWith(".git/") ||
    !/^[A-Za-z0-9_.-]+$/.test(provider.executable ?? "") ||
    !bridge.binaries.includes(provider.executable)
  )
    throw Error(`Invalid provider mapping: ${bridge.id}`);
}
const activeBridges = lock.bridges.filter((bridge) => bridge.enabled !== false);
// A CI secret is passed only through Git's process environment, never persisted in remotes.
const gitEnv = { ...env };
if (gitEnv.PUDDING_BRIDGE_READ_TOKEN) {
  const index = Number(gitEnv.GIT_CONFIG_COUNT || 0);
  gitEnv.GIT_CONFIG_COUNT = String(index + 1);
  gitEnv[`GIT_CONFIG_KEY_${index}`] =
    "http.https://github.com/Pudding-Player/.extraheader";
  gitEnv[`GIT_CONFIG_VALUE_${index}`] =
    `AUTHORIZATION: basic ${Buffer.from(`x-access-token:${gitEnv.PUDDING_BRIDGE_READ_TOKEN}`).toString("base64")}`;
}
delete env.PUDDING_BRIDGE_READ_TOKEN;
delete gitEnv.PUDDING_BRIDGE_READ_TOKEN;

function noLinks(path) {
  let current = resolve(path);
  if (current !== root && !current.startsWith(root + sep))
    throw Error(`Path outside workspace: ${path}`);
  while (current !== root) {
    if (lstatSync(current, { throwIfNoEntry: false })?.isSymbolicLink())
      throw Error(`Redirected bridge path: ${current}`);
    current = dirname(current);
  }
}
function command(binary, args, cwd = root, extra = {}) {
  mkdirSync(temporary, { recursive: true });
  const result = spawnSync(binary, args, {
    cwd,
    env: binary === "git" ? gitEnv : env,
    encoding: "utf8",
    windowsHide: true,
    maxBuffer: 96 * 1024 * 1024,
    ...extra,
  });
  if (result.error) throw result.error;
  if (result.status !== 0)
    throw Error(
      `${binary} failed (${result.status}): ${(result.stderr || result.stdout || "").trim()}`,
    );
  return (result.stdout || "").trim();
}
function git(bridge, ...args) {
  return command("git", args, resolve(root, bridge.path));
}
function plugin(bridge) {
  return resolve(root, bridge.path, "plugins", bridge.id);
}
function output(bridge) {
  return resolve(root, "target/bridge", bridge.id);
}
function providerEntry(bridge) {
  return resolve(root, bridge.path, bridge.provider.build);
}
function buildProvider(bridge) {
  if (process.platform !== "win32")
    throw Error(`Provider builds require Windows: ${bridge.id}`);
  const entry = providerEntry(bridge);
  noLinks(entry);
  if (!lstatSync(entry, { throwIfNoEntry: false })?.isFile())
    throw Error(`Provider build entry is missing: ${bridge.provider.build}`);
  // This entry produces only the provider executable, never the other binaries, so it serves development
  // preparation alone. Production builds run the bridge's own build entry from the lock.
  // The same entry the bridge's production build calls, aimed at the standard target/bridge location.
  command(
    process.env.ComSpec || "cmd.exe",
    ["/d", "/c", bridge.provider.build.replaceAll("/", "\\")],
    resolve(root, bridge.path),
    {
      stdio: "inherit",
      env: {
        ...env,
        PUDDING_BUILD_TMP: temporary,
        PUDDING_BUILD_OUTPUT: output(bridge),
      },
    },
  );
  const path = resolve(output(bridge), bridge.provider.executable);
  noLinks(path);
  if (!lstatSync(path, { throwIfNoEntry: false })?.isFile())
    throw Error(
      `Provider build produced no executable: ${relative(root, path)}`,
    );
}
function inspect(bridge) {
  const path = resolve(root, bridge.path);
  noLinks(path);
  if (!existsSync(resolve(path, ".git"))) return null;
  if (resolve(git(bridge, "rev-parse", "--show-toplevel")) !== path)
    throw Error(`Not an independent checkout: ${bridge.path}`);
  if (git(bridge, "remote", "get-url", "origin") !== bridge.repository)
    throw Error(`Unexpected bridge origin: ${bridge.path}`);
  return {
    revision: git(bridge, "rev-parse", "HEAD"),
    dirty: Boolean(git(bridge, "status", "--porcelain")),
  };
}
function ensure(bridge) {
  if (!/^[a-f0-9]{40}$/.test(bridge.revision))
    throw Error(`Pin a full commit for ${bridge.id} before fetching`);
  const path = resolve(root, bridge.path);
  let state = inspect(bridge);
  if (!state) {
    if (existsSync(path) && readdirSync(path).length)
      throw Error(`Refusing to overwrite existing source: ${bridge.path}`);
    noLinks(path);
    mkdirSync(dirname(path), { recursive: true });
    command("git", [
      "clone",
      "--no-checkout",
      "--filter=blob:none",
      bridge.repository,
      path,
    ]);
    git(bridge, "fetch", "--no-tags", "origin", bridge.revision, "--depth=1");
    git(bridge, "checkout", "--detach", bridge.revision);
    state = inspect(bridge);
  }
  if (locked && state.dirty)
    throw Error(`Uncommitted bridge changes: ${bridge.path}`);
  if (state.revision !== bridge.revision) {
    if (locked || action === "fetch") {
      if (state.dirty)
        throw Error(`Commit local changes before updating ${bridge.id}`);
      git(bridge, "fetch", "--no-tags", "origin", bridge.revision, "--depth=1");
      git(bridge, "checkout", "--detach", bridge.revision);
    } else
      console.error(
        `${bridge.id}: using local ${state.revision}; lockfile pins ${bridge.revision}`,
      );
  }
  return inspect(bridge);
}
function sha(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}
function fingerprint(bridge) {
  const hash = createHash("sha256");
  const files = command(
    "git",
    ["ls-files", "--cached", "--others", "--exclude-standard", "-z"],
    resolve(root, bridge.path),
  )
    .split("\0")
    .filter(Boolean);
  for (const name of [...new Set(files)].sort()) {
    const path = resolve(root, bridge.path, name);
    noLinks(path);
    if (!existsSync(path)) {
      hash.update(`${name}\0deleted\0`);
      continue;
    }
    hash.update(`${name}\0${sha(path)}\0`);
  }
  return hash.digest("hex");
}
function sourceFiles(directory, prefix, icon) {
  noLinks(directory);
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true }).sort(
    (a, b) => a.name.localeCompare(b.name),
  )) {
    const path = resolve(directory, entry.name);
    noLinks(path);
    const name = `${prefix}/${entry.name}`;
    if (path === icon) continue;
    if (entry.isDirectory()) files.push(...sourceFiles(path, name, icon));
    else if (entry.isFile() && /\.(md|json)$/.test(entry.name))
      files.push({ Relative: name, Source: path });
    else throw Error(`Unexpected plugin resource: ${path}`);
  }
  return files;
}
function productFiles() {
  const files = [];
  for (const bridge of activeBridges.filter((b) => b.bundled)) {
    const source = plugin(bridge);
    const manifest = pluginManifestFile(source);
    noLinks(manifest);
    const metadata = JSON.parse(readFileSync(manifest, "utf8"));
    if (metadata.id !== bridge.id)
      throw Error(`Plugin ID mismatch: ${bridge.id}`);
    files.push({
      Relative: `plugins/${bridge.id}/${PLUGIN_MANIFEST_PATH}`,
      Source: manifest,
    });
    const prefix = `plugins/${bridge.id}`;
    // 兼容其他宿主的声明随原插件交付，仍使用同一份清单版本、技能与二进制。
    const bundle = resolve(source, "package.json");
    noLinks(bundle);
    if (lstatSync(bundle, { throwIfNoEntry: false })?.isFile()) {
      const pkg = JSON.parse(readFileSync(bundle, "utf8"));
      if (pkg.dsh?.bundle) {
        const patch = resolve(source, "cordis.patch.yml");
        noLinks(patch);
        if (
          pkg.version !== metadata.version ||
          pkg.dsh.bundle.patch !== "./cordis.patch.yml" ||
          !lstatSync(patch, { throwIfNoEntry: false })?.isFile()
        )
          throw Error(`Invalid DSH bundle: ${bridge.id}`);
        files.push(
          { Relative: `${prefix}/package.json`, Source: bundle },
          { Relative: `${prefix}/cordis.patch.yml`, Source: patch },
        );
        if (pkg.main === "./dsh.mjs") {
          const entry = resolve(source, "dsh.mjs");
          noLinks(entry);
          if (!lstatSync(entry).isFile())
            throw Error(`Invalid DSH entry: ${bridge.id}`);
          files.push({ Relative: `${prefix}/dsh.mjs`, Source: entry });
        }
      }
    }
    // 随包插件同样携带说明和独立版本元数据，使用同一份正式源码。
    for (const name of ["README.md", "version.json"]) {
      const asset = resolve(source, name);
      noLinks(asset);
      if (lstatSync(asset, { throwIfNoEntry: false })?.isFile())
        files.push({ Relative: `${prefix}/${name}`, Source: asset });
    }
    const icon = pluginIconPath(source, metadata);
    if (icon)
      files.push({
        Relative: prefix + "/" + icon,
        Source: resolve(source, icon),
      });
    for (const name of ["skills", "resources"])
      if (existsSync(resolve(source, name)))
        files.push(
          ...sourceFiles(
            resolve(source, name),
            `${prefix}/${name}`,
            icon && resolve(source, icon),
          ),
        );
    // Compiled files always sit in bridge\; only a declared provider executable stands at the plugin root.
    for (const name of bridge.binaries)
      files.push({
        Relative: `${prefix}/${name === bridge.provider?.executable ? "" : "bridge/"}${name}`,
        Source: resolve(output(bridge), name),
      });
    const example = `${prefix}/bridge/bridge.config.example.json`;
    if (bridge.provider) {
      const template = resolve(root, bridge.path, bridge.provider.template);
      noLinks(template);
      if (!lstatSync(template, { throwIfNoEntry: false })?.isFile())
        throw Error(
          `Provider template is missing: ${bridge.provider.template}`,
        );
      files.push({ Relative: example, Source: template });
    } else {
      // An adapter without a provider may ship the example kept with its own plugin.
      const template = resolve(source, "bridge", "bridge.config.example.json");
      noLinks(template);
      if (lstatSync(template, { throwIfNoEntry: false })?.isFile())
        files.push({ Relative: example, Source: template });
    }
  }
  return files;
}
function verify() {
  const state = JSON.parse(readFileSync(statePath, "utf8"));
  if (state.schemaVersion !== 1) throw Error("Invalid bridge build manifest");
  for (const bridge of activeBridges) {
    const current = inspect(bridge);
    const built = state.bridges.find((b) => b.id === bridge.id);
    if (
      !built ||
      !current ||
      built.revision !== current.revision ||
      built.sourceHash !== fingerprint(bridge)
    )
      throw Error(`Bridge source changed after build: ${bridge.id}`);
    if (locked && (current.dirty || current.revision !== bridge.revision))
      throw Error(`Bridge does not match locked source: ${bridge.id}`);
    const paths = new Set(
      bridge.binaries.map((name) =>
        relative(root, resolve(output(bridge), name)).replaceAll("\\", "/"),
      ),
    );
    for (const entry of built.files) {
      if (!paths.delete(entry.path))
        throw Error(`Unexpected bridge output: ${entry.path}`);
      const path = resolve(root, entry.path);
      noLinks(path);
      if (!existsSync(path) || sha(path) !== entry.sha256)
        throw Error(`Bridge binary changed after build: ${entry.path}`);
    }
    if (built.files.length !== bridge.binaries.length)
      throw Error(`Incomplete bridge build: ${bridge.id}`);
  }
}
try {
  if (options.some((option) => option !== "--locked"))
    throw Error("Only --locked is supported");
  if (action === "status") {
    for (const bridge of lock.bridges)
      console.log(
        JSON.stringify({
          id: bridge.id,
          enabled: bridge.enabled !== false,
          path: bridge.path,
          pinned: bridge.revision,
          ...inspect(bridge),
        }),
      );
  } else if (action === "fetch" || action === "ensure") {
    for (const bridge of activeBridges) {
      const state = ensure(bridge);
      console.log(
        `${bridge.id}: ${state.revision}${state.dirty ? " (local changes preserved)" : ""}`,
      );
    }
  } else if (action === "lock") {
    for (const bridge of activeBridges) {
      const state = inspect(bridge);
      if (!state || state.dirty)
        throw Error(`Commit ${bridge.id} before locking it`);
      const remote = command("git", [
        "ls-remote",
        bridge.repository,
        "refs/heads/main",
      ]).split(/\s+/)[0];
      if (remote !== state.revision)
        throw Error(`Push ${bridge.id} main before updating the lockfile`);
      bridge.revision = state.revision;
    }
    writeFileSync(lockPath, JSON.stringify(lock, null, 2) + "\n");
  } else if (action === "prepare") {
    for (const bridge of activeBridges) ensure(bridge);
    // Development only needs the provider, which the standard product list then copies into target/dev/plugins.
    for (const bridge of activeBridges.filter((b) => b.bundled && b.provider))
      buildProvider(bridge);
    // Native files are read from target/bridge/<id>. A fresh checkout without a full bridge build only skips
    // them, so the provider reports what is missing when a connection is requested.
    const files = productFiles()
      .filter((file) => {
        const owner = activeBridges.find((b) =>
          file.Relative.startsWith(`plugins/${b.id}/`),
        );
        const name = file.Relative.slice(`plugins/${owner.id}/`.length);
        if (
          !name.startsWith("bridge/") ||
          /\.(png|jpe?g|ico|icon|webp|avif|gif)$/i.test(name)
        )
          return true;
        return (
          owner.provider &&
          (name.endsWith("/bridge.config.example.json") ||
            owner.binaries.includes(name.slice("bridge/".length)))
        );
      })
      .filter((file) => existsSync(file.Source));
    for (const id of ["windows-scheduler", "web-search"]) {
      const source = resolve(root, "plugins", id);
      const icon = pluginIconPath(
        source,
        JSON.parse(readFileSync(pluginManifestFile(source), "utf8")),
      );
      if (icon)
        files.push({
          Relative: "plugins/" + id + "/" + icon,
          Source: resolve(source, icon),
        });
      files.push(
        {
          Relative: `plugins/${id}/${PLUGIN_MANIFEST_PATH}`,
          Source: resolve(source, PLUGIN_MANIFEST_PATH),
        },
        ...sourceFiles(
          resolve(source, "skills"),
          `plugins/${id}/skills`,
          icon && resolve(source, icon),
        ),
      );
    }
    for (const file of files) {
      const destination = resolve(root, "target/dev", file.Relative);
      noLinks(destination);
      mkdirSync(dirname(destination), { recursive: true });
      if (
        file.Relative.endsWith(`/${PLUGIN_MANIFEST_PATH}`) &&
        !existsSync(destination)
      ) {
        const previous = pluginManifestFile(dirname(dirname(destination)));
        noLinks(previous);
        if (
          previous !== destination &&
          lstatSync(previous, { throwIfNoEntry: false })?.isFile()
        ) {
          renameSync(previous, destination);
        }
      }
      copyFileSync(file.Source, destination);
    }
    console.log("Development plugin resources prepared in target/dev/plugins.");
  } else if (action === "files") console.log(JSON.stringify(productFiles()));
  else if (action === "verify") {
    verify();
    console.log("Bridge sources and compiled payloads verified.");
  } else if (action === "build") {
    if (process.platform !== "win32")
      throw Error("Bridge production builds require Windows");
    for (const bridge of activeBridges) ensure(bridge);
    command(process.execPath, [
      resolve(root, "scripts/generate-adapter-disclosure.mjs"),
      "--check",
    ]);
    const built = [];
    for (const bridge of activeBridges) {
      const source = resolve(root, bridge.path);
      // The lock names the production entry, which builds every file in binaries
      // including an external provider; adapters without one use the legacy default.
      const entry = bridge.build
        ? [bridge.build.replaceAll("/", "\\"), ...(bridge.buildArguments ?? [])]
        : [`plugins\\${bridge.id}\\bridge\\build.cmd`, "--production"];
      console.log(`Building ${bridge.id}...`);
      command(
        process.env.ComSpec || "cmd.exe",
        ["/d", "/c", ...entry],
        source,
        {
          stdio: "inherit",
          env: {
            ...env,
            PUDDING_BUILD_TMP: temporary,
            PUDDING_BUILD_OUTPUT: output(bridge),
          },
        },
      );
      const state = inspect(bridge);
      const files = bridge.binaries.map((name) => {
        const path = resolve(output(bridge), name);
        noLinks(path);
        return {
          path: relative(root, path).replaceAll("\\", "/"),
          sha256: sha(path),
        };
      });
      built.push({
        id: bridge.id,
        ...state,
        sourceHash: fingerprint(bridge),
        files,
      });
    }
    writeFileSync(
      statePath,
      JSON.stringify({ schemaVersion: 1, bridges: built }, null, 2) + "\n",
    );
    verify();
  } else throw Error(`Unknown bridge action: ${action}`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
