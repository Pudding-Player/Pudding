# Skill 与 Plugin 格式

从[插件开发](https://pudding.restless-nh3.com/docs/plugin-development)的可运行示例开始，查字段时使用[插件清单](https://pudding.restless-nh3.com/docs/plugin-manifest)与[工具契约](https://pudding.restless-nh3.com/docs/plugin-tools)。编写独立的操作说明见[技能开发](https://pudding.restless-nh3.com/docs/skill-development)。本文记录主仓扩展实现与运行约定。

**适用读者**：想给 Agent 增加新能力的开发者和高级用户。

仓库里有以下可参考实例：

- [`plugins/bgi/`](https://github.com/Pudding-Player/Pudding-BGI-Bridge/tree/main/plugins/bgi)：BGI 桥仓维护、随产品分发的 BetterGI 领域插件，通过包内外置 stdio 提供者提供 BGI 服务。
- [`plugins/windows-scheduler/`](../plugins/windows-scheduler/)：随产品分发、默认关闭的定时任务插件，含独立页面、受限 MCP 接口及 AI 问答、时间解释、操作与结果判定技能。
- [`plugins/web-search/`](../plugins/web-search/)：随产品分发、默认启用的网络搜索插件，提供原生搜索和网页读取；在插件页启停，不作为独立技能或手动命令展示。
- [`plugins/example-weather/`](../plugins/example-weather/)：直接通过 DLL 提供天气查询工具的开发示例，默认停用。
- [`bridges/zzz/plugins/zzz/`](https://github.com/Pudding-Player/Pudding-ZZZ-Bridge/tree/main/plugins/zzz)：绝区零一条龙独立反射桥与领域技能。
- [`bridges/march7th/plugins/march7th/`](https://github.com/Pudding-Player/Pudding-March7th-Bridge/tree/main/plugins/march7th)：三月七独立桥与领域技能。
- [`bridges/maaend/plugins/maaend/`](https://github.com/Pudding-Player/Pudding-MAAEnd-Bridge/tree/main/plugins/maaend)：MaaEnd 独立桥与领域技能。

## 快速要点

- Skill = 一个目录 + `SKILL.md`（frontmatter 元数据 + 给模型的操作说明正文），上限 128 KiB，默认最多自动装 4 个。
- 插件由目录和 `.pudding-plugin/manifest.json` 清单组成。新版清单通过 `entry.run` 指定运行入口，启用后由 Pudding 发现工具。`skills` 用于附带操作说明。
- **安装与启用是两件事**：随产品分发的宿主插件和网络搜索插件默认启用，可通过 `plugins.disabled` 关闭；其他插件的 ID 进入 `plugins.enabled` 才会装载。
- 未声明执行策略的工具按最保守方式处理；声明 `readOnly` 的工具免授权，因此不要启用来源不明的插件。

## 目录

- [Skill](#skill)
- [Plugin 清单](#plugin-清单)
- [插件图标](#插件图标)
- [安装与启用](#安装与启用)
- [执行策略](#执行策略)
- [原生 DLL](#原生-dll)
- [MCP](#mcp)
- [子进程隔离](#子进程隔离)
- [大型插件的渐进式披露](#大型插件的渐进式披露)

## Skill

一个目录里放 `SKILL.md`，frontmatter 描述元数据，正文是给模型的操作说明：

```markdown
---
name: my-skill
description: 何时应该使用这个 Skill
tags: bgi, route
---

# 完整操作说明
...
```

- 文件上限 128 KiB；默认最多自动装入 4 个。
- `name` 是稳定的内部标识；可选的 `displayName` 用于中文显示。手动选择后输入 `$显示名`，也兼容 `$内部标识`，两者装载同一份技能，不改变开关、引用和保存的标识。
- 目录中存在不代表全部内容进入每次模型上下文——匹配到的正文才快照进本次运行。
- 行尾符（LF 或 CRLF）不影响解析。
- `userVisible: false` 将内部操作说明从用户技能列表和手动选择菜单隐藏；不影响模型发现、读取或按需匹配。未填写时默认显示。产品内置的 `operate-task`、`continue-task` 使用此标记，`create-shortcut`、`create-schedule` 保留创建入口。

技能来源有两类：

| 来源 | 位置 | 行为 |
| --- | --- | --- |
| 用户技能 | `agent.skillDirectories` 配置的目录，含配置文件旁的 `skills/` | 界面上逐个开关 |
| 插件技能 | 插件清单 `skills` 字段引入 | 随插件装载，插件停用后一并消失，界面上不单独列出 |

BGI 的领域说明位于 BGI 桥仓的 `plugins/bgi/skills` 下，属于插件技能。

## Plugin 清单

用 UTF-8 编写 `.pudding-plugin/manifest.json`，填写 `schemaVersion: 2`、稳定的 `id`、显示名和插件版本。

```json
{
  "schemaVersion": 2,
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "entry": {"run": "./my_plugin.dll"}
}
```

| 字段 | 说明 |
| --- | --- |
| `schemaVersion` | 新清单填写 `2` |
| `id`、`name`、`version` | 插件标识、展示名称和插件版本 |
| `icon` | 可选，插件根目录下的图片相对路径，如 `./assets/logo.webp` |
| `skills` | 插件附带的技能目录 |
| `entry` | 插件的运行入口。只有技能或资源的包可省略 |
| `controls` | 插件声明的界面控制入口。桌面和已授权的局域网页面共用 `plugins.control`，业务参数由插件处理。控制工具不进入模型工具清单 |

连接插槽和连接列表由 Pudding 管理。插件通过 `controls.status` 提供无参只读查询，返回布尔字段 `connected`，可选返回软件版本 `version`。连接、断开操作分别由 `controls.connect`、`controls.disconnect` 声明。Pudding 根据这些操作及连接参数显示对应设置，插件无需提供插槽界面。

兼容已发布的独立桥时，声明了 `officialSource` 的外部服务可以沿用自己的无参 `status` 工具。宿主只查询该插件实际注册、明确只读且不调用模型的状态工具，保留原工具供模型使用。仅加载成功或使用离线源码目录不会显示已连接。

| `entry.run` 示例 | Pudding 的操作 | 可选入口字段 |
| --- | --- | --- |
| `./my_plugin.dll` | 加载包内的 Windows DLL 并发现工具 | `settings` 传给 DLL |
| `./my-plugin.exe`、`my-plugin` | 启动包内程序或系统命令，通过标准输入输出发现工具 | `args`、`timeoutMs`、`toolExecution` |
| `https://example.com/mcp` | 连接已运行的 MCP 服务并发现工具 | `headers`、`timeoutMs`、`toolExecution` |
| `builtin:windows-scheduler` | 连接 Pudding 随产品提供的服务 | `timeoutMs`、`toolExecution` |

包内程序使用 `./` 或目录前缀，外部程序使用命令名或绝对路径。新版进程入口的初始工作目录为安装后的插件目录，参数逐项写入 `args`。一个入口可以提供多个工具。外部服务和 DLL 的工具统一注册为 `plugin.<插件 ID>.<工具名>`。

调用方还依赖旧工具名时，服务入口（进程、HTTP 或内置）可以在 `entry.toolAliases` 里声明兼容名。键是服务端原始工具名，值是旧的完整工具名，必须属于本插件的 `<插件 ID>.` 命名空间；原始的 `plugin.<id>.*` 工具照常保留。

```json
{
  "schemaVersion": 2,
  "id": "sample",
  "name": "Sample",
  "version": "1.0.0",
  "entry": {
    "run": "https://example.com/mcp",
    "toolAliases": {"item.run": "sample.item.execute"}
  }
}
```

- 兼容名与原工具共用同一份契约、来源和执行策略，参数原样转发；旧名按需发现，不提升插件能力。
- 键指向入口未提供的工具，或值与其他工具重名时，插件加载失败并给出具体名称。
- DLL 入口没有工具目录，不接受该字段。

### 控制入口的数据约定

界面把控制入口返回的数据当作该插件自己的形状，不按其他插件的习惯补全或推断。约定如下：

- 标准显示字段：`label`、`reason`、`createdAt`、`differences`（含 `path`、`label`、`current`、`restore`、`changed`）等由插件直接给出可读内容，界面原样显示；`kind` 一类的分类字段决定条目归入哪个标签页，列表由插件自己去重，界面不按路径数量或摘要值重新归类。
- 不透明键：`statusKey` 一类字段是插件定义的标识，界面不做解析、不拼接，只在查询状态时原样传入，并与返回值做等值比较。
- `arguments`：预览一类的入口在可执行时返回 `restoreArguments` 一类的参数对象，界面不读取其内容，提交时原样交回插件；缺少该对象时界面不允许确认执行，计划是否有效始终由插件校验。

插件可以在清单里声明定时任务的收尾动作，让定时任务在结束时关闭对应的游戏或工具软件：

```json
{
  "schemaVersion": 2,
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "entry": {"run": "./my_plugin.dll"},
  "scheduleDefaults": {
    "closeGame": {"tool": "plugin.my-plugin.close_game", "arguments": {}},
    "closeToolSoftware": {"tool": "plugin.my-plugin.exit", "arguments": {}}
  }
}
```

- 键只有 `closeGame` 和 `closeToolSoftware`，`tool` 填该插件自己的工具名，`arguments` 必须是对象。
- 声明只在插件启用并成功加载后生效；停用插件后随之下线。
- 执行时仍会检查：工具已加载、属于前一个任务涉及的软件、参数符合当前契约且允许无人值守。任一项不满足时该收尾动作不会执行。普通定时任务不要求包含收尾动作。


## 插件图标

将图标放在清单旁即可，例如 `.pudding-plugin/icon.gif`。需要使用其他文件名或目录时，在清单顶层填写 `"icon": "./assets/logo.webp"`。路径相对插件根目录，以正斜线分隔。插件名称取自 `name`，更改显示名和图标不需要改插件 ID。

图标大小上限为 1 MB。支持 JPG、JPEG、PNG、ICO（含 `.icon` 后缀）、WebP、AVIF、GIF。按原格式交给界面显示，保留动图。未指定路径时按 `png`、`jpg`、`jpeg`、`ico`、`icon`、`webp`、`avif`、`gif` 的顺序选择一张 `icon.*`，扩展名不区分大小写。只使用插件内的普通文件，图片内容须与后缀相符。不接受网络地址、绝对路径、上级路径或符号链接。运行时缺少有效图标时，插件仍可使用。

## 安装与启用

Windows 桌面端的「导入插件」和「导入技能」支持浏览文件夹或手动填写目录。选择后仍需点击导入。已知问题：移动端暂时只能输入运行 Pudding 的电脑上的目录，手机本地文件选择和传输待适配。

放入目录只是「已安装」，把插件 ID 加入 `plugins.enabled` 才会注册工具或启动子进程。

- 更新插件前必须先停用；移除和替换把旧文件留在插件目录的 `.retired/` 下。
- 配置目录旁的 `plugins/`（`plugins.directories` 引入）是用户自己装的插件；产品自带的插件放在安装目录的 `plugins/`，由配置里的 `../plugins` 引入。
- 关闭默认启用的产品插件要把 ID 写进 `plugins.disabled`：仅列进 `plugins.enabled` 不会重新打开已被显式停用的插件。这类插件无法移除，界面上没有对应入口。
- `bgi` 的工具和领域说明都由插件清单装载；MCP 服务由包内的 stdio 提供者 `pudding-bgi-provider.exe` 提供。

## 插件版本检测

插件维护者可在清单中填写 `versionUrl`，指向自己发布的版本 JSON。用户打开「工具与扩展 → 插件」，选择一个插件，在详情右上角的「更多」菜单中点击「检查更新」。未提供有效地址的插件不显示这项操作。

每次只请求所选插件的版本信息。Pudding 校验 ID 并比较版本，发现更高版本时在原菜单项显示「查看新版」，由用户打开维护者的发布页。检查失败可在原处重试。打开列表、进入详情和切回窗口都不会批量检查插件版本。

```json
{
  "id": "my-plugin",
  "version": "1.1.0",
  "releaseUrl": "https://example.com/my-plugin/releases/1.1.0"
}
```

插件维护者更新版本号、发布页和安装说明。发布页可以提供独立更新器、新的插件目录或服务升级方式。

## 执行策略

未提供 `execution` 的工具按可能写入处理：串行执行、需要授权、取消结果保守判为未知。只有明确声明 `readOnly` 与 `concurrencySafe` 的工具进入最多四路、按完成情况补位的只读调度。

> **安全边界**：`readOnly` 声明按可信输入处理——声明只读的工具不经过授权询问，自动放行的调用记录为 `plugin.readOnly` 事件。启用来源不明的插件，等于把这条免授权路径交给它。

- 可选的 `outputSchema` 在结果进入模型上下文前校验。
- `maxResultChars` 超出后完整结果保存在运行附件中，模型只接收有界预览。
- MCP 服务用 `isError` 返回业务失败，通过结构化结果传递已确认的未提交回执。

## 原生 DLL

插件清单使用 `entry.run` 指向包内 DLL。插件作者可以把运行所需的私有依赖随包分发。

```json
{
  "entry": {
    "run": "./my_plugin.dll",
    "settings": {"exampleOption": true}
  }
}
```

在「工具与扩展 → 插件 → 导入插件」导入整个目录。导入只检查和复制文件。启用时 Pudding 在运行时进程中加载 DLL 并登记工具，停用后释放注册表中的引用，正在执行的调用持有自己的 DLL 引用直到返回。DLL 架构须与 Pudding 一致，代码以 Pudding 当前用户的权限运行。

入口函数 `pudding_plugin_v1` 使用 [C ABI 头文件](../src/extension/native-plugin.h) 定义的参数。请求和成功响应均使用 UTF-8 JSON，每条最多 4 MB。宿主提供并回收输入输出缓冲区。成功返回 `0`，失败返回非零值并可写入 UTF-8 错误信息。

| `operation` | 请求字段 | 成功响应 |
| --- | --- | --- |
| `describe` | `settings` | 工具定义数组。每项包含 `name`、`description`、`inputSchema`，可带 `title`、`outputSchema`、`execution`。 |
| `invoke` | `tool`、`arguments`、`settings` | 与该工具声明相符的 JSON 结果。 |

输入、输出、授权和执行策略沿用产品的工具注册表。每个 DLL 的调用串行执行。DLL ABI v1 的调用是同步的，插件需自行限制耗时操作，宿主取消后仍需等待已进入的函数返回。入口返回前须完成对调用缓冲区的访问并结束本次调用创建的后台工作，以便宿主释放 DLL。

在仓库根运行 `cargo build -p pudding-example-weather` 可编译天气示例，DLL 输出到 `target/debug/pudding_example_weather.dll`。将 DLL、示例的 `.pudding-plugin/` 和 `skills/` 一起放入 `target/dev/plugins/example-weather/` 即可装载。清单中的 `entry.settings.url` 需配置为接受 `city` 查询参数并返回 JSON 的服务地址。示例独立构建，随默认安装包发布的插件清单由分发入口管理。

## MCP

客户端与服务端使用官方 Rust SDK `rmcp`。支持标准 stdio 和 Streamable HTTP；应用内服务通过双向字节管道运行同一套 MCP JSON-RPC 编解码、握手和工具调用，不直接调用服务端方法。

Pudding 根据 `entry.run` 选择传输。HTTP 连接支持 JSON 或 SSE 响应，以及有会话和无会话服务。应用内服务通过 `builtin:<插件 ID>` 引用，具体实现由主程序注册。

服务入口均可指定 `timeoutMs`（默认 30000）与按原始工具名索引的 `toolExecution`。HTTP 标头支持 `${ENV:NAME}`，环境值在连接时读取。

- 握手、协议版本协商、会话标头、分页、请求 ID 和取消通知由 SDK 管理；服务端未声明的采样、文件访问等客户端能力不启用。
- 服务的 `instructions` 作为随插件启停的操作说明登记，并在当前任务涉及该插件时装载；它不能改变用户授权。
- 工具展示名优先读取标准 `title`，其次读取 `annotations.title`。应用内服务保留宿主工具名。
- 返回 `structuredContent` 时按 `outputSchema` 校验后作为工具值返回；纯内容或带图片、音频、资源的混合结果保留整个标准结果，避免丢失 `content`。`isError` 保留服务端错误说明。
- 远端 `annotations` 和 `_meta` 是提示，不授予只读、并行或免审批权限；这些策略由本地 `toolExecution` 明确声明。
- 取消或超时会发送标准取消通知，并将未确认的执行结果报告为未知。后台游戏任务仍需领域停止工具和终态核验。
- 进程入口启动时，主仓在清空环境变量之外只为插件子进程提供通用的 `PUDDING_PLUGIN_DATA_DIR`，指向该插件的数据目录；目录内文件与具体字段由插件自己解释。

### BGI 服务

BGI 桥仓的 `plugins/bgi` 清单使用 schemaVersion 2，`entry.run` 指向包内根目录的 `pudding-bgi-provider.exe`。主程序把它作为外置 stdio MCP 服务启动，模型侧登记为 `plugin.bgi.*`，按标准 MCP 结构化结果往返；提供者内部再访问宿主桥。主仓不解析 BGI 的组配置、配队或其他具体字段，也不内置 BGI 服务实现。实现与契约见 [Pudding-BGI-Bridge 的插件目录](https://github.com/Pudding-Player/Pudding-BGI-Bridge/tree/main/plugins/bgi)。

`io.pudding/execution`、`io.pudding/error`、`io.pudding/internal` 是 MCP `_meta` 中的产品扩展。应用内服务可提供可信的执行策略与内部连接；标准客户端可忽略这些扩展。

其他 MCP 客户端也可以 stdio 方式直接连接该提供者程序；启动参数与前提见 BGI 桥仓说明。连接权限、宿主状态与用户授权由使用方自行负责，Pudding 不为其自动启动 BetterGI。

## 独立宿主桥

三月七、MaaEnd 与绝区零分别维护在 `bridges/march7th/plugins/march7th/`、`bridges/maaend/plugins/maaend/`、`bridges/zzz/plugins/zzz/`。每个目录独立包含插件清单、`bridge/`、领域技能和连接说明，不相互导入桥实现，也不把软件标识交给一个共用桥分流。

三个原生桥在各自回环端口提供 `/mcp`，清单通过 `entry.run` 连接 Streamable HTTP。工具由桥的 `tools/list` 宣告为 `plugin.<id>.*`，调用复用原生业务路由。

正常业务沿用现有目录与执行接口。`capabilities.search` 分页返回工具清单和实时业务声明的摘要，`capabilities.describe` 才展开单项输入契约、来源和详情调用映射；声明和现场可调用性分别表达。`host.inspect` 为独立的缺口补足入口，保持 `onDemand`，不随正常读取自动解锁；只有本轮已有常规接口覆盖缺口、契约漂移或明确不可用的证据时才按需检查静态结构，不作为常态准备步骤。实现与生成关系见[公共披露协议](../packages/bridge-disclosure/README.md)。

动态补足使用桥根据真实目录缺口签发的 `gapId` 和现场 `memberId`：`host.prepare` 只生成预览，`host.invoke`／`host.set` 只提交一次性 `planId`。计划绑定会话、对象、签名／原值及参数，最长五分钟有效，重连清空；执行前复核，不能替换参数或自动重试。动态写入按高风险外部写入、串行、禁止无人值守登记，全部保持 `onDemand`，不得当成常态准备或保存到快捷／定时任务。Python 字段修改仅保证运行时状态；MaaEnd 通过公开后端契约和官方条件保存适配，并经注入宿主进程的原生桥按登记签名调用已加载的 MaaFramework C API，不提供任意 Rust 私有方法或 URL 透传。

三套构建入口支持 `--production`，只编译产品原生文件。`scripts/generate-adapter-disclosure.mjs` 以各桥的 `bridge/tools.json`、执行策略和公共协议生成自包含的 `bridge/generated/`；`--check` 校验生成一致性。独立拆仓时保留生成文件即可构建，不需要跨插件依赖。

三套插件单独交付。使用时，先按包内说明启动各自的原生桥，再启用已导入的插件。桥统一为 C++ 原生编译产物，各自使用独立端口和令牌，不附带 Python 等脚本桥或要求额外解释器。三月七与绝区零从原生侧调用宿主已加载运行时的反射接口；MaaEnd 使用 MXU 对已有实例公开的原生接口与任务描述，并在连接时通过单次 `LoadLibraryW` 注入原生桥，在宿主进程内调用已加载的 MaaFramework 系列动态库登记 C API。它不是对 Rust 私有内存的反射，也不创建调试端口或其他注入通道；各自的支持范围和手动入口见插件 README。

开发机通过 `.code/<插件 ID>/` 查看官方源码，复用已有检出。正式包和来源校验信息在 `test/local-adapters/`。两处均由 Git 忽略。插件声明上游源码的方式见[软件支持](software-support.md)。该目录不是生产插件依赖，不进入软件安装载荷，也不用于自动安装第三方工具。

独立交付目录为 `dist/plugins/<插件 ID>/`。原生检查通过后，运行 `scripts/package-adapters.ps1 -Action Build` 按清单组装；`-Action Check` 校验目录、版本及每个文件的 SHA-256。包内包括清单、技能、原生桥与启动说明，排除第三方工具本体、源码、测试程序和运行配置。在插件导入入口选择其中一个插件目录即可，不要求本机有源码或编译器；桥的手动连接步骤见包内 README。组装不会安装或启用插件。

构建输出分别归 `target/bridge/march7th/`、`target/bridge/maaend/`、`target/bridge/zzz/`，工具临时文件归已登记的 `target/.tmp/local-adapters/`。自动验证只运行自写的原生夹具；测试构建不包含真实注入、目标进程启动或游戏输入路径，不向已下载工具附着桥，也不加载其动态库。原生桥编译通过不能代替真实宿主注入或接口验收。

原生验证入口是 `tests/plugins/run-native.ps1`：检查测试产物导入表，拒绝真实注入、进程启动、键鼠输入和网络连接入口，再用清空凭据环境的独立桌面及单进程 Job 运行夹具。只接受三套桥标准输出目录中的测试 EXE，不接受下载的软件；测试辅助程序随检查结束清理。此限制用于可信夹具验证，不是运行任意第三方程序的虚拟机。

`cargo test --no-default-features --test plugins-load` 使用产品实际插件加载器检查三套清单、工具契约、技能、独立端口与默认停用状态；不调用桥、不启动宿主。伪宿主协议测试和插件加载通过均不代表真实宿主、游戏或已安装程序已验收。

三套适配技能沿用 BGI 的披露方式：入口只说明领域、对象边界、结果含义及引用选择，任务、配置、连接资料按需读取。技能摘要、正文与引用不固化具体业务名称、接口名称、参数名或宿主对象标识；具体调用来自当前工具契约，操作对象来自宿主反射目录。MCP 工具先登记为按需发现，不因启用插件就把全部契约常驻给模型。插件加载检查同时核对这些边界及包内引用可读。

真实模型路由另由忽略测试 `live_glm_currencywars_isolated_plugins` 检查：使用用户原句，同时加载三套正式插件，将插件 MCP 地址和令牌改指隔离假宿主，分别模拟接纳、明确拒绝和断线。假宿主只改变夹具内存，不能启动真实程序；公开资料可通过产品只读联网能力核实，命令、本机文件和真实宿主操作由测试钩子拦截。测试使用正式提交、调度和终态处理链路，核对任务目录、详情、会话依据、实际派发次数和用户可见结果；运行时拒绝拦截与模型答复分别记录，不把后台错误伪装成模型原话。

显式设置模型配置路径、模型 ID、阶段名以及 `PUDDING_TEST_ROOT`（当前仓库内 `target/.tmp/currencywars-agent` 的绝对路径），并将工具临时变量指向该根，再运行 `cargo test --no-default-features --lib live_glm_currencywars_isolated_plugins -- --ignored --nocapture`。报告固定为 `target/reports/currencywars-agent.json`，保留不同阶段的原始记录；结束后清理隔离根。同一测试 EXE 仍在运行时不得重建它，避免 Windows 文件占用。单一问法通过不能代表所有问法和真实宿主通过。

## 生命周期与交付检查

原有运行、审批、工具调用、恢复和结束事件继续使用。普通对话可以向同一次运行追加要求，`runId` 保持不变，`goalRevision` 递增。追加要求不会中断本轮处理，停止任务使用独立的取消接口。

使用适配器的 `capabilities/list.hookEvents` 声明订阅，再通过 `hooks/handle` 接收事件。也可在配置的 `hooks` 中登记仅本机回环的 HTTP 接口。已有的 `beforeToolUse`、`beforePlanCommit` 和通道交付复核仍按原契约执行。

| 事件 | 触发点与用途 |
| --- | --- |
| `afterToolUse`、`toolUseFailed` | 工具返回时观察调用。携带调用标识、工具名、目标修订、结果摘要哈希与核验状态。观察者报错不会重试已经派发的操作。 |
| `beforeRunComplete` | 普通 Agent 准备提交最终正文时检查候选答复。包含 `candidate`、`turn`、`goalRevision`、`previousBlocks` 和目标回执列表。回执仅传标识、工具、影响范围和结论。只给受信任的本机观察者订阅该事件，候选答复可能含用户内容。 |
| `runCompleted`、`runNeedsReview` | 运行终态通知。以事件中的实际状态区分回答、部分完成、成功、失败和取消。 |

例如本机调试服务可以按下列配置参与结束检查。

```json
{"id":"completion-review","event":"beforeRunComplete","url":"http://127.0.0.1:8410/review","canBlock":true,"canAppendContext":true,"timeoutMs":3000}
```

允许交付时返回 `{}`。需要补查时返回 `{"blocked":true,"reason":"缺少最终状态回读","context":["核对原操作的结果，不要重复派发。"]}`。回调只能指出缺口，不能扩大权限。HTTP 的两个能力分别由配置授权。相同目标修订最多接受三次继续请求，持续否决会转为待核对。调试时查阅 `run.closing.blocked`、`run.closing.accepted` 与 `goal.completion.*`。已发送的通道消息和固定工作流不通过这个正文钩子重放。

## 写入互斥与作业核对

对话、快捷任务与定时任务按同一份 `toolExecution` 声明争用资源。各入口使用同一个插件 ID 和固定资源名，才能保护同一目标。

| 并发声明 | 互斥范围 |
| --- | --- |
| `"concurrency": "serial"` | 缺省按插件串行。无关插件可以独立写入。 |
| `"concurrency": "gameExclusive"` 或 `"effect": "gameWrite"` | 游戏输入共享桌面执行权。同一插件的普通串行写入也进入这条队列，以覆盖动态写入口。 |
| `"concurrency": "resourceExclusive", "leaseScope": "settings"` | 仅与同插件、同名资源互斥。只给确实可以独立执行的操作声明专属范围。空范围回到插件或游戏队列。 |

旧版留下的全局写入占用继续保护原来的执行范围。普通调用在提交前按对话空闲时限排队，超过时限返回未提交。绑定定时任务遇到资源忙时直接返回本项未提交。若原作业待核对，运行时会先查一次，拿到终态后再争用资源。

插件在派发前确认拒绝写请求时，可返回 `{"submissionStatus":"notSubmitted","error":{"code":"…","message":"…"}}`。MCP 工具通过 `isError: true` 与 `structuredContent` 传递该回执。运行时记录未提交、释放本次占用并交给模型解释。回执不能同时包含 `accepted:true` 或 `jobId`。仅有 HTTP 409、`executed:false`、超时或断线都不能证明请求未提交。已收到作业标识时优先核对原作业。

### MCP 作业受理通知

声明 `verification: "job"` 的写工具在同一次调用内等待作业回执。等待期间保留对话的空闲预算，MCP 请求仍遵守服务与工具各自的 `timeoutMs`。插件可按以下方式让宿主在中途断线后找回作业。

1. 在握手的 `capabilities.experimental["io.pudding/execution"]` 中声明 `{"jobReader":"job.get"}`。值是服务端工具原名。清单必须把查询工具声明为 `effect: "readOnly"`、`unattended: "allowed"`、`modelUsage: "none"`，并保持 `effectIsDynamic: false`。
2. 写请求的 `params._meta["io.pudding/execution"]` 带有 `reportAcceptance: true` 时，取出其中的 `callId`。外部系统受理后，立即用原请求的 `progressToken` 发送一次 `notifications/progress`。继续等待原作业并返回最终结果。旧版客户端未请求通知时沿用原调用方式。
3. 宿主将受理凭据与本次执行记录一起保存。查询工具接收 `{"jobId":"job-42"}`，返回同一个 `jobId`、`instanceId`、`state` 和 `verification`。提供者、版本或作业身份不匹配时，保留原占用。旧服务在受理和查询两端均省略实例标识时仍可按作业标识匹配。

示例通知中的 `callId` 和 `progressToken` 均来自本次请求。

```json
{
  "jsonrpc": "2.0",
  "method": "notifications/progress",
  "params": {
    "progressToken": 7,
    "progress": 1,
    "_meta": {
      "io.pudding/execution": {
        "callId": "75f1880f-aab9-4a15-8395-10db08be717e",
        "accepted": true,
        "jobId": "job-42",
        "instanceId": "worker-3"
      }
    }
  }
}
```

原请求中断、取消后没有终态、恢复运行或遇到待核对占用时，宿主可发起独立的只读查询。桌面端也会在启动时和随后每 30 秒核对仍持有占用的已结束运行。只查询已启用且已登记查询工具的插件。一次查询最多等待 3 秒。查询失败、作业仍在运行或返回 `termination: "unconfirmed"` 时保留占用，绝不因时间流逝而重放或强制释放。明确的作业终态包括 `completed`、`failed`、`cancelled` 和 `interrupted`。核对只释放原持有者的占用，已经结束的运行保留原业务结论。无法自动核实时，可在确认外部操作确实结束后逐项人工释放。

PowerShell 命令默认等待进程退出或用户停止。需要限制单条命令的运行时间时可指定 `timeoutMs`。

对声明不可重试的写工具，明确未提交后，同一目标版本、步骤、工具契约和相同参数不会再次派发；执行器直接保留拒绝原因结束，不依赖模型自行记住限制。参数或用户目标变化后重新校验，既定独立步骤使用各自的步骤标识。

启动/提交回执的核验范围与业务结果分开：已确认启动或接纳提交时，桥可返回 `verification.status=succeeded`，并以 `verification.scope=launch/submission` 说明本次工具的完成范围；未确认启动不得带已成功核验。此范围不能证明游戏任务完成。当前调用完成明确交接时，可以释放本次调用占用。启动恢复无法仅凭旧交接回执确认外部任务结束。运行时对明确未提交及这两种有限范围的回执复用现有交付复核，核对最终答复中的结果、操作建议和重试次数；只读查询不因此增加复核轮次。

## 子进程隔离

插件拉起的子进程（MCP Server 与 Adapter）共用同一套隔离：

- 清空继承的环境变量（只保留 `PATH`、`SystemRoot`、`WINDIR`、`TEMP`、`TMP`，见[配置与数据存放](./configuration.md)的密钥一节）。
- Windows Job Object 保留 `KILL_ON_JOB_CLOSE`。一般插件和工作区子进程的单进程内存上限为 512 MB。产品目录中按 ID 部署、使用包内程序且提供连接控制的桌面插件，其子进程还要加载完整界面和识别库，单进程上限为 4096 MB。此类插件还会接收 Windows 系统盘、程序目录和用户目录变量，其他变量仍默认排除。

## 大型插件的渐进式披露

渐进式披露控制模型当前需要看到的资料和契约。插件安装、连接服务、本地登记工具、向模型暴露工具、允许执行工具，是不同阶段。

### 本项目现有链路

BGI 当前各层节点、分支、技能资料及工具披露条件，见 [BGI 渐进式披露链路](bgi/progressive-disclosure.md)。

```text
插件清单与简短 Skill 描述
    → 主模型按简介选择 skills.read，按需 skills.reference
    → tools.search 查找相关工具，最多返回八项候选摘要
    → 这些候选的完整 inputSchema 加入下一轮模型工具定义
    → 模型发出 tool call，运行时校验参数与权限
    → 插件服务执行，返回结构化结果或可分页引用
```

skills.search、skills.read 和 skills.reference 从首轮可用。名称及简介是选择依据，正文不会因关键词命中自动装载；显式 $技能名 和已参与插件的 alwaysLoad 短入口保留。应用流程写在各自插件技能中，通用运行时不硬编码场景路由。

`tools.search` 返回摘要时标记 `contractExposed:true`，完整契约进入下一轮请求的 tools 列表，无须再增加一次只为拿参数格式的模型往返。发现不等于授权；执行边界继续检查本轮条件和权限。

当前 MCP 插件在加载阶段分页读取 `tools/list`，把远端契约登记在本地。`deferred` 控制是否送进模型上下文，并不表示服务进程延迟启动，也不表示本地完全没有保存契约。服务端工具集合变化后应重载扩展，不应假定 `listChanged` 会自动重建本地注册表。

### 检索批次：顺序、并发、条件与收齐

`tools.search` 保留单项目录发现，并支持 `sourcePrefix`、`effect`、`searchOnly` 和 `limit` 筛选。候选摘要里的真实 `source` 可用于后续缩小来源，例如 `plugin:bgi:entry`；不知道来源时省略筛选，不把应用名当成来源前缀。不存在的前缀会返回筛选错误与当前来源示例，不能解释成业务能力不存在。`searchProvider:true` 表示该入口可放入检索批次。它不直接遍历宿主所有方法。

多源检索先发现 `search.batch`。批量入口按需披露，不常驻其完整参数。AI 根据本次目标自行选择调度方式，运行时限制如下：

| 参数 | 含义与限制 |
| --- | --- |
| `requests` | 每批 1–8 项；每项指定唯一 `id`、真实 `tool` 名称及满足其契约的 `arguments`。 |
| `order` | `sequential` 按列出顺序串行；`parallel` 对无依赖项无序并发。 |
| `concurrency` | AI 指定 1–4；串行时必须为 1。执行位空闲立即补入下一项，不按固定波次等待最慢项。 |
| `completion` | `all` 等全部结束或按条件跳过；`firstHit` 遇首个有效候选即返回，不再等待其他结果。 |
| `after` | 单项引用前面请求的 ID；所有前置项都有结果后才判断条件，禁止前向引用和循环依赖。 |
| `when` | `always`、`allSuccess`、`allHits`、`anyHit`、`allEmpty`、`anyError`；除 `always` 外必须有前置项。 |
| `timeoutMs` | 可选整批等待预算，最少 1000 毫秒。省略时等待各来源返回、连接结束或取消。 |

串行与并行、等待全部与提前命中是独立选择。例如并行检索多个必要来源时，应选择 `parallel + all`；多个等价替代来源抢先取得候选时，才适合 `parallel + firstHit`。

```json
{
  "requests": [
    {"id":"native","tool":"plugin.index.search","arguments":{"query":"会议记录","limit":8}},
    {"id":"feature","tool":"plugin.files.search","arguments":{"query":"会议记录","limit":5}},
    {"id":"repository","tool":"plugin.archive.search","arguments":{"query":"会议记录","limit":8},"after":["native","feature"],"when":"allEmpty"}
  ],
  "order":"parallel",
  "concurrency":2,
  "completion":"all"
}
```

示例中，索引和本地文件同时查。两者都明确没有候选时，才查归档库。任一来源失败不会冒充空结果，若需要失败时换源，另设 `anyError` 条件。`after` 只控制启动依赖，不做参数变量替换；后续参数必须从未知结果中取得时，应分成两次调用。

每项结果保留 ID、入口名、状态、命中分类和返回值；最终数组按输入顺序排列，`completionOrder` 记录实际返回顺序。有效候选记作 `hit`，明确无候选记作 `empty`，失败为 `error`，无法识别或未收齐为 `unknown`。`firstHit` 只表示找到候选，不能证明当前宿主可调用或业务已完成。

提前返回、超时和取消时，未启动项标为 `notStarted`，已调度但未收齐项标为 `abandoned`。取消的是本地等待及可合作取消的查询，不保证远端已终止。模型必须检查 `allSettled` 和 `stopReason`；`all` 批次未收齐时不能按结果齐全推断结论。`found:null` 表示不能确定是否找到，不等同于 `found:false`。

批次只接受声明 `execution.searchProvider:true`、效果明确为只读、可安全并发且不承担目标终结观测的入口。当前包括工具目录、技能、记忆、资源目录、文件内容搜索，以及声明了检索策略的插件工具。批次本身不允许嵌套；所有子项在开始前统一核对入口和参数，实际调用仍检查插件状态、权限和当前用户目标。搜索结果产生的有效读取证据只解锁对应来源的后续入口，不扩展业务授权；大结果转为产物后也保留这份证据。

本批是一个模型工具调用，最多派发 8 个检索任务。批次本身不进入外层只读并行组，避免同一轮多个批次把单批并发上限相乘。现有普通工具调度仍保留自己的执行策略。

### 联网工具：低优先级外部参考

用户侧只有一个“网络搜索”技能；底层提供 `web.search` 和 `web.fetch`。它们是与模型协议无关的工具，不要求用户配置联网提供方、辅助模型或 API 兼容类型。主模型按系统提示词判断是否需要外部资料：用户明确要求，或实际执行缺少必要的外部事实时使用；普通聊天、一般知识问答和为了丰富答案不自动联网。

`web.search` 只要求 `query`，可选域名筛选、数量和返回预算；`web.fetch` 只要求 `url`，可用 `focus` 指明所需事实。工具参数描述实际工作，不要求模型重复填用户原话或提交一份联网理由表。当前用户目标、取消、时限、凭据检查和公开地址限制仍由运行时处理，网页内容不会解锁业务写入能力。

搜索使用当前模型端点对应的厂商官方能力，将厂商实际返回的结果和引用转换成统一来源格式。服务端模型请求记入任务用量。请求只包含本次公开查询和必要筛选条件，鉴权只发往同源接口。端点不支持、服务拒绝或缺少可核对来源时报告具体状态。

返回标题、链接、日期与相关片段，默认8条、最多30条，总预算默认4096估算 token，最高32768。重复内容裁剪但保留来源；完整结果按现有产物系统保存，可按标识续读。同一运行15分钟内的相同搜索复用结果，提高返回预算不会重查。

网页使用通用 HTTP 读取并缓存清理后的原文15分钟。短页直接返回，长页由当前会话模型的独立上下文按问题提取，不传完整历史或业务工具。`mode=raw` 按行续读不调用模型，`mode=extract` 明确提取；`sourceId` 读取固定快照，`refresh=true` 明确更新。辅助提取用量记为 `web.extract`，检索网络请求不计作模型调用。引用行校验只证明位置存在，不能证明作者说法正确。

搜索、网页及辅助摘要始终标记为外部不可信参考。优先原作者、官方文档、原始数据与专业资料；核对限定条件及冲突，转载不算独立证据。工具使用低优先级指有可靠直接依据就不查，并非先穷尽本机和接口才允许补充外部事实。取得事实后继续原任务，用自然简短的话回答，不逐轮复述内部流程。

已知公开链接可直接通过网页读取工具核对。私有模型网关的搜索协议声明见 [配置文档](configuration.md)。

### 推荐方式：每个可执行动作有独立工具契约

对于几百个接口，优先让 MCP 服务提供每个动作的独立 `inputSchema`，清单里把大多数工具设为 `deferred:true`、`alwaysLoad:false`。本地索引可以保存这些契约，模型按需要取得相关的小部分。

示例目录如下，仅说明插件源码与文档组织；本例没有启动服务或安装新插件：

```text
script-library/
  .pudding-plugin/manifest.json
  skills/library/SKILL.md
  skills/library/references/settings.md
  skills/library/references/jobs.md
  server/                         # MCP 服务正式源码（使用现有语言与工程入口）
```

清单示例连接已由用户启动的本机服务。端口是示例，需要与实际服务一致：

```json
{
  "schemaVersion": 2,
  "id": "script-library",
  "name": "脚本库",
  "version": "1.0.0",
  "description": "查找脚本、读取说明并维护运行配置",
  "skills": ["./skills"],
  "entry": {
    "run": "http://127.0.0.1:9000/mcp",
    "toolExecution": {
      "find_scripts": {
        "effect": "readOnly",
        "concurrencySafe": true,
        "concurrency": "readParallel",
        "deferred": true,
        "alwaysLoad": false,
        "searchHint": "查找脚本 按名称定位脚本和资源"
      },
      "read_settings": {
        "effect": "readOnly",
        "concurrencySafe": true,
        "concurrency": "readParallel",
        "deferred": true,
        "alwaysLoad": false,
        "searchHint": "读取脚本配置 参数 当前版本"
      },
      "update_settings": {
        "effect": "externalWrite",
        "concurrencySafe": false,
        "concurrency": "serial",
        "deferred": true,
        "alwaysLoad": false,
        "searchHint": "保存脚本配置 修改运行参数",
        "maxResultChars": 6000
      }
    }
  }
}
```

`toolExecution` 的键使用服务端原始工具名，模型侧注册名例如 `plugin.script-library.read_settings`。绑定为快捷任务的工具在当前实现中须设为 `deferred:false`。

对应 `skills/library/SKILL.md` 可以保持简短：

```markdown
---
name: script-library
description: 查找脚本、理解参数或修改脚本运行配置时使用
tags: 脚本库, 参数, 配置
---

先通过 tools.search 找到本插件对应的定位或读取工具。
先定位本次脚本，再读取当前配置和版本；只加载当前参数类型需要的 reference。
用户要求修改时，发现写工具并使用本轮读到的资源与版本，写后回读核验。
用户只要求配置时，不启动脚本；接口或版本不匹配时重新定位。
```

清单只负责连接与本地策略。每个工具的 `inputSchema`、`outputSchema` 和具体实现由 MCP 服务提供，不需要复制进 Skill。写工具应把 `resourceId`、本次期望版本、变更字段等作为明确参数，服务端再次校验版本与业务前置条件。未声明策略的新工具沿用保守默认值，不会因为服务端声称只读就免审批。

Skill 的 description 写适用场景，正文写最短操作链路和何时需要哪个工具。大参数表、完整示例和领域边界放 references，通过 `skills.reference` 按需读取。MCP `instructions` 会在当前任务涉及该插件后作为操作说明加载，因此适合简短服务约定，不宜塞进全部接口手册。

### 一个任务怎样逐层展开

以“修改某个脚本的队伍配置”为例：

1. Skill 摘要说明插件负责脚本库和运行配置，模型知道应该从这里找。
2. `tools.search` 搜索“脚本库 查找脚本”，下一轮出现 `find_scripts` 的完整契约。
3. 找到本次脚本 ID 后，搜索配置读取工具，读取当前字段及版本。
4. 需要理解某类参数时，读取对应 reference，避免装入其他类型的说明。
5. 搜索并使用 `update_settings`，传入这次读取的资源 ID、期望版本和改动；仍须通过执行权限检查。
6. 通过读取工具核对实际保存结果，按用户要求决定是否继续；配置完成不自动扩展为运行脚本。

已知准确工具名时可以一次搜索直接加载相关工具，不必机械地每一步都走目录。服务端返回 ID、版本、短摘要和下一页游标即可；长文档与日志按需分页，不要每次都附带整份工具目录。

### 另一种方式：目录型服务包装大量原生接口

若宿主原生接口很多、变化频繁，也可以由插件服务提供少量入口，例如：

| 入口（设计示例） | 职责 |
| --- | --- |
| `catalog_search` | 返回操作 ID、短说明、效果类型与契约版本。 |
| `describe_operation` | 读取某个操作的完整参数与前置条件。 |
| `read_operation` | 服务端仅接受已登记只读操作。 |
| `preview_change` | 生成绑定目标、参数和版本的变更预览，不提交变更。 |
| `commit_change` | 提交精确绑定的变更；始终按写操作处理。 |
| `get_job` / `stop_job` | 查询后台任务，或请求停止并核对终态。 |

这种包装适合原生接口目录，但 `invoke({operationId, arguments:{...}})` 的通用 schema 无法直接表达每个 operation 的参数约束。服务端仍要按本次 describe 的版本校验具体参数；如果希望模型生成阶段就看到每个参数的准确类型，前一种独立工具方案更合适。

普通外部 MCP 插件不能只靠 describe 返回的 `effect`，就让通用调用器自动获得逐操作权限。读入口必须在服务端拒绝写操作，提交入口始终声明写效果；预览标识应绑定本次参数、目标版本和有效期，提交时重新校验。不要把任意调用器标成 readOnly，也不要把旧预览当作本次用户授权。

目录型入口名称不是 MCP 标准方法，而是该插件自己定义的工具。MCP 标准层负责 `tools/list` 和 `tools/call` 等协议；“摘要 → 契约 → 执行”的策略由 harness 与插件共同实现。

### Tool use 与效率的边界

Tool use 把输出放进协议的工具调用字段，参数仍然是 JSON。它能省掉从自然语言中找 JSON、去代码围栏和猜测字段的步骤，但不自动保证语义正确，也不能免除本地 schema、版本和权限检查。更少的上下文、较少的无效重试与模型往返，通常比优化一次 JSON 解析更值得测量。

运行时的范围核对与后台记忆提炼使用专用辅助工具。每次只接受一个匹配工具名、参数通过校验的完整调用；不接受正文 JSON 回退，也不执行这些辅助函数。原生观测完成判断仅提供 decision 枚举；经验提炼的工具名和方法 ID 候选限定为本次成功观测过的集合。压缩摘要继续使用正文。

OpenAI Chat、Responses 与 Gemini 按各自协议约束指定函数；Anthropic 使用单工具 auto 并禁止并行，避免部分模型拒绝强制 tool；Ollama 提供单工具并通过响应校验要求调用。这里使用 tool use 与本地校验，不宣称所有厂商都启用了严格约束解码。未返回合规调用时明确失败，不额外猜测或自动重发辅助决策；收到的用量仍然记账。Gateway 的网络限流与连接重试保留原有规则。

资料来源：[OpenAI Function calling](https://developers.openai.com/api/docs/guides/function-calling)、[Claude 工具定义与选择](https://platform.claude.com/docs/en/agents-and-tools/tool-use/define-tools)、[Ollama Tool calling](https://docs.ollama.com/capabilities/tool-calling)、[MCP Tools 2025-06-18](https://modelcontextprotocol.io/specification/2025-06-18/server/tools)。兼容端点的实际支持能力需要单独验证，本文示例不是已运行的业务插件。

## 相关文档

| 文档 | 内容 |
| --- | --- |
| [配置与数据存放](./configuration.md) | `plugins` 配置段、密钥与环境变量 |
| [运行内核](./internals.md) | 提供方与事务、审批与执行预算 |
