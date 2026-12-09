import { createServer } from "node:http";
import { randomInt } from "node:crypto";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { extname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { catalog } from "../../packages/ui/preview/catalog.ts";
import frame from "../../packages/ui/preview/config.ts";
import { installPuddingFixture } from "./moduloom-fixture.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const version = JSON.parse(
  await readFile(resolve(root, "package.json"), "utf8"),
).version;
const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".svg": "image/svg+xml",
  ".woff2": "font/woff2",
  ".txt": "text/plain; charset=utf-8",
};
const profiles = [
  { id: "desktop", width: 1280, height: 900, theme: "light", locale: "zh-CN" },
  { id: "dark", width: 1280, height: 900, theme: "dark", locale: "zh-CN" },
  { id: "narrow", width: 390, height: 844, theme: "light", locale: "zh-CN" },
  {
    id: "narrow-dark",
    width: 390,
    height: 844,
    theme: "dark",
    locale: "zh-CN",
  },
];
const entries = {
  chat: [".chat-workspace", null],
  tasks: [".tasks-page", "快捷任务"],
  schedules: [".schedules-page", "定时任务"],
  memory: [".memory-page", "记忆"],
  extensions: [".extensions-page", "工具与扩展"],
  settings: [".settings-general", null, "settings"],
  models: [".model-settings", null, "models"],
  bridge: [".bridge-page", null, "bridge"],
  sponsor: [".settings-content", null, "sponsor"],
  about: [".settings-about-page", null, "about"],
  onboarding: [".sd-guide", null],
  tray: [".tray-menu", null],
};
const components = [
  ...catalog.map((component) => ({
    ...component,
    kind: "component",
    app: "pudding-ui",
    library: "pudding",
    path: "/components/preview.html",
    scene: component.preview?.scene !== false,
    sources: [`packages/ui/${component.source}`],
  })),
  ...Object.entries(entries).map(([id, [selector]]) => ({
    id: `pudding-desktop:${id}`,
    name: id,
    app: "pudding-desktop",
    kind: "page",
    selector,
    path: id === "tray" ? "/tray.html" : "/",
    startup: id === "chat" || id === "tray" || id === "onboarding",
    state: id === "onboarding" ? "onboarding" : "populated",
    sources: ["web/src/App.tsx", "web/src/main.tsx", "packages/ui"],
  })),
  ...["chat", "tasks", "schedules", "memory", "models"].map((id) => ({
    id: `pudding-desktop:${id}-empty`,
    name: `${id} empty`,
    app: "pudding-desktop",
    kind: "page",
    selector: entries[id][0],
    path: "/",
    state: "empty",
    startup: id === "chat",
    sources: ["web/src/App.tsx", "packages/ui"],
  })),
];

const by = (selector, nth) => ({
  selector,
  ...(nth === undefined ? {} : { nth }),
});
const button = (name) => ({ role: "button", name });
const click = (target) => ({ action: "click", target });
const press = (key, target) => ({
  action: "press",
  key,
  ...(target ? { target } : {}),
});
const visible = (target) => ({ action: "visible", target });
const hidden = (target) => ({ action: "hidden", target });
const attribute = (target, name, value) => ({
  action: "attribute",
  target,
  name,
  value,
});
const wait = (ms) => ({ action: "wait", ms });
const nextGuide = by("[data-guide-next]");
const guideStep = (step, total) => ({
  action: "text",
  target: by(".sd-guide-progress"),
  value: `${step} / ${total}`,
});
const windowControl = (index, method) => [
  click(by(".title-bar-controls button", index)),
  attribute(by("html"), "data-qa-window-action", `window.${method}`),
];
const historySwitch = "conversation-history-starts-at-rest";
const failedSubmit = "failed-submit-retains-draft";
const scheduleDateToDaily = "schedule-date-to-daily";
const memoryDetailMotion = "memory-detail-text-stable";
const memoryDetail = ".memory-detail-dialog";
const shortConversation =
  '[data-sd-slot="conversation"][data-sd-id="route"] > button';
const longConversation =
  '[data-sd-slot="conversation"][data-sd-id="other"] > button';
const lastHistoryReply =
  '[data-turn-key="assistant:history-18:0"] [data-answer]';
