import { uiStylesheetUrl, uiMotionStylesheetUrl } from "./runtime.mjs";
// Real ChatPage/Session/API with controllable IPC. Owned server/browser/cache:
// target/.tmp/composer-interrupt; finally closes processes, root cleans cache.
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
const scratch =
  process.env.PUDDING_UI_CAPTURE_DIR ??
  path.join(root, "target/.tmp/composer-interrupt");
fs.mkdirSync(scratch, { recursive: true });
process.env.TEMP = process.env.TMP = process.env.TMPDIR = scratch;
const states = [
  "deciding",
  "executing",
  "awaitingApproval",
  "awaitingUser",
  "cancelling",
];
const fixture = `
import React from 'react';
import ReactDOM from 'react-dom/client';
import { ChatPage } from '/src/pages/chat/ChatPage.tsx';
import { MessageProvider } from '@pudding/ui/overlay/Message';
import { PREVIEW_PERMISSION } from '/src/ipc/types.ts';
import '${uiStylesheetUrl}';
import '${uiMotionStylesheetUrl}';
const bootstrap = {models:[{id:'m',name:'Model',model:'fixture',active:true}],
conversations:${JSON.stringify([...states, "failure", "switch", "accepted"].map((id) => ({ id, title: id })))},
tools:[], skills:[{name:'create-shortcut',displayName:'创建快捷任务',description:'创建快捷任务',enabled:true,available:true}], tasks:[],permission:PREVIEW_PERMISSION,runtimeToolLabels:{}};
function Fixture() {
 const [id,setId] = React.useState('deciding');
 window.showConv = setId;
 window.currentConv = id;
 return React.createElement('div',{style:{height:'100vh'}},React.createElement(ChatPage,{bootstrap,conversationId:id,onConversation:setId,reload:()=>window.holdReload ? new Promise(()=>{}) : Promise.resolve()}));
}
ReactDOM.createRoot(document.getElementById('root')).render(
 React.createElement(MessageProvider, null, React.createElement(Fixture)));`;
