// 从 MXU 正式配置类型生成字段契约；未知类型直接失败，不生成任意 JSON 写入口。
import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const check = process.argv.includes("--check");
const source = path.resolve(
  process.env.PUDDING_MXU_SOURCE ||
    path.join(root, "test/local-adapters/maaend/mxu-source"),
);
const output = path.join(
  root,
  "bridges/maaend/plugins/maaend/direct/generated",
);
const declarations = new Map();
const sources = {};
for (const relative of [
  "src/types/config.ts",
  "src/types/interface.ts",
  "src/themes/types.ts",
  "src/skins/types.ts",
]) {
  const text = fs
    .readFileSync(path.join(source, relative), "utf8")
    .replace(/\r\n/g, "\n");
  sources[relative] = crypto.createHash("sha256").update(text).digest("hex");
  const file = ts.createSourceFile(
    relative,
    text,
    ts.ScriptTarget.Latest,
    true,
  );
  for (const item of file.statements) {
    if (ts.isInterfaceDeclaration(item) || ts.isTypeAliasDeclaration(item))
      declarations.set(item.name.text, item);
  }
}
function shape(node, chain = []) {
  if (!node) throw Error("配置字段缺少类型");
  if (ts.isParenthesizedTypeNode(node)) return shape(node.type, chain);
  if (node.kind === ts.SyntaxKind.StringKeyword)
    return { type: "string", maxLength: 16384 };
  if (node.kind === ts.SyntaxKind.NumberKeyword) return { type: "number" };
  if (node.kind === ts.SyntaxKind.BooleanKeyword) return { type: "boolean" };
  if (ts.isLiteralTypeNode(node)) {
    const text = node.literal.getText();
    if (text === "null") return { type: "null" };
    return {
      const: ts.isStringLiteral(node.literal)
        ? node.literal.text
        : JSON.parse(text),
    };
  }
  if (ts.isUnionTypeNode(node))
    return { anyOf: node.types.map((type) => shape(type, chain)) };
  if (ts.isIntersectionTypeNode(node))
    return { allOf: node.types.map((type) => shape(type, chain)) };
  if (ts.isArrayTypeNode(node))
    return {
      type: "array",
      maxItems: 10000,
      items: shape(node.elementType, chain),
    };
  if (ts.isTypeReferenceNode(node)) {
    const name = node.typeName.getText();
    if (
      name === "Record" &&
      node.typeArguments?.length === 2 &&
      node.typeArguments[0].kind === ts.SyntaxKind.StringKeyword
    )
      return {
        type: "object",
        additionalProperties: shape(node.typeArguments[1], chain),
      };
    if (chain.includes(name))
      throw Error("配置类型存在递归：" + [...chain, name].join(" -> "));
    const declaration = declarations.get(name);
    if (!declaration) throw Error("未解析配置类型：" + name);
    const value = shape(
      ts.isTypeAliasDeclaration(declaration) ? declaration.type : declaration,
      [...chain, name],
    );
    if (name === "SchedulePolicy") {
      value.properties.id = {
        type: "string",
        pattern: "^[A-Za-z0-9_-]{1,128}$",
      };
      value.properties.weekdays = {
        type: "array",
        uniqueItems: true,
        maxItems: 7,
        items: { type: "integer", minimum: 0, maximum: 6 },
      };
      value.properties.times = {
        type: "array",
        uniqueItems: true,
        maxItems: 1440,
        items: { type: "string", pattern: "^([01][0-9]|2[0-3]):[0-5][0-9]$" },
      };
    }
    return value;
  }
  if (ts.isInterfaceDeclaration(node) || ts.isTypeLiteralNode(node)) {
    // TypeScript 的空类型字面量用于 string & {}，不表示 JSON 空对象。
    if (ts.isTypeLiteralNode(node) && !node.members.length) return {};
    const properties = {},
      required = [];
    for (const member of node.members) {
      if (!ts.isPropertySignature(member))
        throw Error("不支持的配置成员：" + member.getText());
      const key = member.name.text;
      properties[key] = shape(member.type, chain);
      if (!member.questionToken) required.push(key);
    }
    return {
      type: "object",
      properties,
      required,
      additionalProperties: false,
    };
  }
  throw Error("未支持的配置类型：" + node.getText());
}