const assertHistorySwitch = [
  click(by(shortConversation)),
  visible(by('[data-turn-key="assistant:history:0"] [data-answer]')),
  click(by(longConversation)),
  visible(by(lastHistoryReply)),
  attribute(by("html"), "data-qa-history-stable", "true"),
];
const modelGuideSteps = [
  attribute(by(".model-workspace"), "inert", ""),
  ...["provider", "endpoint", "key", "model", "save"].flatMap(
    (field, index) => [
      ...(index ? [click(nextGuide), guideStep(index + 1, 5), wait(580)] : []),
      visible(by(`[data-ai-guide="${field}"].driver-active-element`)),
    ],
  ),
];
const finishModelGuide = [
  click(nextGuide),
  hidden(by(".sd-guide")),
  attribute(by("html"), "data-qa-model-tutorial-completed", "true"),
  attribute(by("html"), "data-qa-model-writes", "0"),
];

const contracts = [
  {
    id: "guide-visible-placement",
    component: "pudding:guide",
    motion: true,
    profiles: ["dark", "narrow-dark"],
    watch: [".sd-guide"],
    steps: [
      click(button("开始引导")),
      guideStep(1, 4),
      wait(580),
      click(nextGuide),
      guideStep(2, 4),
      wait(580),
      click(nextGuide),
      guideStep(3, 4),
      wait(580),
      click(button("上一步")),
      guideStep(2, 4),
      wait(580),
      press("Escape"),
      hidden(by(".sd-guide")),
    ],
  },
  {
    id: "guide-window-controls",
    component: "pudding-desktop:models",
    motion: true,
    profiles: ["desktop", "dark", "narrow-dark"],
    watch: [".sd-guide", ".title-bar-controls"],
    steps: [
      click(button("配置教程")),
      guideStep(1, 5),
      wait(580),
      ...windowControl(0, "minimize"),
      ...windowControl(1, "toggleMaximize"),
      ...modelGuideSteps,
      ...windowControl(2, "close"),
      visible(by(".sd-guide")),
      ...finishModelGuide,
    ],
  },
  {
    id: "guide-first-setup-placement",
    component: "pudding-desktop:onboarding",
    motion: true,
    profiles: ["dark", "narrow-dark"],
    watch: [".sd-guide", ".app-body", ".model-list"],
    steps: [
      guideStep(1, 5),
      wait(580),
      ...[2, 3, 4, 5].flatMap((index) => [
        click(nextGuide),
        guideStep(index, 5),
        wait(580),
      ]),
      click(nextGuide),
      click(button("开始教程")),
      guideStep(1, 5),
      wait(580),
      ...modelGuideSteps,
      ...finishModelGuide,
    ],
  },
  {
    id: "error-over-dialog",
    component: "pudding-desktop:settings",
    motion: true,
    profiles: ["desktop", "dark", "narrow"],
    watch: [".sd-dialog", ".toast"],
    steps: [
      click(button("编辑配置")),
      visible(by(".sd-dialog textarea")),
      click(button("保存")),
      {
        action: "text",
        target: by(".toast-message"),
        value: "模拟校验失败，配置尚未保存。",
      },
      visible(by(".sd-dialog textarea")),
      click(by(".toast-close")),
      hidden(by(".toast")),
    ],
  },
  {
    id: historySwitch,
    component: "pudding-desktop:chat",
    motion: true,
    profiles: ["desktop", "dark"],
    watch: [lastHistoryReply, ".chat-scroll"],
    steps: [...assertHistorySwitch, ...assertHistorySwitch],
  },
  {
    id: failedSubmit,
    component: "pudding-desktop:chat",
    motion: true,
    profiles: ["desktop", "dark"],
    watch: [".composer-dock", ".toast"],
    steps: [
      {
        action: "fill",
        target: by(".composer-dock textarea"),
        value: "保留这段测试草稿",
      },
      press("Enter", by(".composer-dock textarea")),
      {
        action: "value",
        target: by(
          '.composer-dock:has(.send-action[data-pending="true"]) textarea',
        ),
        value: "保留这段测试草稿",
      },
      {
        action: "text",
        target: by(".toast-message"),
        value: "模拟连接失败，草稿已保留。",
      },
      {
        action: "value",
        target: by(".composer-dock textarea"),
        value: "保留这段测试草稿",
      },
    ],
  },
  {
    id: "message-enter-exit",
    component: "pudding:message",
    motion: true,
    profiles: ["desktop", "dark", "narrow"],
    watch: [".toast"],
    steps: [
      click(button("显示消息")),
      visible(by('.toast[data-visible="true"]')),
      click(by(".toast-close")),
      attribute(by(".toast"), "data-visible", "false"),
      hidden(by(".toast")),
    ],
  },
  {
    id: "select-reopen-and-close",
    component: "pudding:select",
    motion: true,
    profiles: ["desktop", "dark", "narrow"],
    watch: ['[data-ui="select-menu"]'],
    steps: [
      click(by('[role="combobox"]')),
      visible(by('[role="listbox"]')),
      press("Escape"),
      attribute(by('[role="combobox"]'), "aria-expanded", "false"),
      click(by('[role="combobox"]')),
      visible(by('[role="listbox"]')),
      press("Escape"),
      hidden(by('[role="listbox"]')),
    ],
  },
  {
    id: "gallery-switches-are-independent",
    component: "pudding:component-gallery",
    motion: true,
    profiles: ["desktop", "narrow"],
    watch: ['.component-gallery [role="switch"][aria-label="启用"]'],
    steps: [
      click({ role: "switch", name: "启用" }),
      attribute({ role: "switch", name: "启用" }, "aria-checked", "false"),
      attribute({ role: "switch", name: "路线助手" }, "aria-checked", "true"),
      click({ role: "switch", name: "启用" }),
      attribute({ role: "switch", name: "启用" }, "aria-checked", "true"),
    ],
  },
  {
    id: "schedule-discard-keeps-list-unfocused",
    component: "pudding:schedule-editor",
    motion: true,
    profiles: ["desktop", "dark"],
    watch: [".schedule-queue", ".schedule-drag-ghost"],
    steps: [
      click(by(".schedule-day-interval input")),
      { action: "focused", target: by(".schedule-day-interval input") },
      {
        action: "drag",
        target: by(".schedule-drag-handle", 0),
        via: [by(".schedule-queue"), by(".schedule-library-row", 0)],
        to: by(".schedule-library-row", 1),
      },
      hidden(by(".schedule-drag-ghost")),
      hidden(by(".schedule-settings :focus")),
      hidden(by(".schedule-queue-row", 1)),
      visible(by(".schedule-queue-row", 0)),
      { action: "move-away" },
      hidden(by(".schedule-settings :focus")),
    ],
  },
  {
    id: "schedule-popover-escape",
    component: "pudding:schedule-editor",
    motion: true,
    profiles: ["desktop", "narrow-dark"],
    watch: [".schedule-wheel", ".schedule-dialog"],
    steps: [
      click(button("选择时刻 1")),
      visible(by(".schedule-wheel")),
      press("Escape"),
      hidden(by(".schedule-wheel")),
      visible(by(".schedule-dialog")),
      wait(240),
    ],
  },
  {
    id: memoryDetailMotion,
    component: "pudding-desktop:memory",
    motion: true,
    profiles: ["desktop", "dark", "narrow", "narrow-dark"],
    watch: [
      memoryDetail,
      `${memoryDetail} .sd-dialog-head h2`,
      `${memoryDetail} .memory-detail-section p`,
    ],
    steps: [0, 1].flatMap((index) => [
      click(by(".memory-entry-trigger", index)),
      visible(by(memoryDetail)),
      attribute(by("html"), "data-qa-memory-text-stable", "true"),
      press("Escape"),
      hidden(by(memoryDetail)),
    ]),
  },
  {
    id: scheduleDateToDaily,
    component: "pudding-desktop:schedules",
    motion: true,
    profiles: ["desktop", "dark", "narrow-dark"],
    watch: [".schedule-queue-heading", ".schedule-time-field"],
    steps: [
      click(button("新建定时任务")),
      visible(by(".schedule-dialog")),
      wait(260),
      click(button("指定日期")),
      visible(by(".schedule-date-field")),
      wait(280),
      click(button("按天")),
      visible(by(".schedule-day-interval")),
      attribute(by("html"), "data-qa-schedule-layout-stable", "true"),
      hidden(by(".schedule-date-field")),
      click(button("指定日期")),
      visible(by(".schedule-date-field")),
      wait(280),
    ],
  },
];

