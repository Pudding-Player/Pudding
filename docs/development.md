# 开发与验证

## 环境与命令

Windows 构建需要 Rust stable（edition 2024）、Node.js 22.18+、.NET 8 SDK、Visual Studio 2022 C++ Build Tools（x64）。主程序运行需要 WebView2 Runtime；安装器使用 Slint 原生界面，启动不依赖 WebView2。Linux 桌面开发另需 GTK/WebKitGTK。

```powershell
pnpm run bridges:fetch
pnpm install --frozen-lockfile
pnpm run dist
```

| 命令 | 用途 |
| --- | --- |
| `pnpm run dev` | Vite 界面开发服务器 |
| `pnpm run frame` | Loom 组件与主题工作台，默认 `http://127.0.0.1:4321/` |
| `pnpm frame:setup` | 独立安装可选的本地预览工具，不写入产品依赖 |
| `pnpm run frame:typecheck` | 单独检查预览适配类型，需要先安装本地工具 |
| `pnpm run frame:build` | 构建静态组件工作台至 `packages/ui/target/frame/` |
| `pnpm run frame:serve` | 预览已构建的组件工作台 |
| `pnpm run test:frame` | 本地产品页面、Frame 组件及两端视觉一致性检查 |
| `pnpm run backend` | 本地开发 IPC 网关 |
| `pnpm run desktop` | 完整构建并启动组装后的桌面程序 |
| `pnpm run build` | 发布配置校验、前端类型检查与生产构建 |
| `pnpm run typecheck` | 只检查前端类型 |
| `pnpm run dist` | 桥、前端、桌面程序与安装包的完整构建 |
| `pnpm test` | 分发服务与发布脚本测试 |
| `pnpm run format:check` | 前端格式检查 |
| `pnpm run format` | 格式化前端 |
| `pnpm run clean:rust -- -WhatIf` | 预览可清理的 Rust 缓存 |
| `pnpm run clean:rust` | 清理上述缓存 |

完整构建由 `scripts/build.cmd` 执行，先按锁定文件获取并编译启用的桥，再构建主仓 UI、Rust 主程序和安装器。独立仓构建入口与本地开发方式见[仓库与构建链路](repositories.md)。桥通过影拷贝加载；重建不强制结束 BetterGI，连接后核对实际加载版本。

安装器入口为 `src/bin/pudding-setup.rs`，原生界面为 `src/setup/ui.slint`，由 `setup` 特性构建并嵌入。Vite 只构建主程序和托盘界面。安装器固定使用深色样式，不读取主程序主题设置；要求管理员权限，窗口首次显示时居中。运行时检测、安装、更新和卸载通过 Rust 安装引擎执行。

`pnpm-lock.yaml` 与 `Cargo.lock` 随源码提交，CI 使用 `pnpm install --frozen-lockfile`；桥仓使用完整提交 SHA 锁定。构建脚本把 `TEMP`、`TMP` 指向 `target/tmp/`，pnpm 缓存复用用户配置的共享仓库。

Rust 中间产物继承 Cargo 的全局共享 `build-dir` 配置，构建入口不覆盖为项目目录。全局缓存保留供多个项目复用；`target/debug/`、`target/release/` 继续保存程序等标准输出，隔离测试数据仍归 `target/.tmp/`。

## 输出与数据

| 路径 | 内容 |
| --- | --- |
| `target/debug/`、`target/release/` | Rust 标准构建结果与缓存 |
| `target/ui/` | 前端生产构建 |
| `target/bridge/` | 桥组件 |
| `target/dotnet/` | .NET 与 native 构建缓存 |
| `target/setup/staging/` | 清单组装的安装包暂存目录，结束后自动清理 |
| `target/setup/payload.bin`、`target/setup/payload.json` | 安装器内嵌载荷，结束后自动清理 |
| `target/dev/user/` | 开发 IPC 网关配置与用户数据 |
| `target/dev/plugins/` | 开发时装载的插件和资源 |
| `target/dev/desktop/` | 通过 `pnpm run desktop` 启动的组装版程序及用户数据 |
| `target/frame/`、`target/frame-android/` | 可选的 Web 和 Android 预览产物 |
| `target/android/`、`target/tmp/android/` | Android 构建、Gradle 缓存和运行临时文件 |
| `target/android/maven/` | Android 组件本地 Maven 仓库 |
| `target/reports/` | 可重新生成的检查报告 |
| `target/.tmp/` | 隔离测试、截图与工具临时数据 |
| `target/tmp/`、`target/npm-cache/` | 工具临时文件和构建入口使用的依赖缓存 |
| `dist/Pudding-<版本>-setup.exe` | 当前版本分发安装包，配套 `.sha256` 与 `release.json` |

