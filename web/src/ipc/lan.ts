export interface LanControlState {
  enabled: boolean;
  address: string | null;
  accessUrl: string | null;
  error: string | null;
}

export const lanIpcUrl = "/lan/ipc";

/** 由桌面服务提供的 HTML 带此标记，和 Vite 的本机预览分开。 */
export function isLanPage() {
  return document.documentElement.hasAttribute("data-pudding-lan");
}
