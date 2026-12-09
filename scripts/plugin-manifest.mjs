import { resolve } from "node:path";

export const PLUGIN_MANIFEST_PATH = ".pudding-plugin/manifest.json";

export function pluginManifestFile(directory) {
  return resolve(directory, PLUGIN_MANIFEST_PATH);
}
