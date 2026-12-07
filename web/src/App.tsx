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
import { AiSetupWelcome } from "./app/AiSetupWelcome";
import { restoreTheme } from "./appearance";
import { restoreLocale } from "./appearance/locale";
import {
  isRunning,
  readError,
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
  const [page, setPage] = useState<Page>("chat");
  const currentPage = useRef(page);
  currentPage.current = page;
  const [extensionsTab, setExtensionsTab] = useState<"skills" | "plugins">(
    "skills",
  );
  const [conversation, setConversation] = useState<string | undefined>();
  const currentConversation = useRef(conversation);
  currentConversation.current = conversation;
  const [bootstrap, setBootstrap] = useState<Bootstrap>();
  const bootstrapGeneration = useRef(0);
  // 快捷任务侧栏只在用户点开时出现，启动一律收起，也不记忆开关状态。
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [selectedTask, setSelectedTask] = useState<string>();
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
  const [aiSetup, setAiSetup] = useState<
    "pending" | "welcome" | "configuring" | "idle"
  >("pending");
  const aiSetupScope = useRef("");

  useEffect(() => {
    if (!bootstrap) return;
    const key = bootstrap.configPath;
    if (aiSetupScope.current === key) return;
    aiSetupScope.current = key;
    if (!bootstrap.onboarding?.aiSetupCompleted) {
      setAiSetup("welcome");
      setReleaseNotesOpen(false);
    } else setAiSetup("idle");
  }, [bootstrap]);

  useEffect(() => {
    if (aiSetup !== "configuring" || page === "models") return;
    setPage("models");
  }, [aiSetup, page]);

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
        if (currentConversation.current !== id) return;
        setConversation(undefined);
        setSelectedTask(undefined);
        setDetailsOpen(false);
      }),
    [],
  );

  useEffect(() => {
    if (!releaseNotesOpen || aiSetup !== "idle") return;
    localStorage.setItem("pudding-version", __APP_VERSION__);
  }, [releaseNotesOpen, aiSetup]);

  const reload = useCallback(async () => {
    const generation = ++bootstrapGeneration.current;
    try {
      const value = await api.bootstrap();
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
    [appMessage, t],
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
  }, [reload]);

  if (!bootstrap) {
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

  const openConversation = (id: string) => {
    setConversation(id || undefined);
    setSelectedTask(undefined);
    if (!id) setDetailsOpen(false);
    setPage("chat");
  };

  const hostOn = hostPluginEnabled(bootstrap);
  const visiblePage = page === "bridge" && !hostOn ? "settings" : page;
  const openConnect = () => {
    setSelectedTask(undefined);
    setDetailsOpen(false);
    if (hostOn) setPage("bridge");
    else {
      setExtensionsTab("plugins");
      setPage("extensions");
    }
  };
  const openSchedule = (task: TaskSummary) => {
    setScheduleTask(task);
    setDetailsOpen(false);
    setPage("schedules");
  };

  return (
    <AppShell
      bootstrap={bootstrap}
      page={visiblePage}
      conversationId={conversation}
      detailsOpen={detailsOpen}
      details={
        <DetailsPanel
          bootstrap={bootstrap}
          selectedTask={selectedTask}
          onSelectTask={setSelectedTask}
          onOpenConversation={openConversation}
          onConnectTools={openConnect}
          onSchedule={openSchedule}
          reload={reload}
          onClose={() => setDetailsOpen(false)}
        />
      }
      onPage={(next) => {
        setPage(next);
      }}
      onNew={() => {
        setConversation(undefined);
        setSelectedTask(undefined);
        setDetailsOpen(false);
        setPage("chat");
      }}
      onConversation={openConversation}
      onToggleDetails={() => {
        if (!detailsOpen) setSelectedTask(undefined);
        setDetailsOpen(!detailsOpen);
      }}
      reload={reload}
      composingNewChat={composingNewChat}
    >
      <MotionSwitch
        viewKey={
          visiblePage === "chat"
            ? "chat"
            : visiblePage === "tasks"
              ? "tasks"
              : visiblePage === "schedules"
                ? "schedules"
                : visiblePage === "extensions"
                  ? "extensions"
                  : visiblePage === "memory"
                    ? "memory"
                    : "settings"
        }
      >
        {visiblePage === "chat" ? (
          <ChatPage
            bootstrap={bootstrap}
            conversationId={conversation}
            onConversation={openConversation}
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
            onOpenTask={(task: TaskSummary) => {
              setSelectedTask(task.id);
              setDetailsOpen(true);
            }}
            onConnectTools={openConnect}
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
            onTab={setExtensionsTab}
            onOpenHost={() => setPage("bridge")}
          />
        ) : (
          <SettingsPage
            modelGuideRequested={aiSetup === "configuring"}
            onModelGuideStart={() => setAiSetup("configuring")}
            onModelGuideClose={(reason) => {
              if (reason === "complete") {
                setAiSetup("idle");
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
            onSection={setPage}
            reload={reload}
          />
        )}
      </MotionSwitch>
      <UpdateDialog
        open={releaseNotesOpen && aiSetup === "idle"}
        initialTab={releaseNotesTab}
        onClose={() => setReleaseNotesOpen(false)}
      />
      <AiSetupWelcome
        open={aiSetup === "welcome"}
        onStart={() => {
          setPage("models");
          setDetailsOpen(false);
          setAiSetup("configuring");
        }}
      />
      <ReleaseNotifications paused={releaseNotesOpen || aiSetup !== "idle"} />
    </AppShell>
  );
}
