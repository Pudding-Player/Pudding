import { useEffect, useSyncExternalStore } from "react";
import { api } from "../ipc/api";
import { latestContextUsage, type ContextUsage } from "./context-usage";
import type {
  ContextActivity,
  ExecutionReview,
  ShortcutProposal,
  MessageInfo,
  QuestionRequestInfo,
  RunApproval,
  RunEvent,
  TaskInfo,
  ToolActivity,
} from "../ipc/types";

/** 把任意抛出物变成给人看的一句话。 */
export function readError(reason: unknown): string {
  if (reason instanceof Error) return reason.message;
  return String(reason);
}

/** 运行状态文案，与运行时 `RunState::label` 一一对应。 */
export const taskLabels: Record<string, string> = {
  queued: "排队中",
  preflighting: "正在检查运行条件",
  deciding: "正在处理请求",
  running: "运行中",
  executing: "正在执行",
  awaitingUser: "等待补充信息",
  awaitingApproval: "等待确认操作",
  waitingResource: "等待执行资源",
  waitingJob: "等待工具完成",
  verifying: "正在核对结果",
  recovering: "正在恢复运行状态",
  cancelling: "正在停止",
  blocked: "暂时无法运行",
  cancelled: "已停止",
  answered: "已回答",
  succeeded: "已完成",
  failed: "执行失败",
  needsReview: "结果待核对",
  partial: "部分完成",
};

/** 仍在推进的运行。`needsReview` 不是「运行中」，但它仍占着互斥锁。 */
export const isRunning = (task?: TaskInfo) =>
  !!task &&
  ![
    "answered",
    "succeeded",
    "failed",
    "cancelled",
    "needsReview",
    "partial",
    "blocked",
  ].includes(task.state);

/** 快捷任务的运行是否在推进：对话（agent 来源）的运行不算，别点亮任务入口。 */
export const isTaskRunActive = (task?: TaskInfo) =>
  isRunning(task) && task?.source?.kind !== "agent";

