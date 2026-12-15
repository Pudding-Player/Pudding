import { Button } from "@pudding/ui";
import { useCallback, useEffect, useRef, useState } from "react";

import { api, subscribeNativeEvents } from "./ipc/api";
import { Wordmark } from "@pudding/ui/icons";
import { AppShell } from "./components/shell/AppShell";
import { DetailsPanel } from "./components/shell/DetailsPanel";
import { useMessage } from "@pudding/ui/overlay/Message";
import { MotionSwitch } from "@pudding/ui/controls/MotionSwitch";
import { ChatPage } from "./pages/chat/ChatPage";
import { ExtensionsPage } from "./pages/extensions/ExtensionsPage";
import { SettingsPage } from "./pages/settings/SettingsPage";
import { MemoryPage } from "./pages/memory/MemoryPage";
import { TasksPage } from "./pages/tasks/TasksPage";
import { SchedulesPage } from "./pages/tasks/SchedulesPage";
import { UpdateDialog, hasReleaseNotes } from "./app/UpdateDialog";
import { ReleaseNotifications } from "./app/ReleaseSettings";
import { LanAccess } from "./app/LanAccess";
import { isLanPage } from "./ipc/lan";
import { AiSetupWelcome } from "./app/AiSetupWelcome";
import { isSettingsPage, useAppNavigation } from "./app/navigation";
import { usageGuideKey } from "./app/UsageGuide";
import { restoreTheme } from "./appearance";
import { restoreLocale } from "./appearance/locale";
import {
  isRunning,
  readError,
  subscribeConversationTitles,
  subscribeRuns,
  subscribeSessionDeletions,
  watchTasks,
} from "./session";
import type { Bootstrap, TaskSummary } from "./ipc/types";
import { hostPluginEnabled } from "./ipc/providers";
import { useT } from "./i18n";
import { applyBridgeStatus, watchBridgeStatus } from "./session/bridge-status";

export type Page =
  | "chat"
  | "tasks"
  | "schedules"
  | "memory"
  | "models"
  | "extensions"
  | "bridge"
  | "settings"
  | "sponsor"
  | "about";

