# 工程约定

Pudding 是游戏脚本工具的通用本地桌面助手，目前适配 BetterGI。目录结构、产物位置和清理验收以根目录 [AGENTS.md](AGENTS.md) 为准；工程命令见 [README](README.md) 与 [开发文档](docs/development.md)，发布流程见 [发布文档](docs/distribution.md)。

## 架构边界

- 通用运行时负责模型协议、会话、技能与工具加载、权限、持久化、取消、恢复和快捷任务。
- BGI 术语、资源格式、目标路由、参数与前置条件放在 BGI 桥仓的 `plugins/bgi/provider/`、`plugins/bgi/bridge/` 和 `bgi-bridge/`，由桥仓作为独立插件自行构建与发行，不写入通用内核。主仓 `src/` 只维护通用主程序：按 schemaVersion 2 清单启动外置 stdio 提供者（BGI 为插件目录根的 `pudding-bgi-provider.exe`），并为子进程提供通用的 `PUDDING_PLUGIN_DATA_DIR`；组配置、配队等具体字段只由桥提供者解释。
- 执行时以实际接口契约与现场状态为准；技能、源码索引与静态测试不能证明游戏任务已经完成。

## 文件与构建

- 主程序与 UI 在本仓库原地修改；四套桥在 `bridges/<ID>/` 的独立仓库中维护，由主仓锁定版本并自动获取。不创建源码副本或 worktree。
- `.cmd` 必须为 ASCII；脚本从自身位置解析仓库根目录。
- 构建、开发运行、组包暂存、报告和验证数据按 `AGENTS.md` 归入 `target/`；`dist/` 仅放最终软件交付物；宣传片沿用 `video/output/`。工具临时目录必须重定向到项目缓存。
- 构建覆盖程序文件，保留 `user/` 与含 token 的现有配置；打包按 `scripts/pack-payload.ps1` 的清单执行，不能直接压缩工作安装目录。
- `pnpm-lock.yaml` 与 `Cargo.lock` 随仓库提交，保证开源构建可复现；改动依赖后同步更新锁文件。
- 生成报告不进 Git；桥仓 `bgi-bridge/managed/generated/host-documentation.json`、插件功能索引与 `dev/fixtures/` 是构建或测试输入，更新时核对生成来源。
- 工程脚本通过 `scripts/remove-build-output.ps1` 清理白名单输出，本维护工作站自动转交 `E:\tools\Remove-Directory.ps1`；仅删除已核实属于目标范围的资源，检查退出码与路径是否还存在。

## 修改与验证

- 保留用户和其他任务已有修改。搬文件后检查所有引用，包含 `.github/`。
- 先读真实源码、日志与契约；问题无法观测时明确说明，不用推测代替结论。
- 匹配周围代码风格，避免无关重构、依赖和特例。注释保留外部约束、协议与不变量，不记录设计辩解或修改历史。
- 文档、注释与界面使用简体中文技术文体；内部字段和接口名不直接倾倒给普通用户。
- 交付前执行改动相关的检查；Rust 改动还需格式检查、两种默认特性组合检查与本地 clippy，具体命令见开发文档。
- 核对结果与证据边界，清理本次调试资源；说明保留文件、未清理路径与未验证事项。

- Web UI 源码由 packages/ui/ 子模块对应的 Pudding-Player/Pudding-UI 维护。使用 pnpm install --frozen-lockfile，主程序构建先运行 UI 的 build；gitlink 是 UI 版本事实源。
