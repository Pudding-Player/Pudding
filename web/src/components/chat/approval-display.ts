import type { RunApproval } from "../../ipc/types";

export interface ApprovalChange {
  label: string;
  value: string;
}

export interface ApprovalPresentation {
  title: string;
  summary: string;
  changes: ApprovalChange[];
}

/** 值统一限长，超长标明省略；按 unicode 码点截断，避免劈开代理对。 */
const MAX_VALUE_CHARS = 300;
const VALUE_TRUNCATED = "…（已截断）";
/** 非 JSON 文件内容最多展示的行数。 */
const MAX_CONTENT_LINES = 40;
/** JSON 内容最多展开的条目数，超出显式标注省略数量。 */
const MAX_CONTENT_ITEMS = 40;
/** 内容嵌套展开的最大深度，超出显式标注。 */
const MAX_CONTENT_DEPTH = 8;

/** 平台自有参数的中文标签；其余保留完整参数名，不假造中文。 */
const LEAF_LABELS: Record<string, string> = {
  path: "目标文件",
  name: "名称",
  command: "命令",
  backup: "备份",
  recursive: "包含子目录",
  cwd: "运行位置",
};

/** 平台自有方法会在正文列出的参数。 */
const KNOWN_PARAM_KEYS = new Set([
  "path",
  "command",
  "backup",
  "recursive",
  "cwd",
]);

/** 敏感键名：secret/password/token/apiKey/privateKey/单独 key/cookie/authorization 等。
 *  单独 key 用分隔符边界匹配，避免误伤 monkey、keyboard 之类普通词。 */
const SECRET_KEY =
  /secret|password|passwd|token|api_?key|private_?key|authorization|cookie|credential|(^|[^a-z0-9])key([^a-z0-9]|$)/i;

export function limitValue(value: string): string {
  if ([...value].length <= MAX_VALUE_CHARS) return value;
  return [...value].slice(0, MAX_VALUE_CHARS).join("") + VALUE_TRUNCATED;
}

/** 深拷贝式脱敏视图：不改原参数；命中敏感键名的值全部遮住；
 *  content 里能解析成 JSON 的字符串同样按嵌套结构脱敏后再序列化回字符串。 */
export function safeApprovalArguments(args: unknown): unknown {
  return sanitize(args, false, 0);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function sanitize(value: unknown, secret: boolean, depth: number): unknown {
  if (depth > 12) return secret ? "（已隐藏）" : "…（层级过深，省略）";
  if (value === null) return secret ? "（已隐藏）" : null;
  if (Array.isArray(value)) {
    return value.map((item) => sanitize(item, secret, depth + 1));
  }
  if (isRecord(value)) {
    const out: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      const childSecret = secret || SECRET_KEY.test(key);
      if (key === "content" && typeof item === "string") {
        try {
          const parsed: unknown = JSON.parse(item);
          if (isRecord(parsed) || Array.isArray(parsed)) {
            out[key] = JSON.stringify(sanitize(parsed, childSecret, depth + 1));
            continue;
          }
        } catch {
          /* 不是 JSON 文本，按普通字符串处理 */
        }
      }
      out[key] = sanitize(item, childSecret, depth + 1);
    }
    return out;
  }
  if (typeof value === "string") {
    return secret ? "（已隐藏）" : limitValue(value);
  }
  return secret ? "（已隐藏）" : value;
}

/** 审批卡正文三件套：以 request.presentation 的 title/summary/changes 为展示契约，
 *  由发起操作的插件或平台按自己的业务数据生成，前端只负责限长。
 *  未提供（或为空）时：平台自有方法给出对应的真实说明，其余只做通用参数罗列，
 *  不从方法名或参数字段推断业务；binding.description 不进入用户 summary。 */
export function approvalPresentation(
  request: RunApproval["request"],
): ApprovalPresentation {
  const methodId =
    typeof request.methodId === "string" ? request.methodId : undefined;
  const args = request.arguments;
  const presentation = request.presentation;
  return {
    title: presentation?.title?.trim() || fallbackTitle(methodId),
    summary: presentation?.summary?.trim() || describeEffect(methodId),
    changes: presentation?.changes?.length
      ? presentation.changes.map((change) => ({
          label: limitValue(change.label),
          value: limitValue(change.value),
        }))
      : changesFromArguments(args, methodId),
  };
}

/** 平台自有方法的标题；其余不暴露原始方法标识。 */
function fallbackTitle(methodId?: string): string {
  if (methodId === "workspace.write") return "修改文件";
  if (methodId === "workspace.delete") return "删除文件";
  if (methodId === "workspace.shell") return "运行命令";
  return "执行操作";
}

/** 写入类操作的目标只展示 basename，完整 path 留给详情面板的原始 JSON。 */
function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? path;
}

/** 无 presentation 时的说明：平台自有方法写明真实影响，其余不猜测。 */
function describeEffect(methodId: string | undefined): string {
  if (methodId === "workspace.write")
    return "更新所选文件的内容；以下列出将写入的内容，未核对旧值。";
  if (methodId === "workspace.delete") return "删除所列文件或目录。";
  if (methodId === "workspace.shell") return "在所列位置运行以下命令。";
  return "执行以下操作。";
}

/** 只有 write 才有"将更新该文件内容"；其余只列目标文件，不谎称替换。 */
function isWriteMethod(methodId?: string): boolean {
  return methodId === "workspace.write";
}