`dist/` 仅保留当前版本的交付物。按需构建的独立插件放在 `dist/plugins/<ID>/`，Android 安装包与校验文件放在 `dist/android/`。构建前发现未知交付项会停止。不要在分发目录启动程序或保存运行数据。

构建与安装覆盖程序文件，保留用户数据和凭据。安装器按文件清单打包并使用空凭据模板，排除 `user/`。安装与发布细节见 [发布文档](distribution.md)，数据解析规则见 [配置文档](configuration.md)。

Rust 缓存清理保留 EXE、用户数据、桥、前端、安装载荷和 `dist/`，只清理 debug/release 中的 deps、build、incremental、.fingerprint 与顶层调试符号、Rust 库文件。编译进行中或目录含链接时拒绝清理。工程清理入口为 `scripts/remove-build-output.ps1`，在维护工作站自动转交规定的本机删除通道；不要使用 `cargo clean` 或删除整个 `target/`。

## 验证

```powershell
pnpm run check:repo
pnpm run build
pnpm test
cargo fmt --all -- --check
cargo check
cargo check --no-default-features
cargo test --no-default-features --lib
cargo test --no-default-features --lib extension::mcp::tests
cargo clippy --all-targets --no-default-features -- -D warnings
python bridges/bgi/bgi-bridge/dev/feature-guide-builder.py --check
dotnet run --project bridges/bgi/bgi-bridge/dev/ProductionCoreChecks.csproj -- --check-interfaces bridges/bgi/bgi-bridge/dev/bgi-method-metadata.json
```

CI 执行前端、发布脚本、Rust 格式／编译／库测试及功能索引一致性检查；clippy 在本地执行。

MCP 协议测试使用 `tests/runtime/mcp-fixture.mjs` 作为独立 Node 测试端，覆盖 stdio、HTTP JSON/SSE、有会话与无会话服务、取消通知、输出契约、错误，以及 BGI 工具迁移前后的契约一致性。测试端只绑定随机回环端口，退出时结束本任务子进程；不连接真实游戏或模型。

`tests/ui/` 用 Playwright 验证实际 React 界面，`tests/desktop/` 验证窗口与托盘，`tests/runtime/` 验证运行时行为。`bridges/bgi/bgi-bridge/dev/` 保留桥专项 C# 检查、元数据生成器及宿主接口盘点工具。需要模型或真实宿主的验证必须单独说明环境与范围，不能算作游戏全流程通过。

## 浏览器预览

### 定时任务界面验收

`node tests/ui/scheduler-ui-check.mjs --production` 检查最终前端产物，附加 `--dark` 检查深色主题。检查覆盖空、单条、长内容、宽窄窗口、重复拖入和排序、直接输入与循环拨轮、快速连续输入、拖动取消、保存失败保留，以及执行区 FLIP 连续性。

真实 WebView2 验证使用现有 `window-chrome` 测试入口。将 `PUDDING_WINDOW_VALIDATION` 指向本仓库 `target/tmp/scheduler-ui/webview2`，执行 `cargo test --test window-chrome scheduler_layout_driver -- --ignored --nocapture`，看到驱动端口后在另一终端运行上述脚本并附加 `--webview2`。宿主保留 Wry 的原生 IPC 通道，通过独立回环服务获取隔离演示数据；必须同时检查脚本和原生驱动的退出结果。截图和数据只放 `target/.tmp/scheduler-ui`、`target/tmp/scheduler-ui`，结束后清理。此验证覆盖实际渲染和界面交互，不注册 Windows 任务，也不代表真实 BGI 执行或已安装程序的验收。

### 动画与滚动

共享运动入口为 `packages/ui/src/motion/`。视觉插值使用 Web Animations 的 `transform`、`opacity`；手势移动直接写 DOM，每帧合并一次，只有顺序、开关等语义状态进入 React。松手以位置和速度生成临界阻尼弹簧；重新指定目标时采样当前位置和速度，不从旧终点重播。

浮层用 `usePresence`，需要真实布局空间的折叠区用 `useCssPresence`，按实际动画完成卸载。取消或被新目标替代的动画不得执行完成清理。列表以真实 ID 保持节点身份，`useFlipList` 集中读取几何后应用 FLIP，并保留阅读锚点。