export default function App() {
  const t = useT();
  // 每次启动都从对话页开始；要记住的是窗口在桌面上的位置与尺寸，由桌面壳负责。
  const {
    destination,
    canGoBack,
    canGoForward,
    visit,
    step,
    exitSettings,
    forget,
  } = useAppNavigation();
  const { page, conversationId: conversation, extensionsTab } = destination;
  const setPage = useCallback((next: Page) => visit({ page: next }), [visit]);
  const currentPage = useRef(page);
  currentPage.current = page;
  const currentConversation = useRef(conversation);
  currentConversation.current = conversation;
  const [bootstrap, setBootstrap] = useState<Bootstrap>();
  const bootstrapGeneration = useRef(0);
  // 快捷任务侧栏只在用户点开时出现，启动一律收起，也不记忆开关状态。
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [selectedTask, setSelectedTask] = useState<string>();
  const [connectionTarget, setConnectionTarget] = useState<{ id: string }>();
  useEffect(() => {
    if (page !== "bridge") setConnectionTarget(undefined);
  }, [page]);
  const [scheduleTask, setScheduleTask] = useState<TaskSummary>();
  const [loadFailed, setLoadFailed] = useState(false);
  const loadMessage = useMessage();
  const appMessage = useMessage();
  const runMessage = useMessage();
  const reportedRuns = useRef(new Map<string, string>());
  const [releaseNotesTab, setReleaseNotesTab] = useState("changelog");
  const [releaseNotesOpen, setReleaseNotesOpen] = useState(
    () =>
      hasReleaseNotes &&
      localStorage.getItem("pudding-version") !== __APP_VERSION__,
  );
  const [composingNewChat, setComposingNewChat] = useState(false);
  const [guide, setGuide] = useState<
    "pending" | "usage" | "firstUsage" | "modelIntro" | "model" | "idle"
  >("pending");
  const guideScope = useRef("");
  const historyEnabled = guide === "idle" && !releaseNotesOpen;

  useEffect(() => {
    if (!bootstrap) return;
    const key = bootstrap.configPath;
    if (guideScope.current === key) return;
    guideScope.current = key;
    const modelCompleted = Boolean(bootstrap.onboarding?.aiSetupCompleted);
    if (!bootstrap.onboarding?.usageGuideCompleted) {
      setGuide(modelCompleted ? "usage" : "firstUsage");
      setReleaseNotesOpen(false);
    } else if (!modelCompleted) {
      setGuide("modelIntro");
      setReleaseNotesOpen(false);
    } else setGuide("idle");
  }, [bootstrap]);

  useEffect(() => {
    if (guide === "model" && page !== "models") visit({ page: "models" }, true);
  }, [guide, page, visit]);

  const moveHistory = useCallback(
    (offset: -1 | 1) => {
      if (
        !historyEnabled ||
        !(offset === -1 ? canGoBack : canGoForward) ||
        document.querySelector('.sd-dialog-layer[data-visible="true"]')
      )
        return;
      setSelectedTask(undefined);
      step(offset);
    },
    [canGoBack, canGoForward, historyEnabled, step],
  );

  useEffect(() => {
    if (!historyEnabled) return;
    const keydown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        !event.ctrlKey ||
        event.shiftKey ||
        event.altKey ||
        event.metaKey ||
        event.isComposing ||
        (event.code !== "BracketLeft" && event.code !== "BracketRight")
      )
        return;
      event.preventDefault();
      moveHistory(event.code === "BracketLeft" ? -1 : 1);
    };
    const auxclick = (event: MouseEvent) => {
      if (event.defaultPrevented || (event.button !== 3 && event.button !== 4))
        return;
      event.preventDefault();
      moveHistory(event.button === 3 ? -1 : 1);
    };
    window.addEventListener("keydown", keydown);
    window.addEventListener("auxclick", auxclick);
    return () => {
      window.removeEventListener("keydown", keydown);
      window.removeEventListener("auxclick", auxclick);
    };
  }, [historyEnabled, moveHistory]);

  useEffect(
    () =>
      subscribeSessionDeletions((id) => {
        bootstrapGeneration.current += 1;
        setBootstrap((previous) =>
          previous
            ? {
                ...previous,
                conversations: previous.conversations.filter(
                  (item) => item.id !== id,
                ),
                tasks: previous.tasks.filter(
                  (item) => item.conversationId !== id,
                ),
              }
            : previous,
        );
        forget(id);
        if (currentConversation.current !== id) return;
        setSelectedTask(undefined);
        setDetailsOpen(false);
      }),
    [forget],
  );

  useEffect(() => {
    if (!releaseNotesOpen || guide !== "idle") return;
    localStorage.setItem("pudding-version", __APP_VERSION__);
  }, [releaseNotesOpen, guide]);

  const reload = useCallback(async () => {
    const generation = ++bootstrapGeneration.current;
    try {
      const value = await api.bootstrap();
      if (generation !== bootstrapGeneration.current) return;
      if (window.__PUDDING_DESKTOP__) {
        const legacyKey = usageGuideKey(value.configPath);
        if (localStorage.getItem(legacyKey) === "true") {
          if (!value.onboarding.usageGuideCompleted) {
            // 从旧桌面窗口迁移已完成的使用引导，等宿主确认后再清理旧记录。
            const migrated = await api
              .completeUsageGuide()
              .catch(() => undefined);
            if (migrated?.completed)
              value.onboarding.usageGuideCompleted = true;
          }
          if (value.onboarding.usageGuideCompleted)
            localStorage.removeItem(legacyKey);
        }
      }
      if (generation !== bootstrapGeneration.current) return;
      bootstrapGeneration.current += 1;
      setBootstrap(value);
      setLoadFailed(false);
      loadMessage.dismiss();
    } catch (reason) {
      if (generation !== bootstrapGeneration.current) return;
      bootstrapGeneration.current += 1;
      setLoadFailed(true);
      loadMessage.error(readError(reason));
    }
  }, [loadMessage]);

  const bridgeVisible = bootstrap ? hostPluginEnabled(bootstrap) : false;
  useEffect(() => {
    if (!bridgeVisible) return;
    return watchBridgeStatus({
      read: api.bridgeStatus,
      generation: () => bootstrapGeneration.current,
      publish: (bridge) =>
        setBootstrap((previous) => applyBridgeStatus(previous, bridge)),
    });
  }, [bridgeVisible]);

  // 外部插件在后台恢复后，拉取它重新注册的工具和技能。手动接入前不会有状态条目。
  const restored = bootstrap?.plugins.find(
    (plugin) =>
      plugin.configurableConnection &&
      !plugin.managedConnection &&
      (plugin.status === "failed" || plugin.status === "disconnected") &&
      Object.hasOwn(bootstrap.bridge.connections ?? {}, plugin.manifest.id) &&
      !bootstrap.plugins.some(
        (other) =>
          other.manifest.id === plugin.manifest.id &&
          other.status === "enabled",
      ),
  )?.manifest.id;
  useEffect(() => {
    if (restored) void reload();
  }, [restored, reload]);

  useEffect(() => {
    void reload();
    restoreTheme();
    restoreLocale();
    if (Boolean((window as { __VIDEO__?: unknown }).__VIDEO__)) {
      document.documentElement.dataset.reducedMotion = "true";
    } else {
      delete document.documentElement.dataset.reducedMotion;
    }
    localStorage.removeItem("pudding-reduced-motion");
  }, [reload]);

  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState === "visible") void reload();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, [reload]);

  useEffect(
    // 急停热键：掐掉运行后壳会把窗口带回前台，这里只负责告知。
    () =>
      subscribeNativeEvents((name, payload) => {
        if (name === "panicStop") {
          const stopped =
            payload && typeof payload === "object" && "stopped" in payload
              ? Number(payload.stopped)
              : 1;
          appMessage.info(
            stopped === 0 ? t.app.panicStopIdle : t.app.panicStop,
          );
        }
        if (
          name === "trayError" &&
          payload &&
          typeof payload === "object" &&
          "message" in payload
        ) {
          appMessage.error(String(payload.message));
        }
        if (name === "openSettings") setPage("settings");
        if (name === "openHelp") {
          setReleaseNotesTab("guide");
          setReleaseNotesOpen(true);
        }
      }),
    [appMessage, setPage, t],
  );

  useEffect(() => {
    // 「使用说明」「版本与更新」等入口：detail 指定要打开的标签页。
    const open = (event: Event) => {
      const tab = (event as CustomEvent<string>).detail;
      setReleaseNotesTab(typeof tab === "string" ? tab : "changelog");
      setReleaseNotesOpen(true);
    };
    window.addEventListener("pudding:open-release-notes", open);
    return () => window.removeEventListener("pudding:open-release-notes", open);
  }, []);

  useEffect(
    () =>
      subscribeConversationTitles((id, runId, title) => {
        setBootstrap((previous) => {
          const entry = previous?.conversations.find((item) => item.id === id);
          if (!previous || !entry || entry.titleRunId !== runId)
            return previous;
          return {
            ...previous,
            conversations: previous.conversations.map((item) =>
              item === entry
                ? { ...entry, title: title ?? entry.title, titleRunId: null }
                : item,
            ),
          };
        });
      }),
    [],
  );

  useEffect(() => {
    // 运行列表靠会话事件推进，不定时打 task.list。
    return subscribeRuns((task) => {
      const problem =
        !isRunning(task) &&
        ["failed", "partial", "blocked"].includes(task.state)
          ? task.error || task.result
          : undefined;
      if (
        problem &&
        reportedRuns.current.get(task.id) !== problem &&
        (currentPage.current !== "chat" ||
          currentConversation.current !== task.conversationId)
      ) {
        reportedRuns.current.set(task.id, problem);
        runMessage.error(problem);
      }
      setBootstrap((previous) => {
        if (!previous) return previous;
        const tasks = previous.tasks.some((item) => item.id === task.id)
          ? previous.tasks.map((item) => (item.id === task.id ? task : item))
          : [task, ...previous.tasks];
        return { ...previous, tasks };
      });
      if (isRunning(task)) watchTasks([task]);
    });
  }, [runMessage]);

  useEffect(() => {
    if (bootstrap) watchTasks(bootstrap.tasks);
  }, [bootstrap]);

  useEffect(() => {
    const saved = () => void reload();
    const models = () => setPage("models");
    window.addEventListener("pudding:open-models", models);
    window.addEventListener("pudding:shortcut-saved", saved);
    return () => {
      window.removeEventListener("pudding:shortcut-saved", saved);
      window.removeEventListener("pudding:open-models", models);
    };
  }, [reload, setPage]);

  const shortcuts =
    bootstrap?.workflows.filter(
      (task) =>
        task.shortcut &&
        task.state !== "deleted" &&
        (page === "tasks" ||
          (page === "chat" &&
            conversation &&
            task.sourceConversationId === conversation &&
            !task.sourceDeleted)),
    ) ?? [];
  const showShortcutEntry = page === "chat" && shortcuts.length > 0;
  // 对话页的「快捷任务」列表只跟开关走；「任务详情」只跟用户点开的选中项走，
  // 没有选中项的列表不随切页、历史导航带到快捷任务页。
  const detailVisible =
    selectedTask !== undefined &&
    shortcuts.some((task) => task.id === selectedTask);
  const panelOpen =
    page === "tasks"
      ? detailVisible
      : showShortcutEntry && (detailsOpen || detailVisible);

  useEffect(() => {
    if (page === "chat" && detailsOpen && !showShortcutEntry) {
      setSelectedTask(undefined);
      setDetailsOpen(false);
    }
  }, [page, detailsOpen, showShortcutEntry]);

  if (!bootstrap) {
    if (loadFailed && isLanPage())
      return <LanAccess onRetry={() => void reload()} />;
    return (
      <div className="product-loading">
        <h1>
          <Wordmark />
        </h1>
        <div className="product-loading-state">
          {loadFailed ? (
            <Button
              type="button"
              variant="primary"
              onClick={() => void reload()}
            >
              {t.common.retry}
            </Button>
          ) : (
            <p role="status">{t.app.loading}</p>
          )}
        </div>
      </div>
    );
  }

  const openConversation = (id: string, replace = false) => {
    setSelectedTask(undefined);
    if (!id) setDetailsOpen(false);
    visit({ page: "chat", conversationId: id || undefined }, replace);
  };

  const hostOn = hostPluginEnabled(bootstrap);
  const visiblePage = page === "bridge" && !hostOn ? "settings" : page;
  const openTaskPlugins = () => {
    setSelectedTask(undefined);
    setDetailsOpen(false);
    visit({ page: "extensions", extensionsTab: "plugins" });
  };
  const closeDetails = () => {
    setSelectedTask(undefined);
    setDetailsOpen(false);
  };
  const openSchedule = (task: TaskSummary) => {
    setScheduleTask(task);
    closeDetails();
    setPage("schedules");
  };

  return (
    <AppShell
      bootstrap={bootstrap}
      page={visiblePage}
      conversationId={conversation}
      detailsOpen={panelOpen}
      details={
        <DetailsPanel
          key={visiblePage === "tasks" ? "tasks" : `chat:${conversation ?? ""}`}
          shortcuts={shortcuts}
          bootstrap={bootstrap}
          selectedTask={selectedTask}
          onSelectTask={setSelectedTask}
          onOpenConversation={openConversation}
          onConnectTools={openTaskPlugins}
          onSchedule={openSchedule}
          reload={reload}
          onClose={closeDetails}
        />
      }
      onPage={(next) => {
        setPage(next);
      }}
      onConnection={(id) => {
        if (!id) return openTaskPlugins();
        setConnectionTarget({ id });
        setPage("bridge");
      }}
      onExitSettings={() => {
        if (guide === "model") setGuide("idle");
        exitSettings();
      }}
      onNew={() => openConversation("")}
      onConversation={openConversation}
      onToggleDetails={
        showShortcutEntry
          ? () => {
              // 按侧栏的实际显示状态切换：关闭时一并清掉详情选中项。
              setSelectedTask(undefined);
              setDetailsOpen(!panelOpen);
            }
          : undefined
      }
      reload={reload}
      composingNewChat={composingNewChat}
      navigation={{
        canGoBack: historyEnabled && canGoBack,
        canGoForward: historyEnabled && canGoForward,
        onBack: () => moveHistory(-1),
        onForward: () => moveHistory(1),
      }}
      usageGuideOpen={guide === "usage" || guide === "firstUsage"}
      onUsageGuideClose={(reason) => {
        if (reason === "complete") {
          bootstrapGeneration.current += 1;
          setBootstrap(
            (previous) =>
              previous && {
                ...previous,
                onboarding: {
                  ...previous.onboarding,
                  usageGuideCompleted: true,
                },
              },
          );
          setGuide(
            guide === "firstUsage" && !bootstrap.onboarding?.aiSetupCompleted
              ? "modelIntro"
              : "idle",
          );
        } else setGuide("idle");
      }}
    >
      <MotionSwitch
        viewKey={isSettingsPage(visiblePage) ? "settings" : visiblePage}
      >
        {visiblePage === "chat" ? (
          <ChatPage
            bootstrap={bootstrap}
            conversationId={conversation}
            onConversation={(id) => openConversation(id, !conversation)}
            reload={reload}
            onComposerDraft={setComposingNewChat}
            onOpenModels={() => setPage("models")}
          />
        ) : visiblePage === "tasks" ? (
          <TasksPage
            bootstrap={bootstrap}
            onSchedule={openSchedule}
            reload={reload}
            onOpenConversation={openConversation}
            onOpenTask={(task: TaskSummary) => setSelectedTask(task.id)}
            onConnectTools={openTaskPlugins}
          />
        ) : visiblePage === "schedules" ? (
          <SchedulesPage
            bootstrap={bootstrap}
            reload={reload}
            initialTask={scheduleTask}
            onConsumed={() => setScheduleTask(undefined)}
          />
        ) : visiblePage === "memory" ? (
          <MemoryPage bootstrap={bootstrap} />
        ) : visiblePage === "extensions" ? (
          <ExtensionsPage
            bootstrap={bootstrap}
            reload={reload}
            tab={extensionsTab}
            onTab={(tab) => visit({ extensionsTab: tab })}
            onOpenHost={() => setPage("bridge")}
          />
        ) : (
          <SettingsPage
            modelGuideRequested={guide === "model"}
            onModelGuideStart={() => setGuide("model")}
            onModelGuideClose={(reason) => {
              setGuide("idle");
              if (reason === "complete") {
                appMessage.success(t.aiSetup.completed);
              }
            }}
            bootstrap={bootstrap}
            section={
              visiblePage === "models" ||
              visiblePage === "bridge" ||
              visiblePage === "sponsor" ||
              visiblePage === "about"
                ? visiblePage
                : "settings"
            }
            connectionTarget={connectionTarget}
            onSection={setPage}
            reload={reload}
          />
        )}
      </MotionSwitch>
      <UpdateDialog
        open={releaseNotesOpen && guide === "idle"}
        initialTab={releaseNotesTab}
        onClose={() => setReleaseNotesOpen(false)}
        onStartUsageGuide={() => {
          setReleaseNotesOpen(false);
          const firstUsage =
            !bootstrap.onboarding?.usageGuideCompleted &&
            !bootstrap.onboarding?.aiSetupCompleted;
          setGuide(firstUsage ? "firstUsage" : "usage");
        }}
      />
      <AiSetupWelcome
        open={guide === "modelIntro"}
        onStart={() => {
          setPage("models");
          setDetailsOpen(false);
          setGuide("model");
        }}
      />
      <ReleaseNotifications paused={releaseNotesOpen || guide !== "idle"} />
    </AppShell>
  );
}