function changesFromArguments(
  args: unknown,
  methodId?: string,
): ApprovalChange[] {
  if (!isRecord(args)) return [];
  const out: ApprovalChange[] = [];
  if (typeof args.path === "string") {
    // write 正文只放目标 basename，完整路径留在详情原始 JSON；其余保留完整路径。
    const shownPath = isWriteMethod(methodId) ? baseName(args.path) : args.path;
    const note = isWriteMethod(methodId) ? "（将更新该文件内容）" : "";
    out.push({
      label: LEAF_LABELS.path ?? "目标文件",
      value: limitValue(shownPath + note),
    });
  }
  for (const [key, value] of Object.entries(args)) {
    if (key === "path" || key === "content") continue;
    if (!KNOWN_PARAM_KEYS.has(key)) continue;
    const label = LEAF_LABELS[key] ?? key;
    if (SECRET_KEY.test(key)) {
      out.push({ label, value: "（已隐藏）" });
      continue;
    }
    const text = formatValue(value);
    if (text !== null) out.push({ label, value: limitValue(text) });
  }
  const content = args.content;
  if (
    typeof content === "string" ||
    isRecord(content) ||
    Array.isArray(content)
  ) {
    const parsed = parseContent(content);
    if (parsed !== null) {
      out.push(...flattenContent(parsed));
    } else if (typeof content === "string") {
      out.push(...contentLinesChange(content));
    }
  }
  // 未命中平台参数时，把顶层原始参数逐项列出，保证真实参数可见；
  // 疑似代码/长文本（含换行或超长字符串）不进正文，细节留在详情的原始 JSON；
  // 无中文映射的英文原始字段不进普通正文，计数提示而非静默丢弃。
  if (out.length === 0) {
    let omittedUnknown = 0;
    for (const [key, value] of Object.entries(args)) {
      if (SECRET_KEY.test(key)) {
        out.push({ label: LEAF_LABELS[key] ?? key, value: "（已隐藏）" });
        continue;
      }
      const label = LEAF_LABELS[key];
      if (!label && !/[\u4e00-\u9fff]/.test(key)) {
        omittedUnknown += 1;
        continue;
      }
      const text = formatValue(value);
      if (text === null) continue;
      if (looksLikeCode(text)) continue;
      out.push({ label: label ?? key, value: limitValue(text) });
    }
    if (omittedUnknown > 0) {
      out.push({ label: "其它参数", value: `其余 ${omittedUnknown} 项见详情` });
    }
  }
  return out.slice(0, MAX_CONTENT_ITEMS);
}

/** 换行或多段脚本体量的字符串视为代码字段，正文不直接 dump。 */
function looksLikeCode(text: string): boolean {
  return text.includes("\n") || [...text].length > 200;
}

function parseContent(content: unknown): unknown {
  if (typeof content === "string") {
    try {
      const parsed: unknown = JSON.parse(content);
      if (isRecord(parsed) || Array.isArray(parsed)) return parsed;
      return null;
    } catch {
      return null;
    }
  }
  return isRecord(content) || Array.isArray(content) ? content : null;
}

/** JSON content 按叶路径逐项列出"将写入：值"；无旧基线，不做 diff。
 *  条目数/深度超限时显式标注省略数量，不静默丢弃。 */
function flattenContent(value: unknown): ApprovalChange[] {
  const out: ApprovalChange[] = [];
  let omitted = 0;
  const walk = (node: unknown, prefix: string, depth: number) => {
    if (isRecord(node) || Array.isArray(node)) {
      const entries = isRecord(node)
        ? Object.entries(node)
        : node.map((item, index) => [String(index), item] as const);
      if (depth > MAX_CONTENT_DEPTH) {
        omitted += entries.length;
        if (out.length < MAX_CONTENT_ITEMS)
          out.push({
            label: prefix || "内容",
            value: `…（嵌套过深，该层 ${entries.length} 项省略）`,
          });
        return;
      }
      for (const [key, item] of entries) {
        if (out.length >= MAX_CONTENT_ITEMS) {
          omitted += 1;
          continue;
        }
        const path = prefix ? `${prefix}.${key}` : key;
        if (SECRET_KEY.test(key)) {
          out.push({ label: path, value: "将写入：（已隐藏）" });
        } else if (isRecord(item) || Array.isArray(item)) {
          walk(item, path, depth + 1);
        } else {
          out.push({
            label: path,
            value: `将写入：${limitValue(formatScalar(item))}`,
          });
        }
      }
    }
  };
  walk(value, "", 0);
  if (omitted > 0) {
    out.push({ label: "…", value: `其余 ${omitted} 项省略` });
  }
  return out;
}

function contentLinesChange(content: string): ApprovalChange[] {
  const lines = content.split(/\r?\n/);
  const shown = lines.slice(0, MAX_CONTENT_LINES);
  const rest = lines.length - shown.length;
  const value =
    rest > 0
      ? `${shown.join("\n")}\n…（其余 ${rest} 行省略）`
      : shown.join("\n");
  return [{ label: "内容", value: limitValue(value) }];
}

/** 技术参数保持原输入文本，只在 details 层做脱敏/限长。 */
function formatValue(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean")
    return String(value);
  return JSON.stringify(safeApprovalArguments(value));
}

function formatScalar(value: unknown): string {
  if (value === null || value === undefined) return String(value);
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}