拖影负责落位时，目标行以 `data-sd-flip-skip` 跳过自身的位移动画，保持真实落点稳定。拖影到位后与目标行交叉淡入，最后在同次语义提交中交接显隐；不能用提前结束的定时淡出留下透明空帧。`flushSync` 仅用于手势提交与显隐交接，不进入逐帧移动。

聊天滚动统一由 `useConversationScroll` 协调。跟随最新、用户阅读和输入框伸缩共用一个控制器，避免另加原生 `smooth` 滚动争抢位置。支持时由原生 `field-sizing: content` 调整输入框，旧浏览器保留兼容测量；流式文字按真实数据更新，使用 `useDeferredValue` 让后台 Markdown 渲染让出交互优先级，不用计时器逐字追赶。

`node tests/ui/motion-ui-check.mjs` 使用真实 React 页面和演示 IPC，验证连续反向、退场重开、取消拖拽、提交次数预算、内容及图片增高后的阅读位置和宽窄窗口；`--production` 对已构建的 `target/ui/` 运行相同交互检查。使用已安装的 Edge，结果及截图写入 `target/.tmp/web-motion/`，工具临时文件归 `target/tmp/web-motion/`；测试关闭自建浏览器与服务器，任务结束后按删除通道清理数据。`--baseline` 只采集修改前指标，不创建源码副本。

### 组件与页面预览