const run = (id) => ({
  id: `run-${id}`,
  conversationId: id,
  prompt: "old",
  source: { kind: "agent" },
  state: states.includes(id) ? id : "deciding",
  createdAt: "2026-10-07T00:00:00Z",
  updatedAt: "2026-10-07T00:00:01Z",
});
const calls = [];
const submissions = () => calls.filter((call) => call.method === "task.submit");
let held;
let server, browser;
try {
  server = await createServer({
    configFile: path.join(root, "vite.config.ts"),
    logLevel: "silent",
    server: { host: "127.0.0.1", port: 0, hmr: false, forwardConsole: false },
  });
  await server.listen();
  const entry = await server.transformRequest("/src/main.tsx");
  const react = entry.code.match(/from "([^"]*\/react\.js\?[^"]*)"/)[1];
  const dom = entry.code.match(
    /from "([^"]*\/react-dom_client\.js\?[^"]*)"/,
  )[1];
  const chat = await server.transformRequest("/src/pages/chat/ChatPage.tsx");
  const message = chat.code.match(/useMessage\s*,?\s*}\s*from\s*"([^"]+)"/)[1];
  browser = await chromium.launch({
    headless: true,
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
  });
  const page = await browser.newPage({
    viewport: { width: 1100, height: 850 },
  });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.addInitScript(() => localStorage.setItem("pudding-locale", "zh"));
  await page.route("**/ipc", async (route) => {
    const request = route.request().postDataJSON();
    calls.push(request);
    const id = request.params?.conversationId ?? request.params?.id;
    let result = {};
    if (request.method === "conversation.get")
      result = {
        id,
        messages: [],
        runs: [run(id)],
        questionRequests:
          id === "awaitingUser"
            ? [
                {
                  runId: `run-${id}`,
                  requestId: "q",
                  questions: [
                    { id: "team", header: "队伍", question: "用哪个队伍？" },
                  ],
                },
              ]
            : [],
      };
    if (request.method === "events.read") {
      const approval = {
        id: "approval",
        runId: `run-${id}`,
        expiresAt: Math.floor(Date.now() / 1000) + 600,
        request: { methodId: "bgi.start_game", arguments: {} },
      };
      const events =
        id === "awaitingApproval"
          ? [
              {
                sequence: 1,
                runId: `run-${id}`,
                kind: "approval.requested",
                data: approval,
              },
            ]
          : [];
      result = {
        events: events.filter((event) => event.sequence > request.params.after),
      };
    }
    if (request.method === "task.submit") {
      if (held) {
        const pending = held;
        await pending.ack;
        held = undefined;
        if (pending.fail) {
          await route.fulfill({
            contentType: "application/json",
            body: JSON.stringify({
              id: request.id,
              ok: false,
              error: { message: "Rejected submission" },
            }),
          });
          return;
        }
      }
      // 补充要求返回原运行，问答和审批仍需用户单独处理。
      result = run(id ?? "accepted");
    }
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({ id: request.id, ok: true, result }),
    });
  });
  await page.route("**/__composer_fixture.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: fixture
        .replace("'react'", JSON.stringify(react))
        .replace("'react-dom/client'", JSON.stringify(dom))
        .replace("'@pudding/ui/overlay/Message'", JSON.stringify(message)),
    }),
  );
  const html = await server.transformIndexHtml(
    "/__fixture",
    '<html data-theme="dark"><body><div id="root"></div><script type="module" src="/__composer_fixture.js"></script></body></html>',
  );
  await page.route("**/__fixture", (route) =>
    route.fulfill({ contentType: "text/html", body: html }),
  );
  await page.goto(
    `http://127.0.0.1:${server.httpServer.address().port}/__fixture`,
  );
  const field = page.locator(".sd-composer-deck textarea");
  const plus = page.getByRole("button", { name: "快捷命令", exact: true });
  const send = page.getByRole("button", { name: "发送", exact: true });
  const add = page.getByRole("button", { name: "补充到当前任务", exact: true });
  const pick = page.getByRole("menuitem", { name: "创建快捷任务" });
  const pending = page.locator(
    '.composer-submit .send-action[data-pending="true"]',
  );
  const waitForClear = () =>
    page.waitForFunction(
      () => document.querySelector(".sd-composer-deck textarea").value === "",
    );
  const holdSubmit = async (action, fail = false) => {
    const { promise, resolve } = Promise.withResolvers();
    held = { ack: promise, release: resolve, fail };
    await action.click();
    await pending.waitFor();
  };
  for (const state of states) {
    await page.evaluate((id) => window.showConv(id), state);
    await page.waitForFunction((id) => window.currentConv === id, state);
    await page.locator('.composer-submit [data-action="stop"]').waitFor();
    const waiting = state === "awaitingUser" || state === "awaitingApproval";
    const request = page.locator(".pending-request-card");
    if (waiting) await request.waitFor();
    assert.ok(await field.isEditable(), `${state}: typing enabled`);
    assert.ok(await plus.isEnabled(), `${state}: + enabled`);
    await plus.click();
    await pick.click();
    assert.equal(await field.inputValue(), "$创建快捷任务 ");
    await field.fill("/");
    await pick.waitFor({ state: "visible" });
    await field.press("Enter");
    assert.equal(await field.inputValue(), "$创建快捷任务 ");
    const prompt = `supplement ${state}`;
    await field.fill(prompt);
    if (state === "cancelling") {
      // 停止中可以编辑草稿，但不能把内容送给正在取消的任务。
      const stopping = page.getByRole("button", {
        name: "正在停止",
        exact: true,
      });
      assert.ok(await stopping.isDisabled());
      await field.press("Enter");
      assert.equal(await field.inputValue(), prompt);
      continue;
    }
    assert.ok(await add.isEnabled());
    await add.click();
    await waitForClear();
    if (waiting) assert.ok(await request.isVisible());
  }
  assert.deepEqual(
    submissions().map(({ params }) => [
      params.conversationId,
      params.steerRunId,
    ]),
    states
      .filter((state) => state !== "cancelling")
      .map((id) => [id, `run-${id}`]),
  );

  // 送达前保留原文，允许继续输入；失败时不能用旧内容覆盖新草稿。
  await page.evaluate(() => window.showConv("failure"));
  await page.waitForFunction(() => window.currentConv === "failure");
  await field.fill("first");
  await holdSubmit(add, true);
  assert.equal(await field.inputValue(), "first");
  await field.fill("/");
  await pick.waitFor({ state: "visible" });
  await field.press("Enter");
  assert.ok(await plus.isEnabled());
  await field.fill("next draft");
  held.release();
  await page
    .locator(".toast-message")
    .filter({ hasText: "Rejected submission" })
    .waitFor();
  assert.equal(await field.inputValue(), "next draft");
  const failed = submissions().at(-1).params;
  await field.fill("first");
  await add.click();
  await waitForClear();
  const retry = submissions().at(-1).params;
  assert.ok(failed.clientKey);
  assert.equal(failed.steerRunId, "run-failure");
  assert.equal(retry.clientKey, failed.clientKey);
  assert.equal(retry.steerRunId, failed.steerRunId);

  // 新对话首条消息走普通发送，收到确认后只迁移未发送的草稿。
  await page.evaluate(() => {
    window.showConv(undefined);
    window.holdReload = true;
  });
  await page.waitForFunction(() => window.currentConv === undefined);
  await field.fill("new conversation");
  await holdSubmit(send);
  assert.equal(await field.inputValue(), "new conversation");
  await field.fill("draft written before ACK");
  held.release();
  await page.waitForFunction(() => window.currentConv === "accepted");
  assert.equal(submissions().at(-1).params.steerRunId, undefined);
  assert.equal(await field.inputValue(), "draft written before ACK");
  assert.ok(await add.isEnabled(), "shell reload must not block next send");

  // 补充的确认迟到时不跳回原会话，也不覆盖另一会话的草稿。
  await holdSubmit(add);
  await page.evaluate(() => window.showConv("switch"));
  await page.waitForFunction(() => window.currentConv === "switch");
  await field.fill("other conversation draft");
  held.release();
  await page.waitForFunction(
    () => sessionStorage.getItem("pudding-draft:accepted:pending") === null,
  );
  assert.equal(submissions().at(-1).params.steerRunId, "run-accepted");
  assert.equal(await page.evaluate(() => window.currentConv), "switch");
  assert.equal(await field.inputValue(), "other conversation draft");
  assert.ok(
    submissions().every(({ params }) => !("interruptActive" in params)),
  );
  assert.deepEqual(errors, []);
  console.log(
    JSON.stringify({
      passed: true,
      states,
      checks: [
        "typing",
        "plus",
        "slash",
        "steerRunId",
        "failed submit draft",
        "new conversation draft",
        "reload independence",
        "switch isolation",
      ],
    }),
  );
} finally {
  if (held?.release) held.release();
  await browser?.close();
  await server?.close();
}
