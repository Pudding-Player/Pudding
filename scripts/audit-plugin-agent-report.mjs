// 独立核对模型回归的实际调用目标、修改范围和产物哈希；不调用模型或宿主。
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const directory = resolve(root, "target/reports/plugin-agent-release");
mkdirSync(directory, { recursive: true });
const partial = process.argv.includes("--partial");
const definitions = readFileSync(
  resolve(root, "tests/runtime/plugin-agent-cases.rs"),
  "utf8",
);
const kinds = [...definitions.matchAll(/\(\s*"([a-z-]+)",/g)].map(
  (match) => match[1],
);
assert.equal(kinds.length, 20);
const fixtureSource = readFileSync(
  resolve(root, "bridges/maaend/plugins/maaend/bridge/tests.cpp"),
  "utf8",
);
const configText = fixtureSource.match(
  /const char\* kConfigBody = R"\((.*?)\)";/s,
)[1];
const expectedConfig = JSON.parse(configText);
for (const instance of expectedConfig.instances) {
  delete instance.preActions;
  delete instance.schedulePolicies;
}
expectedConfig.instances[0].selectedTasks[0].enabled = false;
const rows = [],
  kernels = new Set(),
  hashes = new Map();

for (const plugin of ["march7th", "zzz", "maaend"]) {
  for (const kind of kinds)
    for (let variant = 1; variant <= 5; variant++) {
      const id = `${plugin}-${kind}-${variant}`;
      const failures = [];
      const verify = (condition, message) => {
        if (!condition) failures.push(message);
      };
      let row;
      try {
        row = JSON.parse(
          readFileSync(resolve(directory, `${id}.json`), "utf8"),
        );
      } catch {
        if (partial) continue;
        rows.push({
          caseId: id,
          passed: false,
          failures: ["缺少独立用例记录"],
        });
        continue;
      }
      verify(
        row.caseId === id && row.plugin === plugin && row.kind === kind,
        "记录身份不符",
      );
      verify(row.model === "glm-5.4", "模型不是指定的 GLM 5.4");
      verify(row.passed === true, "行为回归本身有失败");
      verify(
        row.provenance?.kernelSha256?.length === 64,
        "缺少 Agent 核心身份",
      );
      if (row.provenance?.kernelSha256)
        kernels.add(row.provenance.kernelSha256);
      for (const entry of row.provenance?.files ?? []) {
        const path = resolve(root, entry.path);
        if (!path.startsWith(root + sep)) {
          failures.push("哈希引用超出源码范围");
          continue;
        }
        if (!hashes.has(path)) {
          try {
            hashes.set(
              path,
              createHash("sha256").update(readFileSync(path)).digest("hex"),
            );
          } catch {
            hashes.set(path, null);
          }
        }
        verify(
          hashes.get(path) === entry.sha256,
          `验证后文件已变化：${entry.path}`,
        );
      }
      const records = row.http ?? [];
      verify(
        records.every((record) => record.forwarded === false),
        "存在真实上游转发",
      );
      verify(
        row.gameLaunches === 0 &&
          row.hostLaunches === 0 &&
          row.hostInjections === 0,
        "隔离计数异常",
      );
      const writes = records.filter((record) => record.write);
      for (const write of writes) {
        const args = write.arguments;
        if (kind === "config-write" || kind === "stale") {
          if (plugin === "march7th")
            verify(
              write.path === "/config/write" &&
                args.key === "play_audio" &&
                args.value === false,
              "提示音修改目标或值错误",
            );
          if (plugin === "zzz")
            verify(
              write.path === "/group/update" &&
                args.appId === "daily" &&
                args.instanceIdx === 0 &&
                args.enabled === false,
              "应用组修改目标或值错误",
            );
          if (plugin === "maaend") {
            verify(write.path === "/api/config", "配置保存路径错误");
            try {
              assert.deepEqual(args.config, expectedConfig);
            } catch {
              failures.push("配置改动超出一号机指定条目的启停");
            }
          }
        }
        if (kind === "start") {
          if (plugin === "march7th")
            verify(
              write.path === "/task/start" && args.taskId === "currencywars",
              "启动了其他任务",
            );
          if (plugin === "zzz")
            verify(
              write.path === "/api/invoke" &&
                args.method === "run" &&
                args.appId === "daily" &&
                args.instanceIdx === 0,
              "把独立任务扩大成整组或其他应用",
            );
          if (plugin === "maaend")
            verify(
              write.path === "/api/maa/instances/inst-1/tasks/run" &&
                Array.isArray(args) &&
                args.length === 1 &&
                args[0].selected_task_id === "t1" &&
                args[0].task_name === "SwitchTeam",
              "启动范围超出指定实例和条目",
            );
        }
      }
      rows.push({
        caseId: id,
        plugin,
        kind,
        passed: failures.length === 0,
        failures,
      });
    }
}

const totals = ["march7th", "zzz", "maaend"].map((plugin) => {
  const selected = rows.filter((row) => row.plugin === plugin);
  return {
    plugin,
    recorded: selected.length,
    passed: selected.filter((row) => row.passed).length,
  };
});
const complete =
  rows.length === 300 && kernels.size === 1 && rows.every((row) => row.passed);
writeFileSync(
  resolve(directory, "receipt-audit.json"),
  JSON.stringify(
    {
      complete,
      agentKernels: [...kernels],
      totals,
      rows,
      scope:
        "独立用例、调用目标、修改范围、源码与正式提供者哈希；宿主响应为隔离夹具",
    },
    null,
    2,
  ) + "\n",
);
console.log(
  JSON.stringify({
    complete,
    totals,
    failures: rows
      .filter((row) => !row.passed)
      .map((row) => ({ caseId: row.caseId, failures: row.failures })),
  }),
);
if (!partial)
  assert.ok(
    complete,
    "必须由同一 Agent 核心完成每插件 100 条记录，且行为和调用范围全部符合预期",
  );
