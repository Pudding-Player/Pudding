/** 技能、工具和快捷任务只认提供方。 */

import type { Bootstrap } from "./types";

type ConnectionSource = Pick<Bootstrap, "plugins" | "bridge">;

/** 插槽和设置共用同一份软件列表，外部软件可以只报告状态。 */
export function connectionPlugins({ plugins, bridge }: ConnectionSource) {
  const seen = new Set<string>();
  return plugins.filter((plugin) => {
    const id = plugin.manifest.id;
    if (
      plugin.configuredEnabled === false ||
      plugin.status === "disabled" ||
      seen.has(id)
    )
      return false;
    if (
      !plugin.controls?.includes("status") &&
      !Object.hasOwn(bridge.connections ?? {}, id) &&
      !(plugin.softwareSupport && plugin.status === "failed") &&
      !(plugin.host && !bridge.connections)
    )
      return false;
    seen.add(id);
    return true;
  });
}

export function hostPluginEnabled(bootstrap: ConnectionSource) {
  return connectionPlugins(bootstrap).length > 0;
}

/** 只有不提供逐项状态的旧宿主才允许单一软件回退到总开关。 */
export function pluginConnected(
  bridge: Bootstrap["bridge"],
  plugin: Bootstrap["plugins"][number],
  count: number,
) {
  if (!bridge.enabled || bridge.error || plugin.status === "failed")
    return false;
  return bridge.connections
    ? bridge.connections[plugin.manifest.id]?.connected === true
    : count === 1 && bridge.connected;
}

export function providerOfTool(name: string, source: string) {
  if (source === "core:web" || name.startsWith("web.")) return "web-search";
  if (source.startsWith("plugin:")) {
    const id = source.slice("plugin:".length).split(":")[0];
    return id || undefined;
  }
}
