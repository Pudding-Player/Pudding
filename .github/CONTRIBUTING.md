# 贡献指南

主程序源码维护在当前仓库，Web UI 由 packages/ui/ 中的 Pudding-UI 子模块维护，桥源码在 `bridges/<ID>/` 的独立仓库中维护。请先阅读[仓库分工](../docs/repositories.md)和[开发文档](../docs/development.md)。

## 开始开发

Windows 使用 Rust stable、Node.js 22.18+、.NET 8 SDK 和 Visual Studio 2022 C++ Build Tools。先执行 git submodule update --init packages/ui，再在仓库根目录运行 `pnpm run bridges:fetch` 与 `pnpm install --frozen-lockfile`；`pnpm run build` 构建界面，`pnpm run dist` 构建 Windows 安装包。首次构建会下载依赖。Moduloom 是可选预览工具，不是构建前提。Android 另需对应 SDK 与工具链。

根目录的 Cargo/pnpm 锁文件随源码提交，桥仓使用 `scripts/bridges.lock.json` 锁定完整提交。桥修改先提交、推送到对应仓库，再更新主仓锁定文件；详见[仓库与构建链路](../docs/repositories.md)。

## 修改边界

- 通用 Agent 与 Harness 放在 `src/runtime/`、`src/model/`、`src/extension/`；BGI 适配放在 BGI 桥仓的 `plugins/bgi/`（提供者源码 `provider/`、原生件 `bridge/`）与 `bgi-bridge/`，由桥仓自行构建与发行；主仓 `src/` 只放通用主程序，不放宿主专有逻辑。
- 共用 React 组件放在 `packages/ui/`，产品页面放在 `web/`；不复制组件到另一套页面。
- 运行数据、截图、测试数据库与工具临时文件只使用规定的 `target/` 子目录。`dist/` 只放最终安装包及对应校验文件和清单。
- 配置模板使用空凭据或环境变量引用，不提交真实配置、数据库、模型请求记录、私钥或用户资源。
- 生成的宿主声明、功能索引与测试基准是正式构建输入；通过生成器更新，并说明来源。测试样本不能写入生产提示词来制造命中。

## 提交与验证

一个提交围绕一个可解释的功能或修复；重构、行为修改和生成数据更新尽量分别说明。提交说明写清问题、最终行为和实际验证范围。

先运行 `pnpm run check:repo`，按改动范围参照[验证命令](../docs/development.md#验证)。前端改动需要核对生产构建，Rust 改动需要检查格式、两种特性配置和 Clippy。更新桥组件时按对应仓库的说明核对索引和生成文件。

真实模型、Windows 桌面与游戏验证需要明确环境并手动选择，不因提交自动执行。编译通过、模拟测试通过、真实宿主调用与游戏任务完成分别报告。修改用户数据、运行游戏和发布线上资产需要符合任务授权。

项目内清理入口为 `scripts/remove-build-output.ps1`，只接受规定的可再生输出；当前维护工作站自动转交本机强制删除通道，其他开发机与 CI 使用仓库内的边界检查。不要删除整个 `target/` 或把目录冲突转移到系统 Temp。

## 反馈与许可

在仓库 Issues 提交问题时，请附上版本、复现步骤、预期与实际行为。日志先脱敏。功能请求请说明使用场景。疑似安全问题按 [安全说明](SECURITY.md) 私下报告。

项目代码使用 [GNU GPL v3.0（GPL-3.0-only）](../LICENSE)。提交者应确保有权提交所含代码和资源；BetterGI、其他宿主、第三方依赖与外部资源分别遵守各自许可。
