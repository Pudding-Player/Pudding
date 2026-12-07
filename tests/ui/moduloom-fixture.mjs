/** Run inside a fresh browser context. All requests stay in this in-memory fixture. */
export function installPuddingFixture({ theme, version, state, frameless = false, longConversation = false }) {
  if (window !== window.top) return;
  localStorage.setItem("pudding-theme", theme);
  localStorage.setItem("pudding-version", version);
  localStorage.setItem("pudding-locale", "zh");
  localStorage.setItem("pudding-sidebar-collapsed", "false");
  if (state !== "onboarding") {
    localStorage.setItem("pudding-usage-guide:fixture/config.json", "true");
  }
  if (frameless) window.__PUDDING_FRAMELESS__ = true;
  window.__TRAY_STATE__ = { dark: theme === "dark", active: true, bridge: true };
  const empty = state === "empty";
  const sampleTitle = "整理每周保存的采集路线和运行顺序。";
  const bridge = { enabled: true, connected: true, baseUrl: "http://127.0.0.1:19990" };
  const conversation = (id, title) => ({
    id, title, createdAt: "2026-10-16T09:00:00Z", updatedAt: "2026-10-16T09:10:00Z",
  });
  const history = longConversation ? Array.from({ length: 18 }, (_, index) => {
    const runId = `history-${index + 1}`;
    const callId = `${runId}-lookup`;
    const createdAt = "2026-10-16T09:00:00Z";
    return [
      { role: "user", runId, createdAt, content: `继续核对第 ${index + 1} 个计划任务。` },
      {
        role: "assistant", runId, createdAt, content: "核对当前执行项。",
        toolCalls: [{ id: callId, name: "scheduler.list", arguments: {} }],
      },
      { role: "tool", runId, createdAt, toolCallId: callId, content: '{"items":[]}' },
      {
        role: "assistant", runId, createdAt: "2026-10-16T09:02:15Z",
        content: "已核对任务配置。\n\n- 已检查执行顺序和定时时间。\n- 已保存结果和下一次运行所需的数据。",
      },
    ];
  }).flat() : null;
  const shortcut = {
    id: "shortcut-fixture", name: "采集路线", description: sampleTitle,
    state: "readyUnverified", runnable: true, actionLabel: "运行", pinned: false, zeroToken: true,
    sourceDeleted: false, publishedRevision: 1,
    shortcut: { applicationName: "BetterGI", targetName: "采集路线组", prepare: [], action: { tool: "demo.run", arguments: {} } },
  };
  const binding = { kind: "shortcut", shortcutId: shortcut.id, expectedPublishedRevision: 1 };
  const schedule = {
    id: "schedule-fixture", revision: 1, name: "每日采集", enabled: true, registration: "verified",
    trigger: { kind: "daily", localTimes: ["09:30"] },
    entries: [
      { entryId: "one", title: shortcut.name, binding },
      { entryId: "two", title: "运行后整理较长名称的任务结果并确认日志已保存", binding },
    ],
  };
  const bootstrap = {
    configPath: "fixture/config.json", onboarding: { aiSetupCompleted: state !== "onboarding" },
    models: empty ? [] : [{ id: "model", model: "demo-model", name: "本地演示模型", protocol: "openai-chat", active: true, baseUrl: "https://model.invalid/v1" }],
    conversations: empty ? [] : [
      conversation("route", "采集路线配置"),
      conversation("other", "长标题对话：整理每天的任务和已有运行配置"),
    ],
    conversationGroups: { groups: [], membership: {}, order: [] },
    tasks: [], strategies: [], workflows: empty ? [] : [shortcut],
    operations: [], resources: [], diagnostics: [], notifications: [], tools: [],
    skills: [{ name: "create-schedule", description: "创建一项定时任务", source: "product", tags: [], available: true }],
    plugins: [
      { manifest: { id: "bgi", name: "BetterGI", version: "1.0.0" }, status: "enabled", configuredEnabled: true, host: true },
      { manifest: { id: "windows-scheduler", name: "计划任务", version: "1.0.0" }, status: "enabled", configuredEnabled: true },
    ],
    bridge,
  };
  const release = {
    currentVersion: version, currentChannel: "stable", channel: "stable",
    analyticsEnabled: false, automaticUpdates: false, downloaded: false, release: null,
    update: { phase: "idle", received: 0, total: 0, source: null, error: null },
  };
  const software = {
    connected: bridge.connected, configured: true, packages: [],
    preferences: { autoConnect: false, launch: false, reconnect: true, closeLaunched: false },
  };
  let memory = { enabled: true, revision: 1 };
  const reads = {
    bootstrap, "bridge.status": bridge, "bridge.catalog": { total: 0, items: [] },
    "bridge.recoveryList": { records: [], runningTargets: [] },
    "memory.list": { entries: [] },
    "task.list": [], "events.read": { events: [] }, "model.list": { models: [] },
    "release.state": release, "release.check": release,
    "scheduler.list": { items: empty ? [] : [schedule] },
    "scheduler.actions.list": { items: [{ id: shortcut.id, title: shortcut.name, content: sampleTitle, binding, available: true }], total: 1, nextOffset: null },
    "scheduler.history": { items: [] },
    "softwareSupport.status": software, "softwareSupport.refresh": software,
    "config.read": { path: bootstrap.configPath, content: '{\n  "language": "zh"\n}' },
    "tray.state": { enabled: true },
  };
  const failures = {
    "config.write": "模拟校验失败，配置尚未保存。",
    "task.submit": "模拟连接失败，草稿已保留。",
    "softwareSupport.connect": "模拟连接失败，请重试。",
  };
  window.ipc = {
    postMessage(text) {
      const request = JSON.parse(text);
      if (!request.id) return;
      if (frameless && ["window.minimize", "window.toggleMaximize", "window.close"].includes(request.method)) {
        document.documentElement.dataset.qaWindowAction = request.method;
        if (request.method === "window.toggleMaximize") window.__puddingWindow?.({ maximized: true });
        return;
      }
      // The product declares the native receiver after loading its bundle.
      window.setTimeout(() => {
        const failure = failures[request.method];
        let result = reads[request.method] ?? {};
        if (request.method === "memory.state") {
          result = memory;
        } else if (request.method === "memory.setEnabled") {
          memory = { enabled: request.params.enabled, revision: memory.revision + 1 };
          result = memory;
        } else if (request.method === "onboarding.completeAiSetup") {
          bootstrap.onboarding.aiSetupCompleted = true;
          result = { completed: true };
        } else if (request.method === "conversation.get") {
          result = {
            conversation: bootstrap.conversations.find((item) => item.id === request.params.id),
            messages: (request.params.id === "other" && history) ||
              [{ id: "intro", role: "assistant", content: sampleTitle }],
            tasks: [],
          };
        }
        window.__puddingReceive?.({
          kind: "response", id: request.id, ok: !failure, result,
          ...(failure ? { error: { message: failure } } : {}),
        });
      }, request.method === "events.read" ? 250 :
        request.method === "conversation.get" && request.params.id === "other" && history ? 180 : 12);
    },
  };
}
