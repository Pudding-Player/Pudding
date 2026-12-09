import fs from "node:fs";
import http from "node:http";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import {
  IPC_PROXY_RESPONSE_MARGIN_MS,
  MAX_IPC_TIMEOUT_MS,
} from "./web/src/ipc/timeouts.ts";

const IPC_PORT_FILE = fileURLToPath(
  new URL("./target/dev/ipc.port", import.meta.url),
);

function ipcPort() {
  try {
    const port = Number(fs.readFileSync(IPC_PORT_FILE, "utf8").trim());
    if (Number.isInteger(port) && port >= 1 && port <= 65535) return port;
  } catch {
    // pudding-dev 还没写出端口文件时，沿用默认。
  }
  return 47124;
}

function ipcProxy(): Plugin {
  return {
    name: "pudding:ipc-proxy",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const url = req.url ?? "";
        if (!url.startsWith("/ipc")) {
          next();
          return;
        }
        const port = ipcPort();
        const proxy = http.request(
          {
            hostname: "127.0.0.1",
            port,
            path: url,
            method: req.method,
            headers: { ...req.headers, host: `127.0.0.1:${port}` },
            // 与调用端共用同一张时限表：最大时限加有限余量，代理不在调用端预算之前断开。
            timeout: MAX_IPC_TIMEOUT_MS + IPC_PROXY_RESPONSE_MARGIN_MS,
          },
          (incoming) => {
            res.writeHead(incoming.statusCode ?? 502, incoming.headers);
            incoming.pipe(res);
          },
        );
        proxy.on("timeout", () => {
          proxy.destroy();
          if (!res.headersSent) {
            res.statusCode = 504;
            res.end();
          }
        });
        proxy.on("error", () => {
          if (!res.headersSent) {
            res.statusCode = 502;
            res.end();
          }
        });
        req.pipe(proxy);
      });
    },
  };
}

/**
 * 主程序的组件样式按「@pudding/ui/styles.css 排在最后」覆盖同权重的组件样式。
 * 主窗口与托盘共用这份样式后它落进共享 chunk，先于入口 chunk 加载，覆盖关系会反过来。
 * 这里把主窗口的共享样式移回入口样式之后。
 */
function designCssLast(): Plugin {
  const own = (chunk: unknown) =>
    (chunk as { viteMetadata?: { importedCss: Set<string> } } | undefined)
      ?.viteMetadata?.importedCss;
  return {
    name: "pudding:design-css-last",
    apply: "build",
    enforce: "post",
    transformIndexHtml: {
      order: "post",
      handler(html, ctx) {
        if (!ctx.filename.endsWith("index.html")) return html;
        const css = own(ctx.chunk);
        const stylesheet = /<link[^>]*rel="stylesheet"[^>]*>/g;
        const tags = html.match(stylesheet);
        if (!css?.size || !tags || tags.length < 2) return html;
        const isOwn = (tag: string) =>
          [...css].some((file) => tag.includes(file));
        const ordered = [
          ...tags.filter(isOwn),
          ...tags.filter((tag) => !isOwn(tag)),
        ];
        let next = 0;
        return html.replace(stylesheet, (tag) => ordered[next++] ?? tag);
      },
    },
  };
}

/** The local subset can begin loading while the entry scripts and styles are parsed. */
function preloadInterfaceFont(): Plugin {
  return {
    name: "pudding:preload-interface-font",
    apply: "build",
    transformIndexHtml: {
      order: "post",
      handler(_html, ctx) {
        const font = Object.keys(ctx.bundle ?? {}).find((file) =>
          /(?:^|\/)noto-sans-sc-.+\.woff2$/.test(file),
        );
        if (!font) return;
        return [
          {
            tag: "link",
            attrs: {
              rel: "preload",
              as: "font",
              type: "font/woff2",
              crossorigin: "anonymous",
              href: "/" + font,
            },
            injectTo: "head-prepend",
          },
        ];
      },
    },
  };
}

const appVersion = JSON.parse(
  fs.readFileSync(new URL("./package.json", import.meta.url), "utf8"),
).version;
const releaseNotesPath = new URL(
  `./web/src/app/release-notes/changelog-${appVersion}.md`,
  import.meta.url,
);

export default defineConfig({
  resolve: { dedupe: ["react", "react-dom"] },
  plugins: [react(), designCssLast(), preloadInterfaceFont(), ipcProxy()],
  // 版本号唯一来源是 package.json：更新弹窗拿它和本地记录比对。
  define: {
    __APP_CHANNEL__: JSON.stringify(
      JSON.parse(
        fs.readFileSync(
          fileURLToPath(new URL("./release-channel.json", import.meta.url)),
          "utf8",
        ),
      ).channel,
    ),
    __APP_VERSION__: JSON.stringify(appVersion),
    __APP_RELEASE_NOTES__: JSON.stringify(
      fs.existsSync(releaseNotesPath)
        ? fs.readFileSync(releaseNotesPath, "utf8")
        : "",
    ),
  },
  root: "web",
  build: {
    outDir: "../target/ui",
    emptyOutDir: true,
    rolldownOptions: {
      // 主窗口与主题一致的托盘菜单使用各自入口。
      input: {
        index: fileURLToPath(new URL("./web/index.html", import.meta.url)),
        tray: fileURLToPath(new URL("./web/tray.html", import.meta.url)),
      },
    },
  },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: false,
    watch: process.env.WSL_DISTRO_NAME
      ? {
          usePolling: true,
          interval: 250,
          awaitWriteFinish: { stabilityThreshold: 400, pollInterval: 100 },
        }
      : undefined,
  },
});
