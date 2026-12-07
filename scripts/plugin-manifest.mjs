import { lstatSync } from 'node:fs';
import { resolve } from 'node:path';

export const PLUGIN_MANIFEST_PATH = '.pudding-plugin/manifest.json';

export function pluginManifestFile(directory) {
  const current = resolve(directory, PLUGIN_MANIFEST_PATH);
  if (lstatSync(current, { throwIfNoEntry: false })) return current;
  const legacy = resolve(directory, '.pudding-plugin/plugin.json');
  return lstatSync(legacy, { throwIfNoEntry: false }) ? legacy : current;
}
