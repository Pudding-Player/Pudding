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
import { usePresentedText } from "./usePresentedText";
import { prepareCjkStrong, remarkCjkStrong } from "./remarkCjkStrong";
import { useCssPresence } from "@pudding/ui/motion";

type Call = NonNullable<MessageInfo["toolCalls"]>[number];
const emptyToolActivities: ReadonlyMap<string, ToolActivity> = new Map();
interface Activity extends Call {
  result?: string;
  displayLabel?: string;
  displaySubject?: string;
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

/** 参数里最能说明「动了哪个对象」的那个值。 */
const subjectKeys = [
  "path",
  "name",
  "query",
  "command",
  "methodId",
  "folderName",
  "id",
];

function subjectOf(args: unknown) {
  if (!args || typeof args !== "object") return "";
  const record = args as Record<string, unknown>;
  for (const key of subjectKeys) {
    const value = record[key];
    if (typeof value !== "string" || !value.trim()) continue;
    const text = value.trim().replace(/\s+/g, " ");
    return text.length > 56 ? `${text.slice(0, 55)}…` : text;
  }
  return "";
}

/** Use actual BetterGI contract titles; never infer an action from a method ID. */
function bgiActivityLabel(value: string | undefined) {
  return value &&
    value.length <= 80 &&
    !/宿主|注入|反射|程序集|桥接|原生构造器|(?:bgi|cmd)\./.test(value)
    ? value
    : undefined;
}
function bgiActivitySubject(call: Call) {
  if (call.name === "bgi.api.describe") return "";
  if (call.name !== "bgi.api.invoke") return subjectOf(call.arguments);
  const args = call.arguments as Record<string, unknown> | undefined;
  const target = args?.arguments as Record<string, unknown> | undefined;
  if (!target || typeof target !== "object") return "";
  const groups = target.groupNames;
  if (
    Array.isArray(groups) &&
    groups.every((name) => typeof name === "string")
  ) {
    return subjectOf({ name: groups.join("、") });
  }
  return subjectOf({
    name: target.groupName ?? target.scriptGroupName ?? target.name,
    path: target.path ?? target.relativePath,
  });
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
): Turn[] {
  const results = new Map(
    messages
      .filter((message) => message.role === "tool")
      .map((message) => [message.toolCallId, message.content]),
  );
  const bgiLabels = new Map<string, string>();
  for (const message of messages) {
    for (const call of message.toolCalls ?? []) {
      if (call.name !== "bgi.api.describe") continue;
      try {
        const detail = JSON.parse(results.get(call.id) ?? "null");
        const name = bgiActivityLabel(
          detail?.ok === true ? detail.value?.displayName : undefined,
        );
        const method = (call.arguments as Record<string, unknown>)?.methodId;
        if (name && typeof method === "string")
          bgiLabels.set(`${message.runId ?? ""}:${method}`, name);
      } catch {
        /* Missing or incomplete metadata keeps the ordinary tool label. */
      }
    }
  }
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
        const method = (call.arguments as Record<string, unknown>)?.methodId;
        const displayLabel =
          call.name === "bgi.api.invoke" && typeof method === "string"
            ? bgiLabels.get(`${message.runId ?? ""}:${method}`)
            : undefined;
        part.activities.push({
          ...call,
          ...(displayLabel ? { displayLabel } : {}),
          ...(call.name.startsWith("bgi.")
            ? { displaySubject: bgiActivitySubject(call) }
            : {}),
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
    const at =
      nextText >= 0
        ? nextText
        : last?.kind === "text" && !last.hasTools
          ? turn.parts.length - 1
          : turn.parts.length;
    turn.parts.splice(at, 0, { kind: "context", activity });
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

function ActivityDetails({
  activities,
  labels,
  live,
  active,
  waiting,
}: {
  activities: Activity[];
  labels: ToolLabels;
  live: ReadonlyMap<string, ToolActivity> | undefined;
  active: boolean;
  waiting?: string | undefined;
}) {
  const t = useT();
  return (
    <>
      {activities.map((activity) => {
        const state = live?.get(activity.id)?.state;
        const result = outcome(activity);
        const label =
          activity.displayLabel ?? labels[activity.name] ?? activity.name;
        const subject = activity.displaySubject ?? bgiActivitySubject(activity);
        const status =
          result === "failed" || state === "failed"
            ? t.transcript.callFailed
            : result === "done" || state === "completed"
              ? undefined
              : !active
                ? t.transcript.noToolResult
                : state === "running"
                  ? (waiting ?? t.chat.statusRunning)
                  : t.transcript.toolPending;
        return (
          <div className="activity-item" key={activity.id}>
            <p className="activity-item-heading">
              <strong>{label}</strong>
              {subject && <span>{subject}</span>}
              {status && <span>{status}</span>}
            </p>
            {activity.arguments !== undefined && (
              <ActivityDetailDisclosure label={t.transcript.params}>
                {JSON.stringify(activity.arguments, null, 2)}
              </ActivityDetailDisclosure>
            )}
            {activity.result && (
              <ActivityDetailDisclosure label={t.transcript.returnData}>
                {activity.result}
              </ActivityDetailDisclosure>
            )}
          </div>
        );
      })}
    </>
  );
}

function ActivityDetailDisclosure({
  label,
  children,
}: {
  label: string;
  children: string;
}) {
  const [expanded, setExpanded] = useState(false);
  return (
    <section className="activity-subdetails" data-expanded={expanded}>
      <button
        type="button"
        className="activity-subsummary"
        aria-expanded={expanded}
        onClick={() => setExpanded((open) => !open)}
      >
        <DisclosureChevron expanded={expanded} />
        <span>{label}</span>
      </button>
      <div
        className="activity-disclosure-motion"
        aria-hidden={!expanded}
        inert={!expanded}
      >
        <div className="activity-disclosure-inner">
          <pre>{children}</pre>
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

/** 活动的摘要固定在一行。显式展开后，结束运行也继续保留阅读位置。 */
function ProcessDisclosure({
  label,
  children,
  visible,
  working,
  hasDetails,
  finished,
  seconds,
}: {
  label: string;
  children: ReactNode;
  visible: boolean;
  working: boolean;
  hasDetails: boolean;
  finished: boolean;
  seconds?: number | undefined;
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
  const expanded = open && hasDetails && visible;
  const shown = useCssPresence(visible, shell);
  const present = useCssPresence(expanded, motion);
  return (
    <div
      className="process-disclosure"
      hidden={!shown}
      data-expanded={expanded}
      data-visible={visible}
      aria-hidden={!visible}
      inert={!visible}
    >
      <div className="activity-disclosure-motion" ref={shell}>
        <div className="activity-disclosure-inner">
          <section
            className="process-disclosure-body"
            data-expanded={expanded}
            data-finished={finished}
          >
            <button
              type="button"
              className="process-disclosure-summary"
              aria-expanded={hasDetails ? expanded : undefined}
              aria-disabled={!hasDetails}
              tabIndex={hasDetails && visible ? 0 : -1}
              onClick={hasDetails ? () => setOpen(!open) : undefined}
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
              {hasDetails && (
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
                {present && <div className="activity-detail">{children}</div>}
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
}: {
  text: string;
  streaming?: boolean;
}) {
  const prepared = prepareCjkStrong(streaming ? stabilizeMarkdown(text) : text);
  return (
    <Markdown
      remarkPlugins={[remarkGfm, [remarkCjkStrong, prepared.starts]]}
      components={markdownComponents}
    >
      {prepared.text}
    </Markdown>
  );
});

function CopyButton({ text }: { text: string }) {
  const t = useT();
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
        void navigator.clipboard?.writeText(text).then(() => {
          setCopied(true);
          window.clearTimeout(timer.current);
          timer.current = window.setTimeout(() => setCopied(false), 1600);
        });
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

const messageTime = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

function formatMessageTime(value?: string) {
  if (!value) return "";
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? "" : messageTime.format(date);
}

function renderText(
  part: Extract<Part, { kind: "text" | "stream" }>,
  index: number,
  answer = false,
) {
  const streaming = part.kind === "stream" || Boolean(part.revealing);
  return (
    <div
      key={"text:" + index}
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
  toolActivities?: ReadonlyMap<string, ToolActivity>;
}) {
  const t = useT();
  const presented = usePresentedText(messages, stream, currentTask?.id);
  // 先用完整消息决定折叠结构，吐字只改变正文的可见内容。
  const turns = buildTurns(
    messages,
    stream,
    presented,
    currentTask?.id,
    contextActivities,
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
        const text = turn.parts.filter(
          (part) => part.kind === "text" || part.kind === "stream",
        );
        const terminal = turn.parts.at(-1);
        const answer =
          terminal?.kind === "stream" ||
          (terminal?.kind === "text" && !terminal.hasTools)
            ? terminal
            : undefined;
        const process = turn.parts.filter(
          (part) => part.kind !== "text" && part.kind !== "stream",
        );
        const live = active ? toolActivities : undefined;
        const knownCalls = new Map(
          process.flatMap((part) =>
            part.kind === "activities"
              ? part.activities.map((call) => [call.id, call] as const)
              : [],
          ),
        );
        const visibleCalls = [...(live?.values() ?? [])].filter(
          (call) =>
            isVisibleTool(call.name) && !call.name.startsWith("memory."),
        );
        const runningTool = visibleCalls.findLast(
          (call) => call.state === "running",
        );
        const unrecorded = visibleCalls.filter(
          (call) => !knownCalls.has(call.id),
        );
        const compacting = process.some(
          (part) =>
            part.kind === "context" && part.activity.state === "running",
        );
        const knownTool = runningTool && knownCalls.get(runningTool.id);
        const label = runningTool
          ? (knownTool?.displayLabel ??
            toolLabels[runningTool.name] ??
            runningTool.name)
          : compacting
            ? t.context.compacting
            : (phase ?? t.transcript.thinkingRunning);
        const subject =
          runningTool &&
          (knownTool?.displaySubject ?? bgiActivitySubject(runningTool));
        const elapsed = isRunLast[index]
          ? elapsedLabel(turn, task, t)
          : undefined;
        const hasDetails = process.length > 0 || unrecorded.length > 0;
        const working =
          active && !waiting && (!answer || Boolean(runningTool) || compacting);
        const showActivity = hasDetails || (working && !answer);
        const activityLabel = working
          ? subject
            ? label + " " + subject
            : label
          : (!active && elapsed) || t.transcript.process;
        const copy =
          turn.role === "assistant" && answer?.kind === "text"
            ? answer.text
            : turnCopyText(turn);
        const time = formatMessageTime(turn.createdAt);
        return (
          <article
            key={turn.key}
            className={`message-turn ${turn.role}`}
            data-turn-key={turn.key}
          >
            <div className="message-content">
              {turn.role === "user" ? (
                <div className="user-message">
                  <MarkdownText text={copy} />
                </div>
              ) : (
                [
                  ...text
                    .filter((part) => part !== answer)
                    .map((part, at) => renderText(part, at)),
                  <ProcessDisclosure
                    key="activity"
                    visible={showActivity}
                    hasDetails={hasDetails}
                    working={working}
                    finished={!active}
                    label={activityLabel}
                    seconds={working && seconds > 0 ? seconds : undefined}
                  >
                    {process.map((part) =>
                      part.kind === "activities" ? (
                        <ActivityDetails
                          key={part.activities[0]?.id}
                          activities={part.activities}
                          labels={toolLabels}
                          live={live}
                          active={active}
                          waiting={waiting}
                        />
                      ) : part.kind === "memory" ? (
                        <div key="memory" className="memory-activity">
                          <HistoryIcon className="activity-icon" />
                          <span>{t.transcript.memoryActivity}</span>
                        </div>
                      ) : (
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
                      ),
                    )}
                    {unrecorded.length > 0 && (
                      <ActivityDetails
                        key="live-tools"
                        activities={unrecorded}
                        labels={toolLabels}
                        live={live}
                        active={active}
                        waiting={waiting}
                      />
                    )}
                  </ProcessDisclosure>,
                  ...(answer
                    ? [renderText(answer, text.length - 1, true)]
                    : []),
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
