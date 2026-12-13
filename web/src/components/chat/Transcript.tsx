import {
  Children,
  isValidElement,
  memo,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { Components } from "react-markdown";
import { AlertIcon, CheckIcon, CopyIcon, HistoryIcon } from "@pudding/ui/icons";
import { DisclosureChevron } from "@pudding/ui/controls/DisclosureChevron";
import type {
  ContextActivity,
  MessageInfo,
  TaskInfo,
  ToolActivity,
} from "../../ipc/types";
import "./Transcript.css";
import { useT } from "../../i18n";
import type { ProgressEntry } from "../../session";
import { useTimestampFormatter } from "../../timestamps";
import { usePresentedText } from "./usePresentedText";
import { remarkBareLinkBoundary } from "./remarkBareLinkBoundary";
import { prepareCjkStrong, remarkCjkStrong } from "./remarkCjkStrong";
import { useCssPresence } from "@pudding/ui/motion";
import { useMessage } from "@pudding/ui/overlay/Message";
import { copyText } from "../../clipboard";

type Call = NonNullable<MessageInfo["toolCalls"]>[number];
const emptyToolActivities: ReadonlyMap<string, ToolActivity> = new Map();
interface Activity extends Call {
  result?: string;
  displayLabel?: string;
}
type Part =
  | {
      kind: "text";
      text: string;
      visibleText: string;
      hasTools?: boolean;
      revealing?: boolean;
      boundary?: number;
    }
  | { kind: "stream"; text: string; visibleText: string }
  | { kind: "activities"; activities: Activity[] }
  | { kind: "memory"; activities: Activity[] }
  | { kind: "progress"; entry: ProgressEntry }
  | { kind: "context"; activity: ContextActivity };
export interface Turn {
  key: string;
  role: "user" | "assistant";
  parts: Part[];
  runId?: string;
  /** 轮次首条消息的时刻，只在开轮时写入。 */
  createdAt?: string;
  /** 轮次内最新一条消息的时刻，随消息推进。 */
  lastAt?: string;
}

/** 工具在界面上显示的名字。 */
type ToolLabels = Record<string, string>;

function isVisibleTool(name: string) {
  return name !== "plan.update" && name !== "user.ask";
}

/** 参数里最能说明「动了哪个对象」的那个值，按顺序取第一个有内容的。 */
const subjectKeys = [
  "path",
  "url",
  "query",
  "pattern",
  "command",
  "name",
  "groupName",
  "folderName",
  "id",
];

function subjectOf(args: unknown) {
  const pick = (record: Record<string, unknown>) => {
    for (const key of subjectKeys) {
      const value = record[key];
      if (typeof value !== "string" || !value.trim()) continue;
      const text = value.trim().replace(/\s+/g, " ");
      return text.length > 56 ? `${text.slice(0, 55)}…` : text;
    }
    return "";
  };
  if (!args || typeof args !== "object") return "";
  const record = args as Record<string, unknown>;
  // 宿主操作常把作用对象包在 arguments 里，例如 BGI 的脚本组名。
  const nested = record.arguments;
  return (
    pick(record) ||
    (nested && typeof nested === "object"
      ? pick(nested as Record<string, unknown>)
      : "")
  );
}

/** 把消息组装成对话轮次。 */
export function buildTurns(
  messages: MessageInfo[],
  stream: string,
  presentation?: Pick<
    ReturnType<typeof usePresentedText>,
    "messages" | "stream" | "revealingMessages"
  >,
  streamRunId?: string,
  contextActivities: ContextActivity[] = [],
  progress: ProgressEntry[] = [],
): Turn[] {
  const results = new Map(
    messages
      .filter((message) => message.role === "tool")
      .map((message) => [message.toolCallId, message.content]),
  );
  const turns: Turn[] = [];
  const counts = new Map<string, number>();
  const keyFor = (role: string, owner: string) => {
    const prefix = `${role}:${owner}`;
    const ordinal = counts.get(prefix) ?? 0;
    counts.set(prefix, ordinal + 1);
    return `${prefix}:${ordinal}`;
  };
  for (const [messageIndex, message] of messages.entries()) {
    if (message.role !== "user" && message.role !== "assistant") continue;
    const calls = (message.toolCalls ?? []).filter((call) =>
      isVisibleTool(call.name),
    );
    if (!message.content && !calls.length) continue;
    let turn = turns.at(-1);
    if (
      !turn ||
      turn.role !== message.role ||
      message.role === "user" ||
      (message.runId && turn.runId && turn.runId !== message.runId)
    ) {
      const nextTurn: Turn = {
        role: message.role,
        key: keyFor(message.role, message.runId ?? "history"),
        parts: [],
        ...(message.runId ? { runId: message.runId } : {}),
        ...(message.createdAt ? { createdAt: message.createdAt } : {}),
      };
      turns.push(nextTurn);
      turn = nextTurn;
    }
    if (!turn.runId && message.runId) turn.runId = message.runId;
    if (message.createdAt) turn.lastAt = message.createdAt;
    if (message.content)
      turn.parts.push({
        kind: "text",
        text: message.content,
        visibleText:
          presentation?.messages[messageIndex]?.content ?? message.content,
        hasTools: Boolean(message.toolCalls?.length),
        revealing: presentation?.revealingMessages.has(messageIndex) ?? false,
        ...(message.streamBoundary != null
          ? { boundary: message.streamBoundary }
          : {}),
      });
    for (const call of calls) {
      const memory = call.name.startsWith("memory.");
      let part: Part | undefined = memory
        ? turn.parts.find((part) => part.kind === "memory")
        : undefined;
      if (!part) {
        part = memory
          ? { kind: "memory", activities: [] }
          : { kind: "activities", activities: [] };
        turn.parts.push(part);
      }
      if (part?.kind === "activities" || part?.kind === "memory") {
        part.activities.push({
          ...call,
          ...(results.has(call.id) ? { result: results.get(call.id)! } : {}),
        });
      }
    }
  }
  // 同一运行可因追加输入拆成多段。按序合并时间线，每个事件只插入一次。
  const calls = new Map<string, number>();
  const timelines = new Map<string, Array<{ sequence: number; part: Part }>>();
  const record = (runId: string, sequence: number, part: Part) => {
    const timeline = timelines.get(runId) ?? [];
    timeline.push({ sequence, part });
    timelines.set(runId, timeline);
  };
  for (const activity of contextActivities)
    record(activity.runId, activity.id, { kind: "context", activity });
  for (const entry of progress) {
    if (entry.live) continue;
    if (entry.kind === "toolAnchor") {
      if (entry.callId) calls.set(entry.callId, entry.sequence);
      continue;
    }
    if (entry.callId && entry.kind === "analyzed" && !calls.has(entry.callId))
      calls.set(entry.callId, entry.sequence);
    record(entry.runId, entry.sequence, { kind: "progress", entry });
  }
  const byRun = new Map<string, Turn[]>();
  for (const turn of turns) {
    if (turn.role !== "assistant" || !turn.runId) continue;
    const list = byRun.get(turn.runId) ?? [];
    list.push(turn);
    byRun.set(turn.runId, list);
  }
  for (const [runId, timeline] of timelines) {
    const candidates = byRun.get(runId) ?? [];
    if (!candidates.length) {
      const userIndex = turns.findLastIndex(
        (candidate) => candidate.role === "user" && candidate.runId === runId,
      );
      if (userIndex < 0) continue;
      const placeholder: Turn = {
        key: keyFor("assistant", runId),
        role: "assistant",
        runId,
        parts: [],
      };
      turns.splice(userIndex + 1, 0, placeholder);
      candidates.push(placeholder);
    }
    timeline.sort((a, b) => a.sequence - b.sequence);
    let index = 0;
    for (const turn of candidates) {
      const parts: Part[] = [];
      for (const part of turn.parts) {
        const boundary =
          part.kind === "text"
            ? part.boundary
            : part.kind === "activities" || part.kind === "memory"
              ? calls.get(part.activities[0]?.id ?? "")
              : undefined;
        while (
          index < timeline.length &&
          timeline[index]!.sequence <= (boundary ?? 0)
        )
          parts.push(timeline[index++]!.part);
        parts.push(part);
      }
      turn.parts = parts;
    }
    // 旧消息或未流式外发的草稿没有正文边界，最终答复仍然放在过程之后。
    const last = candidates.at(-1)!;
    const terminal = last.parts.at(-1);
    const at =
      terminal?.kind === "text" && !terminal.hasTools
        ? last.parts.length - 1
        : last.parts.length;
    last.parts.splice(
      at,
      0,
      ...timeline.slice(index).map((event) => event.part),
    );
  }
  if (stream) {
    let turn = turns.at(-1);
    const owner = streamRunId ?? turn?.runId ?? "history";
    if (
      turn?.role !== "assistant" ||
      (streamRunId && turn.runId !== streamRunId)
    ) {
      turn = {
        key: keyFor("assistant", owner),
        role: "assistant",
        parts: [],
        ...(streamRunId ? { runId: streamRunId } : {}),
      };
      turns.push(turn);
    }
    turn.parts.push({
      kind: "stream",
      text: stream,
      visibleText:
        presentation && stream.startsWith(presentation.stream)
          ? presentation.stream
          : stream,
    });
  }
  return turns;
}

export function turnCopyText(turn: Turn) {
  return turn.parts
    .flatMap((part) =>
      part.kind === "text" || part.kind === "stream" ? [part.text] : [],
    )
    .join("\n\n")
    .trim();
}

/** 补上未闭合的代码围栏。 */
export function stabilizeMarkdown(text: string) {
  const fences = text.match(/^```/gm)?.length ?? 0;
  return fences % 2 === 1 ? `${text}\n\`\`\`` : text;
}

/** 只从通用回执读取可核对的状态，不把任意插件正文当作界面提示。 */
function outcome(
  activity: Activity,
  text: ReturnType<typeof useT>["transcript"],
) {
  if (activity.result === undefined) return undefined;
  try {
    const response = JSON.parse(activity.result);
    const result = response?.value;
    const verdict = result?.verification ?? result?.result?.verification;
    if (
      response?.outcome === "unknown" ||
      result?.termination === "unconfirmed" ||
      verdict?.status === "unknown"
    )
      return text.needsReview;
    if (
      response?.submissionStatus === "notSubmitted" ||
      result?.submissionStatus === "notSubmitted"
    )
      return text.notSubmitted;
    if (
      response?.ok === false ||
      verdict?.status === "failed" ||
      ["failed", "interrupted", "cancelled"].includes(result?.state)
    )
      return text.callFailed;
    if (
      verdict?.scope === "submission" ||
      verdict?.scope === "launch" ||
      (result?.accepted === true && result?.executed === false)
    )
      return text.handedOff;
    if (verdict?.status === "succeeded") return text.verified;
    if (Array.isArray(result)) return text.itemsRead(result.length);
    if (Array.isArray(result?.items))
      return text.itemsRead(result.items.length);
    if (typeof result?.found === "boolean")
      return result.found ? text.found : text.notFound;
  } catch {
    // 旧插件可以只返回纯文本。
  }
  return undefined;
}

/** 返回内容只留工具给出的部分：失败的错误，或成功时的取值。 */
function toolOutput(result: string, failed: boolean, errorLabel: string) {
  try {
    const parsed = JSON.parse(result) as {
      ok?: boolean;
      error?: unknown;
      value?: unknown;
    };
    if (failed || parsed.ok === false)
      return (
        errorLabel +
        (typeof parsed.error === "string"
          ? // 运行时给工具错误加的统一前缀，在这里和“错误：”重复。
            parsed.error.replace(/^工具错误：/, "")
          : JSON.stringify(parsed.error ?? parsed, null, 2))
      );
    return typeof parsed.value === "string"
      ? parsed.value
      : JSON.stringify(parsed.value ?? parsed, null, 2);
  } catch {
    return result;
  }
}

/** 折叠区的展开状态：收起后保留高度过渡，动画结束再卸载内容。 */
function useDisclosure() {
  const [open, setOpen] = useState(false);
  const motion = useRef<HTMLDivElement>(null);
  const present = useCssPresence(open, motion);
  return { open, setOpen, motion, present };
}

/** 展开内容对齐 Codex：完整的调用签名，加上完整的返回内容。 */
function OperationDetails({
  activity,
  failed,
}: {
  activity: Activity;
  failed: boolean;
}) {
  const t = useT();
  return (
    <div className="operation-detail">
      <p className="operation-invocation">
        <span className="operation-tool">{activity.name}</span>
        {activity.arguments !== undefined && (
          <span className="operation-arguments">
            ({JSON.stringify(activity.arguments)})
          </span>
        )}
      </p>
      {activity.result && (
        <pre className="operation-output">
          {toolOutput(activity.result, failed, t.transcript.operationError)}
        </pre>
      )}
    </div>
  );
}

/** 一次工具调用：一行简要说明；展开后是完整的调用与返回内容。 */
function OperationRow({
  activity,
  labels,
  state,
  active,
  waiting,
}: {
  activity: Activity;
  labels: ToolLabels;
  state: ToolActivity["state"] | undefined;
  active: boolean;
  waiting?: string | undefined;
}) {
  const t = useT();
  const { open, setOpen, motion, present } = useDisclosure();
  const result = outcome(activity, t.transcript);
  const failed = result === t.transcript.callFailed || state === "failed";
  // 等待用户确认或作答的那一步还没开始，不算执行中。
  const running = active && !waiting && state === "running";
  // 执行中的行由“正在…”说明状态；只有等待用户时才另注提示。
  const status =
    result ??
    (failed
      ? t.transcript.callFailed
      : running || activity.result !== undefined || state === "completed"
        ? undefined
        : !active
          ? t.transcript.noToolResult
          : state === "running"
            ? waiting
            : t.transcript.toolPending);
  const name = activity.displayLabel ?? labels[activity.name] ?? activity.name;
  const subject = subjectOf(activity.arguments);
  return (
    <section className="operation" data-expanded={open}>
      <button
        type="button"
        className="operation-row"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {running ? (
          <span className="activity-spinner" aria-hidden="true" />
        ) : (
          <span
            className="operation-marker"
            data-failed={failed}
            aria-hidden="true"
          />
        )}
        <span className="operation-label">
          {running ? t.transcript.toolRunning(name) : name}
        </span>
        {subject && <span className="operation-subject">{subject}</span>}
        {status && <span className="operation-status">{status}</span>}
        <DisclosureChevron
          expanded={open}
          className="process-caret operation-caret"
        />
      </button>
      <div
        className="activity-disclosure-motion"
        ref={motion}
        aria-hidden={!open}
        inert={!open}
      >
        <div className="activity-disclosure-inner">
          {present && <OperationDetails activity={activity} failed={failed} />}
        </div>
      </div>
    </section>
  );
}

/** 运行总用时。task 缺席时退回轮次首尾消息的间隔。 */
function elapsedLabel(
  turn: Turn,
  task: TaskInfo | undefined,
  t: ReturnType<typeof useT>,
): string | undefined {
  const started = new Date(task?.createdAt ?? turn.createdAt ?? "").getTime();
  const finished = new Date(task?.updatedAt ?? turn.lastAt ?? "").getTime();
  if (!Number.isFinite(started) || !Number.isFinite(finished)) return undefined;
  const elapsed = Math.max(0, Math.round((finished - started) / 1000));
  if (elapsed <= 0) return undefined;
  const minutes = Math.floor(elapsed / 60);
  const seconds = elapsed % 60;
  return elapsed < 60
    ? t.transcript.turnElapsedS(elapsed)
    : elapsed >= 3600
      ? t.transcript.turnElapsedHms(
          Math.floor(elapsed / 3600),
          Math.floor(minutes % 60),
          seconds,
        )
      : t.transcript.turnElapsedM(minutes, seconds);
}

/**
 * 过程区。运行中过程直接铺开，状态行跟在最后；结束后折成一行总用时，
 * 最终输出只留回答，展开才看过程。
 */
function ProcessDisclosure({
  label,
  working,
  live,
  entering,
  visible,
  collapsible,
  seconds,
  children,
}: {
  label: string;
  working: boolean;
  /** 所属轮次仍在运行：过程保持铺开。 */
  live: boolean;
  entering: boolean;
  visible: boolean;
  /** 结束且有最终回答：折成一行，由用户展开。 */
  collapsible: boolean;
  seconds?: number | undefined;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [displayed, setDisplayed] = useState(label);
  const displayedAt = useRef(0);
  const shell = useRef<HTMLDivElement>(null);
  const motion = useRef<HTMLDivElement>(null);
  // 快速连续调用只展示最新摘要。终态或等待用户时立即切换。
  useEffect(() => {
    if (label === displayed) return;
    const commit = () => {
      displayedAt.current = performance.now();
      setDisplayed(label);
    };
    const remaining = 1000 - (performance.now() - displayedAt.current);
    if (!working || remaining <= 0) {
      commit();
      return;
    }
    const timer = window.setTimeout(commit, remaining);
    return () => window.clearTimeout(timer);
  }, [displayed, label, working]);
  // 折不起来的过程（没有最终回答）保持铺开。
  const expanded = visible && (live || !collapsible || open);
  const shown = useCssPresence(visible, shell);
  const present = useCssPresence(expanded, motion);
  // 状态行铺开时跟在过程后面；运行结束的收起动画走完前留在原位，不在折起时跳动。
  const wasLive = useRef(false);
  useEffect(() => {
    if (expanded) wasLive.current = live;
  }, [expanded, live]);
  const summaryLast = expanded ? live : present && wasLive.current;
  return (
    <div
      className="process-disclosure"
      data-entering={entering}
      hidden={!shown}
      data-visible={visible}
      aria-hidden={!visible}
      inert={!visible}
    >
      <div className="activity-disclosure-motion" ref={shell}>
        <div className="activity-disclosure-inner">
          <section
            className="process-disclosure-body"
            data-expanded={expanded}
            data-finished={!live}
            data-summary-last={summaryLast}
          >
            <button
              type="button"
              className="process-disclosure-summary"
              aria-expanded={collapsible ? expanded : undefined}
              aria-disabled={!collapsible}
              tabIndex={collapsible && visible ? 0 : -1}
              onClick={collapsible ? () => setOpen(!open) : undefined}
            >
              <span
                className="process-disclosure-label"
                data-working={working}
                role="status"
              >
                {working ? displayed || label : label}
              </span>
              {seconds !== undefined && (
                <time aria-hidden="true">{seconds}s</time>
              )}
              {collapsible && (
                <DisclosureChevron
                  expanded={expanded}
                  className="process-caret"
                />
              )}
            </button>
            <div
              className="activity-disclosure-motion"
              ref={motion}
              aria-hidden={!expanded}
              inert={!expanded}
            >
              <div className="activity-disclosure-inner">
                {present && children}
              </div>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}

function fenceText(children: ReactNode) {
  const code = Children.toArray(children).find((child) =>
    isValidElement(child),
  );
  if (!isValidElement<{ children?: ReactNode; className?: string }>(code)) {
    return { text: "", lang: "" };
  }
  const lang = /language-(\S+)/.exec(code.props.className ?? "")?.[1] ?? "";
  const text = String(code.props.children ?? "").replace(/\n$/, "");
  return { text, lang };
}

function CodeFence({ children }: { children?: ReactNode }) {
  const t = useT();
  const { text, lang } = fenceText(children);
  return (
    <div className="md-fence">
      <div className="md-fence-bar">
        <span className="md-fence-lang">{lang || t.transcript.code}</span>
        <CopyButton text={text} />
      </div>
      <pre>{children}</pre>
    </div>
  );
}

const markdownComponents: Components = {
  pre({ children }) {
    return <CodeFence>{children}</CodeFence>;
  },
  a({ href, children }) {
    const external = Boolean(href && /^https?:/i.test(href));
    return (
      <a
        href={href}
        {...(external ? { target: "_blank", rel: "noreferrer noopener" } : {})}
      >
        {children}
      </a>
    );
  },
};

export const MarkdownText = memo(function MarkdownText({
  text,
  streaming = false,
  userMessage = false,
}: {
  text: string;
  streaming?: boolean;
  userMessage?: boolean;
}) {
  const prepared = prepareCjkStrong(streaming ? stabilizeMarkdown(text) : text);
  return (
    <Markdown
      remarkPlugins={[
        remarkGfm,
        [remarkCjkStrong, prepared.starts],
        ...(userMessage ? [remarkBareLinkBoundary] : []),
      ]}
      components={markdownComponents}
    >
      {prepared.text}
    </Markdown>
  );
});

function CopyButton({ text }: { text: string }) {
  const t = useT();
  const message = useMessage();
  const [copied, setCopied] = useState(false);
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return (
    <button
      type="button"
      className="copy-action"
      aria-label={copied ? t.common.copied : t.common.copy}
      title={copied ? t.common.copied : t.common.copy}
      onClick={(event) => {
        event.stopPropagation();
        void copyText(text).then(
          () => {
            setCopied(true);
            window.clearTimeout(timer.current);
            timer.current = window.setTimeout(() => setCopied(false), 1600);
          },
          () => message.error(t.contextMenu.clipboardFailed),
        );
      }}
    >
      {copied ? (
        <CheckIcon className="copy-action-icon" />
      ) : (
        <CopyIcon className="copy-action-icon" />
      )}
    </button>
  );
}

function renderText(
  part: Extract<Part, { kind: "text" | "stream" }>,
  key: string,
  answer = false,
) {
  const streaming = part.kind === "stream" || Boolean(part.revealing);
  return (
    <div
      key={key}
      data-answer={answer ? "" : undefined}
      className={
        streaming ? "assistant-message is-streaming" : "assistant-message"
      }
    >
      <MarkdownText text={part.visibleText} streaming={streaming} />
    </div>
  );
}

export const Transcript = memo(function Transcript({
  messages,
  stream,
  phase,
  seconds,
  toolLabels,
  tasks = [],
  currentTask,
  running = Boolean(phase),
  waiting,
  contextActivities = [],
  progress = [],
  toolActivities = emptyToolActivities,
}: {
  messages: MessageInfo[];
  stream: string;
  phase?: string | undefined;
  seconds: number;
  toolLabels: ToolLabels;
  tasks?: TaskInfo[];
  currentTask?: TaskInfo | undefined;
  running?: boolean;
  /** 等待用户输入（问答/审批）的提示文案：active turn 不再画执行中 spinner。 */
  waiting?: string | undefined;
  contextActivities?: ContextActivity[];
  progress?: ProgressEntry[] | undefined;
  toolActivities?: ReadonlyMap<string, ToolActivity>;
}) {
  const t = useT();
  const formatTime = useTimestampFormatter();
  const presented = usePresentedText(messages, stream, currentTask?.id);
  // 先用完整消息决定行序，吐字只改变正文的可见内容。
  const turns = buildTurns(
    messages,
    stream,
    presented,
    currentTask?.id,
    contextActivities,
    progress,
  );
  // 首个 delta 到来前就占据同一助手轮次，等待状态不另建一个临时节点。
  const latest = turns.at(-1);
  if (
    running &&
    (latest?.role !== "assistant" ||
      (currentTask && latest.runId !== currentTask.id))
  ) {
    const owner = currentTask?.id ?? latest?.runId ?? "history";
    const prefix = `assistant:${owner}:`;
    const ordinal = turns.filter((turn) => turn.key.startsWith(prefix)).length;
    turns.push({
      key: `${prefix}${ordinal}`,
      role: "assistant",
      parts: [],
      ...(currentTask ? { runId: currentTask.id } : {}),
    });
  }
  // 每个运行只在它的最后一轮收尾处显示一次总用时。
  const isRunLast = turns.map(() => false);
  // 对话首帧已有的过程（包括后台仍在输出的轮次）和正文一起入场。
  const [initialTurns] = useState(() => new Set(turns.map((turn) => turn.key)));
  const seenRuns = new Set<string>();
  const recordedCalls = new Set(
    messages.flatMap((message) =>
      message.role === "assistant" && message.runId === currentTask?.id
        ? (message.toolCalls ?? []).map((call) => call.id)
        : [],
    ),
  );
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    const runId = turns[i]!.runId;
    if (!runId || seenRuns.has(runId)) continue;
    seenRuns.add(runId);
    isRunLast[i] = true;
  }
  return (
    <>
      {turns.map((turn, index) => {
        const task =
          currentTask?.id === turn.runId
            ? currentTask
            : tasks.find((item) => item.id === turn.runId);
        const active =
          turn.role === "assistant" &&
          index === turns.length - 1 &&
          running &&
          (!currentTask || !turn.runId || currentTask.id === turn.runId);
        const terminal = turn.parts.at(-1);
        const answer =
          terminal?.kind === "text" && !terminal.hasTools
            ? terminal
            : undefined;
        const live =
          active || (running && currentTask && currentTask.id === turn.runId)
            ? toolActivities
            : undefined;
        const unrecorded = active
          ? [...toolActivities.values()].filter(
              (call) =>
                isVisibleTool(call.name) &&
                !call.name.startsWith("memory.") &&
                !recordedCalls.has(call.id),
            )
          : [];
        const compacting = turn.parts.some(
          (part) =>
            part.kind === "context" && part.activity.state === "running",
        );
        const modelPhase =
          active && task?.state === "deciding"
            ? progress.findLast(
                (entry) => entry.live && entry.runId === turn.runId,
              )?.kind
            : undefined;
        // 活动阶段来自当前请求。已写入的工具行继续独立展示真实状态。
        const label = compacting
          ? t.context.compacting
          : modelPhase && modelPhase !== "toolAnchor"
            ? t.transcript.phases[modelPhase]
            : stream
              ? t.transcript.responding
              : (phase ?? t.transcript.thinkingRunning);
        const elapsed = isRunLast[index]
          ? elapsedLabel(turn, task, t)
          : undefined;
        // 过程是最终回答之前的全部内容。
        const process = answer ? turn.parts.slice(0, -1) : turn.parts;
        const hasDetails =
          process.some(
            (part) => part.kind !== "text" && part.kind !== "stream",
          ) || unrecorded.length > 0;
        // 结束后只留最终回答：过程折成一行，展开才看。没有最终回答的过程保持铺开。
        const collapsible =
          !active && answer?.kind === "text" && process.length > 0;
        // 运行期间一直报当前阶段与已用时间；等待用户时报在等什么，结束后留一行总用时。
        const paused = active ? waiting : undefined;
        const working = active && !paused;
        const toolCount = process.reduce(
          (sum, part) =>
            part.kind === "activities" || part.kind === "memory"
              ? sum + part.activities.length
              : sum,
          0,
        );
        const processLabel = toolCount
          ? t.transcript.processTools(toolCount)
          : t.transcript.process;
        const activityLabel =
          paused ??
          (working
            ? label
            : elapsed
              ? `${processLabel}  ${elapsed}`
              : processLabel);
        const copy =
          turn.role === "assistant" && answer?.kind === "text"
            ? answer.text
            : turnCopyText(turn);
        const time = formatTime(turn.createdAt);
        // 每次调用各占一行，用工具名和作用对象说明做了什么。
        const renderOperations = (activities: Activity[], key: string) =>
          activities.map((activity) => (
            <OperationRow
              key={`${key}:${activity.id}`}
              activity={activity}
              labels={toolLabels}
              state={live?.get(activity.id)?.state}
              active={Boolean(live)}
              waiting={waiting}
            />
          ));
        const nodes = turn.parts.map((part, at) => {
          // 补入过程或压缩记录时，最终正文不随过程条数变化而重建。
          const key =
            part === answer
              ? "answer"
              : `${part.kind === "stream" ? "text" : part.kind}:${at}`;
          if (part.kind === "text" || part.kind === "stream")
            return renderText(part, key, part === answer);
          if (part.kind === "progress") {
            if (part.entry.kind === "toolAnchor") return null;
            const current =
              active &&
              ((part.entry.kind === "jobWait" &&
                task?.state === "waitingJob") ||
                (part.entry.kind === "resourceWait" &&
                  task?.state === "waitingResource") ||
                (part.entry.kind === "verification" &&
                  task?.state === "verifying"));
            if (current && at === turn.parts.length - 1) return null;
            return (
              <div
                className="progress-activity"
                key={`progress:${part.entry.sequence}`}
              >
                <span className="operation-marker" aria-hidden="true" />
                <span>
                  {part.entry.kind === "analyzed" && part.entry.analysisSeconds
                    ? t.transcript.analyzedFor(part.entry.analysisSeconds)
                    : t.transcript.phases[part.entry.kind]}
                </span>
              </div>
            );
          }
          if (part.kind === "memory")
            return (
              <div key={key} className="memory-activity">
                <HistoryIcon className="activity-icon" />
                <span>{t.transcript.memoryActivity}</span>
              </div>
            );
          // 正在压缩时已有实时状态行，完成后再把记录留在过程列表里。
          if (
            part.kind === "context" &&
            working &&
            part.activity.state === "running"
          )
            return null;
          if (part.kind === "context")
            return (
              <div
                className="context-activity"
                key={"context:" + part.activity.id}
              >
                {part.activity.state === "running" ? (
                  <span className="activity-spinner" aria-hidden="true" />
                ) : part.activity.state === "completed" ? (
                  <CheckIcon className="activity-icon" />
                ) : (
                  <AlertIcon className="activity-icon" />
                )}
                {part.activity.state === "running"
                  ? t.context.compacting
                  : part.activity.state === "completed"
                    ? t.context.compactedShort
                    : t.context.compactionFailed}
              </div>
            );
          return renderOperations(part.activities, key);
        });
        return (
          <article
            key={turn.key}
            className={`message-turn ${turn.role}`}
            data-turn-key={turn.key}
          >
            <div className="message-content">
              {turn.role === "user" ? (
                <div className="user-message">
                  <MarkdownText text={copy} userMessage />
                </div>
              ) : (
                [
                  <ProcessDisclosure
                    key="process"
                    visible={active || collapsible || hasDetails}
                    live={active}
                    entering={active && !initialTurns.has(turn.key)}
                    collapsible={collapsible}
                    working={working}
                    label={activityLabel}
                    seconds={working && seconds > 0 ? seconds : undefined}
                  >
                    {answer ? nodes.slice(0, -1) : nodes}
                    {unrecorded.length > 0 &&
                      renderOperations(unrecorded, "live-tools")}
                  </ProcessDisclosure>,
                  answer ? nodes[nodes.length - 1] : undefined,
                ]
              )}
            </div>
            {turn.role === "assistant" &&
              !active &&
              isRunLast[index] &&
              task?.state === "cancelled" && (
                <div className="turn-outcome-note">
                  {task.error || t.transcript.stopped}
                </div>
              )}
            <div
              className={`message-actions${turn.role === "user" ? " is-user" : ""}`}
              data-hidden={
                active || (answer?.kind === "text" && answer.revealing)
              }
            >
              {time && (
                <time className="message-time" dateTime={turn.createdAt}>
                  {time}
                </time>
              )}
              {copy && <CopyButton text={copy} />}
            </div>
          </article>
        );
      })}
    </>
  );
});
