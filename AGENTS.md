# Pudding 维护约定

本文件是主仓及其子目录的统一维护入口。开发命令见[开发与验证](docs/development.md)，跨仓改动见[仓库与构建链路](docs/repositories.md)，发版见[发布与更新](docs/distribution.md)。脚本与目录约定冲突时一起修正。

## 修改边界

- 主仓在 `E:\BetterGIProject\Pudding` 原地维护。先核对源码、工作区改动、运行进程和已有交付物，保留用户数据及并行工作。未经明确要求不复制仓库、不建分支副本、镜像或 worktree。
- `src/` 负责 Rust 桌面端、通用 Agent、存储、插件装载与安装器。`web/` 负责主程序和托盘页面。共享组件只改 `packages/ui/` 子模块，Android 工程和共享组件分别在 `android/`、`packages/ui-android/`。
- `plugins/` 维护通用插件。软件专用逻辑在 `bridges/<ID>/` 独立仓库，按 `scripts/bridges.lock.json` 固定提交。主程序按插件清单启动提供者，传入 `PUDDING_PLUGIN_DATA_DIR`，软件术语、配置和调用方式由插件解释。
- `assets/` 放正式资源，`scripts/` 放可复用脚本，`tests/` 放测试源码和固定输入，`cloudflare/` 维护分发服务。文档从 [docs/README.md](docs/README.md) 进入，不提交生成报告、会话记录或临时素材。
- `.code/`、`test/local-adapters/` 仅供本机只读参考。复用已有检出和缓存，自动验证不得安装或运行第三方软件或游戏。维护技能放在 `.agents/skills/`，写更新日志时使用 [release-note-generator](.agents/skills/release-note-generator/SKILL.md)。
- 只改任务相关内容。文案、注释和文档用简体中文。移动文件后检查代码、文档、脚本和工作流引用。脚本从自身位置定位仓库，`.cmd` 保持 ASCII。

## 目录与清理

- 根目录只放正式模块、项目入口、工具必需的配置和锁文件。社区文档归 `.github/`。变更目录布局时同步 `scripts/check-repository.mjs`。
- 创建临时资源前在会话中登记用途、路径、进程或端口及清理时间。工具链必须复制时先检查固定位置，同一项目最多一份。一次性脚本、隔离安装、样例数据、截图和日志归 `target/.tmp/<任务名>/`。
- 启动工具前把 `TEMP`、`TMP`、`TMPDIR` 指向 `target/tmp/`，禁止写入用户或系统 Temp。Node 编译缓存归 `target/tmp/node-compile-cache/`。Rust 沿用 Cargo 全局 `build-dir`，不覆盖或清理共享缓存。
- 构建目录见[输出与数据](docs/development.md#输出与数据)。前端写 `target/ui/`，桥写 `target/bridge/`，开发运行写 `target/dev/`。可再生报告按需保留在 `target/reports/`。宣传片缓存放 `target/video-build/`，成片只放 `video/output/`。
- 不论成功、失败或中断，只停止本任务启动的进程、服务和转发。核实绝对路径及归属后，只清理本任务创建或用户明确指定的资源。禁止删除整个 `target/`，保留安装目录下的 `user/`、`bridge-cache/` 及其他用户数据。
- 本机删除统一使用 `E:\tools\Remove-Directory.ps1 -Path <绝对路径> -Json`。退出码为零且复查目标不存在，或返回 `ALREADY_ABSENT`，才算成功。遇到 `REFUSED`、`FAILED` 或非零退出码，原样报告失败项和原因，不换方式绕过。
- 构建脚本使用 `scripts/remove-build-output.ps1`，不把本机绝对路径写入 CI。Actions 组包清理须核实 `GITHUB_WORKSPACE`，只处理 `target/setup/` 的已知暂存项，拒绝链接和未知文件。

## 界面

- 优先复用共享组件、SVG、主题色和动效。主题色上的文字与线条用白色。页面、弹窗、抽屉和交互反馈保留完整过渡。表单末尾通常右对齐，弹窗使用 `Dialog.footer`，就近操作跟随所属内容。
- 字号至少 14px，正文和说明 15px，列表主标题至少 16px。常规纵向列表左右各留 20px。悬停、按下与键盘聚焦共用 `var(--radius)` 和点击区域。导航箭头使用 20px 共用图标，独占空间、垂直居中。
- 快捷任务、定时任务、记忆、工具与扩展共用内容宽度、内边距和工具栏。标题与主操作同行，下一行左侧 Tab、右侧搜索，窄窗换行。空状态整体居中，页头开关对齐完整内容块。
- 快捷任务页说明不随 Tab 改变。卡片标题旁用胶囊标出软件，保留描述，下方只列组项名称并留间距，不加分隔点或运行状态标签。右键和更多按钮共用菜单。记忆页只显示标题「记忆」。
- 有参考图先看原图。用生产样式核对深浅主题、宽窄窗口、空列表、单条和长内容，实际查看整页及弹窗的折行、滚动、对齐与显隐。组件预览按[预览指南](docs/development.md#组件与页面预览)复用真实实现和稳定 ID。

## 验证与交付

- JavaScript 使用 pnpm 和共享仓库，依赖变更同步 `pnpm-lock.yaml` 或 `Cargo.lock`。修改生成输入时核对来源，并保留构建必需的声明、索引和固定样本。
- 先运行 `pnpm run check:repo`，按改动范围核对生产构建。Rust 修改检查格式、默认与无默认特性编译及 Clippy。未经用户明确要求不新增测试、不运行测试命令。
- 验证后原地本地提交，再构建并核对本地安装包。涉及 UI 先提交子模块，主仓同步固定引用和相应锁文件。推送、发版、部署均须另行授权，发布和部署只经手动 Actions 触发。
- 版本由维护者指定，根目录 `package.json` 与 `Cargo.toml` 一致，UI 和插件独立定版。遵循 SemVer 2.0 与 BGI `CompareSortOrderTo`，预发布标识之后逐段按 ASCII 比较构建标识。只有更高版本才提示更新。发布前核对标签、版本与通道，预发布版只进 `test`。
- 安装包按 `scripts/product-files.ps1` 的清单和空凭据模板组装。仅在 `target/setup/staging/` 暂存，打包后清理目录和 `payload.bin`、`payload.json`。不打包开发安装目录、用户数据、第三方源码或预览工具。
- `dist/` 仅保留一套当前版 `Pudding-<版本>-setup.exe`、对应 `.sha256` 和 `Pudding-<版本>-release.json`。按需交付 `plugins/<ID>/` 和 `android/`，不留重复压缩包。核对实际载荷、版本、大小与 SHA-256，本地包标记未发布。不要从 `dist/` 启动软件。
- 交付时说明源码位置、临时副本、输出、保留项、清理范围、遗留原因和验证边界。区分编译、模拟、浏览器、原生宿主和实际安装，不用静态结果代替运行证据。
