# 仓库与构建链路

Pudding 主仓维护主程序、Android 工程、通用插件与组装入口。Web 共享组件由 [Pudding UI](https://github.com/Pudding-Player/Pudding-UI) 独立维护，唯一正式检出位于 packages/ui/，主仓通过固定提交的 Git 子模块和 pnpm workspace 依赖引用。Android Compose 组件仍位于 packages/ui-android/。

桥仓各自独立维护，主仓通过 [桥版本锁定文件](../scripts/bridges.lock.json) 记录完整提交 SHA、本机检出位置、产品文件清单和是否随安装包分发。不使用 submodule，也不把桥源码提交回主仓。

| 仓库 | 本地唯一源码位置 | 内容 |
| --- | --- | --- |
| Pudding | 工程根目录 | 主程序、Android UI、通用插件、公共协议生成器与安装组装 |
| Pudding-UI | packages/ui/ | React 组件、图标、动效及独立 Moduloom 预览 |
| Pudding-BGI-Bridge | `bridges/bgi/` | `bgi-bridge/`、`plugins/bgi/`（提供者源码 `provider/`、原生件 `bridge/`） |
| Pudding-March7th-Bridge | `bridges/march7th/` | `plugins/march7th/`（原生桥 `bridge/`、stdio 连接提供者 `provider/`） |
| Pudding-ZZZ-Bridge | `bridges/zzz/` | `plugins/zzz/`（GUI 本体桥 `bridge/`、正式提供者 `provider/`） |
| Pudding-MAAEnd-Bridge | `bridges/maaend/` | `plugins/maaend/`（插件侧本体接入 `direct/`、业务契约 `bridge/`） |

## 获取与本地开发

```powershell
git clone --recurse-submodules https://github.com/Pudding-Player/Pudding.git
cd Pudding
pnpm run bridges:fetch
pnpm install --frozen-lockfile
pnpm run dist
```

只需手动克隆主仓。`pnpm run dist` 也会先检查并获取缺少的桥仓；先初始化固定版本的 UI 子模块；没有 node_modules 时执行 pnpm install --frozen-lockfile。各桥目录是固定的正式检出，不是缓存、临时副本或 submodule。日常开发的构建使用现存源码，保留未提交修改，不自动更新现有桥分支。显式运行 `bridges:fetch` 会将干净检出切换到锁定提交；有修改且需要切换时拒绝，不执行 reset 或清理。

`pnpm run bridges:status` 汇总四个桥的实际提交、锁定提交与未提交修改。`pnpm run bridges:build` 编译启用的生产桥并生成 `target/bridge/bridge-build.json`，记录源码指纹和产物校验。组包前再次核对，拒绝源码或二进制在构建后发生变化。

主仓的 `pnpm run backend` 会准备 `target/dev/plugins/` 中的产品插件资源；前端开发仍运行 `pnpm run dev`。普通开发不自动启动桥、工具或游戏。桥仓单独克隆后可按各自 README 构建，生成文件已随仓提交。

## 更新依赖与正式构建

先在对应桥仓提交、推送到 main，再在主仓执行 `pnpm run bridges:lock`，审阅并提交锁定文件。锁定命令只接受已推送到桥仓 main 的干净提交，不将主仓工作文件复制到远端。

GitHub Actions 与显式 `--locked` 构建使用锁定 SHA；拒绝未提交的桥源码。主仓只跟踪四个仓库的明确提交，不在发布时取分支最新值。私有桥仓需要在主仓配置仅能读取这些仓库的 Actions secret `BRIDGE_READ_TOKEN`；脚本只在 Git 子进程环境中使用，不写入 URL、文件或凭据配置。公开桥仓不需要该 secret。

构建顺序：获取 UI 子模块与桥源码 → 编译启用的桥 → 构建 @pudding/ui → 构建主仓 Web → Rust 编译并嵌入 target/ui → 按清单组装 target/setup/staging → 生成载荷和安装包。BGI、三月七、ZZZ、MaaEnd 均随安装包分发，锁定清单设置 enabled=true（省略时默认启用）、bundled=true。主程序按 schemaVersion 2 插件清单启动外置 stdio 提供者；提供者位于各插件目录 plugins/<ID> 根，桥 native files 与空示例位于其 bridge/ 下，说明、技能和独立版本元数据一起组装；主程序只为提供者进程提供通用的 `PUDDING_PLUGIN_DATA_DIR`。需要独立交付时使用 scripts/package-adapters.ps1 -Action Build -IncludeBundled。

主仓 `packages/bridge-disclosure/` 是公共协议生成输入的唯一维护位置。生成器把协议与各桥清单编译成桥仓内的 generated 头文件；更新需在对应桥仓分别提交。桥仓生产构建只使用已提交的生成结果，不向主仓反向获取代码。

构建、暂存和最终输出位置见[输出与数据](development.md#输出与数据)。临时资源只在登记的 target 子目录内；本地配置、令牌、用户数据、宿主工具和开发夹具不进入安装包。

从独立导入插件升级到随包版本时，加载器优先使用产品目录中的同 ID 插件，保留用户目录中的旧文件及数据，不重复启动提供者；其他用户插件之间的重复 ID 仍报告冲突。

UI 更新流程为先在 Pudding-UI 提交并发布，再在主仓更新 packages/ui 的 gitlink 与 pnpm-lock.yaml。CI 的 checkout 初始化子模块，产品构建只使用固定提交。独立 UI 预览的框架包由 [Moduloom](https://github.com/Moduloom/moduloom) 提供，独立预览工作区锁定 Release URL 与完整性校验。
