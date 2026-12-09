export interface LanControlState {
  enabled: boolean;
  address: string | null;
  accessUrl: string | null;
  error: string | null;
}

export const lanIpcUrl = "/lan/ipc";
export const lanSessionEnded = "pudding-lan-session-ended";

/** 由桌面服务提供的 HTML 带此标记，和 Vite 的本机预览分开。 */
export function isLanPage() {
  return document.documentElement.hasAttribute("data-pudding-lan");
}

type Access = "ready" | "link" | "expired" | "offline";

export async function readLanAccess(signal: AbortSignal): Promise<Access> {
  const key = new URLSearchParams(location.hash.slice(1)).get("access");
  try {
    const reply = await fetch(
      "/lan/session",
      key === null
        ? { signal }
        : {
            signal,
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({ key }),
          },
    );
    if (reply.ok) {
      if (key !== null)
        history.replaceState(
          history.state,
          "",
          location.pathname + location.search,
        );
      return "ready";
    }
    if (reply.status === 401) return key === null ? "link" : "expired";
    return "offline";
  } catch {
    return "offline";
  }
}
