/** 只处理展示文案。连接参数、工具标识、返回数据和日志保持原值。 */
export function pluginError(
  reason: unknown,
  fallback = "插件暂时不可用，请稍后重试。",
): string {
  const detail = (
    reason instanceof Error
      ? reason.message
      : typeof reason === "string"
        ? reason
        : ""
  )
    .replace(
      /^(?:(?:工具错误|配置错误|插件调用失败|MCP 工具返回失败|MCP 请求被拒绝)\s*[：:]\s*)+/i,
      "",
    )
    .trim();
  // 老插件可能把异常、内部地址或原始响应当成错误说明。不要直接展示这些内容。
  if (
    !detail ||
    detail.length > 160 ||
    /桥|反射|注入|宿主|\b(?:bridge|injector|reflection|CLR|MCP|IPC|DLL|HTTP|HRESULT)\b|\.dll\b|https?:\/\/|127\.0\.0\.1|\b(?:os error|error sending request)\b|[{}\r\n]/i.test(
      detail,
    )
  ) {
    return fallback;
  }
  return detail;
}

/** 旧版插件返回的功能说明可能沿用开发者术语。 */
export function pluginCopy(text: string | undefined | null): string {
  return (text ?? "")
    .replace(
      /(?:原生)?桥接(?:组件|模式|服务|层)?|原生桥|桥(?:组件|服务|层|接器)/g,
      "插件",
    )
    .replace(/桥已连接/g, "已连接")
    .replace(/桥(?=已|未|返回|支持|提供|的|状态|配置|[ A-Za-z])/g, "插件")
    .replace(/(?:通过|使用)?反射(?:机制)?(获取|查找|查阅|调用|读取)/g, "$1")
    .replace(/反射(?:链|机制)?/g, "插件功能")
    .replace(/注入器/g, "插件")
    .replace(/注入/g, "连接")
    .replace(/宿主/g, "软件")
    .replace(/\b(?:MCP|CLR|DLL|IPC|Bridge|Reflection)\b/gi, "插件")
    .replace(/插件\s*插件/g, "插件");
}
