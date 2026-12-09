/** 局域网 HTTP 页面没有异步剪贴板，使用浏览器允许的用户触发复制。 */
export async function copyText(value: string) {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(value);
    return;
  }

  const focus = document.activeElement;
  const field = document.createElement("textarea");
  field.value = value;
  field.readOnly = true;
  field.tabIndex = -1;
  field.style.cssText =
    "position:fixed;inset:0 auto auto 0;opacity:0;pointer-events:none;font-size:16px";
  const container = focus?.closest('[role="dialog"]') ?? document.body;
  container.append(field);
  try {
    field.focus({ preventScroll: true });
    field.select();
    field.setSelectionRange(0, value.length);
    if (!document.execCommand("copy")) throw new Error("Clipboard unavailable");
  } finally {
    field.remove();
    if (focus instanceof HTMLElement) focus.focus({ preventScroll: true });
  }
}
