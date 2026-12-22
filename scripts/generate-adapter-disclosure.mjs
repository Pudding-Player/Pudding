// 生成独立桥仓自包含的 MCP 工具表和渐进披露目录。
import { existsSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";
import { createHash } from "node:crypto";
import { pluginManifestFile } from "./plugin-manifest.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const check = process.argv.includes("--check");
const selected = process.argv
  .find((argument) => argument.startsWith("--plugin="))
  ?.split("=")[1];
const bridgeLock = JSON.parse(
  readFileSync(resolve(root, "scripts/bridges.lock.json"), "utf8"),
);

function cppJson(value) {
  const encoded = Array.from(JSON.stringify(value));
  const chunks = [];
  for (let offset = 0; offset < encoded.length; offset += 3000) {
    chunks.push(
      'R"PD(' + encoded.slice(offset, offset + 3000).join("") + ')PD"',
    );
  }
  return chunks.join("\n");
}

const plugins = selected
  ? [selected]
  : bridgeLock.bridges
      .filter(
        (bridge) =>
          bridge.enabled !== false &&
          existsSync(
            resolve(
              root,
              bridge.path,
              "plugins",
              bridge.id,
              "bridge/delivery.json",
            ),
          ),
      )
      .map((bridge) => bridge.id);

for (const id of plugins) {
  const bridge = bridgeLock.bridges.find((item) => item.id === id);
  if (!bridge) throw new Error("Unknown adapter: " + id);
  const base = resolve(root, bridge.path, "plugins", id);
  if (id === "maaend") {
    // 生产构建复用桥仓已提交的契约；本机存在上游源码时同时检查来源是否漂移。
    const fields = JSON.parse(
      readFileSync(
        resolve(base, "direct/generated/config-fields.json"),
        "utf8",
      ),
    );
    const version = createHash("sha256")
      .update(
        JSON.stringify({ sources: fields.sources, fields: fields.fields }),
      )
      .digest("hex");
    const header = readFileSync(
      resolve(base, "direct/generated/config_fields.hpp"),
      "utf8",
    );
    const compiled = [...header.matchAll(/R"CFG\(([\s\S]*?)\)CFG"/g)]
      .map((match) => match[1])
      .join("");
    if (
      fields.version !== version ||
      !header.includes('kMaaConfigVersion="' + version + '";') ||
      compiled !== JSON.stringify(fields.fields)
    )
      throw Error("MaaEnd 设置契约与编译输入不一致，请重新生成");
    const upstream = resolve(
      process.env.PUDDING_MXU_SOURCE ||
        resolve(root, "test/local-adapters/maaend/mxu-source"),
    );
    if (existsSync(upstream))
      for (const [path, expected] of Object.entries(fields.sources)) {
        if (
          createHash("sha256")
            .update(
              readFileSync(resolve(upstream, path), "utf8").replace(
                /\r\n/g,
                "\n",
              ),
            )
            .digest("hex") !== expected
        )
          throw Error("MaaEnd 设置来源已变化，请重新生成：" + path);
      }
    const maafw = JSON.parse(
      readFileSync(resolve(base, "bridge/generated/maafw-api.json"), "utf8"),
    );
    const maafwVersion = createHash("sha256")
      .update(JSON.stringify(maafw.methods))
      .digest("hex");
    const maafwHeader = readFileSync(
      resolve(base, "bridge/generated/maafw_api.hpp"),
      "utf8",
    );
    const maafwCompiled = [...maafwHeader.matchAll(/R"MFW\(([\s\S]*?)\)MFW"/g)]
      .map((match) => match[1])
      .join("");
    if (
      !Array.isArray(maafw.methods) ||
      maafw.methods.length !== 264 ||
      maafw.catalogVersion !== maafwVersion ||
      !maafwHeader.includes('kMaaFwApiVersion="' + maafwVersion + '";') ||
      maafwCompiled !== JSON.stringify(maafw.methods)
    )
      throw Error("MaaEnd MaaFramework 接口契约与编译输入不一致，请重新生成");
    const nativeCommands = JSON.parse(
      readFileSync(
        resolve(base, "direct/generated/native-commands.json"),
        "utf8",
      ),
    );
    const hostMethods = nativeCommands.methods
      .filter((method) => method.bridgeRuntime)
      .map((method) => ({
        methodId: method.methodId,
        name: method.displayName,
        displayName: method.displayName,
        group: method.group,
        effect: method.effect,
        summary: method.summary,
        inputSchema: method.inputSchema,
        returnType: method.returnType,
        source: method.source,
        bridgeRuntime: true,
      }));
    const hostVersion = createHash("sha256")
      .update(JSON.stringify(hostMethods))
      .digest("hex");
    const hostHeader = readFileSync(
      resolve(base, "bridge/generated/host_commands.hpp"),
      "utf8",
    );
    const hostCompiled = [...hostHeader.matchAll(/R"HOST\(([\s\S]*?)\)HOST"/g)]
      .map((match) => match[1])
      .join("");
    if (
      hostMethods.length !== 57 ||
      !hostHeader.includes('kMaaHostCommandsVersion="' + hostVersion + '";') ||
      hostCompiled !== JSON.stringify(hostMethods)
    )
      throw Error("MaaEnd 宿主命令适配契约与编译输入不一致，请重新生成");
  }
  const manifest = JSON.parse(readFileSync(pluginManifestFile(base), "utf8"));
  const tools = JSON.parse(
    readFileSync(resolve(base, "bridge/tools.json"), "utf8"),
  );
  const delivery = JSON.parse(
    readFileSync(resolve(base, "bridge/delivery.json"), "utf8"),
  );
  const execution = manifest.entry?.toolExecution;
  const providerTools = delivery.providerTools ?? [];
  if (
    manifest.schemaVersion !== 2 ||
    manifest.id !== id ||
    typeof manifest.entry?.run !== "string" ||
    !manifest.entry.run.trim() ||
    !execution ||
    !Array.isArray(tools) ||
    !Array.isArray(providerTools) ||
    new Set(providerTools).size !== providerTools.length ||
    tools.length + providerTools.length !== Object.keys(execution).length ||
    providerTools.some(
      (name) =>
        !Object.hasOwn(execution, name) ||
        tools.some((tool) => tool.name === name),
    ) ||
    !Array.isArray(delivery.headers) ||
    !Array.isArray(delivery.fallbackTools) ||
    delivery.fallbackTools.some((name) => !Object.hasOwn(execution, name)) ||
    (delivery.fallbackTools.length && !delivery.fallbackGuidance?.trim())
  ) {
    throw new Error("Invalid MCP adapter configuration: " + id);
  }
  const fallbackTools = new Set(delivery.fallbackTools);

  const names = new Set();
  const methods = tools.map(
    ({ path, name, title, description, inputSchema }) => {
      const policy = execution[name];
      if (
        !policy ||
        !title?.trim() ||
        !description?.trim() ||
        names.has(name) ||
        !/^[a-z0-9_.-]+$/.test(name) ||
        !/^\/[a-z]+(?:\/[a-z]+)*$/.test(path) ||
        path === "/mcp" ||
        inputSchema?.type !== "object"
      ) {
        throw new Error("Invalid MCP tool: " + id + "/" + name);
      }
      names.add(name);
      const fallbackOnly = fallbackTools.has(name);
      return {
        id: "tool." + name,
        title,
        kind: "tool",
        summary: description,
        source: "mcp",
        availability: "registered",
        bridgeSupported: true,
        callable: null,
        callabilityVerified: false,
        executionVerified: false,
        agentCall: { tool: "plugin." + id + "." + name, inputSchema },
        effect: policy.effect,
        exposure: policy.exposure,
        fallbackOnly,
        next: fallbackOnly
          ? delivery.fallbackGuidance
          : "按 inputSchema 取得当前对象与版本证据；已登记不等于宿主当前可用。",
      };
    },
  );
  const revision = createHash("sha256")
    .update(JSON.stringify(methods))
    .digest("hex");
  const bindings = tools.map(({ path, ...tool }) => ({ path, tool }));
  const outputs = {
    "contracts.hpp": [
      "#pragma once",
      "namespace pudding::disclosure {",
      "inline constexpr const char* kContractVersion = " +
        JSON.stringify(revision) +
        ";",
      "inline constexpr const char* kMcpServerName = " +
        JSON.stringify(id) +
        ";",
      "inline constexpr const char* kMcpServerVersion = " +
        JSON.stringify(manifest.version) +
        ";",
      "inline constexpr const char* kContracts =",
      cppJson(methods) + ";",
      "inline constexpr const char* kMcpBindings =",
      cppJson(bindings) + ";",
      "inline constexpr const char* kToolPolicies =",
      cppJson(execution) + ";",
      "}",
      "",
    ].join("\n"),
  };
  for (const name of delivery.headers) {
    if (
      typeof name !== "string" ||
      !/^[A-Za-z0-9_-]+\.hpp$/.test(name) ||
      Object.hasOwn(outputs, name)
    ) {
      throw new Error("Invalid shared header in bridge/delivery.json: " + id);
    }
    outputs[name] = readFileSync(
      resolve(root, "packages/bridge-disclosure", name),
      "utf8",
    );
  }
  for (const [name, content] of Object.entries(outputs)) {
    const path = resolve(base, "bridge/generated", name);
    const text =
      "// Generated by scripts/generate-adapter-disclosure.mjs. DO NOT EDIT.\n" +
      content;
    let old;
    try {
      old = readFileSync(path, "utf8");
    } catch {}
    if (old === text) continue;
    if (check) throw new Error("Stale generated adapter source: " + path);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
  }
  const providerProfile = resolve(base, "provider/profile.json");
  if (existsSync(providerProfile)) {
    const docs = JSON.parse(
      readFileSync(resolve(base, "provider/src/host-guides.json"), "utf8"),
    );
    if (
      docs.revision !== manifest.officialSource.revision ||
      !Object.keys(docs.entries).length
    ) {
      throw Error("请按当前宿主提交重新生成说明索引：" + id);
    }
    const operations = resolve(base, "provider/src/host_operations.rs");
    const implementation = readFileSync(
      resolve(root, "packages/bridge-disclosure/host_operations.rs"),
      "utf8",
    );
    if (
      !existsSync(operations) ||
      readFileSync(operations, "utf8") !== implementation
    ) {
      if (check) throw Error("本体注册表实现待同步：" + id);
      writeFileSync(operations, implementation);
    }
    const mappings = JSON.parse(
      readFileSync(resolve(base, "provider/runtime-bindings.json"), "utf8"),
    );
    for (const [method, binding] of Object.entries(mappings)) {
      if (
        !method.startsWith("runtime.") ||
        !Array.isArray(binding) ||
        !names.has(binding[0]) ||
        !binding[1]?.trim() ||
        fallbackTools.has(binding[0])
      ) {
        throw Error("无效的运行时业务映射或缺少接口说明：" + id + "/" + method);
      }
    }
    const path = resolve(base, "provider/src/generated.rs");
    let text =
      "// Generated by scripts/generate-adapter-disclosure.mjs. DO NOT EDIT.\n" +
      readFileSync(
        resolve(root, "packages/bridge-disclosure/native-provider.rs"),
        "utf8",
      );
    // 提供者本地工具由各桥自行实现，经过通用 schema 校验，不注册成宿主 HTTP 命令。
    const localPath = resolve(base, "provider/local-tools.json");
    if (existsSync(localPath)) {
      const local = JSON.parse(readFileSync(localPath, "utf8"));
      const seen = new Set();
      for (const row of local) {
        if (
          !providerTools.includes(row.name) ||
          seen.has(row.name) ||
          !row.description?.trim() ||
          row.inputSchema?.type !== "object"
        )
          throw Error("无效的提供者本地工具：" + id + "/" + row.name);
        seen.add(row.name);
      }
      const add = '    json!({"tools":tools})';
      const route = '    validate_input(&definition["inputSchema"], &args)?;';
      if (
        !text.includes(add) ||
        !text.includes(route) ||
        !existsSync(resolve(base, "provider/src/local_tools.rs"))
      )
        throw Error("缺少提供者本地工具接入点：" + id);
      text = text
        .replace(
          add,
          "    tools.extend_from_slice(local_tools::definitions());\n" + add,
        )
        .replace(
          route,
          route +
            "\n    if local_tools::handles(name) {\n        return local_tools::call(name, &args);\n    }",
        );
    }
    const old = existsSync(path) ? readFileSync(path, "utf8") : "";
    // Windows 检出可能转换 Rust 源码换行，生成器的首行始终使用 LF。
    if (old.replaceAll("\r\n", "\n") !== text.replaceAll("\r\n", "\n")) {
      if (check) throw Error("Stale native provider: " + path);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, text);
    }
  }
}
console.log(
  "Adapter disclosure " +
    (check ? "verified: " : "generated: ") +
    plugins.join(", "),
);
