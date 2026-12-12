import { Button, ComposerAction, IconButton, createId } from "@pudding/ui";
import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import "./ChatPage.css";
import { Transcript } from "../../components/chat/Transcript";
import { api } from "../../ipc/api";
import {
  BrandIcon,
  HelpIcon,
  RefreshIcon,
  SettingsIcon,
} from "@pudding/ui/icons";
import {
  SkillMenu,
  filterSkills,
  manualSkills,
  skillCommandName,
} from "../../components/chat/SkillMenu";
import { Select } from "@pudding/ui/controls/Select";
import {
  isRunning,
  phaseLabel,
  readError,
  session,
  taskLabels,
  useSession,
} from "../../session";
import {
  ErrorDetailsButton,
  useErrorMessage,
  useMessage,
} from "@pudding/ui/overlay/Message";
import { ConfirmDialog } from "@pudding/ui/overlay/ConfirmDialog";
import { Dialog } from "@pudding/ui/overlay/Dialog";
import { useLocale } from "../../appearance/locale";
import { usePresence } from "@pudding/ui/motion";
import type {
  Bootstrap,
  ExecutionReview,
  QuestionAnswers,
  QuestionRequestInfo,
  RunApproval,
} from "../../ipc/types";
import { MotionSwitch } from "@pudding/ui/controls/MotionSwitch";
import { DisclosureChevron } from "@pudding/ui/controls/DisclosureChevron";
import { resolveConversationModel } from "../../models";
import { ContextMeter } from "../../components/chat/ContextMeter";
import { ComposerDeck } from "@pudding/ui/chat/ComposerDeck";
import { ComposerField } from "@pudding/ui/chat/ComposerField";
import { PendingRequestLayer } from "../../components/chat/QuestionCard";
import { useT } from "../../i18n";
import { useTimestampFormatter } from "../../timestamps";
import type { Plan } from "../../session";
import { DEFAULT_CONTEXT_WINDOW } from "../../models/presets";
import { useConversationScroll } from "../../components/chat/useConversationScroll";

interface Props {
  bootstrap: Bootstrap;
  conversationId?: string | undefined;
  onConversation(id: string): void;
  reload(): Promise<void>;
  onComposerDraft?(active: boolean): void;
  onOpenModels?(): void;
}

const draftListeners = new Set<() => void>();
const draftSubmissions = new Map<string, { edited: boolean }>();
function subscribeToDrafts(listener: () => void) {
  draftListeners.add(listener);
  return () => {
    draftListeners.delete(listener);
  };
}
function notifyDraftChange() {
  draftListeners.forEach((listener) => listener());
}

export function RunPlanCard({ plan }: { plan: Plan }) {
  const [expanded, setExpanded] = useState(false);
  const t = useT();
  return (
    <section className="run-plan-cluster" data-expanded={expanded}>
      <div className="run-plan">
        <button
          type="button"
          className="run-plan-summary"
          aria-expanded={expanded}
          onClick={() => setExpanded((open) => !open)}
        >
          <span>{t.chat.planSummary(plan.steps.length)}</span>
          <DisclosureChevron expanded={expanded} />
        </button>
        <div
          className="run-plan-motion"
          aria-hidden={!expanded}
          inert={!expanded}
        >
          <div className="run-plan-motion-inner">
            <ol>
              {plan.steps.map((step) => (
                <li key={step.id}>
                  {step.title}
                  {step.outcome && (
                    <span className="muted">
                      {" "}
                      {step.outcome === "active"
                        ? t.chat.statusRunning
                        : step.outcome === "verifiedSucceeded"
                          ? t.chat.statusDone
                          : step.outcome}
                    </span>
                  )}
                </li>
              ))}
            </ol>
          </div>
        </div>
      </div>
    </section>
  );
}

// 从光标往回找 `/查询词` 的起点；`/` 必须在文本空白分界之后，
// token 里再出现别的 `/`（URL、路径）就不算命令，返回 -1。
function slashTokenStart(value: string, caret: number): number {
  for (let i = Math.min(caret, value.length) - 1; i >= 0; i -= 1) {
    const char = value.charAt(i);
    if (char === "/") {
      if (i === 0 || /\s/.test(value.charAt(i - 1))) return i;
      return -1;
    }
    if (/\s/.test(char)) return -1;
  }
  return -1;
}

