import "./runtime.mjs";
// Sidebar regression with fake IPC; never deletes real conversations or calls BGI.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import { chromium } from "playwright";

const root = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);
let server;
let browser;
let releaseDeletion;
try {
  server = await createServer({
    root: path.join(root, "web"),
    configFile: path.join(root, "vite.config.ts"),
    logLevel: "silent",
    server: { host: "127.0.0.1", port: 0 },
  });
  await server.listen();
  const port = server.httpServer.address().port;
  console.log(
    JSON.stringify({ port, cleanup: "finally closes Vite and Chromium" }),
  );
  browser = await chromium.launch({
    headless: true,
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
  });
  const page = await browser.newPage({
    viewport: { width: 1100, height: 760 },
  });
  const title = "帮我把植绒草那个配置组删一下，以后我不采了，留着碍事";
  let conversations = ["first", "second", "nested"].map((id) => ({
    id,
    title,
    createdAt: "2026-09-27T00:00:00Z",
    updatedAt: "2026-09-27T00:00:00Z",
  }));
  let mode = "fullAccess";
  let showRunningStatus = true;
  let failPreview = false;
  let deletionGate;
  const deletionRequests = [];
  const taskDeletionRequests = [];
  let workflows = [
    {
      id: "task",
      name: "保留的快捷任务",
      description: "运行指定的采集任务",
      shortcut: {
        applicationName: "BetterGI",
        targetName: "指定的采集组",
        prepare: [],
        action: { tool: "fixture.run", arguments: { name: "指定的采集组" } },
      },
      state: "draft",
      stateLabel: "草稿",
      actionLabel: "查看",
      runnable: false,
      pinned: false,
      sourceConversationId: "second",
      sourceTitleSnapshot: title,
      sourceDeleted: false,
      modelUsage: "none",
      zeroToken: false,
      nodeCount: 1,
      updatedAt: "2026-09-27T00:00:00Z",
    },
  ];
  const bootstrap = () => ({
    configPath: "fixture/config.json",
    models: [],
    skills: [],
    tools: [],
    runtimeToolLabels: {},
    plugins: [],
    conversations,
    tasks: showRunningStatus
      ? conversations.map((entry) => ({
          id: `run-${entry.id}`,
          conversationId: entry.id,
          prompt: "fixture",
          state: "deciding",
          createdAt: entry.createdAt,
          updatedAt: entry.updatedAt,
        }))
      : [],
    strategies: [],
    workflows,
    operations: [],
    resources: [],
    diagnostics: [],
    notifications: [],
    conversationGroups: {
      groups: [{ id: "group", name: "分组", collapsed: false }],
      membership: { nested: "group" },
      order: ["first", "second", "nested"],
    },
    permission: {
      mode,
      label: "允许执行",
      levels: [{ value: mode, label: mode, description: "fixture" }],
    },
    bridge: {
      enabled: false,
      connected: false,
      baseUrl: "fixture",
      launchSilently: true,
    },
  });
  await page.addInitScript(
    (version) => {
      localStorage.setItem("pudding-version", version);
      localStorage.setItem("pudding-locale", "zh");
      localStorage.setItem("pudding-theme", "dark");
      localStorage.setItem("pudding-sidebar-width", "248");
    },
    JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"))
      .version,
  );
  await page.route("**/ipc", async (route) => {
    const request = route.request().postDataJSON();
    let result = {};
    if (request.method === "bootstrap") result = bootstrap();
    if (request.method === "workflow.list") result = workflows;
    if (request.method === "workflow.delete") {
      taskDeletionRequests.push(request.params);
      workflows = [];
      result = { deleted: true };
    }
    if (request.method === "conversation.get")
      result = {
        id: request.params.id,
        messages: [
          { role: "assistant", content: `对话内容 ${request.params.id}` },
        ],
      };
    if (request.method === "events.read") result = { events: [] };
    if (request.method === "conversation.delete") {
      deletionRequests.push(request.params);
      if (failPreview && !request.params.confirmed) {
        failPreview = false;
        await route.fulfill({
          contentType: "application/json",
          body: JSON.stringify({
            id: request.id,
            ok: false,
            error: { message: "预览删除失败，请重试" },
          }),
        });
        return;
      }
      if (request.params.confirmed) {
        if (deletionGate) {
          deletionGate.started();
          await deletionGate.wait;
          deletionGate = undefined;
        }
        conversations = conversations.filter(
          (entry) => entry.id !== request.params.id,
        );
        result = { deleted: true };
      } else {
        result = {
          requiresConfirmation: true,
          affects: { title, taskCount: 2 },
          keeps: "快捷任务保留",
        };
      }
    }
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({ id: request.id, ok: true, result }),
    });
  });
  await page.goto(`http://127.0.0.1:${port}`);
  const row = (id) =>
    page.locator(`[data-sd-slot="conversation"][data-sd-id="${id}"]`);
  await row("first").waitFor();
  const measure = (id) =>
    row(id).evaluate((node) => {
      const rect = (element) => {
        const box = element.getBoundingClientRect();
        return {
          x: box.x,
          y: box.y,
          width: box.width,
          height: box.height,
          right: box.right,
          bottom: box.bottom,
        };
      };
      return {
        row: rect(node),
        title: rect(node.querySelector(".app-conversation-title")),
        actions: rect(node.querySelector(".app-conversation-actions")),
        status: rect(node.querySelector(".conversation-status")),
        buttons: [
          ...node.querySelectorAll(".app-conversation-actions button"),
        ].map(rect),
      };
    });
  const geometryCases = [];
  for (const width of process.argv.includes("--deletion-only")
    ? []
    : [248, 200, 480]) {
    await page.evaluate(
      (value) => localStorage.setItem("pudding-sidebar-width", String(value)),
      width,
    );
    await page.reload();
    await row("first").waitFor();
    for (const id of ["first", "second", "nested"]) {
      await page.locator("textarea").hover();
      const before = await measure(id);
      await row(id).hover();
      await page.waitForTimeout(220);
      const after = await measure(id);
      if (
        width === 248 &&
        id === "first" &&
        process.env.SIDEBAR_SCREENSHOT_PATH
      ) {
        await page
          .locator(".app-conversations")
          .screenshot({ path: process.env.SIDEBAR_SCREENSHOT_PATH });
      }
      assert(
        before.actions.width === 0 &&
          Math.abs(before.row.right - before.title.right - 10) < 0.5 &&
          before.title.width - after.title.width >= after.actions.width,
        "hidden actions reserve title space or fail to make room on hover",
      );
      assert.equal(
        before.row.height,
        after.row.height,
        "hover changed row height",
      );
      const center = (box) => box.y + box.height / 2;
      assert(
        Math.abs(center(after.status) - center(after.row)) < 0.5,
        "running dot is not vertically centered",
      );
      assert(
        Math.abs(after.status.x - after.row.x - 10) < 0.5,
        "running dot is not at the row's leading edge",
      );
      assert(
        Math.abs(before.status.x - after.status.x) < 0.5,
        "hover moved the running dot",
      );
      assert(
        after.status.right <= after.title.x,
        "running dot overlaps the title",
      );
      assert(after.title.right <= after.actions.x, "actions cover the title");
      for (const button of after.buttons) {
        assert(
          button.x >= after.row.x && button.right <= after.row.right,
          "action outside row horizontally",
        );
        assert(
          button.y >= after.row.y && button.bottom <= after.row.bottom,
          "action outside row vertically",
        );
      }
      geometryCases.push({
        width,
        id,
        gap: after.actions.x - after.title.right,
      });
    }
  }
  console.log(JSON.stringify({ geometryCases }));
  showRunningStatus = false;
  await page.reload();
  await row("first").waitFor();
  await row("first").locator(":scope > button").click();
  await page.getByText("对话内容 first", { exact: true }).waitFor();
  await row("first").hover();
  await row("first")
    .getByRole("button", { name: "删除对话", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "删除对话", exact: true });
  await dialog.waitFor({ timeout: 3000 });
  assert.equal(
    deletionRequests.filter((request) => request.confirmed).length,
    0,
    "clicked delete must only preview, even in fullAccess",
  );
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await page.waitForTimeout(300);
  assert.equal(await row("first").count(), 1);
  assert(await page.getByText("对话内容 first", { exact: true }).isVisible());
  assert.equal(
    deletionRequests.filter((request) => request.confirmed).length,
    0,
  );
  await row("first").hover();
  await row("first")
    .getByRole("button", { name: "删除对话", exact: true })
    .click();
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "删除对话", exact: true }).click();
  await row("first").waitFor({ state: "detached" });
  await page.getByRole("heading", { name: "开始一项新任务" }).waitFor();
  assert(await page.locator(".chat-workspace.is-welcome").isVisible());
  assert.equal(
    await page.getByText("对话内容 first", { exact: true }).count(),
    0,
  );
  assert.equal(
    await page.locator(".app-shell").getAttribute("data-details"),
    "false",
  );
  const screenshots = process.argv.includes("--screenshots")
    ? path.join(root, "target/.tmp/delete-home")
    : null;
  if (screenshots) {
    fs.mkdirSync(screenshots, { recursive: true });
    for (const [name, width, height] of [
      ["wide", 1440, 900],
      ["narrow", 980, 700],
    ]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(350);
      await page.screenshot({ path: path.join(screenshots, `${name}.png`) });
    }
    await page.setViewportSize({ width: 1100, height: 760 });
  }
  assert.equal(
    deletionRequests.filter((request) => request.confirmed).length,
    1,
  );
  assert.equal(await row("second").count(), 1);
  mode = "fullAccess";
  await page.reload();
  await page
    .locator(".app-nav")
    .getByRole("button", { name: "快捷任务", exact: true })
    .click();
  await page
    .locator(".app-view")
    .getByRole("button", { name: "保留的快捷任务 的更多操作", exact: true })
    .click();
  await page.getByRole("menuitem", { name: "删除任务", exact: true }).click();
  const taskDialog = page.getByRole("dialog", {
    name: "删除快捷任务",
    exact: true,
  });
  await taskDialog.waitFor();
  assert.equal(
    taskDeletionRequests.length,
    0,
    "task page bypassed confirmation",
  );
  await taskDialog.getByRole("button", { name: "取消", exact: true }).click();
  await page.waitForTimeout(300);
  await row("second").locator(":scope > button").click();
  await page.locator("[data-details-trigger]").click();
  await page
    .locator(".details-panel")
    .getByRole("button", { name: "保留的快捷任务 的更多操作", exact: true })
    .click();
  await page.getByRole("menuitem", { name: "删除任务", exact: true }).click();
  await taskDialog.waitFor();
  assert.equal(
    taskDeletionRequests.length,
    0,
    "details panel bypassed confirmation",
  );
  await taskDialog.getByRole("button", { name: "删除", exact: true }).click();
  await page.waitForFunction(
    () => !document.querySelector(".details-panel .task-card"),
  );
  assert.equal(taskDeletionRequests.length, 1);
  assert.equal(await row("nested").count(), 1);
  for (const nextMode of ["askEach", "planOnly"]) {
    mode = nextMode;
    await page.reload();
    await row("nested").hover();
    await row("nested")
      .getByRole("button", { name: "删除对话", exact: true })
      .click();
    await dialog.waitFor();
    assert.equal(
      deletionRequests.filter((request) => request.confirmed).length,
      1,
    );
    await page.keyboard.press("Escape");
    await page.waitForTimeout(300);
    assert.equal(await row("nested").count(), 1);
  }
  failPreview = true;
  await row("second").hover();
  await row("second")
    .getByRole("button", { name: "删除对话", exact: true })
    .click();
  await page.getByText("预览删除失败，请重试", { exact: true }).waitFor();
  assert.equal(
    deletionRequests.filter((request) => request.confirmed).length,
    1,
  );
  assert.equal(await row("second").count(), 1);
  // 删除请求发出后切到另一对话，迟到的删除响应不得重置新页面或草稿。
  await row("nested").locator(":scope > button").click();
  await page.getByText("对话内容 nested", { exact: true }).waitFor();
  const started = new Promise((resolve) => {
    deletionGate = {
      started: resolve,
      wait: new Promise((release) => {
        releaseDeletion = release;
      }),
    };
  });
  await row("nested").hover();
  await row("nested")
    .getByRole("button", { name: "删除对话", exact: true })
    .click();
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "删除对话", exact: true }).click();
  await started;
  await row("second").locator(":scope > button").click();
  await page.getByText("对话内容 second", { exact: true }).waitFor();
  await page.locator("textarea").fill("保留当前对话草稿");
  releaseDeletion();
  await row("nested").waitFor({ state: "detached" });
  assert(await page.getByText("对话内容 second", { exact: true }).isVisible());
  assert.equal(await page.locator("textarea").inputValue(), "保留当前对话草稿");
  console.log(
    JSON.stringify({
      deletion:
        "all permission modes confirm; cancel and Escape preserve chat; explicit confirmation deletes only the selected chat; preview errors visible",
      deletedCurrentReturnsHome: true,
      backgroundDeletionPreservesCurrentDraft: true,
      realDataTouched: false,
      taskDeletion:
        "task page and details panel also require explicit confirmation in fullAccess",
    }),
  );
} finally {
  releaseDeletion?.();
  await browser?.close();
  await server?.close();
}