通用控件、弹层、图标、输入容器、扩展条目和任务卡片由 [Pudding UI 独立仓库](https://github.com/Pudding-Player/Pudding-UI) 维护。主仓的 packages/ui 是固定提交的 Git 子模块，主程序和托盘通过 workspace 依赖 @pudding/ui 使用其发布入口。克隆使用 git clone --recurse-submodules；已有检出执行 git submodule update --init packages/ui。

pnpm install --frozen-lockfile 安装产品依赖，pnpm build 先构建 UI 包，再构建主程序与托盘。独立预览先运行 pnpm frame:setup 安装 UI 仓库内的可选预览 workspace，随后 pnpm frame 启动。预览框架锁定为 [Moduloom 组织](https://github.com/Moduloom/moduloom) 的公开 Release 包，产品包不包含预览框架。升级 UI 时更新子模块提交、pnpm 锁文件并构建验证。

根 tsconfig.json 检查产品代码；UI 包和预览拥有各自的 TypeScript 配置。pnpm frame:typecheck 检查独立预览适配。产品类型检查直接使用 @pudding/ui 的编译声明。

用 `pnpm run frame` 预览组件和主题。正式组件来自 `packages/ui/src/`，清单和渲染器位于 `packages/ui/preview/`。主题默认值来自 UI 仓的 `src/styles.css`。

根目录 `frame.config.ts` 为可选的跨平台预览入口，配置在 `frame/config.ts`。Web 适配使用 `frame/catalog.ts` 与 `frame/renderer.tsx`，Android 使用 `frame/android-catalog.ts` 与 `packages/ui-android/`。按真实调用方增量维护清单和参数，保留稳定 ID。确认参数修改能回传、主题和浮层行为与产品一致，演示数据与业务服务隔离。

Moduloom QA 的配置在 `tests/ui/moduloom.config.mjs`。构建主程序前端和组件预览后，以该配置运行 `qa full --scope all`。范围也可以指定为 `pudding-ui`、`pudding-desktop` 或一个组件 ID。页面使用隔离的演示 IPC，覆盖浅色、深色、桌面和窄窗。HTML 报告默认写入 `target/reports/pudding-ui-qa/`。原生宿主和安装包单独验收。

用户需要立即知道的操作失败通过 UI 库的 `useMessage().error()` 播报。历史条目中的失败详情使用 `ErrorDetailsButton`，点击后以同样的悬浮消息展示。

工作台设置默认存在当前浏览器 IndexedDB，端口与 namespace 共同决定存储范围。主题调整保存在工作台中；复制的主题 JSON 不会自动改写产品 CSS。组件结构、样式或资源修改则直接来自 workspace 包，两端会热更新。产品页面仍用于检查应用布局、业务状态和原生宿主行为，Frame 用于日常组件检查。

`pnpm run test:frame` 使用演示 IPC 在独立临时端口运行真实产品和 Frame；不会访问模型或执行游戏操作。抽取前可用 `node tests/ui/frame-ui-check.mjs --baseline` 保存 56 个产品页面状态，之后检查图片差异；只容许少量边缘像素的 1 色阶栅格化差异。两端组件另行核对完整样式树、文字、逐项几何和非文字图像，避免把不同合成上下文中的文字抗锯齿当成设计变化。基准、截图及检查数据位于 `target/.tmp/frame-integration/`，完成核对后走删除脚本清理。Frame 启动脚本按命令隔离运行时目录 `target/tmp/frame/dev/`、`build/` 和 `serve/`，退出时清理各自目录；开发缓存位于 `node_modules/.cache/loom-frame/`。

分别执行 `pnpm run backend` 与 `pnpm run dev`。网关优先使用 47124，端口写入 `target/dev/ipc.port`，开发配置和状态在 `target/dev/user`；旧 `.pudding/dev` 首次启动时自动迁移，目录外的自定义路径保持原指向。Vite 优先使用 5173，并按端口文件转发 `/ipc`。两端占用时均可顺延。浏览器预览调用真实 AppController，不自带模型或 BGI 模拟实现。

## BGI 索引与报告

桥内嵌源码文档是构建输入，更新宿主版本时重新生成：

```powershell
dotnet run --project bridges/bgi/bgi-bridge/dev/MetadataBuilder.csproj -- <BGI源码根目录> bridges/bgi/bgi-bridge/managed/generated/host-documentation.json --surface-output bridges/bgi/bgi-bridge/dev/fixtures/host-surface.json
powershell -NoProfile -File bridges/bgi/bgi-bridge/dev/export-method-metadata.ps1
python bridges/bgi/bgi-bridge/dev/coverage-audit.py <BGI源码根目录> --update-fixture
python bridges/bgi/bgi-bridge/dev/feature-guide-builder.py
```

覆盖报告与现场契约快照生成到 `target/reports/bgi/`。确认需要更新功能索引的基准时，对盘点命令加 `--update-fixture`，再执行 `python bridges/bgi/bgi-bridge/dev/feature-guide-builder.py`。基准位于 `bridges/bgi/bgi-bridge/dev/fixtures/host-features.json`，口语目标测试数据位于同目录的 `user-scenarios.json`；前者供索引生成，后者仅保存测试请求和行为约束，不参与生产检索，不能当作现场运行证据。

`host-surface.json` 额外盘点主程序与其项目引用中的宿主类型、公共方法、命令及构造器。源文件指纹、源码版本和索引必须一致；嵌套类型按词法作用域解析，partial 成员合并后保留各自源文件。未引用的测试工程不进入产品声明。`hostApi` 只是源码引用，不新增可调用方法；桥的注册快照由当前编译结果导出，CI 会拒绝新增接口而快照未更新的情况。

`interface-surface-audit.py --live-snapshot <只读目录JSON> --before-index <更新前索引摘要JSON>` 将运行目录、索引与源码成员逐项对照，输出 `target/reports/bgi/interface-audit.json` 和 `.md`。JSON 保留脱敏目录快照与基准摘要，后续可把同一报告 JSON 传给两个输入参数重新生成，无需保留临时文件。当前连接若已离线可加 `--runtime-offline`；不自动启动或重连宿主。报告分别列出发现缺口、业务适配缺口、定时组合与结果核验，不能把声明数量、callable 或编译通过算作全部业务完成。

`interface-review.py <类型契约JSON>` 将接口审阅报告写到相同报告目录。源码索引、隔离验证、宿主任务记录与实际游戏结果分别判定；Job 完成、接口返回或编译成功均不能单独证明业务成功。


### 主模型的渐进式技能验证

`tests/runtime/progressive-skills.rs` 提供显式运行的真实模型回归：用 PUDDING_MODEL_CONFIG 指定已有配置，PUDDING_TEST_MODEL 选择其中的模型；执行 `cargo test --no-default-features --lib live_model_reads_plugin_references_and_corrects_existing_task_without_running -- --ignored --nocapture`。它走真实 Supervisor 和模型协议，读取隔离练习应用的技能正文、引用资料、配置和文件版本；两轮修改次数并验证不运行、保留其他设置，不连接 BetterGI 或游戏，不修改正式配置。临时目录由 PUDDING_TEST_ROOT 控制，遵守根 AGENTS 的登记和清理要求。此测试只证明通用主循环的行为，不能代替具体插件的现场验收。


### 隔离运行快捷任务和定时任务

无头示例只使用标准输入输出。把独立的 `config.json`、插件和模拟服务资料放入项目 `target/.tmp/<任务名>/`，配置文件中用相对路径设置 `storage.database`（如 `./data/pudding.db`），创建 `runtime.catalogDirectory` 指向的目录。配置 `plugins.enabled` 包含被测插件 ID 和 `windows-scheduler`，`plugins.disabled` 包含 `web-search`。参加验证的外部插件需预先指向隔离服务。宿主移除命令、文件写入和删除工具，文件读取限定在隔离资料范围内。

```powershell
$env:TEMP = (Resolve-Path 'target/tmp').Path
$env:TMP = $env:TEMP
$env:TMPDIR = $env:TEMP
cargo build --locked --release --no-default-features --features dev-ipc --example headless-host
& ./target/release/examples/headless-host.exe './target/.tmp/<任务名>/profile/config.json'
```

逐行发送 UTF-8 JSON。每行返回 `{"ok":true,"value":…}` 或 `{"ok":false,"error":"…"}`。普通操作复用 `AppController.handle`。下列示例中的 ID、快捷工具及参数按实际返回填写，`at` 用含时区的未来时刻。先执行前四行，到达指定时间后再执行第五行。读取历史直到对应执行轮次终结，核对各项的 `state`、`runId` 和提供者回执。

```jsonl
{"op":"app.identity","params":{}}
{"op":"shortcut.save","params":{"name":"演示","binding":{"targetName":"动作","applicationName":"示例","action":{"tool":"plugin.example.run","arguments":{}}}}}
{"op":"workflow.run","params":{"id":"<taskId>","expectedPublishedRevision":1}}
{"op":"scheduler.create","params":{"name":"执行演示","trigger":{"kind":"once","at":"<RFC3339>"},"entries":[{"binding":{"kind":"shortcut","shortcutId":"<taskId>","expectedPublishedRevision":1}}]}}
{"op":"audit.due","params":{"id":"<scheduleId>"}}
{"op":"scheduler.history","params":{"id":"<scheduleId>"}}
{"op":"finish"}
```

`audit.due` 与正式 `--run-schedule` 共用时钟、到期校验和去重键。示例在进程内模拟系统登记及交互桌面。队列、工作流绑定、执行、占用和历史由正式代码处理。测 Windows 系统登记时另用生产入口。结束时等待宿主退出，清理本轮隔离目录。

### 虚拟桥的断点与批量调试

`scripts/debug-bgi-agent.ps1` 用真实 GLM 和已连接的 BetterGI 测短问句。`-ModelConfig` 指向已有模型配置，`-BridgeConfig` 指向现有环回桥配置。可用 `-ModelId` 选择 GLM 5.3 系列模型。调试入口转发目录和允许的只读调用，启动原神返回带 `simulated` 标记的回执。`-Cases` 默认 32，`-Parallel` 默认 4。`-Case start -Breakpoint both` 分别在 Agent 和桥入口暂停，按 Enter 继续，输入 `d` 拒绝。`-SkipBuild` 复用已构建的插件提供者。

脚本只绑定回环，暂存目录固定为 `target/.tmp/bgi-agent-debug`，已存在时拒绝运行；临时环境变量只传给子进程并在退出时还原。报告由测试写入 `target/reports/bgi-agent-debug.json`。无论成败，脚本退出前经 `scripts/remove-build-output.ps1` 清理暂存目录；清理失败时退出码非零并保留现场。

### 基础工具的效率对比

`tests/runtime/skill-efficiency.rs` 的显式真实模型检查走生产 Supervisor、实际 BGI 工具登记及文件读写；仅测试目录位置由本地夹具提供。设置模型配置、模型名、阶段、报告路径及测试根目录对应的 PUDDING 环境变量后，运行 `cargo test --no-default-features --lib live_bgi_skill_efficiency -- --ignored --nocapture`。每个阶段包含只读查询、修改真实配置开关和源码符号关系，各两次。运行时不加载真实游戏，不把测试期望传给模型。报告记录成功率、请求、工具、实际用量及网络耗时，不能用静态目录命中代替模型任务通过。无效或不符合场景约束的样本须单列排除，不纳入有效效率比较。

### 同一目标内的执行凭据

插件在写入回执顶层返回可选的 `executionGuard` 对象。Pudding 按会话运行、目标修订、提供者来源和版本隔离这些对象，后续写入通过 MCP 的 `_meta["io.pudding/execution"].previous` 传给同一提供者。每项含 `jobId`、`outcome`、`guard`，依次表示作业标识、回执核验结果、插件原样返回的对象。首次调用可缺省或为空数组。

提供者在发起外部操作前核对凭据。对象身份、动作等价关系和收尾条件由插件定义。拒绝重复写入时返回 `submissionStatus: "notSubmitted"`，指明前次作业供只读核对。凭据只放必要摘要，不含身份令牌或用户文件正文。已发布的快捷任务与定时任务按各自的步骤号及迭代键执行，保留计划中明确安排的重复步骤。
