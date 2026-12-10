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
  | {
      /** 模型的思考只报状态与用时；`live` 是正在思考的那一段。 */
      kind: "thinking";
      seconds?: number;
      live?: boolean;
    }
  | { kind: "activities"; activities: Activity[] }
  | { kind: "memory"; activities: Activity[] }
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
  thinking = false,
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
    const thinking = message.reasoning?.seconds ?? 0;
    if (!message.content && !calls.length && !thinking) continue;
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
    // 思考只留一行用时，先于同一次响应的正文和工具调用；不足一秒的不占一行。
    if (thinking) turn.parts.push({ kind: "thinking", seconds: thinking });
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
      let part = memory
        ? turn.parts.find((part) => part.kind === "memory")
        : turn.parts.at(-1);
      if (memory ? part?.kind !== "memory" : part?.kind !== "activities") {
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
  for (const activity of contextActivities) {
    let turn = [...turns]
      .reverse()
      .find(
        (candidate) =>
          candidate.role === "assistant" && candidate.runId === activity.runId,
      );
    if (!turn) {
      const userIndex = turns.findIndex(
        (candidate) =>
          candidate.role === "user" && candidate.runId === activity.runId,
      );
      if (userIndex < 0) continue;
      turn = {
        key: keyFor("assistant", activity.runId),
        role: "assistant",
        runId: activity.runId,
        parts: [],
      };
      turns.splice(userIndex + 1, 0, turn);
    }
    const nextText = turn.parts.findIndex(
      (part) =>
        part.kind === "text" &&
        part.boundary != null &&
        part.boundary >= activity.id,
    );
    const last = turn.parts.at(-1);
    // Legacy messages may not have event boundaries. Keep their final answer outside the process.
    let at =
      nextText >= 0
        ? nextText
        : last?.kind === "text" && !last.hasTools
          ? turn.parts.length - 1
          : turn.parts.length;
    // 压缩发生在下一次模型响应之前，排在它的思考行外面。
    if (
      at > 0 &&
      turn.parts[at]?.kind === "text" &&
      turn.parts[at - 1]?.kind === "thinking"
    )
      at -= 1;
    turn.parts.splice(at, 0, { kind: "context", activity });
  }
  if (stream || thinking) {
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
    // 正文开始输出即表示这一段思考结束；响应完成后由消息里的用时接替。
    if (thinking) turn.parts.push({ kind: "thinking", live: !stream });
    if (stream)
      turn.parts.push({
        kind: "stream",
        text: stream,
        visibleText: presentation?.stream ?? stream,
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

function outcome(activity: Activity) {
  if (activity.result === undefined) return undefined;
  try {
    return JSON.parse(activity.result).ok === false ? "failed" : "done";
  } catch {
    return "done";
  }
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

/** 一次工具调用：一行说明；展开后是完整的调用与返回内容。 */
function OperationRow({
  activity,
  label,
  state,
  active,
  waiting,
}: {
  activity: Activity;
  label: string;
  state: ToolActivity["state"] | undefined;
  active: boolean;
  waiting?: string | undefined;
}) {
  const t = useT();
  const { open, setOpen, motion, present } = useDisclosure();
  const result = outcome(activity);
  const failed = result === "failed" || state === "failed";
  const status = failed
    ? t.transcript.callFailed
    : result === "done" || state === "completed"
      ? undefined
      : !active
        ? t.transcript.noToolResult
        : state === "running"
          ? (waiting ?? t.chat.statusRunning)
          : t.transcript.toolPending;
  const subject = subjectOf(activity.arguments);
  return (
    <section className="operation" data-expanded={open}>
      <button
        type="button"
        className="operation-row"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {state === "running" && active ? (
          <span className="activity-spinner" aria-hidden="true" />
        ) : (
          <span
            className="operation-marker"
            data-failed={failed}
            aria-hidden="true"
          />
        )}
        <span className="operation-label">{label}</span>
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

/** 模型的思考只报状态与用时，不展示推理内容。 */
function ThinkingRow({
  seconds,
  live,
}: {
  seconds?: number | undefined;
  live?: boolean | undefined;
}) {
  const t = useT();
  return (
    <div className="process-row thinking-row" data-live={live}>
      <div className="process-disclosure-summary process-status">
        <span
          className="process-disclosure-label thinking-title"
          data-working={live}
        >
          {live ? t.transcript.thinkingRunning : t.transcript.thinking}
        </span>
        {!live && seconds !== undefined && (
          <span className="thinking-seconds">
            {t.transcript.thinkingSeconds(seconds)}
          </span>
        )}
      </div>
    </div>
  );
}

/** 一次响应里的工具调用：摘要一行，展开后每个调用各占一行。 */
function ToolGroup({
  activities,
  labels,
  live,
  active,
  waiting,
  label,
  working,
}: {
  activities: Activity[];
  labels: ToolLabels;
  live: ReadonlyMap<string, ToolActivity> | undefined;
  active: boolean;
  waiting?: string | undefined;
  label: string;
  working: boolean;
}) {
  const { open, setOpen, motion, present } = useDisclosure();
  return (
    <section className="process-row tool-group">
      <div className="process-disclosure-body" data-expanded={open}>
        <button
          type="button"
          className="process-disclosure-summary"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          <DisclosureChevron expanded={open} className="process-caret" />
          <span className="process-disclosure-label" data-working={working}>
            {label}
          </span>
        </button>
        <div
          className="activity-disclosure-motion"
          ref={motion}
          aria-hidden={!open}
          inert={!open}
        >
          <div className="activity-disclosure-inner">
            {present && (
              <div className="activity-detail">
                {activities.map((activity) => (
                  <OperationRow
                    key={activity.id}
                    activity={activity}
                    label={
                      activity.displayLabel ??
                      labels[activity.name] ??
                      activity.name
                    }
                    state={live?.get(activity.id)?.state}
                    active={active}
                    waiting={waiting}
                  />
                ))}
              </div>
            )}
          </div>
        </div>
      </div>
    </section>
  );
}

/** 运行状态行：进行中显示当前阶段与已用时间，结束后只留总用时。 */
function TurnStatus({
  label,
  working,
  finished,
  seconds,
  visible,
}: {
  label: string;
  working: boolean;
  finished: boolean;
  seconds?: number | undefined;
  visible: boolean;
}) {
  const [displayed, setDisplayed] = useState(label);
  const displayedAt = useRef(0);
  const shell = useRef<HTMLDivElement>(null);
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
  const shown = useCssPresence(visible, shell);
  return (
    <div
      className="process-disclosure"
      hidden={!shown}
      data-visible={visible}
      aria-hidden={!visible}
      inert={!visible}
    >
      <div className="activity-disclosure-motion" ref={shell}>
        <div className="activity-disclosure-inner">
          <div className="process-disclosure-body" data-finished={finished}>
            <div className="process-disclosure-summary process-status">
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
            </div>
          </div>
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
  thinking = false,
  phase,
  seconds,
  toolLabels,
  tasks = [],
  currentTask,
  running = Boolean(phase),
  waiting,
  contextActivities = [],
  toolActivities = emptyToolActivities,
}: {
  messages: MessageInfo[];
  stream: string;
  /** 当前运行的模型正在思考；响应结束后由消息里的思考用时接替。 */
  thinking?: boolean | undefined;
  phase?: string | undefined;
  seconds: number;
  toolLabels: ToolLabels;
  tasks?: TaskInfo[];
  currentTask?: TaskInfo | undefined;
  running?: boolean;
  /** 等待用户输入（问答/审批）的提示文案：active turn 不再画执行中 spinner。 */
  waiting?: string | undefined;
  contextActivities?: ContextActivity[];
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
    running && thinking,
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
  const seenRuns = new Set<string>();
  for (let i = turns.length - 1; i >= 0; i--) {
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
          terminal?.kind === "stream" ||
          (terminal?.kind === "text" && !terminal.hasTools)
            ? terminal
            : undefined;
        const live = active ? toolActivities : undefined;
        const knownCalls = new Map(
          turn.parts.flatMap((part) =>
            part.kind === "activities"
              ? part.activities.map((call) => [call.id, call] as const)
              : [],
          ),
        );
        const visibleCalls = [...(live?.values() ?? [])].filter(
          (call) =>
            isVisibleTool(call.name) && !call.name.startsWith("memory."),
        );
        const unrecorded = visibleCalls.filter(
          (call) => !knownCalls.has(call.id),
        );
        const compacting = turn.parts.some(
          (part) =>
            part.kind === "context" && part.activity.state === "running",
        );
        const waitingForResource = active && task?.state === "waitingResource";
        // 正在执行的工具由它所在的行说明，这里只报运行阶段；正文输出中报“正在回复”。
        const label =
          waitingForResource && phase
            ? phase
            : compacting
              ? t.context.compacting
              : stream
                ? t.transcript.responding
                : (phase ?? t.transcript.thinkingRunning);
        const elapsed = isRunLast[index]
          ? elapsedLabel(turn, task, t)
          : undefined;
        const hasDetails =
          turn.parts.some(
            (part) => part.kind !== "text" && part.kind !== "stream",
          ) || unrecorded.length > 0;
        // 运行期间一直报当前阶段与已用时间；结束后有过程才留一行总用时。
        const working = active && !waiting;
        const activityLabel = working
          ? label
          : (elapsed ?? t.transcript.process);
        const copy =
          turn.role === "assistant" && answer?.kind === "text"
            ? answer.text
            : turnCopyText(turn);
        const time = formatTime(turn.createdAt);
        // trailing：这一组位于轮次末尾，调用已记录但可能还没全部结束。
        const renderTools = (
          activities: Activity[],
          key: string,
          trailing: boolean,
        ) => {
          const settled = (activity: Activity) =>
            outcome(activity) !== undefined ||
            ["completed", "failed"].includes(
              live?.get(activity.id)?.state ?? "",
            );
          const nameOf = (activity: Activity) =>
            activity.displayLabel ?? toolLabels[activity.name] ?? activity.name;
          // 等待用户确认或作答时，尚未结束的那一步只报名称，不算执行中。
          const running = waiting
            ? undefined
            : activities.findLast(
                (activity) => live?.get(activity.id)?.state === "running",
              );
          const held = waiting
            ? activities.find((activity) => !settled(activity))
            : undefined;
          const pending =
            active &&
            trailing &&
            !running &&
            !waiting &&
            activities.some((activity) => !settled(activity));
          const summary = running
            ? [
                t.transcript.toolRunning(nameOf(running)),
                subjectOf(running.arguments),
              ]
                .filter(Boolean)
                .join(" ")
            : held
              ? [nameOf(held), subjectOf(held.arguments)]
                  .filter(Boolean)
                  .join(" ")
              : pending
                ? t.transcript.stepsRunning(activities.length)
                : t.transcript.stepsDone(activities.length);
          return (
            <ToolGroup
              key={key}
              activities={activities}
              labels={toolLabels}
              live={live}
              active={active}
              waiting={waiting}
              label={summary}
              working={Boolean(running) || pending}
            />
          );
        };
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
                  ...turn.parts.map((part, at) => {
                    // 流式正文落盘后由同位置的消息接替，键保持不变以免重新渲染。
                    const key = `${part.kind === "stream" ? "text" : part.kind}:${at}`;
                    if (part.kind === "thinking")
                      return (
                        <ThinkingRow
                          key={key}
                          seconds={part.seconds}
                          live={part.live}
                        />
                      );
                    if (part.kind === "text" || part.kind === "stream")
                      return renderText(part, key, part === answer);
                    if (part.kind === "memory")
                      return (
                        <div key={key} className="memory-activity">
                          <HistoryIcon className="activity-icon" />
                          <span>{t.transcript.memoryActivity}</span>
                        </div>
                      );
                    if (part.kind === "context")
                      return (
                        <div
                          className="context-activity"
                          key={"context:" + part.activity.id}
                        >
                          {part.activity.state === "running" ? (
                            <span
                              className="activity-spinner"
                              aria-hidden="true"
                            />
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
                    return renderTools(
                      part.activities,
                      key,
                      at === turn.parts.length - 1,
                    );
                  }),
                  unrecorded.length > 0 &&
                    renderTools(unrecorded, "live-tools", true),
                  <TurnStatus
                    key="status"
                    label={activityLabel}
                    working={working}
                    finished={!active}
                    seconds={working && seconds > 0 ? seconds : undefined}
                    visible={working || (!active && hasDetails)}
                  />,
                ]
              )}
            </div>
            {turn.role === "assistant" &&
              !active &&
              isRunLast[index] &&
              task?.state === "cancelled" && (
                <div className="turn-outcome-note">{t.transcript.stopped}</div>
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