export function ChatPage({
  bootstrap,
  conversationId,
  onConversation,
  reload,
  onComposerDraft,
  onOpenModels,
}: Props) {
  const t = useT();
  const data = useSession(conversationId);
  const {
    messages,
    task,
    stream,
    contextActivities,
    toolActivities,
    contextUsage,
    question,
    questionRequests,
    approval,
    plan,
    loading,
  } = data;
  const busy = isRunning(task);
  const en = useLocale() === "en";
  const steering =
    busy && task?.source?.kind === "agent" && !task?.shortcutConfiguration;
  const [replaceTarget, setReplaceTarget] = useState<string>();
  const [statusOpen, setStatusOpen] = useState(false);
  const [showReviews, setShowReviews] = useState(false);
  const [reviews, setReviews] = useState<ExecutionReview[]>([]);
  const [refreshing, setRefreshing] = useState(false);
  const reviewSequence = useRef(0);
  const draftKey = `pudding-draft:${conversationId ?? "new"}`;
  const prompt = useSyncExternalStore(
    subscribeToDrafts,
    () => localStorage.getItem(draftKey) ?? "",
  );
  const [unread, setUnread] = useState(false);
  const [sending, setSending] = useState(false);
  const submissionEpoch = useRef(0);
  const inputId = useId();
  const [stopping, setStopping] = useState(false);
  const interrupting = stopping || task?.state === "cancelling";
  const commandRow = useRef<HTMLDivElement>(null);
  const showCommands = Boolean(steering && !interrupting) || reviews.length > 0;
  const showRow = usePresence(showCommands, commandRow, {
    y: 4,
    duration: 180,
  });
  // 工具名取自工具定义里的 label，没有 label 的不进表。
  const toolLabels = useMemo(
    () => ({
      ...bootstrap.runtimeToolLabels,
      ...Object.fromEntries(
        bootstrap.tools
          .filter((tool) => tool.label)
          .map((tool) => [tool.name, tool.label] as const),
      ),
    }),
    [bootstrap.tools, bootstrap.runtimeToolLabels],
  );
  const message = useMessage();
  const runProblem =
    task && !busy && ["failed", "partial", "blocked"].includes(task.state)
      ? task.error || task.result || taskLabels[task.state]
      : undefined;
  useErrorMessage(runProblem, task?.id);
  useErrorMessage(data.error, conversationId);
  const [now, setNow] = useState(Date.now());
  const [pendingModel, setPendingModel] = useState<string | null>(null);
  const conversation = bootstrap.conversations.find(
    (entry) => entry.id === conversationId,
  );
  const selectedModel = resolveConversationModel(
    bootstrap.models,
    conversation,
    pendingModel,
  );
  const contextWindow =
    (busy ? contextUsage?.window : undefined) ||
    bootstrap.models.find((entry) => entry.id === selectedModel)
      ?.contextWindow ||
    DEFAULT_CONTEXT_WINDOW;
  const contextUsed = contextUsage?.used ?? (conversationId ? undefined : 0);
  const current = useRef(conversationId);
  current.current = conversationId;
  const alive = useRef(true);
  const scroll = useRef<HTMLDivElement>(null);
  const flow = useRef<HTMLDivElement>(null);
  const dock = useRef<HTMLDivElement>(null);
  const workspace = useRef<HTMLElement>(null);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const follow = useRef(true);
  const returnToLatest = useConversationScroll(
    draftKey,
    loading,
    scroll,
    flow,
    dock,
    follow,
    setUnread,
  );
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  useLayoutEffect(() => {
    submissionEpoch.current += 1;
    message.dismiss();
    setSending(false);
    setPendingModel(null);
  }, [draftKey, message]);
  useEffect(() => {
    onComposerDraft?.(!conversationId && prompt.trim().length > 0);
  }, [conversationId, prompt, onComposerDraft]);
  useEffect(() => {
    return () => onComposerDraft?.(false);
  }, [onComposerDraft]);
  useEffect(() => {
    setStopping(false);
    setReplaceTarget(undefined);
  }, [task?.id, busy]);
  useEffect(() => {
    setStatusOpen(false);
  }, [conversationId]);
  const refreshReviews = async (query = false) => {
    const sequence = ++reviewSequence.current;
    if (query) setRefreshing(true);
    try {
      const pending = await api.executionReviews(query);
      if (sequence !== reviewSequence.current || !Array.isArray(pending))
        return;
      setReviews(pending);
      if (query) {
        if (conversationId) session(conversationId).refresh();
        message.info(
          pending.length
            ? en
              ? "Some actions still need confirmation."
              : "仍有操作需要核对。"
            : en
              ? "No pending actions."
              : "当前没有待核对的操作。",
        );
      }
    } catch (error) {
      if (query) message.error(readError(error));
      else if (sequence === reviewSequence.current)
        setReviews(data.executionReviews);
    } finally {
      if (query) setRefreshing(false);
    }
  };
  const reviewKey = bootstrap.tasks
    .filter((run) => run.state === "needsReview" || run.state === "cancelled")
    .map((run) => run.id)
    .join(",");
  useEffect(() => {
    void refreshReviews();
    const onVisible = () => {
      if (!document.hidden) void refreshReviews();
    };
    const timer =
      reviews.length > 0 ? window.setInterval(onVisible, 15000) : undefined;
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
      reviewSequence.current++;
    };
  }, [
    conversationId,
    busy,
    reviewKey,
    data.executionReviews.length,
    reviews.length,
    statusOpen,
  ]);
  useEffect(() => {
    if (!busy && !approval && !questionRequests.length) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [busy, approval, questionRequests.length]);
  const setDraft = (value: string) => {
    const submission = draftSubmissions.get(draftKey);
    if (submission) submission.edited = true;
    localStorage.setItem(draftKey, value);
    notifyDraftChange();
  };
  const invocableSkills = useMemo(
    () => manualSkills(bootstrap.skills),
    [bootstrap.skills],
  );
  // `/` 菜单：start 是输入框里 `/` 的下标，query 是 `/` 到光标之间的筛选词。
  const [slash, setSlash] = useState<{
    start: number;
    query: string;
    index: number;
  } | null>(null);
  useEffect(() => {
    setSlash(null);
  }, [draftKey]);
  const updateSlash = (value: string, caret: number) => {
    if (!invocableSkills.length) {
      setSlash(null);
      return;
    }
    const start = slashTokenStart(value, caret);
    if (start < 0) {
      setSlash(null);
      return;
    }
    const query = value.slice(start + 1, caret);
    // 同一段 token 的同词不重置高亮；只有 token 或查询词变了才回到第一项。
    setSlash((prev) =>
      prev && prev.start === start && prev.query === query
        ? prev
        : { start, query, index: 0 },
    );
  };
  // 技能菜单把 `$技能名` 插到光标处；运行时按这个前缀显式装载该技能。
  const commandName = (name: string) => {
    const skill = invocableSkills.find((skill) => skill.name === name);
    return skill ? skillCommandName(skill) : name;
  };
  const insertSkill = (name: string) => {
    const marker = `$${commandName(name)} `;
    const node = textarea.current;
    if (!node) {
      setDraft(marker + prompt);
      return;
    }
    const at = node.selectionStart ?? prompt.length;
    // 光标停在还没关掉的 `/查询词` 上时，+ 按钮选同一技能也走替换，别留下 "/$"。
    const token = slashTokenStart(prompt, at);
    if (token >= 0) {
      const query = prompt.slice(token + 1, at);
      if (
        filterSkills(invocableSkills, query).some(
          (skill) => skill.name === name,
        )
      ) {
        const caret = token + marker.length;
        setDraft(prompt.slice(0, token) + marker + prompt.slice(at));
        requestAnimationFrame(() => {
          node.focus();
          node.setSelectionRange(caret, caret);
        });
        return;
      }
    }
    const insertion =
      at > 0 && !/\s/u.test(prompt[at - 1]!) ? ` ${marker}` : marker;
    setDraft(prompt.slice(0, at) + insertion + prompt.slice(at));
    requestAnimationFrame(() => {
      node.focus();
      const caret = at + insertion.length;
      node.setSelectionRange(caret, caret);
    });
  };
  // slash 菜单选中：只替换 `/查询词` 这一段，前后文字与光标位置都保留。
  const applySlashPick = (name: string) => {
    if (!slash) return;
    const node = textarea.current;
    const caret = node?.selectionStart ?? prompt.length;
    const marker = `$${commandName(name)} `;
    const at = slash.start;
    setSlash(null);
    setDraft(prompt.slice(0, at) + marker + prompt.slice(caret));
    requestAnimationFrame(() => {
      node?.focus();
      node?.setSelectionRange(at + marker.length, at + marker.length);
    });
  };
  // 重试保留原目标和意图，防止丢失 ACK 后把同一条补充提交成新任务。
  const send = async (replace = false) => {
    const value = prompt.trim();
    if (!value || sending || interrupting || !bootstrap.models.length) return;
    if (steering && value === "/status") {
      setShowReviews(false);
      setStatusOpen(true);
      setDraft("");
      return;
    }
    const origin = conversationId;
    const epoch = ++submissionEpoch.current;
    const retryKey = `${draftKey}:pending`;
    let pending:
      | { key: string; prompt: string; target?: string; replace?: boolean }
      | undefined;
    try {
      pending =
        JSON.parse(sessionStorage.getItem(retryKey) ?? "null") ?? undefined;
    } catch {
      /* 存的内容不是合法 JSON。 */
    }
    const retry =
      pending?.prompt === value && Boolean(pending.replace) === replace
        ? pending
        : undefined;
    const clientKey = retry?.key ?? createId();
    const target = retry
      ? retry.target
      : steering && !replace
        ? task?.id
        : undefined;
    const attempt = JSON.stringify({
      key: clientKey,
      prompt: value,
      target,
      replace,
    });
    sessionStorage.setItem(retryKey, attempt);
    const submission = { edited: false };
    draftSubmissions.set(draftKey, submission);
    setSending(true);
    setSlash(null);
    follow.current = true;
    message.dismiss();
    try {
      const run = await api.submitTask(
        value,
        origin,
        clientKey,
        origin ? undefined : selectedModel,
        replace,
        target,
      );
      session(run.conversationId).start();
      if (target === run.id && current.current === origin) {
        session(run.conversationId).refresh();
        message.info(en ? "Added to the current task." : "已补充到当前任务。");
      }
      const ownsDraft = draftSubmissions.get(draftKey) === submission;
      // 确认送达后清空这次发送的草稿，期间编辑过的内容留在输入框。
      if (
        ownsDraft &&
        !submission.edited &&
        localStorage.getItem(draftKey) === prompt
      ) {
        localStorage.removeItem(draftKey);
        notifyDraftChange();
      }
      if (
        alive.current &&
        current.current === origin &&
        submissionEpoch.current === epoch
      ) {
        // 新对话首次 ACK 后切到新会话，draftKey 会从 new 键变成会话键；
        // 切换前把用户在等待期间写下的最新草稿（不是已发送的那条）迁移
        // 过去，否则切换读新键会拿到空、草稿丢失。用户已切到其它对话
        // （current !== origin）时不迁移不覆盖；已存在会话不受影响。
        if (!origin && ownsDraft) {
          const latest = localStorage.getItem(draftKey) ?? "";
          if (latest !== "") {
            localStorage.setItem(`pudding-draft:${run.conversationId}`, latest);
            // 迁移完成清掉 new 键，同一段草稿不在下次新建对话时重现。
            localStorage.removeItem(draftKey);
            notifyDraftChange();
          }
        }
        onConversation(run.conversationId);
      }
      if (ownsDraft && sessionStorage.getItem(retryKey) === attempt)
        sessionStorage.removeItem(retryKey);
      // The server has accepted this prompt. A shell refresh failure must not
      // restore the draft and invite the same message to be sent a second time.
      void reload().catch((reason: unknown) => {
        if (
          alive.current &&
          current.current === origin &&
          submissionEpoch.current === epoch
        )
          message.error(readError(reason));
      });
    } catch (reason) {
      if (
        alive.current &&
        current.current === origin &&
        submissionEpoch.current === epoch
      ) {
        message.error(readError(reason));
      }
    } finally {
      if (draftSubmissions.get(draftKey) === submission)
        draftSubmissions.delete(draftKey);
      if (
        alive.current &&
        current.current === origin &&
        submissionEpoch.current === epoch
      )
        setSending(false);
    }
  };
  const stopTask = () => {
    if (!task || interrupting || sending) return;
    setStopping(true);
    message.dismiss();
    void api
      .cancelTask(task.id)
      .then(reload)
      .catch((reason: unknown) => {
        if (!alive.current || current.current !== task.conversationId) return;
        setStopping(false);
        message.error(readError(reason));
      });
  };
  const act = async (action: () => Promise<unknown>) => {
    message.dismiss();
    try {
      await action();
      await reload();
    } catch (reason) {
      message.error(readError(reason));
    }
  };
  const welcome = !conversationId && !messages.length;
  const elapsed = task
    ? Math.max(0, Math.floor((now - new Date(task.createdAt).getTime()) / 1000))
    : 0;
  const phase = interrupting
    ? t.chat.stopping
    : question || questionRequests.length || approval
      ? undefined
      : phaseLabel(task);
  // 追加要求不等于同意审批，审批保留独立入口。
  const waitingForUser = Boolean(
    question || questionRequests.length || approval,
  );
  const canSendDraft = Boolean(prompt.trim()) && bootstrap.models.length > 0;
  const canStopTask = busy || task?.state === "blocked";
  // 运行中有可发送的草稿时，发送与停止共用同一个按钮位。
  const composerAction =
    interrupting || (!sending && canStopTask && !canSendDraft)
      ? "stop"
      : "send";
  const actionLabel =
    composerAction === "send"
      ? steering
        ? en
          ? "Add to current task"
          : "补充到当前任务"
        : t.chat.send
      : interrupting
        ? t.chat.stopping
        : waitingForUser
          ? t.chat.cancelTask
          : t.chat.stop;
  // 问答按真实剩余空间伸展，保留输入框和至少 112px 历史。
  // 仅观察工作区/输入框高度，避免问答面板自身尺寸反馈造成抖动。
  useLayoutEffect(() => {
    const ws = workspace.current;
    const dk = dock.current;
    if (!ws || !dk || !waitingForUser) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const wsH = ws.getBoundingClientRect().height;
      const dkH = dk.getBoundingClientRect().height;
      const waitH =
        ws.querySelector(".composer-waiting")?.getBoundingClientRect().height ??
        0;
      const requestDock = ws.querySelector(".pending-request-dock");
      const requestPad = requestDock
        ? parseFloat(getComputedStyle(requestDock).paddingTop) || 0
        : 0;
      const available =
        wsH -
        dkH -
        waitH -
        requestPad -
        (commandRow.current?.offsetHeight ?? 0);
      const historyReserve = Math.min(
        160,
        Math.max(112, Math.floor(wsH * 0.18)),
        Math.max(48, available - 260),
      );
      const max = Math.max(0, Math.floor(available - historyReserve));
      if (
        ws.style.getPropertyValue("--pending-request-max-height") !== `${max}px`
      )
        ws.style.setProperty("--pending-request-max-height", `${max}px`);
    };
    update();
    const observer = new ResizeObserver(() => {
      if (!frame) frame = requestAnimationFrame(update);
    });
    observer.observe(ws);
    observer.observe(dk);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      ws.style.removeProperty("--pending-request-max-height");
    };
  }, [waitingForUser, showRow]);
  // 结构化答复走专用 RPC；旧事件（无 journal 记录）保持 run.input 兼容。
  const answerQuestion = async (
    request: QuestionRequestInfo,
    answers: QuestionAnswers,
    clientKey: string,
  ) => {
    const origin = conversationId;
    if (request.legacy) {
      const text = answers.answer?.answers[0] ?? "";
      if (!text) throw new Error(t.chat.writeReply);
      await api.supplement(request.runId, text, clientKey);
    } else {
      await api.answerQuestion(
        request.runId,
        request.requestId,
        answers,
        clientKey,
      );
    }
    // ACK 成功：在发起答复的那个会话里立即终结该请求，迟到的事件/快照
    // 都不能复活它；回调按 origin 归属，不写当前恰好打开的别的聊天。
    if (origin)
      session(origin).resolveQuestionRequest(request.runId, request.requestId);
  };
  const decideApproval = async (target: RunApproval, approved: boolean) => {
    message.dismiss();
    try {
      await api.approve(target.id, approved);
      await reload();
    } catch (reason) {
      message.error(readError(reason));
    }
  };
  return (
    <section
      ref={workspace}
      className={`chat-workspace${welcome ? " is-welcome" : ""}`}
    >
      <MotionSwitch
        viewKey={conversationId ?? "new"}
        className="chat-scene-switch"
      >
        <div ref={scroll} className="chat-scroll">
          {welcome ? (
            <div className="chat-welcome">
              <BrandIcon className="welcome-mascot" />
              <h2>{t.chat.startNew}</h2>
              {!bootstrap.models.length &&
                (onOpenModels ? (
                  <Button type="button" variant="subtle" onClick={onOpenModels}>
                    <SettingsIcon className="button-icon" />
                    {t.chat.addModelFirst}
                  </Button>
                ) : (
                  <p className="muted">{t.chat.addModelFirst}</p>
                ))}
              <Button
                type="button"
                variant="subtle"
                onClick={() =>
                  window.dispatchEvent(
                    new CustomEvent("pudding:open-release-notes", {
                      detail: "guide",
                    }),
                  )
                }
              >
                <HelpIcon className="button-icon" />
                {t.account.help}
              </Button>
            </div>
          ) : (
            <div className="conversation-scene">
              {loading && !messages.length && (
                <p className="muted">{t.common.loading}</p>
              )}
              <div ref={flow} className="conversation-flow">
                <Transcript
                  progress={data.progress}
                  messages={messages}
                  stream={stream}
                  phase={phase}
                  seconds={elapsed}
                  running={busy}
                  waiting={
                    waitingForUser
                      ? approval
                        ? t.chat.composerWaitingApproval
                        : t.chat.composerWaitingQuestion
                      : undefined
                  }
                  toolLabels={toolLabels}
                  tasks={bootstrap.tasks}
                  currentTask={task}
                  contextActivities={contextActivities}
                  toolActivities={toolActivities}
                />
                {plan && <RunPlanCard plan={plan} />}
              </div>
            </div>
          )}
        </div>
      </MotionSwitch>
      {unread && (
        <div className="chat-unread-anchor">
          <button
            className="chat-unread"
            onClick={() => {
              returnToLatest();
            }}
          >
            有新内容，回到最新
          </button>
        </div>
      )}
      {showRow && (
        <div ref={commandRow} className="run-commands" inert={!showCommands}>
          {steering && (
            <Button
              variant="subtle"
              onClick={() => {
                setShowReviews(false);
                setStatusOpen(true);
              }}
            >
              {en ? "Progress" : "查看进度"}
            </Button>
          )}
          {reviews.length > 0 && (
            <Button
              variant="subtle"
              onClick={() => {
                setShowReviews(true);
                setStatusOpen(true);
              }}
            >
              {en ? "Pending actions" : "待核对操作"}{" "}
              <span className="tag">{reviews.length}</span>
            </Button>
          )}
          {steering && canSendDraft && (
            <Button
              variant="subtle"
              disabled={sending}
              onClick={() => setReplaceTarget(task?.id)}
            >
              {en ? "Replace task" : "替换任务"}
            </Button>
          )}
        </div>
      )}
      <Dialog
        open={statusOpen}
        onClose={() => setStatusOpen(false)}
        className="run-status-dialog"
        title={
          showReviews
            ? en
              ? "Pending actions"
              : "待核对操作"
            : en
              ? "Task activity"
              : "任务进度"
        }
        compact
        footer={
          <>
            {showReviews && reviews.some((review) => review.canQuery) && (
              <Button
                disabled={refreshing}
                onClick={() => void refreshReviews(true)}
              >
                {refreshing
                  ? en
                    ? "Checking…"
                    : "核对中…"
                  : en
                    ? "Check again"
                    : "重新核对"}
              </Button>
            )}
            <Button variant="primary" onClick={() => setStatusOpen(false)}>
              {t.common.close}
            </Button>
          </>
        }
      >
        <div className="run-status-body">
          {task && !showReviews && (
            <div role="status">
              <strong>
                {phaseLabel(task) ?? taskLabels[task.state] ?? t.chat.stop}
              </strong>
              <p>
                {en ? "Tool calls" : "工具调用"}{" "}
                {task.toolCalls ?? toolActivities.size}
                {busy && (
                  <>
                    {" "}
                    <span className="tag">
                      {Math.floor(elapsed / 60)}
                      {en ? "m " : " 分 "}
                      {elapsed % 60}
                      {en ? "s" : " 秒"}
                    </span>
                  </>
                )}
              </p>
              {busy &&
                [...toolActivities.values()]
                  .filter((call) => call.state === "running")
                  .map((call) => (
                    <p key={call.id}>{toolLabels[call.name] ?? call.name}</p>
                  ))}
            </div>
          )}
          {showReviews && !reviews.length && (
            <p>{en ? "No pending actions." : "没有待核对的操作。"}</p>
          )}
          <ExecutionReviews
            reviews={showReviews ? reviews : []}
            labels={toolLabels}
            onResolved={() => {
              if (conversationId) session(conversationId).refresh();
              void refreshReviews();
            }}
          />
        </div>
      </Dialog>
      <ConfirmDialog
        open={Boolean(replaceTarget)}
        title={en ? "Replace the current task?" : "替换当前任务？"}
        confirmLabel={en ? "Stop and send" : "停止并发送"}
        onClose={() => setReplaceTarget(undefined)}
        onConfirm={() => {
          if (replaceTarget === task?.id && busy) void send(true);
          setReplaceTarget(undefined);
        }}
      >
        <p>
          {en
            ? "This stops the current reply and starts a new task. External actions may still be running."
            : "将停止本轮处理，用输入框里的内容开始新任务。已交给外部软件的操作可能仍在执行。"}
        </p>
      </ConfirmDialog>
      {/* 等待期间明示在等什么；ContextMeter（上下文用量）照常保留，不画 spinner。 */}
      {waitingForUser && (
        <p className="composer-waiting" role="status">
          {approval
            ? t.chat.composerWaitingApproval
            : t.chat.composerWaitingQuestion}
        </p>
      )}
      {/* 问答/审批独立 dock：与 composer 同宽，不覆盖历史与输入框。 */}
      <div className="pending-request-dock">
        <PendingRequestLayer
          requests={questionRequests}
          approval={approval}
          now={now}
          conversationId={conversationId}
          onAnswer={answerQuestion}
          onDecide={decideApproval}
        />
      </div>
      <div className="composer-dock" ref={dock} data-waiting={waitingForUser}>
        <ComposerDeck>
          <ComposerField
            id={inputId}
            ref={textarea}
            aria-label={t.chat.message}
            placeholder={
              steering
                ? en
                  ? "Add instructions to this task"
                  : "补充要求，继续当前任务"
                : t.chat.composerPlaceholderNew
            }
            value={prompt}
            enterKeyHint={
              localStorage.getItem("pudding-send-key") === "modifier"
                ? "enter"
                : "send"
            }
            highlightTerms={invocableSkills.flatMap((skill) => [
              `$${skill.name}`,
              `$${skillCommandName(skill)}`,
            ])}
            onChange={(event) => {
              setDraft(event.target.value);
              const node = event.target;
              updateSlash(node.value, node.selectionStart ?? node.value.length);
            }}
            onKeyDown={(event) => {
              // IME 组合中的按键（含 keyCode 229）一律不拦截。
              if (event.nativeEvent.isComposing || event.keyCode === 229)
                return;
              const modified =
                localStorage.getItem("pudding-send-key") === "modifier";
              // 菜单选择永远是纯 Enter；发送快捷键才跟随用户偏好。
              const menuEnter =
                event.key === "Enter" &&
                !event.shiftKey &&
                !event.ctrlKey &&
                !event.metaKey &&
                !event.altKey;
              const plainEnter =
                event.key === "Enter" &&
                !event.shiftKey &&
                (modified
                  ? event.ctrlKey || event.metaKey
                  : !event.ctrlKey && !event.metaKey);
              if (slash) {
                const items = filterSkills(invocableSkills, slash.query);
                const index = items.length
                  ? Math.min(slash.index, items.length - 1)
                  : -1;
                // 只有看得到匹配项时才截获方向键，普通移动不抢。
                if (
                  (event.key === "ArrowDown" || event.key === "ArrowUp") &&
                  items.length
                ) {
                  event.preventDefault();
                  const next =
                    (index +
                      (event.key === "ArrowDown" ? 1 : -1) +
                      items.length) %
                    items.length;
                  setSlash({ ...slash, index: next });
                  return;
                }
                // 光标移出这段 token 就收起，避免菜单挂在过期的查询词上。
                if (
                  event.key === "ArrowLeft" ||
                  event.key === "ArrowRight" ||
                  event.key === "Home" ||
                  event.key === "End" ||
                  event.key === "PageUp" ||
                  event.key === "PageDown"
                ) {
                  setSlash(null);
                  return;
                }
                if (event.key === "Escape") {
                  setSlash(null);
                  return;
                }
                if (menuEnter && items.length) {
                  event.preventDefault();
                  const choice = items[index];
                  if (choice) applySlashPick(choice.name);
                  return;
                }
              }
              if (plainEnter) {
                event.preventDefault();
                void send();
              }
            }}
            onSelect={(event) => {
              const node = event.currentTarget;
              if ((node.selectionStart ?? 0) !== (node.selectionEnd ?? 0)) {
                setSlash(null);
                return;
              }
              updateSlash(node.value, node.selectionStart ?? node.value.length);
            }}
          />
          <div className="composer-actions">
            <SkillMenu
              skills={invocableSkills}
              onPick={insertSkill}
              slash={slash}
              onSlashPick={applySlashPick}
              onSlashClose={() => setSlash(null)}
              anchorElement={textarea.current}
            />
            <div className="composer-menu composer-approval">
              <Select
                label={t.chat.approvalLevel}
                value={bootstrap.permission.mode}
                options={bootstrap.permission.levels.map((level) => ({
                  value: level.value,
                  label: level.label,
                  description: level.description,
                }))}
                onChange={(mode) =>
                  void act(async () => {
                    await api.setPermission(mode);
                  })
                }
              />
            </div>
            <div className="composer-submit">
              {runProblem && <ErrorDetailsButton error={runProblem} />}
              {task?.state === "blocked" && (
                <IconButton
                  aria-label={t.common.retry}
                  title={t.common.retry}
                  onClick={() => void act(() => api.resumeTask(task.id))}
                >
                  <RefreshIcon className="button-icon" />
                </IconButton>
              )}
              <ContextMeter
                used={contextUsed}
                window={contextWindow}
                cacheHit={contextUsage?.cacheHit ?? 0}
              />
              <div className="composer-menu composer-model">
                <Select
                  label={t.chat.model}
                  value={selectedModel}
                  disabled={sending || !bootstrap.models.length}
                  options={bootstrap.models.map((model) => ({
                    value: model.id,
                    label: model.name,
                    description: model.model,
                  }))}
                  footer={
                    onOpenModels
                      ? {
                          label: t.chat.configureModels,
                          onClick: () => onOpenModels(),
                        }
                      : undefined
                  }
                  onChange={(id) => {
                    if (!conversationId) {
                      setPendingModel(id);
                      return;
                    }
                    void act(async () => {
                      await api.setConversationModel(conversationId, id);
                    });
                  }}
                />
              </div>
              <ComposerAction
                action={composerAction}
                pending={sending || interrupting}
                aria-label={actionLabel}
                title={
                  composerAction === "send" && !bootstrap.models.length
                    ? t.chat.addModelFirst
                    : actionLabel
                }
                disabled={composerAction === "send" && !canSendDraft}
                onClick={
                  composerAction === "stop" ? stopTask : () => void send()
                }
              />
            </div>
          </div>
        </ComposerDeck>
      </div>
    </section>
  );
}

