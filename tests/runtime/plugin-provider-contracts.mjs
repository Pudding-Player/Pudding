// 正式提供者的协议与输入边界核对；所有上游响应由隔离服务拒绝，没有真实宿主路径。
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { readFile, writeFile, mkdir } from "node:fs/promises";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const stage = resolve(root, "target/.tmp/release-readiness/protocol");
const report = resolve(
  root,
  "target/reports/plugin-agent-release/provider-contracts.json",
);
const temp = resolve(root, "target/tmp/release-readiness");
await mkdir(stage, { recursive: true });
await mkdir(temp, { recursive: true });
await mkdir(dirname(report), { recursive: true });
const rows = [];
for (const id of ["march7th", "zzz", "maaend"]) {
  const requests = [];
  const server = createServer((request, response) => {
    requests.push({ method: request.method, path: request.url });
    request.resume();
    response.writeHead(409, { "content-type": "application/json" });
    response.end(
      JSON.stringify({
        error: { code: "isolated", message: "隔离协议检查不执行宿主操作" },
        submissionStatus: "notSubmitted",
      }),
    );
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const data = resolve(stage, id);
  await mkdir(data, { recursive: true });
  await writeFile(
    resolve(data, "bridge.config.json"),
    JSON.stringify(
      id === "maaend"
        ? { upstreamPort: server.address().port }
        : {
            port: server.address().port,
            targetPid: process.pid,
            token: "protocol-isolation-000000000000000000000000",
          },
    ),
  );
  const child = spawn(
    resolve(
      root,
      `dist/plugins/${id}/${id === "maaend" ? "pudding-maaend-direct" : `pudding-${id}-provider`}.exe`,
    ),
    [],
    {
      cwd: data,
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"],
      env: {
        ...process.env,
        TEMP: temp,
        TMP: temp,
        TMPDIR: temp,
        PUDDING_PLUGIN_DATA_DIR: data,
      },
    },
  );
  let buffer = "";
  const lines = [],
    waiters = [];
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (part) => {
    buffer += part;
    for (;;) {
      const end = buffer.indexOf("\n");
      if (end < 0) break;
      const line = buffer.slice(0, end);
      buffer = buffer.slice(end + 1);
      if (waiters.length) waiters.shift()(line);
      else lines.push(line);
    }
  });
  child.stderr.resume();
  let serial = 0;
  const checks = [];
  async function raw(text) {
    let timer, waiter;
    const pending = new Promise((done, reject) => {
      waiter = done;
      if (lines.length) done(lines.shift());
      else waiters.push(done);
      timer = setTimeout(() => reject(new Error("提供者响应超时")), 15000);
    });
    child.stdin.write(text + "\n");
    try {
      return JSON.parse(await pending);
    } finally {
      clearTimeout(timer);
      const index = waiters.indexOf(waiter);
      if (index >= 0) waiters.splice(index, 1);
    }
  }
  const request = (method, params = {}) =>
    raw(JSON.stringify({ jsonrpc: "2.0", id: ++serial, method, params }));
  try {
    assert.equal(
      (
        await request("initialize", {
          protocolVersion: "2025-11-25",
          capabilities: {},
          clientInfo: { name: "pudding-release-contracts", version: "1" },
        })
      ).result.protocolVersion,
      "2025-11-25",
    );
    const tools = (await request("tools/list")).result.tools;
    const manifest = JSON.parse(
      await readFile(
        resolve(root, `dist/plugins/${id}/.pudding-plugin/manifest.json`),
        "utf8",
      ),
    );
    assert.deepEqual(
      tools.map((tool) => tool.name).sort(),
      Object.keys(manifest.entry.toolExecution).sort(),
      "工具与执行策略必须一一对应",
    );
    assert.equal(
      tools.some((tool) =>
        [
          "runtime.invoke",
          "runtime.call",
          "runtime.await",
          "runtime.poll",
          "runtime.release",
          "connection.attach",
        ].includes(tool.name),
      ),
      false,
    );
    checks.push({
      check: "compiled-tool-policy-match",
      passed: true,
      tools: tools.length,
    });
    for (const tool of tools) {
      if (["connection.connect", "connection.disconnect"].includes(tool.name))
        continue;
      const before = requests.length;
      const result = await request("tools/call", {
        name: tool.name,
        arguments: { __undeclared_release_probe: true },
      });
      assert.ok(
        result.error || result.result?.isError,
        `${tool.name} 必须拒绝未声明参数`,
      );
      assert.equal(
        requests.length,
        before,
        `${tool.name} 参数校验必须先于宿主请求`,
      );
      checks.push({ check: "undeclared-input", tool: tool.name, passed: true });
      if (tool.inputSchema.required?.length) {
        const missing = await request("tools/call", {
          name: tool.name,
          arguments: {},
        });
        assert.ok(
          missing.error || missing.result?.isError,
          `${tool.name} 必须拒绝缺少必填字段`,
        );
        assert.equal(requests.length, before);
        checks.push({ check: "required-input", tool: tool.name, passed: true });
      }
    }
    const beforeReadMisuse = requests.length;
    const readMisuse = await request("tools/call", {
      name: "api.invoke",
      arguments: {
        methodId: "tool.status",
        catalogVersion: "unused",
        arguments: {},
      },
    });
    assert.ok(readMisuse.error || readMisuse.result?.isError);
    if (id !== "maaend") {
      assert.equal(
        readMisuse.result.structuredContent.validation.stage,
        "toolInput",
      );
      assert.equal(readMisuse.result.structuredContent.executed, false);
    }
    assert.equal(
      requests.length,
      beforeReadMisuse,
      "只读方法不得由写入口派发或占用资源",
    );
    checks.push({
      check: "write-entry-rejects-read-before-host",
      passed: true,
    });
    assert.ok((await raw("{")).error);
    assert.ok((await raw("[]")).error);
    assert.ok(
      (await raw(JSON.stringify({ jsonrpc: "1.0", id: 991, method: "ping" })))
        .error,
    );
    assert.ok((await raw("x".repeat(2 * 1024 * 1024))).error);
    assert.deepEqual(
      (await request("ping")).result,
      {},
      "错误和超长输入之后仍须响应",
    );
    checks.push({ check: "malformed-and-oversized-recovery", passed: true });
    rows.push({
      plugin: id,
      passed: true,
      checks,
      upstreamRequests: requests,
      hostForwardingImplemented: false,
    });
  } catch (error) {
    rows.push({
      plugin: id,
      passed: false,
      checks,
      error: error.message,
      upstreamRequests: requests,
      hostForwardingImplemented: false,
    });
  } finally {
    const exited = new Promise((done) => child.once("exit", done));
    child.stdin.end();
    const timer = setTimeout(() => child.kill(), 3000);
    if (child.exitCode === null) await exited;
    clearTimeout(timer);
    server.closeAllConnections();
    await new Promise((done) => server.close(done));
  }
  console.log(id, rows.at(-1).passed ? "通过" : rows.at(-1).error);
}
await writeFile(
  report,
  JSON.stringify({ rows, passed: rows.every((row) => row.passed) }, null, 2) +
    "\n",
);
assert.ok(
  rows.every((row) => row.passed),
  "协议边界存在失败，详见保留报告",
);