async function start() {
  const app = resolve(root, "target/ui");
  const library = resolve(root, "packages/ui/target/frame");
  const server = createServer(async (request, response) => {
    try {
      if (!["GET", "HEAD"].includes(request.method))
        return response.writeHead(405).end();
      const path = decodeURIComponent(
        new URL(request.url, "http://127.0.0.1").pathname,
      );
      const framePath =
        path.startsWith("/components/") || path === "/frame.svg";
      const directory = framePath ? library : app;
      const file = resolve(
        directory,
        "." +
          (framePath ? path.replace(/^\/components/, "") : path) +
          (path.endsWith("/") ? "index.html" : ""),
      );
      const offset = relative(directory, file);
      if (
        !offset ||
        offset === ".." ||
        offset.startsWith(".." + sep) ||
        path.includes("\\")
      )
        return response.writeHead(404).end();
      if (path === "/favicon.ico") return response.writeHead(204).end();
      const bytes = await readFile(file);
      response.writeHead(200, {
        "Content-Type": types[extname(file)] ?? "application/octet-stream",
        "Cache-Control": "no-store",
      });
      response.end(request.method === "HEAD" ? undefined : bytes);
    } catch {
      response.writeHead(404).end();
    }
  });
  for (let attempt = 0; attempt < 12; attempt++) {
    const listening = once(server, "listening");
    server.listen(randomInt(49152, 65535), "127.0.0.1");
    try {
      await listening;
      break;
    } catch (error) {
      if (error.code !== "EADDRINUSE" || attempt === 11) throw error;
    }
  }
  return {
    url: `http://127.0.0.1:${server.address().port}/`,
    close: () => new Promise((done) => server.close(done)),
  };
}

