/**
 * 各 IPC 方法的调用端时限（毫秒），取自与桌面端共享的方法策略表。
 * 表外或未写 timeoutMs 的方法用 DEFAULT。开发代理的空闲超时取自这里的最大值。
 */
import methodPolicy from "./method-policy.json" with { type: "json" };

const policy: Readonly<
  Record<
    string,
    {
      readonly lan?: boolean;
      readonly serialConfig?: boolean;
      readonly timeoutMs?: number;
    }
  >
> = methodPolicy;

export const IPC_TIMEOUT_MS: Readonly<Record<string, number>> =
  Object.fromEntries(
    Object.entries(policy).flatMap(([method, rule]) =>
      rule.timeoutMs === undefined ? [] : [[method, rule.timeoutMs]],
    ),
  );

export const DEFAULT_IPC_TIMEOUT_MS = 15_000;

export function ipcTimeoutMs(method: string): number {
  return IPC_TIMEOUT_MS[method] ?? DEFAULT_IPC_TIMEOUT_MS;
}

/** 调用端最长时限；须大于等于表内与默认值。 */
export const MAX_IPC_TIMEOUT_MS = Math.max(
  DEFAULT_IPC_TIMEOUT_MS,
  ...Object.values(IPC_TIMEOUT_MS),
);

/** 开发代理在调用端预算之外额外等待的响应余量。 */
export const IPC_PROXY_RESPONSE_MARGIN_MS = 10_000;
