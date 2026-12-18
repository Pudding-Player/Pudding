// 从固定的 maa-framework-rs 动态绑定声明提取 MaaFramework C API 元数据。
// 生成文件是独立插件仓的固定输入；未提供上游绑定源码时只做 --check 一致性校验。
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const output = resolve(root, "bridges/maaend/plugins/maaend/bridge/generated");
const jsonPath = resolve(output, "maafw-api.json");
const headerPath = resolve(output, "maafw_api.hpp");
const check = process.argv.includes("--check");
const sourceArgument = process.argv
  .slice(2)
  .find((value) => !value.startsWith("--"));
const source =
  sourceArgument || process.env.PUDDING_MAAFRAMEWORK_BINDINGS || "";
const UPSTREAM =
  "https://github.com/MaaXYZ/maa-framework-rs@a6fb8ccb06564ee917e470bd28f6da5f52a8a8a2";

function cppJson(value) {
  const chars = Array.from(JSON.stringify(value));
  const chunks = [];
  for (let offset = 0; offset < chars.length; offset += 3000) {
    chunks.push(
      'R"MFW(' + chars.slice(offset, offset + 3000).join("") + ')MFW"',
    );
  }
  return chunks.join("\n");
}

function splitTop(text, separator = ",") {
  const out = [];
  let depth = 0,
    start = 0;
  for (let i = 0; i < text.length; i++) {
    if (text.startsWith("->", i)) {
      i++;
      continue;
    }
    const c = text[i];
    if ("<([".includes(c)) depth++;
    else if (">)]".includes(c)) depth--;
    else if (c === separator && depth === 0) {
      out.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  if (text.slice(start).trim()) out.push(text.slice(start).trim());
  return out;
}

function structBody(text, name) {
  const start = text.indexOf(`pub struct ${name} {`);
  if (start < 0) throw Error("缺少结构：" + name);
  let depth = 0;
  for (let i = start; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}") {
      depth--;
      if (depth === 0) return text.slice(start + 1, i);
    }
  }
  throw Error("结构未闭合：" + name);
}

