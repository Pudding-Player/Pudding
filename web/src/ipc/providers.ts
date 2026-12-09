/** 技能、工具和快捷任务只认提供方。 */

import type { Bootstrap } from "./types";

/** 已启用、并向界面公开 status 的软件插件；没有这样的插件时没有「连接」入口。 */
export function connectionPlugins(bootstrap: Pick<Bootstrap, "plugins">) {
  return bootstrap.plugins.filter(
    (plugin) =>
      plugin.configuredEnabled !== false && plugin.controls?.includes("status"),
  );
}

export function hostPluginEnabled(bootstrap: Pick<Bootstrap, "plugins">) {
  return connectionPlugins(bootstrap).length > 0;
}

/** 汇总的连接状态：关闭、连接失败或带错误时都不算已连接。 */
export function bridgeConnected(bridge: Bootstrap["bridge"]) {
  return bridge.enabled && bridge.connected && !bridge.error;
}

export function providerOfTool(name: string, source: string) {
  if (source === "core:web" || name.startsWith("web.")) return "web-search";
  if (source.startsWith("plugin:")) {
    const id = source.slice("plugin:".length).split(":")[0];
    return id || undefined;
  }
}