function ExecutionReviews({
  reviews,
  labels,
  onResolved,
}: {
  reviews: ExecutionReview[];
  labels: Record<string, string>;
  onResolved(): void;
}) {
  const t = useT();
  const message = useMessage();
  const [selected, setSelected] = useState<ExecutionReview>();
  const [busy, setBusy] = useState(false);
  const formatTime = useTimestampFormatter();
  const en = useLocale() === "en";
  const label = (review: ExecutionReview) => {
    const sources = en
      ? {
          chat: "Chat",
          schedule: "Schedule",
          shortcut: "Shortcut",
          strategy: "Strategy",
        }
      : {
          chat: "对话",
          schedule: "定时任务",
          shortcut: "快捷任务",
          strategy: "策略",
        };
    const tool = [
      review.sourceKind && sources[review.sourceKind],
      labels[review.tool] ?? review.tool ?? t.chat.externalExecution,
    ]
      .filter(Boolean)
      .join(" ");
    const time = formatTime(review.endedAt ?? undefined);
    return [tool, time].filter(Boolean).join("  ");
  };
  const confirm = async () => {
    if (!selected || busy) return;
    setBusy(true);
    try {
      await api.confirmExternalEnd(selected.runId, selected.attemptId);
      setSelected(undefined);
      onResolved();
    } catch (error) {
      message.error(readError(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      {reviews.length > 0 && (
        <div className="detail-actions">
          {reviews.map((review) => (
            <Button
              key={review.attemptId}
              variant="secondary"
              onClick={() => setSelected(review)}
            >
              {label(review)}
            </Button>
          ))}
        </div>
      )}
      <ConfirmDialog
        open={Boolean(selected)}
        title={t.chat.confirmExternalEnd}
        confirmLabel={t.chat.releaseExecution}
        busy={busy}
        busyLabel={t.chat.releasingExecution}
        onClose={() => setSelected(undefined)}
        onConfirm={() => void confirm()}
      >
        {selected && <p>{t.chat.externalEndNote(label(selected))}</p>}
        {selected?.jobId && (
          <p className="run-review-job">
            {en ? "Task ID" : "任务编号"} {selected.jobId}
          </p>
        )}
      </ConfirmDialog>
    </>
  );
}