function parseFunctions(bindings) {
  const body = structBody(bindings, "MaaFramework");
  const marks = [...body.matchAll(/\n    pub (\w+):\s*/g)].map((match) => ({
    name: match[1],
    start: match.index,
    end: match.index + match[0].length,
  }));
  const functions = [];
  for (let index = 0; index < marks.length; index++) {
    const current = marks[index];
    const segment = body
      .slice(
        current.end,
        index + 1 < marks.length ? marks[index + 1].start : body.length,
      )
      .trim();
    const call = /unsafe extern "C" fn\s*\(/.exec(segment);
    if (!call) throw Error("无法解析函数签名：" + current.name);
    const paren = call.index + call[0].length - 1;
    let depth = 0,
      close = -1;
    for (let i = paren; i < segment.length; i++) {
      if (segment[i] === "(") depth++;
      else if (segment[i] === ")") {
        depth--;
        if (depth === 0) {
          close = i;
          break;
        }
      }
    }
    if (close < 0) throw Error("函数参数未闭合：" + current.name);
    const paramsText = segment.slice(paren + 1, close);
    let rest = segment.slice(close + 1).trim();
    let returns = "()";
    if (rest.startsWith("->")) {
      rest = rest.slice(2).trim();
      const cut = splitTop(rest);
      returns = (cut[0] || "").replace(/,$/, "").trim();
    }
    const params = splitTop(paramsText).map((entry) => {
      const split = entry.indexOf(":");
      if (split < 0) throw Error("无法解析参数：" + current.name + " " + entry);
      return {
        name: entry
          .slice(0, split)
          .trim()
          .replace(/^mut\s+/, ""),
        type: entry.slice(split + 1).trim(),
      };
    });
    functions.push({
      name: current.name,
      params,
      returns,
      signature: segment.replace(/\s+/g, " "),
    });
  }
  return functions;
}

const HANDLE_TYPES = new Set([
  "MaaTasker",
  "MaaResource",
  "MaaController",
  "MaaContext",
  "MaaStringBuffer",
  "MaaImageBuffer",
  "MaaStringListBuffer",
  "MaaImageListBuffer",
  "MaaRect",
  "MaaAgentClient",
  "MaaToolkitAdbDevice",
  "MaaToolkitAdbDeviceList",
  "MaaToolkitDesktopWindow",
  "MaaToolkitDesktopWindowList",
  "MaaToolkitGamescopeInstance",
  "MaaToolkitGamescopeInstanceList",
  "MaaToolkitIOSDevice",
  "MaaToolkitIOSDeviceList",
  "MaaToolkitWin32ChildSession",
  "MaaToolkitPortalHelper",
]);

const CATEGORY = [
  ["tasker", /^MaaTasker/],
  ["resource", /^MaaResource/],
  [
    "controller",
    /^Maa(?:Controller|Win32ControllerCreate|AdbControllerCreate|HarmonyOSControllerCreate|IOSControllerCreate|MacOSControllerCreate|AndroidNativeControllerCreate|IpcControllerCreate|CustomController|DbgControllerCreate|ReplayControllerCreate|RecordControllerCreate|PlayCoverControllerCreate|WlRootsControllerCreate|KWinControllerCreate|LinuxControllerCreate|GamepadControllerCreate)/,
  ],
  ["context", /^MaaContext/],
  [
    "buffer",
    /^Maa(?:StringBuffer|StringListBuffer|ImageBuffer|ImageListBuffer|Rect)/,
  ],
  ["agent", /^MaaAgent(?:Client|Server)/],
  ["toolkit", /^MaaToolkit/],
  ["global", /^Maa(?:Global|SetGlobalOption|Version)/],
];
const GROUP_NAMES = {
  tasker: "MaaFramework · 任务器",
  resource: "MaaFramework · 资源",
  controller: "MaaFramework · 控制器",
  context: "MaaFramework · 上下文",
  buffer: "MaaFramework · 缓冲",
  agent: "MaaAgent · 客户端与服务",
  toolkit: "MaaToolkit · 设备与窗口",
  global: "MaaFramework · 全局",
  general: "MaaFramework · 其他",
};
const MODULE_NAMES = {
  toolkit: "MaaToolkit.dll",
  agentClient: "MaaAgentClient.dll",
  agentServer: "MaaAgentServer.dll",
  framework: "MaaFramework.dll",
};

function categoryOf(name) {
  for (const [category, pattern] of CATEGORY)
    if (pattern.test(name)) return category;
  return "general";
}

function moduleOf(name, category) {
  if (category === "toolkit") return MODULE_NAMES.toolkit;
  if (name.startsWith("MaaAgentClient")) return MODULE_NAMES.agentClient;
  if (name.startsWith("MaaAgentServer")) return MODULE_NAMES.agentServer;
  return MODULE_NAMES.framework;
}

function unwrapPointer(type) {
  const match = /^\*(?:const|mut)\s+(.+)$/.exec(type);
  return match ? match[1].trim() : null;
}

const INT_KINDS = {
  MaaBool: "bool",
  MaaSize: "u64",
  MaaId: "i64",
  MaaCtrlId: "i64",
  MaaResId: "i64",
  MaaTaskId: "i64",
  MaaRecoId: "i64",
  MaaActId: "i64",
  MaaNodeId: "i64",
  MaaWfId: "i64",
  MaaSinkId: "i64",
  MaaStatus: "i32",
  MaaOption: "i32",
  MaaGlobalOption: "i32",
  MaaResOption: "i32",
  MaaCtrlOption: "i32",
  MaaTaskerOption: "i32",
  MaaLoggingLevel: "i32",
  MaaStatusEnum: "u32",
  MaaLoggingLevelEnum: "u32",
  MaaInferenceDevice: "i32",
  MaaInferenceExecutionProvider: "i32",
  MaaInferenceDeviceEnum: "i32",
  MaaInferenceExecutionProviderEnum: "u32",
  MaaGlobalOptionEnum: "u32",
  MaaResOptionEnum: "u32",
  MaaCtrlOptionEnum: "u32",
  MaaTaskerOptionEnum: "u32",
  MaaAdbScreencapMethod: "u64",
  MaaAdbInputMethod: "u64",
  MaaHarmonyOSScreencapMethod: "u64",
  MaaHarmonyOSInputMethod: "u64",
  MaaIOSScreencapMethod: "u64",
  MaaIOSConnectionMethod: "i32",
  MaaIOSConnectionMethodEnum: "u32",
  MaaWin32ScreencapMethod: "u64",
  MaaWin32InputMethod: "u64",
  MaaMacOSScreencapMethod: "u64",
  MaaMacOSInputMethod: "u64",
  MaaLinuxScreencapMethod: "u64",
  MaaLinuxInputMethod: "u64",
  MaaGamepadType: "u64",
  MaaGamepadButton: "u64",
  MaaGamepadTouch: "u64",
  MaaControllerFeature: "u64",
  MaaMacOSPermission: "i32",
  MaaMacOSPermissionEnum: "u32",
  "::std::os::raw::c_int": "i32",
  i32: "i32",
  i64: "i64",
  u16: "u32",
  u32: "u32",
  u64: "u64",
};

const OUT_KINDS = {
  MaaBool: "out-bool",
  MaaSize: "out-u64",
  MaaId: "out-i64",
  MaaCtrlId: "out-i64",
  MaaResId: "out-i64",
  MaaTaskId: "out-i64",
  MaaRecoId: "out-i64",
  MaaActId: "out-i64",
  MaaNodeId: "out-i64",
  MaaWfId: "out-i64",
  MaaStatus: "out-i32",
  MaaLoggingLevel: "out-i32",
  i32: "out-i32",
  "::std::os::raw::c_int": "out-i32",
  u32: "out-u32",
  i64: "out-i64",
  u64: "out-u64",
};

function classifyParam(fn, param, index, params) {
  const { name, type } = param;
  if (name === "trans_arg") return { kind: "trans-arg", hidden: true };
  if (name === "userdata") return { kind: "userdata", hidden: true };
  if (type === "MaaOptionValue") return { kind: "option-value", visible: true };
  if (
    type === "MaaOptionValueSize" &&
    params[index - 1]?.type === "MaaOptionValue"
  )
    return { kind: "option-size", hidden: true };
  if (type === "MaaEventCallback") return { kind: "event-sink", hidden: true };
  if (type === "MaaToolkitIOSDeviceCancelCallback")
    return { kind: "cancel-callback", hidden: true };
  if (
    type === "MaaCustomRecognitionCallback" ||
    type === "MaaCustomActionCallback"
  )
    return { kind: "callback-pointer", hidden: true };

  if (
    type === "*const ::std::os::raw::c_char" ||
    type === "*mut ::std::os::raw::c_char"
  )
    return { kind: "string" };
  if (type === "MaaImageRawData") return { kind: "raw-bytes" };
  if (type === "MaaImageEncodedData") return { kind: "encoded-bytes" };
  if (type === "*mut ::std::os::raw::c_void") {
    if (/^hWnd$/i.test(name)) return { kind: "window-handle" };
    if (name === "controller_arg")
      return { kind: "callback-pointer", hidden: true };
    throw Error(`未分类的 void* 参数：${fn.name}.${name}`);
  }
  if (
    type === "*const MaaCustomControllerCallbacks" ||
    type === "*mut MaaCustomControllerCallbacks"
  )
    return { kind: "callback-pointer", hidden: true };

  if (INT_KINDS[type]) return { kind: INT_KINDS[type], rustType: type };

  const pointee = unwrapPointer(type);
  if (pointee) {
    if (HANDLE_TYPES.has(pointee))
      return { kind: "handle", handleType: pointee };
    if (OUT_KINDS[pointee]) {
      const next = params[index + 1];
      const pair =
        /_list$/.test(name) &&
        next &&
        next.type === "*mut MaaSize" &&
        /_size$/.test(next.name);
      if (pair) {
        return {
          kind: "out-array",
          hidden: true,
          elem: OUT_KINDS[pointee] === "out-i64" ? "i64" : "i32",
          pair: next.name,
        };
      }
      return { kind: OUT_KINDS[pointee], hidden: true };
    }
    throw Error(`未分类的指针参数：${fn.name}.${name}: ${type}`);
  }
  throw Error(`未分类的参数类型：${fn.name}.${name}: ${type}`);
}

function classifyReturn(type) {
  if (type === "()") return { kind: "null" };
  if (type === "MaaBool") return { kind: "bool" };
  if (INT_KINDS[type]) return { kind: INT_KINDS[type], rustType: type };
  if (type === "*const ::std::os::raw::c_char") return { kind: "string" };
  if (type === "MaaImageRawData") return { kind: "raw-bytes-return" };
  if (type === "MaaImageEncodedData") return { kind: "encoded-bytes-return" };
  if (type === "*mut ::std::os::raw::c_void") return { kind: "ptr-int" };
  const pointee = unwrapPointer(type);
  if (pointee && HANDLE_TYPES.has(pointee))
    return { kind: "handle", handleType: pointee };
  throw Error(`未分类的返回类型：${type}`);
}

function isReadOnly(name, category) {
  if (/^MaaVersion$/.test(name)) return true;
  if (category === "tasker")
    return (
      /(?:Status|Wait|Running|Stopping|Inited|Get\w+)$/.test(name) &&
      !/^MaaTaskerCreate/.test(name)
    );
  if (category === "resource")
    return (
      /(?:Loaded|GetHash|GetNodeData|Get\w+)$/.test(name) &&
      !/Clear|Destroy|Create/.test(name)
    );
  if (category === "controller")
    return /(?:Connected|CachedImage|Get\w+)$/.test(name);
  if (category === "context")
    return /^MaaContext(?:Get\w+|Anchor\w*|HitCount\w*)$/.test(name);
  if (category === "buffer")
    return /(?:IsEmpty|Size|Width|Height|Channels|Type|Get\w+|At)$/.test(name);
  if (category === "toolkit")
    return (
      /(?:ListSize|ListAt|ListGetWarnings|Get\w+|CheckPermission|Is\w+)$/.test(
        name,
      ) && !/Set|Destroy|Create|Find|Init|Request|Reveal/.test(name)
    );
  if (category === "agent")
    return /(?:Identifier|Connected|Alive|GetCustom\w+)$/.test(name);
  if (category === "global") return name === "MaaVersion";
  return false;
}

function isGameWrite(name, category) {
  if (category === "controller" && /^MaaControllerPost/.test(name)) return true;
  if (
    name === "MaaTaskerPostTask" ||
    name === "MaaTaskerPostRecognition" ||
    name === "MaaTaskerPostAction" ||
    name === "MaaTaskerPostStop"
  )
    return true;
  if (
    /^MaaContext(?:RunTask|RunRecognition|RunAction|RunRecognitionDirect|RunActionDirect|WaitFreezes|OverridePipeline|OverrideNext|OverrideImage)$/.test(
      name,
    )
  )
    return true;
  return false;
}

const EXACT_SUMMARIES = {
  MaaVersion: "读取当前已加载的 MaaFramework 版本字符串。",
  MaaTaskerCreate:
    "创建任务器句柄。需要绑定资源与控制器并完成初始化后才能提交任务。",
  MaaTaskerDestroy:
    "销毁任务器并释放其资源；已提交任务的回执可能与句柄生命周期无关。",
  MaaTaskerBindResource: "将现有资源句柄绑定到任务器。",
  MaaTaskerBindController: "将现有控制器句柄绑定到任务器。",
  MaaTaskerInited: "查询任务器是否已完成资源和控制器绑定。",
  MaaTaskerPostTask:
    "提交任务入口和流程覆盖 JSON，返回任务编号。受理不代表任务完成。",
  MaaTaskerPostRecognition: "提交单次识别请求并返回编号。",
  MaaTaskerPostAction: "提交单次动作请求并返回编号。",
  MaaTaskerStatus: "按任务编号查询状态；终态需按返回状态解释。",
  MaaTaskerWait:
    "阻塞等待指定任务到达终态并返回状态；调用会占用当前请求直至返回。",
  MaaTaskerRunning: "查询任务器是否仍有任务在运行。",
  MaaTaskerPostStop:
    "请求停止任务器当前任务并返回编号；停止是否生效需继续查询状态。",
  MaaTaskerStopping: "查询任务器是否正在停止。",
  MaaTaskerGetResource: "读取任务器当前绑定的资源句柄。",
  MaaTaskerGetController: "读取任务器当前绑定的控制器句柄。",
  MaaTaskerClearCache: "清除任务器缓存的识别与节点数据。",
  MaaTaskerOverridePipeline: "覆盖已提交任务的流程参数，影响后续节点。",
  MaaResourceCreate: "创建资源句柄。",
  MaaResourceDestroy: "销毁资源并释放其加载内容。",
  MaaResourcePostBundle: "提交资源目录加载并返回编号；完成后用 Loaded 查询。",
  MaaResourcePostOcrModel: "提交 OCR 模型目录加载并返回编号。",
  MaaResourcePostPipeline: "提交流程目录加载并返回编号。",
  MaaResourcePostImage: "提交图片目录加载并返回编号。",
  MaaResourceOverridePipeline: "覆盖已加载资源中的流程定义。",
  MaaResourceOverrideNext: "覆盖指定节点的 next 列表。",
  MaaResourceOverrideImage: "覆盖已加载资源中的指定图片。",
  MaaResourceGetNodeData: "读取指定节点的流程定义文本。",
  MaaControllerPostConnection:
    "提交控制器连接并返回编号；连接结果需查询 Connected。",
  MaaControllerConnected: "查询控制器是否已连接。",
  MaaControllerPostClick: "向控制器提交点击请求并返回编号。",
  MaaControllerPostScreencap:
    "向控制器提交截图请求并返回编号；图像需另行读取。",
  MaaControllerCachedImage: "将控制器最近缓存的截图写入指定图像缓冲。",
  MaaControllerGetResolution: "读取控制器当前分辨率宽高。",
  MaaControllerPostClickKey: "向控制器提交按键点击请求并返回编号。",
  MaaControllerPostInputText: "向控制器提交文本输入请求并返回编号。",
  MaaControllerPostStartApp: "向控制器提交启动应用请求并返回编号。",
  MaaControllerPostStopApp: "向控制器提交停止应用请求并返回编号。",
  MaaControllerPostSwipe: "向控制器提交滑动请求并返回编号。",
  MaaControllerPostTouchDown: "向控制器提交触摸按下请求并返回编号。",
  MaaControllerPostTouchMove: "向控制器提交触摸移动请求并返回编号。",
  MaaControllerPostTouchUp: "向控制器提交触摸抬起请求并返回编号。",
  MaaControllerPostClickV2: "按扩展参数向控制器提交点击请求并返回编号。",
  MaaControllerPostSwipeV2: "按扩展参数向控制器提交滑动请求并返回编号。",
  MaaControllerPostShellCommand:
    "通过控制器执行命令并返回编号；输出需通过 GetShellOutput 读取。",
  MaaStringBufferCreate: "创建字符串缓冲句柄，用于接收文本类接口输出。",
  MaaStringBufferGet: "读取字符串缓冲中的 UTF-8 文本副本。",
  MaaStringBufferSet: "设置字符串缓冲内容（以 NUL 结尾的文本）。",
  MaaStringBufferSetEx:
    "按显式长度设置字符串缓冲内容；大小由桥按文本字节长度自动填入。",
  MaaImageBufferCreate: "创建图像缓冲句柄，用于接收截图或识别图像。",
  MaaImageBufferGetEncoded: "读取图像缓冲中的编码图像字节（Base64 返回）。",
  MaaImageBufferGetEncodedSize: "读取图像缓冲中编码图像的字节数。",
  MaaImageBufferSetEncoded:
    "将 Base64 编码图像字节写入图像缓冲；大小自动计算。",
  MaaImageBufferGetRawData: "读取图像缓冲原始像素字节（Base64 返回）。",
  MaaImageBufferSetRawData:
    "将 Base64 原始像素写入图像缓冲并指定宽高与像素类型。",
  MaaImageListBufferCreate: "创建图像列表缓冲句柄。",
  MaaStringListBufferCreate: "创建字符串列表缓冲句柄。",
  MaaRectCreate: "创建矩形句柄，用于接收识别或节点位置结果。",
  MaaRectSet: "设置矩形句柄的 x、y、宽与高。",
  MaaGlobalSetOption:
    "设置 MaaFramework 全局选项；值类型与宽度按选项要求编码。",
  MaaSetGlobalOption: "设置 MaaFramework 全局选项（旧别名）。",
  MaaGlobalLoadPlugin: "在当前进程内加载 MaaFramework 插件库。",
  MaaGlobalGetPluginList: "读取已加载插件的声明列表 JSON。",
  MaaGlobalFlushPlugins: "刷新已加载插件状态。",
  MaaGlobalShutdownPlugins: "关闭并释放已加载插件。",
  MaaToolkitConfigInitOption: "初始化 MaaToolkit 配置目录与默认配置。",
  MaaToolkitAdbDeviceFind: "扫描 ADB 设备并填充结果列表。",
  MaaToolkitDesktopWindowFindAll: "枚举桌面窗口并填充结果列表。",
  MaaAgentClientCreate: "创建 Agent 客户端句柄，按默认标识连接。",
  MaaAgentClientCreateV2: "使用字符串缓冲中的标识创建 Agent 客户端。",
  MaaAgentClientCreateTcp: "按端口创建 TCP 模式的 Agent 客户端。",
  MaaAgentClientConnect: "连接 Agent 服务并返回是否成功。",
  MaaAgentClientConnected: "查询 Agent 客户端当前是否已连接。",
  MaaAgentClientAlive: "查询 Agent 客户端会话是否存活。",
  MaaAgentClientBindResource: "将资源句柄绑定到 Agent 客户端。",
  MaaAgentClientGetCustomActionList: "读取已连接 Agent 注册的自定义动作列表。",
  MaaAgentClientGetCustomRecognitionList:
    "读取已连接 Agent 注册的自定义识别列表。",
  MaaAgentServerStartUp: "以指定标识启动 MaaAgentServer 监听。",
  MaaAgentServerShutDown: "关闭 MaaAgentServer 监听。",
  MaaAgentServerJoin: "等待 MaaAgentServer 会话结束。",
  MaaAgentServerDetach: "分离 MaaAgentServer 会话。",
  MaaTaskerAddSink: "为任务器注册事件回调；桥接管回调并把事件写入事件队列。",
  MaaTaskerAddContextSink:
    "为任务器注册上下文事件回调；桥接管回调并写入事件队列。",
  MaaResourceAddSink: "为资源注册事件回调；桥接管回调并写入事件队列。",
  MaaControllerAddSink: "为控制器注册事件回调；桥接管回调并写入事件队列。",
  MaaTaskerGetRecognitionDetail:
    "读取识别结果详情，包含节点名、算法、命中、矩形、详情 JSON 与图像缓冲。",
  MaaTaskerGetActionDetail: "读取动作结果详情。",
  MaaTaskerGetWaitFreezesDetail: "读取等待冻结结果详情与识别编号列表。",
  MaaTaskerGetNodeDetail: "读取节点详情与关联的识别、动作编号。",
  MaaTaskerGetTaskDetail: "读取任务详情、节点编号列表与状态。",
};

const ACTION_WORDS = [
  ["Create", "创建"],
  ["Destroy", "销毁"],
  ["ClearCustom", "清空自定义"],
  ["RegisterCustom", "注册自定义"],
  ["UnregisterCustom", "注销自定义"],
  ["Clear", "清空"],
  ["AddContextSink", "添加上下文事件回调到"],
  ["AddSink", "添加事件回调到"],
  ["RemoveContextSink", "移除上下文事件回调自"],
  ["RemoveSink", "移除事件回调自"],
  ["ClearContextSinks", "清空上下文事件回调于"],
  ["ClearSinks", "清空事件回调于"],
  ["Post", "提交操作到"],
  ["Override", "覆盖"],
  ["Bind", "绑定"],
  ["Get", "读取"],
  ["Set", "设置"],
  ["Is", "查询"],
  ["Find", "扫描"],
  ["Load", "加载"],
  ["Flush", "刷新"],
  ["Shutdown", "关闭"],
  ["StartUp", "启动"],
  ["ShutDown", "关闭"],
  ["Join", "等待"],
  ["Detach", "分离"],
  ["Connect", "连接"],
  ["Disconnect", "断开"],
  ["Register", "登记"],
  ["Resize", "调整尺寸"],
  ["At", "读取项"],
  ["Append", "追加"],
  ["Remove", "移除"],
  ["Run", "执行"],
  ["WaitFreezes", "等待画面稳定"],
  ["Clone", "克隆"],
  ["RevealPermissionSettings", "打开权限设置"],
  ["RequestPermission", "请求权限"],
  ["CheckPermission", "检查权限"],
];
const OBJECT_WORDS = {
  MaaTasker: "任务器",
  MaaResource: "资源",
  MaaController: "控制器",
  MaaContext: "上下文",
  MaaStringBuffer: "字符串缓冲",
  MaaStringListBuffer: "字符串列表缓冲",
  MaaImageBuffer: "图像缓冲",
  MaaImageListBuffer: "图像列表缓冲",
  MaaRect: "矩形",
  MaaAgentClient: "Agent 客户端",
  MaaAgentServer: "Agent 服务",
  MaaToolkitAdbDevice: "ADB 设备",
  MaaToolkitAdbDeviceList: "ADB 设备列表",
  MaaToolkitDesktopWindow: "桌面窗口",
  MaaToolkitDesktopWindowList: "桌面窗口列表",
  MaaToolkitGamescopeInstance: "Gamescope 实例",
  MaaToolkitGamescopeInstanceList: "Gamescope 实例列表",
  MaaToolkitIOSDevice: "iOS 设备",
  MaaToolkitIOSDeviceList: "iOS 设备列表",
  MaaToolkitWin32ChildSession: "Win32 子会话",
  MaaToolkitPortalHelper: "Portal 辅助器",
  MaaGlobal: "全局",
};

const FIELD_WORDS = {
  Name: "名称",
  AdbPath: "ADB 路径",
  Address: "地址",
  ScreencapMethods: "截图方式",
  InputMethods: "输入方式",
  Config: "配置",
  ClassName: "窗口类名",
  WindowName: "窗口标题",
  Handle: "窗口句柄",
  DisplayNo: "显示编号",
  EisSocketPath: "EIS 套接字路径",
  PipeWireNodeId: "PipeWire 节点编号",
  Udid: "设备标识",
  State: "设备状态",
  Connections: "连接方式",
  Warnings: "警告列表",
  X: "横坐标",
  Y: "纵坐标",
  W: "宽度",
  H: "高度",
  Width: "宽度",
  Height: "高度",
  Channels: "通道数",
  Size: "长度",
  Data: "数据",
  Type: "类型",
  Version: "版本",
  Hash: "哈希",
  Anchor: "锚点",
  HitCount: "命中计数",
  TaskId: "任务编号",
  Tasker: "任务器",
  Resource: "资源",
  Controller: "控制器",
};

function describe(name, category) {
  if (EXACT_SUMMARIES[name]) return EXACT_SUMMARIES[name];
  let rest = name.replace(/^Maa/, "");
  const matchedObject = Object.keys(OBJECT_WORDS)
    .filter((key) => key !== "MaaGlobal" && name.startsWith(key))
    .sort((left, right) => right.length - left.length)[0];
  if (matchedObject) rest = rest.slice(matchedObject.length - 3);
  else if (name.startsWith("MaaGlobal")) rest = rest.slice("Global".length);
  else if (name.startsWith("MaaToolkit")) rest = rest.slice("Toolkit".length);
  const object = matchedObject
    ? OBJECT_WORDS[matchedObject]
    : name.startsWith("MaaToolkit")
      ? "工具集"
      : name.startsWith("MaaGlobal")
        ? "全局"
        : "MaaFramework";
  if (!rest) return `读取${object}接口。`;
  if (rest === "FindWithOptions")
    return `使用附加选项扫描${object}并填充结果列表。`;
  if (rest.startsWith("List")) {
    const sub = rest.slice(4);
    if (sub === "At") return `读取${object}中的指定一项。`;
    if (sub === "Size") return `读取${object}的条目数量。`;
  }
  const [prefix, word] =
    ACTION_WORDS.find(([key]) => rest.startsWith(key)) || [];
  if (prefix) {
    const tail = rest.slice(prefix.length);
    if (!tail) return `${word}${object}。`;
    if (FIELD_WORDS[tail]) return `${word}${object}的${FIELD_WORDS[tail]}。`;
    return `${word}${object}（${tail}）。`;
  }
  return `调用${object}接口 ${name}。`;
}

function schemaFor(param) {
  switch (param.kind) {
    case "bool":
      return { type: "boolean" };
    case "i32":
      return { type: "integer", minimum: -2147483648, maximum: 2147483647 };
    case "u32":
      return { type: "integer", minimum: 0, maximum: 4294967295 };
    case "i64":
      return {
        type: "integer",
        minimum: -9007199254740991,
        maximum: 9007199254740991,
      };
    case "u64":
      return { type: "integer", minimum: 0, maximum: 9007199254740991 };
    case "string":
      return { type: "string" };
    case "handle":
      return {
        type: "string",
        pattern: "^h[0-9]+$",
        description: `${param.handleType} 句柄编号，由返回该类型的函数创建或读取`,
      };
    case "window-handle":
      return {
        type: "integer",
        minimum: 0,
        maximum: 9007199254740991,
        description: "窗口句柄整数值",
      };
    case "option-value":
      return {
        description:
          "选项值：布尔按 1 字节编码，字符串按 UTF-8 字节，整数默认 int32，数组按 int32 序列；需要 64 位计数或显式宽度时传 {type:'bool'|'int32'|'int64'|'uint64'|'string'|'bytes'|'int32[]', value:...}",
      };
    case "raw-bytes":
    case "encoded-bytes":
      return { type: "string", description: "Base64 编码的二进制数据" };
    default:
      return null;
  }
}

function buildMetadata(functions) {
  const methods = [];
  for (const fn of functions) {
    const category = categoryOf(fn.name);
    const params = [];
    const properties = {};
    const required = [];
    const hidden = new Set();
    let unsupported = null;
    let hasCallback = false;
    let outArray = null;
    for (let index = 0; index < fn.params.length; index++) {
      const raw = fn.params[index];
      let classified;
      try {
        classified = classifyParam(fn, raw, index, fn.params);
      } catch (error) {
        throw Error(error.message + " @ " + fn.signature);
      }
      if (classified.kind === "callback-pointer") hasCallback = true;
      if (classified.kind === "out-array") {
        if (outArray) throw Error("多个输出数组：" + fn.name);
        outArray = {
          param: raw.name,
          elem: classified.elem,
          sizeParam: classified.pair,
        };
        hidden.add(classified.pair);
      }
      if (
        (classified.kind === "string" ||
          classified.kind === "raw-bytes" ||
          classified.kind === "encoded-bytes") &&
        fn.params[index + 1]?.name === "size" &&
        /^u64$/.test(INT_KINDS[fn.params[index + 1].type] || "")
      ) {
        hidden.add("size");
      }
      const entry = {
        name: raw.name,
        type: classified.kind,
        ...(classified.handleType ? { handleType: classified.handleType } : {}),
        ...(classified.rustType ? { rustType: classified.rustType } : {}),
      };
      if (classified.kind === "out-array") {
        entry.elem = classified.elem;
        entry.sizeParam = classified.pair;
      }
      if (classified.hidden) entry.hidden = true;
      params.push(entry);
      if (!classified.hidden && !hidden.has(raw.name)) {
        const schema = schemaFor(classified);
        if (!schema)
          throw Error(
            `缺少参数模式：${fn.name}.${raw.name}: ${classified.kind}`,
          );
        properties[raw.name] = schema;
        required.push(raw.name);
      }
    }
    if (hasCallback) {
      properties.callback = {
        type: "object",
        description:
          "桥侧回调配置：识别/自定义动作支持 {mode:'http',url:'http://127.0.0.1:端口/路径'} 或 {mode:'fixed',return:true,box:[x,y,w,h],detail:'...'}；自定义控制器仅支持 {mode:'http',url:'...'}。",
      };
      required.push("callback");
    }
    for (let index = 0; index < fn.params.length; index++) {
      const raw = fn.params[index];
      if (hidden.has(raw.name)) {
        const entry = params[index];
        entry.hidden = true;
      }
    }
    const result = classifyReturn(fn.returns);
    if (result.kind === "unsupported-return")
      unsupported = "返回值是原始指针，JSON 接口无法安全表达。";
    const fields = Object.keys(properties).filter((key) =>
      required.includes(key),
    );
    const inputSchema = {
      type: "object",
      properties,
      required,
      additionalProperties: false,
    };
    const method = {
      methodId: "maafw." + fn.name,
      name: fn.name,
      module: moduleOf(fn.name, category),
      category,
      group: GROUP_NAMES[category],
      effect: isReadOnly(fn.name, category)
        ? "readOnly"
        : isGameWrite(fn.name, category)
          ? "gameWrite"
          : "hostCommand",
      summary: describe(fn.name, category),
      signature: fn.signature,
      params,
      result,
      inputSchema,
      ...(unsupported ? { unsupportedReason: unsupported } : {}),
    };
    if (/^Maa\w+Destroy$/.test(fn.name) && params[0]?.type === "handle")
      method.destroysFirstHandle = true;
    if (
      result.kind === "handle" &&
      params[0]?.type === "handle" &&
      /List$/.test(params[0].handleType) &&
      !/List$/.test(result.handleType)
    )
      method.borrowedFromFirstParam = true;
    methods.push(method);
  }
  return methods;
}

function generate() {
  if (!source) throw Error("请提供 maa-framework-rs dynamic_bindings.rs 路径");
  if (!existsSync(source)) throw Error("绑定源码不存在：" + source);
  const bindings = readFileSync(source, "utf8");
  const functions = parseFunctions(bindings);
  const methods = buildMetadata(functions);
  const version = createHash("sha256")
    .update(JSON.stringify(methods))
    .digest("hex");
  const data = {
    upstream: UPSTREAM,
    source: source.replaceAll("\\", "/"),
    catalogVersion: version,
    methods,
  };
  return {
    json: JSON.stringify(data, null, 2) + "\n",
    header:
      "// 由 scripts/generate-maaend-maafw.mjs 从固定 maa-framework-rs 绑定生成。\n" +
      "#pragma once\n" +
      "inline constexpr const char* kMaaFwApi=\n" +
      cppJson(methods) +
      ';\ninline constexpr const char* kMaaFwApiVersion="' +
      version +
      '";\ninline constexpr const char* kMaaFwApiUpstream="' +
      UPSTREAM +
      '";\n',
    data,
  };
}

function verifyCommitted() {
  if (!existsSync(jsonPath) || !existsSync(headerPath))
    throw Error("缺少已生成的 MaaFramework 接口文件");
  const data = JSON.parse(readFileSync(jsonPath, "utf8"));
  const methods = data.methods;
  const version = createHash("sha256")
    .update(JSON.stringify(methods))
    .digest("hex");
  const header = readFileSync(headerPath, "utf8");
  const compiled = [...header.matchAll(/R"MFW\(([\s\S]*?)\)MFW"/g)]
    .map((match) => match[1])
    .join("");
  if (
    data.catalogVersion !== version ||
    !header.includes('kMaaFwApiVersion="' + version + '";') ||
    compiled !== JSON.stringify(methods)
  )
    throw Error("MaaFramework 接口契约与编译输入不一致，请重新生成");
  return methods;
}

if (check) {
  const methods = verifyCommitted();
  console.log(`MaaFramework API metadata checked: ${methods.length} functions`);
} else {
  const generated = generate();
  writeFileSync(jsonPath, generated.json);
  writeFileSync(headerPath, generated.header);
  console.log(
    `MaaFramework API metadata generated: ${generated.data.methods.length} functions, version ${generated.data.catalogVersion}`,
  );
}