async function open(page, scenario, base) {
  const url = new URL(scenario.path, base);
  if (scenario.kind === "component") {
    url.searchParams.set("library", "pudding");
    url.searchParams.set("id", scenario.component);
    url.searchParams.set("theme", scenario.profile.theme);
    await page.addInitScript(
      (data) => {
        window.addEventListener("message", (event) => {
          if (event.source !== window || event.origin !== location.origin)
            return;
          if (event.data?.type === "frame:ready")
            window.postMessage(
              { type: "frame:render", ...data },
              location.origin,
            );
          if (event.data?.type === "frame:painted")
            document.documentElement.dataset.qaPainted = "true";
        });
      },
      {
        id: scenario.component,
        props: scenario.props,
        libraryKey: "pudding",
        theme: frame.libraries[0].defaults[scenario.profile.theme],
        scene: Boolean(scenario.scene),
      },
    );
  }
  const response = await page.goto(url.href, { waitUntil: "domcontentloaded" });
  if (!response?.ok())
    throw new Error("未找到生产构建，请先构建 Pudding 和组件预览");
  if (scenario.kind === "component") {
    await page.locator('html[data-qa-painted="true"] .preview-root').waitFor();
    return;
  }
  const id = scenario.component.split(":")[1].replace(/-empty$/, "");
  const [selector, nav, settings] = entries[id];
  if (nav)
    await page
      .locator(".app-nav")
      .getByRole("button", { name: nav, exact: true })
      .click();
  if (settings) {
    await page.locator(".app-account").click();
    await page
      .locator(".app-account-menu")
      .getByRole("menuitem", { name: "设置", exact: true })
      .click();
    if (settings !== "settings")
      await page
        .locator(".settings-nav")
        .locator(`[data-tab-id="${settings}"]`)
        .click();
  }
  await page.locator(selector).first().waitFor();
  if (scenario.contractId === memoryDetailMotion) {
    await page.evaluate(async (detail) => {
      await document.fonts.ready;
      let generation = 0;
      document.addEventListener(
        "click",
        (event) => {
          if (
            !(event.target instanceof Element) ||
            !event.target.closest(".memory-entry-trigger")
          )
            return;
          const token = ++generation;
          const data = document.documentElement.dataset;
          delete data.qaMemoryTextStable;
          delete data.qaMemoryTextMotion;
          const deadline = performance.now() + 620;
          const ranges = [
            ".sd-dialog-head h2",
            ".memory-detail-section h3",
            ".memory-detail-section p",
          ].map(() => ({
            min: [Infinity, Infinity, Infinity, Infinity],
            max: [-Infinity, -Infinity, -Infinity, -Infinity],
          }));
          let frames = 0;
          let fading = false;
          const sample = (now) => {
            if (token !== generation) return;
            const panel = document.querySelector(detail);
            if (panel) {
              const labels = [
                panel.querySelector(".sd-dialog-head h2"),
                panel.querySelector(".memory-detail-section h3"),
                panel.querySelector(".memory-detail-section p"),
              ];
              const alpha =
                Number(getComputedStyle(panel).opacity) *
                Number(
                  getComputedStyle(panel.closest(".sd-dialog-layer")).opacity,
                );
              if (alpha > 0.025 && labels.every(Boolean)) {
                frames++;
                fading ||= alpha < 0.95;
                labels.forEach((label, index) => {
                  const range = document.createRange();
                  range.selectNodeContents(label);
                  const r = range.getBoundingClientRect();
                  [r.x, r.y, r.width, r.height].forEach((value, axis) => {
                    const bounds = ranges[index];
                    bounds.min[axis] = Math.min(bounds.min[axis], value);
                    bounds.max[axis] = Math.max(bounds.max[axis], value);
                  });
                });
              }
            }
            if (now < deadline) {
              requestAnimationFrame(sample);
              return;
            }
            const drift = frames
              ? Math.max(
                  ...ranges.flatMap(({ min, max }) =>
                    max.map((value, axis) => value - min[axis]),
                  ),
                )
              : null;
            data.qaMemoryTextMotion = JSON.stringify({ frames, fading, drift });
            data.qaMemoryTextStable = String(
              frames >= 6 && fading && drift <= 0.5,
            );
          };
          requestAnimationFrame(sample);
        },
        true,
      );
    }, memoryDetail);
  }
  if (scenario.contractId === scheduleDateToDaily) {
    await page.evaluate(() => {
      document.addEventListener(
        "click",
        (event) => {
          const target =
            event.target instanceof Element &&
            event.target.closest('button[data-tab-id="daily"]');
          const section = target && target.closest(".schedule-time-section");
          if (
            !section?.querySelector(
              '.schedule-primary-timing[data-mode="once"]',
            )
          )
            return;
          const queue = section.parentElement?.querySelector(
            ".schedule-queue-heading",
          );
          if (!queue) return;
          const offset = () =>
            queue.getBoundingClientRect().top -
            section.getBoundingClientRect().top;
          const dataset = document.documentElement.dataset;
          delete dataset.qaScheduleLayoutStable;
          const first = offset();
          let low = first;
          let high = first;
          let frames = 0;
          let overlapping = false;
          const deadline = performance.now() + 520;
          const sample = (now) => {
            if (!queue.isConnected) return;
            const current = offset();
            low = Math.min(low, current);
            high = Math.max(high, current);
            frames++;
            const date = section.querySelector(".schedule-date-timing[inert]");
            const interval = section.querySelector(".schedule-day-interval");
            overlapping ||= Boolean(
              date &&
              interval &&
              Number(getComputedStyle(date).opacity) > 0.05 &&
              Number(getComputedStyle(interval).opacity) > 0.05,
            );
            if (now < deadline) requestAnimationFrame(sample);
            else {
              const excursion = Math.max(
                high - Math.max(first, current),
                Math.min(first, current) - low,
              );
              dataset.qaScheduleLayoutExcursion = excursion.toFixed(2);
              dataset.qaScheduleLayoutStable = String(
                frames > 4 && excursion <= 2 && !overlapping,
              );
            }
          };
          requestAnimationFrame(sample);
        },
        true,
      );
    });
  }
  if (scenario.contractId === historySwitch) {
    await page.evaluate(
      ({ row, reply }) => {
        return document.fonts.ready.then(() => {
          document.addEventListener(
            "click",
            (event) => {
              if (
                !(event.target instanceof Element) ||
                !event.target.closest(row)
              )
                return;
              const status = document.documentElement.dataset;
              delete status.qaHistoryStable;
              const deadline = performance.now() + 2100;
              let contentFirstSeen,
                minY = Infinity,
                maxY = -Infinity,
                gap = 0;
              const observe = (now) => {
                const answer = document.querySelector(reply);
                const scroll = answer?.closest(".chat-scroll");
                if (scroll) {
                  contentFirstSeen ??= now;
                  // 工作区的进场过渡同时移动滚动框。这里只量正文相对滚动框的位移。
                  const y =
                    answer.getBoundingClientRect().top -
                    scroll.getBoundingClientRect().top;
                  minY = Math.min(minY, y);
                  maxY = Math.max(maxY, y);
                  gap = Math.max(
                    gap,
                    scroll.scrollHeight -
                      scroll.clientHeight -
                      scroll.scrollTop,
                  );
                  if (now - contentFirstSeen >= 480) {
                    const drift = maxY - minY;
                    status.qaHistoryDrift = drift.toFixed(2);
                    status.qaHistoryStable = String(drift <= 2 && gap <= 2);
                    return;
                  }
                }
                if (now < deadline) requestAnimationFrame(observe);
              };
              requestAnimationFrame(observe);
            },
            true,
          );
        });
      },
      { row: longConversation, reply: lastHistoryReply },
    );
  }
}

export default {
  root,
  components,
  profiles,
  contracts,
  start,
  open,
  reportDir: resolve(root, "target/reports/pudding-ui-qa"),
  scratchDir: resolve(root, "target/.tmp/pudding-ui-polish/moduloom"),
  async prepare(page, scenario) {
    if (scenario.kind === "page")
      await page.addInitScript(installPuddingFixture, {
        theme: scenario.profile.theme,
        state: scenario.state,
        version,
        frameless: [
          "guide-window-controls",
          "guide-first-setup-placement",
        ].includes(scenario.contractId),
        longConversation: scenario.contractId === historySwitch,
        delayFailedSubmit: scenario.contractId === failedSubmit,
      });
  },
};
