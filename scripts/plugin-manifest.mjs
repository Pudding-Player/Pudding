import { lstatSync, readFileSync, readdirSync } from "node:fs";
import { extname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const PLUGIN_MANIFEST_PATH = ".pudding-plugin/manifest.json";

export function pluginManifestFile(directory) {
  return resolve(directory, PLUGIN_MANIFEST_PATH);
}

const formats = ["png", "jpg", "jpeg", "ico", "icon", "webp", "avif", "gif"];
const defaults = formats.map((ext) => "icon." + ext);
const imageMatches = (ext, bytes) => {
  const text = (at, size) => bytes.toString("latin1", at, at + size);
  switch (ext) {
    case "png":
      return bytes.subarray(0, 8).toString("hex") === "89504e470d0a1a0a";
    case "jpg":
    case "jpeg":
      return bytes.subarray(0, 3).toString("hex") === "ffd8ff";
    case "ico":
    case "icon":
      return (
        bytes.length >= 22 &&
        bytes.readUInt32LE(0) === 65536 &&
        bytes.readUInt16LE(4) > 0
      );
    case "webp":
      return text(0, 4) === "RIFF" && text(8, 4) === "WEBP";
    case "gif":
      return ["GIF87a", "GIF89a"].includes(text(0, 6));
    case "avif": {
      if (text(4, 4) !== "ftyp") return false;
      const length = bytes.readUInt32BE(0);
      if (length < 16 || length > bytes.length) return false;
      for (let i = 8; i + 4 <= length; i += 4) {
        if (i !== 12 && ["avif", "avis"].includes(text(i, 4))) return true;
      }
      return false;
    }
    default:
      return false;
  }
};

// 同一规则用于内置、独立和连接更新包。只选中一张包内图片。
export function pluginIconPath(directory, manifest) {
  let name = manifest.icon;
  if (name == null) {
    const meta = resolve(directory, ".pudding-plugin");
    if (!lstatSync(meta).isDirectory())
      throw Error("Invalid plugin metadata directory");
    const entries = readdirSync(meta).sort();
    const hit = defaults
      .map((file) => entries.find((item) => item.toLowerCase() === file))
      .find(Boolean);
    if (!hit) return null;
    name = ".pudding-plugin/" + hit;
  }
  if (typeof name !== "string")
    throw Error("Expected a plugin-relative icon path");
  name = name.replace(/^\.\//, "");
  const parts = name.split("/");
  const ext = extname(name).slice(1).toLowerCase();
  if (
    !formats.includes(ext) ||
    parts.some(
      (p) =>
        !p ||
        /[\\:*?"<>|\u0000-\u001f]|[. ]$/.test(p) ||
        /^(?:\.git|node_modules)$/i.test(p),
    )
  ) {
    throw Error("Invalid plugin icon path: " + name);
  }
  let target = directory;
  let stat;
  for (const part of parts) {
    target = resolve(target, part);
    stat = lstatSync(target);
    if (stat.isSymbolicLink())
      throw Error("Plugin icon must not cross links: " + name);
  }
  if (
    !stat.isFile() ||
    stat.size > 1_000_000 ||
    !imageMatches(ext, readFileSync(target))
  ) {
    throw Error("Invalid or oversized plugin icon: " + name);
  }
  return name;
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const directory = resolve(process.argv[2]);
  const manifest = JSON.parse(
    readFileSync(pluginManifestFile(directory), "utf8"),
  );
  const icon = pluginIconPath(directory, manifest);
  if (icon) console.log(encodeURIComponent(icon));
}