/** 阶段文案：显示当前在哪一步。 */
export function phaseLabel(task?: TaskInfo): string | undefined {
  if (!isRunning(task) || !task) return undefined;
  switch (task.state) {
    case "queued":
      return "排队中";
    case "preflighting":
      return "正在检查运行条件";
    case "cancelling":
      return "正在停止";
    case "waitingResource":
      return taskLabels.waitingResource;
    case "waitingJob":
      return taskLabels.waitingJob;
    case "verifying":
      return "正在核对结果";
    case "recovering":
      return "正在恢复运行状态";
    case "executing":
      return "正在执行";
    case "awaitingUser":
      return "等待补充信息";
    case "awaitingApproval":
      return "等待确认操作";
    case "running":
      return "正在处理请求";
    default:
      return "等待模型响应";
  }
}
export interface Plan {
  goal: string;
  steps: Array<{ id: string; title: string; tool?: string; outcome?: string }>;
}
const modelPhases = [
  "requesting",
  "receiving",
  "retrying",
  "reasoning",
  "preparingTool",
  "responding",
  "preparingDraft",
  "checking",
] as const;
type ModelPhase = (typeof modelPhases)[number];
const milestones = {
  "attempt.accepted": "accepted",
  "attempt.reconciled": "reconciled",
  "delivery.review.started": "review",
  "goal.completion.checked": "review",
  "delivery.review.resumed": "rechecking",
  "goal.completion.reopened": "rechecking",
  "run.closing.blocked": "rechecking",
  "retrieval.completion.reopened": "continuing",
  "model.fallback": "fallback",
  "output.truncated": "resuming",
  "model.output_budget.adjusted": "resuming",
} as const;
export interface ProgressEntry {
  sequence: number;
  runId: string;
  analysisSeconds?: number;
  kind:
    | ModelPhase
    | (typeof milestones)[keyof typeof milestones]
    | "analyzed"
    | "retried"
    | "toolAnchor"
    | "resourceWait"
    | "jobWait"
    | "verification";
  live?: boolean;
  callId?: string;
}
interface ModelRequest {
  id: string;
  phase?: ProgressEntry;
  reasoningAt?: number;
  reasoningStartMs?: number;
  analysisSeconds?: number;
}
export interface Snapshot {
  contextUsage: ContextUsage | undefined;
  shortcutProposal: ShortcutProposal | undefined;
  messages: MessageInfo[];
  task: TaskInfo | undefined;
  stream: string;
  progress: ProgressEntry[];
  contextActivities: ContextActivity[];
  toolActivities: ReadonlyMap<string, ToolActivity>;
  executionReviews: ExecutionReview[];
  question: string;
  /** 当前 open 的结构化问答请求；旧 question 字符串继续保留给旧消费者。 */
  questionRequests: QuestionRequestInfo[];
  approval: RunApproval | undefined;
  plan: Plan | undefined;
  loading: boolean;
  error: string;
}
const empty: Snapshot = {
  contextUsage: undefined,
  shortcutProposal: undefined,
  messages: [],
  task: undefined,
  stream: "",
  progress: [],
  contextActivities: [],
  toolActivities: new Map(),
  executionReviews: [],
  question: "",
  questionRequests: [],
  approval: undefined,
  plan: undefined,
  loading: false,
  error: "",
};
class Session {
  snapshot: Snapshot = { ...empty, loading: true };
  listeners = new Set<() => void>();
  private cursor = 0;
  private running = false;
  private needsHistory = true;
  private historyLoading = false;
  private disposed = false;
  private runs = new Map<string, TaskInfo>();
  private pendingRuns = new Map<string, TaskInfo>();
  private streams = new Map<
    string,
    Array<{ sequence: number; text: string }>
  >();
  private streamBoundaries = new Map<string, number>();
  private messageEventBoundary = 0;
  private titleUntil = 0;
  private visibleRuns = new Set<string>();
  private progress = new Map<number, ProgressEntry>();
  private progressStates = new Map<string, string>();
  private activeRequests = new Map<string, ModelRequest>();
  private questions = new Map<string, string>();
  /** key = `${runId}:${requestId}`，只存 open 请求。 */
  private questionRequests = new Map<string, QuestionRequestInfo>();
  /** 本会话里已答复（ACK）的请求：旧 question 事件与迟到快照都不得复活它。 */
  private resolvedQuestions = new Set<string>();
  /** 已请求取消的运行：cancel.requested 先于权威 run.changed 到达，
   *  迟到的同 revision awaitingUser 快照不得重开这些运行的题目。 */
  private cancelledRuns = new Set<string>();
  private approvals = new Map<string, RunApproval>();
  private plans = new Map<string, Plan>();
  private shortcutProposals = new Map<string, ShortcutProposal>();
  private contextActivities = new Map<number, ContextActivity>();
  private contextActivityBoundary = 0;
  private toolActivities = new Map<string, Map<string, ToolActivity>>();
  constructor(readonly id: string) {}
  subscribe = (listener: () => void) => {
    if (this.disposed) return () => {};
    this.listeners.add(listener);
    this.start();
    return () => {
      this.listeners.delete(listener);
      if (
        this.disposed &&
        !this.listeners.size &&
        sessions.get(this.id) === this
      )
        sessions.delete(this.id);
    };
  };
  read = () => this.snapshot;
  private publish(patch: Partial<Snapshot>) {
    const task = this.currentTask();
    this.snapshot = {
      ...this.snapshot,
      ...patch,
      progress: [
        ...this.progress.values(),
        ...[...this.activeRequests.values()].flatMap((request) =>
          request.phase ? [request.phase] : [],
        ),
      ],
      toolActivities: new Map(
        task ? this.toolActivities.get(task.id) : undefined,
      ),
      contextUsage: latestContextUsage(this.runs.values(), task),
    };
    this.listeners.forEach((listener) => listener());
  }
  private acceptRun(run: TaskInfo) {
    const previous = this.runs.get(run.id);
    if (previous && (previous.revision ?? 0) > (run.revision ?? 0)) return;
    // A snapshot from before the interrupt must not reopen the old waiting state.
    if (this.cancelledRuns.has(run.id) && isRunning(run))
      run = { ...run, state: "cancelling" };
    // 已合并的历史快照不再逐条通知壳层。同版本下的取消与终态仍按状态合并。
    if (
      run.revision != null &&
      previous &&
      previous.revision === run.revision &&
      previous.state === run.state &&
      previous.error === run.error &&
      previous.result === run.result
    )
      return;
    this.runs.set(run.id, run);
    this.pendingRuns.set(run.id, run);
    // 只有取消语义进 cancelledRuns；blocked/failed 等终态允许后续重试，
    // 重试后重新 awaitingUser 时题目要能再次出现。
    if (run.state === "cancelling" || run.state === "cancelled")
      this.cancelledRuns.add(run.id);
    if (!isRunning(run)) {
      this.toolActivities.delete(run.id);
      this.approvals.delete(run.id);
      this.questions.delete(run.id);
      for (const key of [...this.questionRequests.keys()])
        if (key.startsWith(`${run.id}:`)) this.questionRequests.delete(key);
      for (const activity of this.contextActivities.values())
        if (activity.runId === run.id && activity.state === "running")
          activity.state = "failed";
    }
  }
  /** 已知运行不在等待回答（取消中或已结束）：它的题目不得再被事件/快照恢复。
   *  运行状态未到的按保守放行，实际 question 事件前会有 run.changed(awaitingUser)。 */
  private runAcceptsQuestions(runId: string) {
    if (this.cancelledRuns.has(runId)) return false;
    const run = this.runs.get(runId);
    return !run || run.state === "awaitingUser";
  }
  private acceptRunSnapshot(history: { runs?: TaskInfo[] }) {
    for (const run of history.runs ?? []) this.acceptRun(run);
  }
  private acceptToolActivity(event: RunEvent) {
    const { data, runId, kind } = event;
    if (!isRunning(this.runs.get(runId))) return;
    if (kind === "tool.started") {
      if (typeof data.id !== "string" || typeof data.name !== "string") return;
      const tools = this.toolActivities.get(runId) ?? new Map();
      tools.set(data.id, {
        id: data.id,
        name: data.name,
        arguments: data.arguments,
        state: "running",
      });
      this.toolActivities.set(runId, tools);
    } else if (typeof data.callId === "string") {
      const tools = this.toolActivities.get(runId);
      const call = tools?.get(data.callId);
      if (!call) return;
      const result = data.result as { ok?: boolean } | undefined;
      tools?.set(call.id, {
        ...call,
        state: result?.ok === false ? "failed" : "completed",
      });
    }
  }
  /** 阶段只使用事件类型与请求标识。旧轮次的草稿、推理和工具参数均不作为进展文案。 */
  private acceptProgress({ runId, sequence, kind, data }: RunEvent) {
    const callId = typeof data.callId === "string" ? data.callId : undefined;
    const current = this.activeRequests.get(runId);
    const id = typeof data.requestId === "string" ? data.requestId : "";
    if (kind === "run.changed" || kind === "run.created") {
      const state = String(data.state);
      if (state !== this.progressStates.get(runId)) {
        this.progressStates.set(runId, state);
        const step =
          state === "waitingResource"
            ? "resourceWait"
            : state === "waitingJob"
              ? "jobWait"
              : state === "verifying"
                ? "verification"
                : undefined;
        if (step) this.progress.set(sequence, { sequence, runId, kind: step });
      }
      if (!isRunning(data as unknown as TaskInfo)) {
        this.activeRequests.delete(runId);
        this.streams.delete(runId);
      }
    }
    if (kind === "model.progress" || kind === "assistant.delta") {
      if (current && id && current.id !== id) this.streams.delete(runId);
      const request: ModelRequest = current?.id === id ? current : { id };
      this.activeRequests.set(runId, request);
      if (kind === "model.progress") {
        const phase = modelPhases.find((value) => data.phase === value);
        if (!phase) return;
        request.phase = {
          sequence,
          runId,
          kind:
            phase === "responding" && data.pendingReview
              ? "preparingDraft"
              : phase,
          live: true,
        };
        if (phase === "reasoning") {
          request.reasoningAt ??= sequence;
          if (typeof data.elapsedMs === "number")
            request.reasoningStartMs ??= data.elapsedMs;
        } else if (
          request.reasoningStartMs !== undefined &&
          typeof data.elapsedMs === "number"
        ) {
          request.analysisSeconds ??= Math.max(
            0,
            Math.round((data.elapsedMs - request.reasoningStartMs) / 1000),
          );
        }
        if (phase === "retrying")
          this.progress.set(sequence, { sequence, runId, kind: "retried" });
      }
    }
    if (kind === "goal.completion.started" && current) {
      current.phase = { sequence, runId, kind: "checking", live: true };
    }
    if (
      kind === "goal.completion.reopened" ||
      kind === "run.closing.blocked" ||
      kind === "retrieval.completion.reopened"
    ) {
      this.streams.delete(runId);
    }
    if (kind === "assistant.completed" || kind === "assistant.discarded") {
      if (current && id && id !== current.id) return;
      if (current?.reasoningAt && kind === "assistant.completed") {
        this.progress.set(current.reasoningAt, {
          sequence: current.reasoningAt,
          runId,
          kind: "analyzed",
          ...(current.analysisSeconds
            ? { analysisSeconds: current.analysisSeconds }
            : {}),
          ...(callId ? { callId } : {}),
        });
      }
      this.activeRequests.delete(runId);
      this.streams.delete(runId);
    }
    if (Object.hasOwn(milestones, kind)) {
      this.progress.set(sequence, {
        sequence,
        runId,
        kind: milestones[kind as keyof typeof milestones],
        ...(callId ? { callId } : {}),
      });
    }
    if (kind === "tool.started" && typeof data.id === "string") {
      this.progress.set(sequence, {
        sequence,
        runId,
        kind: "toolAnchor",
        callId: data.id,
      });
    }
  }
  private currentTask() {
    const runs = [...this.runs.values()];
    return (
      runs.find((run) => isRunning(run) && run.state !== "queued") ??
      runs.find(isRunning) ??
      runs.at(-1)
    );
  }
  /** 快照是 open 请求的权威集合：整体重建，已答复的自然不会回来。
   *  ACK 之后才返回的过期快照由 resolved 集合过滤，不能复活已答问题。 */
  private acceptQuestionRequests(history: {
    questionRequests?: QuestionRequestInfo[];
  }) {
    if (history.questionRequests == null) return;
    this.questionRequests = new Map(
      history.questionRequests
        .filter(
          (request) =>
            request &&
            typeof request.requestId === "string" &&
            typeof request.runId === "string" &&
            Array.isArray(request.questions) &&
            this.runAcceptsQuestions(request.runId),
        )
        .map((request): [string, QuestionRequestInfo] => [
          `${request.runId}:${request.requestId}`,
          request,
        ])
        .filter(([key]) => !this.resolvedQuestions.has(key)),
    );
  }
  private acceptQuestionEvent(event: {
    runId: string;
    data: Record<string, unknown>;
  }) {
    const request = event.data.request as QuestionRequestInfo | undefined;
    const key = `${event.runId}:${request?.requestId ?? "legacy"}`;
    if (this.resolvedQuestions.has(key)) return;
    if (!this.runAcceptsQuestions(event.runId)) return;
    if (
      request &&
      typeof request === "object" &&
      typeof request.requestId === "string" &&
      Array.isArray(request.questions)
    ) {
      // 事件 data.request 只带 requestId/questions；runId 以事件归属为权威。
      this.questionRequests.set(key, { ...request, runId: event.runId });
    } else {
      // 旧事件只有 question:string：合成 legacy 请求，答复仍走 run.input。
      const text = String(event.data.question ?? "");
      if (text)
        this.questionRequests.set(`${event.runId}:legacy`, {
          requestId: "legacy",
          runId: event.runId,
          legacy: true,
          questions: [
            { id: "answer", header: "", question: text, options: [] },
          ],
        });
    }
  }
  /** ACK 成功后由界面调用：终结该请求并清掉该 run 的旧 question 文本，
   *  其它 open 请求不受影响。 */
  resolveQuestionRequest = (runId: string, requestId: string) => {
    const key = `${runId}:${requestId}`;
    this.resolvedQuestions.add(key);
    this.questions.delete(runId);
    const removed = this.questionRequests.delete(key);
    // 该 run 已无其它 open 请求时同步清掉旧提示文本，不等下一次事件刷新。
    const task = this.currentTask();
    const staleHint =
      this.snapshot.question !== "" &&
      task?.id === runId &&
      ![...this.questionRequests.keys()].some((k) => k.startsWith(`${runId}:`));
    if (removed || staleHint)
      this.publish({
        questionRequests: [...this.questionRequests.values()],
        ...(staleHint ? { question: "" } : {}),
      });
  };
  private acceptHistory(messages: MessageInfo[]) {
    this.visibleRuns.clear();
    for (const message of messages) {
      if (message.runId) this.visibleRuns.add(message.runId);
      if (
        message.role !== "assistant" ||
        !message.runId ||
        message.streamBoundary == null
      )
        continue;
      const boundary = Math.max(
        this.streamBoundaries.get(message.runId) ?? 0,
        message.streamBoundary,
      );
      this.streamBoundaries.set(message.runId, boundary);
      const stream = this.streams.get(message.runId);
      if (stream)
        this.streams.set(
          message.runId,
          stream.filter((part) => part.sequence > boundary),
        );
    }
  }
  private streamFor(runId?: string) {
    return runId && isRunning(this.runs.get(runId))
      ? (this.streams.get(runId) ?? []).map((part) => part.text).join("")
      : "";
  }
  private acceptContext(history: {
    contextActivities?: ContextActivity[];
    contextActivityBoundary?: number;
  }) {
    if (history.contextActivities == null) return;
    this.contextActivities = new Map(
      history.contextActivities.map((activity) => [
        activity.id,
        { ...activity },
      ]),
    );
    this.contextActivityBoundary = history.contextActivityBoundary ?? 0;
  }
  start() {
    if (this.disposed) return;
    if (!this.running) {
      this.running = true;
      this.needsHistory = true;
      void this.consume();
    }
  }
  /** 进入对话时重取快照；后台事件循环仍在运行时也不能只使用页面缓存。 */
  refresh() {
    if (this.disposed) return;
    if (!this.historyLoading) this.needsHistory = true;
    this.start();
  }
  private async readHistory() {
    this.historyLoading = true;
    try {
      const history = await api.conversation(this.id);
      this.messageEventBoundary = history.messageEventBoundary ?? 0;
      return history;
    } finally {
      this.historyLoading = false;
    }
  }
  dispose() {
    const wasSubscribed = this.listeners.size > 0;
    this.disposed = true;
    this.runs.clear();
    this.pendingRuns.clear();
    this.streams.clear();
    this.streamBoundaries.clear();
    this.visibleRuns.clear();
    this.messageEventBoundary = 0;
    this.activeRequests.clear();
    this.progress.clear();
    this.progressStates.clear();
    this.questions.clear();
    this.questionRequests.clear();
    this.cancelledRuns.clear();
    this.approvals.clear();
    this.plans.clear();
    this.contextActivities.clear();
    this.toolActivities.clear();
    this.publish({ ...empty });
    this.listeners.clear();
    return wasSubscribed;
  }
  private async consume() {
    let failures = 0;
    try {
      // 卸载页面不中断运行。
      do {
        try {
          if (this.needsHistory) {
            const history = await this.readHistory();
            if (this.disposed) break;
            this.acceptHistory(history.messages);
            this.acceptContext(history);
            this.acceptRunSnapshot(history);
            this.acceptQuestionRequests(history);
            const task = this.currentTask();
            this.publish({
              task,
              messages: history.messages,
              executionReviews: history.executionReviews ?? [],
              stream: this.streamFor(task?.id),
              questionRequests: [...this.questionRequests.values()],
              contextActivities: [...this.contextActivities.values()].map(
                (activity) => ({ ...activity }),
              ),
              loading: false,
            });
            this.needsHistory = false;
          }
          const batch = await api.events(this.id, this.cursor);
          if (this.disposed) break;
          if (batch.snapshotRequired) {
            // 事件窗口被裁过，游标已经对不上：重取消息快照并从头续流。
            this.cursor = 0;
            this.streams.clear();
            this.activeRequests.clear();
            this.progress.clear();
            this.progressStates.clear();
            this.contextActivities.clear();
            this.contextActivityBoundary = 0;
            this.toolActivities.clear();
            this.needsHistory = true;
            continue;
          }
          let refresh = false;
          for (const event of batch.events) {
            if (event.sequence <= this.cursor) continue;
            // 水位只覆盖持久化的聊天消息。进度、草稿、工具和交互请求始终逐条重放。
            const unseen = event.sequence > this.messageEventBoundary;
            this.acceptProgress(event);
            // 首次命名在答复交付后异步完成。切到别的对话时仍接收这一次结果。
            if (event.kind === "conversation.title.pending" && unseen) {
              this.titleUntil = Date.now() + 25000;
            } else if (event.kind === "conversation.title") {
              this.titleUntil = 0;
              const title =
                typeof event.data.title === "string"
                  ? event.data.title
                  : undefined;
              titleListeners.forEach((listener) =>
                listener(this.id, event.runId, title),
              );
            }
            if (["run.created", "run.changed"].includes(event.kind)) {
              const run = event.data as unknown as TaskInfo;
              this.acceptRun(run);
              if (
                unseen &&
                (!isRunning(run) ||
                  (run.state !== "queued" && !this.visibleRuns.has(run.id)))
              )
                refresh = true;
            }
            if (
              event.kind === "context.compaction.started" &&
              event.sequence > this.contextActivityBoundary
            ) {
              this.contextActivities.set(event.sequence, {
                id: event.sequence,
                runId: event.runId,
                state: "running",
              });
            }
            if (
              event.kind === "context.compacted" &&
              event.data.mode === "summary" &&
              event.sequence > this.contextActivityBoundary
            ) {
              const activity = [...this.contextActivities.values()].findLast(
                (item) =>
                  item.runId === event.runId && item.state === "running",
              );
              if (activity) activity.state = "completed";
              else
                this.contextActivities.set(event.sequence, {
                  id: event.sequence,
                  runId: event.runId,
                  state: "completed",
                });
            }
            if (
              event.kind === "assistant.delta" &&
              event.sequence > (this.streamBoundaries.get(event.runId) ?? 0)
            ) {
              const stream = this.streams.get(event.runId) ?? [];
              stream.push({
                sequence: event.sequence,
                text: String(event.data.text ?? ""),
              });
              this.streams.set(event.runId, stream);
            }
            if (unseen && event.kind === "assistant.completed") {
              refresh = true;
            }
            if (event.kind === "shortcut.proposed")
              this.shortcutProposals.set(
                event.runId,
                event.data as unknown as ShortcutProposal,
              );
            if (event.kind === "shortcut.saved") {
              window.dispatchEvent(new CustomEvent("pudding:shortcut-saved"));
            }
            if (
              event.kind === "cancel.requested" ||
              event.kind === "interrupt.requested"
            ) {
              // 立即记住取消并清掉该 run 的问题/旧提示，不等权威 run.changed；
              // 走 acceptRun 让审批、问题与上下文活动一起收尾。
              this.cancelledRuns.add(event.runId);
              this.approvals.delete(event.runId);
              const run = this.runs.get(event.runId);
              const hadHint = this.questions.has(event.runId);
              this.questions.delete(event.runId);
              for (const key of [...this.questionRequests.keys()])
                if (key.startsWith(`${event.runId}:`))
                  this.questionRequests.delete(key);
              if (run && isRunning(run))
                this.acceptRun({ ...run, state: "cancelling" });
              const task = this.currentTask();
              this.publish({
                questionRequests: [...this.questionRequests.values()],
                ...(task?.id === event.runId && hadHint
                  ? { question: "" }
                  : {}),
              });
            }
            if (
              event.kind === "tool.started" ||
              event.kind === "tool.completed"
            )
              this.acceptToolActivity(event);
            if (
              unseen &&
              [
                "input.received",
                "tool.completed",
                "attempt.reconciled",
              ].includes(event.kind)
            )
              refresh = true;
            if (
              event.kind === "approval.requested" &&
              !this.cancelledRuns.has(event.runId)
            )
              this.approvals.set(
                event.runId,
                event.data as unknown as RunApproval,
              );
            if (
              event.kind === "question" &&
              !this.cancelledRuns.has(event.runId)
            ) {
              this.questions.set(
                event.runId,
                String(event.data.question ?? ""),
              );
              this.acceptQuestionEvent(event);
            }
            if (
              event.kind === "question.answered" ||
              event.kind === "question.superseded"
            ) {
              // 终态事件都带 requestId；缺它就不是本协议的事件，不动状态。
              const requestId = String(event.data.requestId ?? "");
              if (requestId) {
                this.resolvedQuestions.add(`${event.runId}:${requestId}`);
                this.questionRequests.delete(`${event.runId}:${requestId}`);
              }
            }
            if (event.kind === "plan.changed")
              this.plans.set(event.runId, event.data as unknown as Plan);
            if (["step.started", "step.finished"].includes(event.kind)) {
              const plan = this.plans.get(event.runId);
              if (plan)
                this.plans.set(event.runId, {
                  ...plan,
                  steps: plan.steps.map((step) =>
                    step.id === event.data.id
                      ? {
                          ...step,
                          outcome:
                            event.kind === "step.started"
                              ? "active"
                              : String(event.data.outcome),
                        }
                      : step,
                  ),
                });
            }
            this.cursor = event.sequence;
          }
          // Commit persisted messages and their stream replacement together.
          // Publishing in between briefly duplicates answers and changes height.
          const history =
            refresh || failures || this.needsHistory
              ? await this.readHistory()
              : undefined;
          if (this.disposed) break;
          if (history) {
            this.needsHistory = false;
            this.acceptHistory(history.messages);
            this.acceptContext(history);
            this.acceptRunSnapshot(history);
            // refresh 分支同样吸收权威 open 快照，中途产生/终结的问题不漏。
            this.acceptQuestionRequests(history);
          }
          const task = this.currentTask();
          for (const runId of this.toolActivities.keys()) {
            if (runId !== task?.id && !isRunning(this.runs.get(runId)))
              this.toolActivities.delete(runId);
          }
          if (batch.events.length || history || this.snapshot.error)
            this.publish({
              ...(history
                ? {
                    messages: history.messages,
                    executionReviews: history.executionReviews ?? [],
                  }
                : {}),
              task,
              stream: this.streamFor(task?.id),
              contextActivities: [...this.contextActivities.values()].map(
                (activity) => ({ ...activity }),
              ),
              question:
                task?.state === "awaitingUser"
                  ? (this.questions.get(task.id) ?? "")
                  : "",
              questionRequests: [...this.questionRequests.values()],
              approval:
                task?.state === "awaitingApproval"
                  ? this.approvals.get(task.id)
                  : undefined,
              plan: task ? this.plans.get(task.id) : undefined,
              shortcutProposal: task
                ? this.shortcutProposals.get(task.id)
                : undefined,
              error: "",
              loading: false,
            });
          failures = 0;
          for (const run of this.pendingRuns.values()) emitRun(run);
          this.pendingRuns.clear();
          if (!batch.events.length && !window.ipc) {
            await new Promise((resolve) => setTimeout(resolve, 1000));
          }
        } catch (error) {
          if (this.disposed) break;
          failures++;
          this.publish({
            error: `暂时无法同步对话，正在重试。${readError(error)}`,
            loading: false,
          });
          await new Promise((resolve) =>
            setTimeout(
              resolve,
              Math.min(1000 * 2 ** Math.min(failures - 1, 4), 10000),
            ),
          );
        }
      } while (
        !this.disposed &&
        (this.listeners.size ||
          Date.now() < this.titleUntil ||
          [...this.runs.values()].some(isRunning))
      );
    } catch (error) {
      this.publish({
        error: error instanceof Error ? error.message : String(error),
        loading: false,
      });
    } finally {
      this.running = false;
    }
  }
}
const sessions = new Map<string, Session>();
const sessionDeletionListeners = new Set<(id: string) => void>();