const fields = [];
const restart = new Set([
  "tcpCompatMode",
  "webServerEnabled",
  "allowLanAccess",
  "webServerPort",
  "singleInstance",
]);
const immutable = new Set(["id", "controllerId", "resourceId", "tasks"]);
function describe(scope, type, selected) {
  const declaration = declarations.get(type);
  if (!declaration || !ts.isInterfaceDeclaration(declaration))
    throw Error("缺少配置声明：" + type);
  for (const member of declaration.members) {
    const key = member.name.text;
    if (selected && !selected.includes(key)) continue;
    const schema = shape(member.type);
    if (scope === "app" && key === "webServerPort")
      Object.assign(schema, { type: "integer", minimum: 1, maximum: 65535 });
    if (scope === "app" && key === "backgroundOpacity")
      Object.assign(schema, { minimum: 0, maximum: 100 });
    if (scope === "app" && key === "scheduledUpdateCheckTime")
      schema.pattern = "^([01][0-9]|2[0-3]):[0-5][0-9]$";
    if (scope === "app" && key === "addTaskPanelHeight")
      Object.assign(schema, { minimum: 100, maximum: 600 });
    if (scope === "app" && key === "maxLogsPerInstance")
      Object.assign(schema, { type: "integer", minimum: 1 });
    if (scope === "app" && key === "preActionConnectDelaySec")
      Object.assign(schema, { minimum: 0 });
    const file = member.getSourceFile();
    const location = file.getLineAndCharacterOfPosition(member.getStart());
    // getFullText 的前导 trivia 会包含上一字段的行尾注释，不能错配成当前字段说明。
    const precedingLine = file.getLineAndCharacterOfPosition(member.pos).line;
    const endingLine = file.getLineAndCharacterOfPosition(member.end).line;
    const comments = [
      ...(ts.getLeadingCommentRanges(file.text, member.pos) || []).filter(
        (range) =>
          file.getLineAndCharacterOfPosition(range.pos).line > precedingLine,
      ),
      ...(ts.getTrailingCommentRanges(file.text, member.end) || []).filter(
        (range) =>
          file.getLineAndCharacterOfPosition(range.pos).line === endingLine,
      ),
    ];
    const comment = comments
      .map((range) => file.text.slice(range.pos, range.end))
      .join("\n")
      .replace(/\r/g, "")
      .replace(/\/\*\*?|\*\/|\/\/|^\s*\*\s?/gm, "")
      .trim();
    const writable = scope !== "instance" || !immutable.has(key);
    fields.push({
      scope,
      key,
      schema,
      writable,
      optional: !!member.questionToken,
      sensitive:
        /cdk|token|secret|password|credential|githubPat/i.test(key) ||
        JSON.stringify(schema).includes('"githubPat"'),
      requiresRestart: scope === "app" && restart.has(key),
      description: comment || `${type}.${key}`,
      source: `${file.fileName}:${location.line + 1}`,
      ...(writable
        ? {}
        : {
            writeTool:
              key === "tasks"
                ? "config.update / selection.add / selection.remove"
                : "实例身份由宿主管理",
          }),
    });
  }
}
describe("app", "AppSettings");
describe("instance", "SavedInstance");
// 这两项是保存在根对象的界面偏好；其余根字段由专用实例、任务与选项入口管理。
const projectPreferences = ["customAccents", "lastActiveInstanceId"];
const structural = new Set([
  "version",
  "instances",
  "settings",
  "globalOptionValues",
  "recentlyClosed",
  "interfaceTaskSnapshot",
  "newTaskNames",
  "presetInitialized",
]);
for (const member of declarations.get("MxuConfig").members)
  if (
    !projectPreferences.includes(member.name.text) &&
    !structural.has(member.name.text)
  )
    throw Error("需要分类新的项目配置字段：" + member.name.text);
describe("project", "MxuConfig", projectPreferences);
const value = { sources, fields };
value.version = crypto
  .createHash("sha256")
  .update(JSON.stringify(value))
  .digest("hex");
const encoded = Array.from(JSON.stringify(fields));
const chunks = [];
for (let i = 0; i < encoded.length; i += 3000)
  chunks.push('R"CFG(' + encoded.slice(i, i + 3000).join("") + ')CFG"');
const files = {
  "config-fields.json": JSON.stringify(value, null, 2) + "\n",
  "config_fields.hpp":
    "// 由 scripts/generate-maaend-settings.mjs 从宿主配置类型生成。\n#pragma once\ninline constexpr const char* kMaaConfigFields=\n" +
    chunks.join("\n") +
    ';\ninline constexpr const char* kMaaConfigVersion="' +
    value.version +
    '";\n',
};
for (const [name, text] of Object.entries(files)) {
  const destination = path.join(output, name);
  if (check) {
    if (
      !fs.existsSync(destination) ||
      fs.readFileSync(destination, "utf8") !== text
    )
      throw Error("设置契约需要重新生成：" + destination);
  } else fs.writeFileSync(destination, text);
}
console.log(
  JSON.stringify({
    fields: fields.length,
    writable: fields.filter((field) => field.writable).length,
    version: value.version,
    check,
  }),
);