export function subscribeSessionDeletions(listener: (id: string) => void) {
  sessionDeletionListeners.add(listener);
  return () => {
    sessionDeletionListeners.delete(listener);
  };
}

export function forgetSession(id: string) {
  const entry = sessions.get(id);
  if (entry && !entry.dispose()) sessions.delete(id);
  localStorage.removeItem(`pudding-draft:${id}`);
  sessionDeletionListeners.forEach((listener) => listener(id));
}
export function session(id: string) {
  let entry = sessions.get(id);
  if (!entry) {
    entry = new Session(id);
    sessions.set(id, entry);
  }
  return entry;
}
const runListeners = new Set<(task: TaskInfo) => void>();
type TitleListener = (
  conversationId: string,
  runId: string,
  title: string | undefined,
) => void;
const titleListeners = new Set<TitleListener>();

export function subscribeConversationTitles(listener: TitleListener) {
  titleListeners.add(listener);
  return () => {
    titleListeners.delete(listener);
  };
}

function emitRun(task: TaskInfo) {
  runListeners.forEach((listener) => listener(task));
}

/** 运行状态变化时通知壳层，用于更新列表。 */
export function subscribeRuns(listener: (task: TaskInfo) => void) {
  runListeners.add(listener);
  return () => {
    runListeners.delete(listener);
  };
}

export function watchTasks(tasks: TaskInfo[]) {
  for (const task of tasks)
    if (isRunning(task)) session(task.conversationId).start();
}
const noSubscribe = () => () => {};
const readEmpty = () => empty;
export function useSession(id?: string) {
  const entry = id ? session(id) : undefined;
  useEffect(() => {
    entry?.refresh();
  }, [entry]);
  return useSyncExternalStore(
    entry?.subscribe ?? noSubscribe,
    entry?.read ?? readEmpty,
  );
}
