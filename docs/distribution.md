# 发布与更新

正式源码为当前 Git 仓库。普通分支推送触发检查，推送到 `main` 还会同步 CNB 源码。安装包发布、更新通道切换、同版热修复和服务部署均需手动启动。

当前发布主仓为 [Pudding-Player/Pudding](https://github.com/Pudding-Player/Pudding)。Cloudflare、R2 与 GA 的发布配置在此仓库的 Actions Secrets 中维护。分发服务由维护者手动触发 `deploy-service`，软件更新通道由独立的发布流程维护。

## 地址与资源

### GitHub Actions 手动入口

在 [Actions](https://github.com/Pudding-Player/Pudding/actions) 选择工作流，再选 **Run workflow**。发布前先把 UI 和四个插件的锁定提交推到各自仓库，确认主仓检查通过。

| 工作流 | 用途 |
| --- | --- |
| [check](https://github.com/Pudding-Player/Pudding/actions/workflows/check.yml) | 检查指定分支并构建安装包，产物仅供核对。 |
| [mirror-source](https://github.com/Pudding-Player/Pudding/actions/workflows/mirror-source.yml) | 自动或手动同步主仓 `main`，回读 CNB 提交并只读核对已发布通道。不推标签，不创建 Release。 |
| [mirror-updates](https://github.com/Pudding-Player/Pudding/actions/workflows/mirror-updates.yml) | 默认 `verify` 只核对公开文件。选择 `sync` 可补同步已发布版本。通道可选 `stable`、`test` 或 `all`，可指定完整标签。 |
| [release](https://github.com/Pudding-Player/Pudding/actions/workflows/release.yml) | 手动选择发布分支或同版本标签，并选择正式或测试通道。首次发布无需填写续接参数。 |
| [release-bridges](https://github.com/Pudding-Player/Pudding/actions/workflows/release-bridges.yml) | 手动发布四座桥或单个插件到 CNB，仅更新选中插件的版本索引。 |
| [replace-release](https://github.com/Pudding-Player/Pudding/actions/workflows/replace-release.yml) | 仅用于明确授权的同版正式包热修复。 |
| [deploy-service](https://github.com/Pudding-Player/Pudding/actions/workflows/deploy-service.yml) | 只部署分发服务，不修改客户端版本或通道。 |

### 后台更新与国内源

手动发布或同版热修复成功后，原工作流直接调用 `mirror-updates`，传入本次标签与通道。先核对公开通道和 GitHub 的安装包、SHA-256 与版本清单，再同步 CNB 标签、发布说明和附件。匿名回读附件通过后才写 GitHub 主分支的 `.github/updates/`，同步 CNB 主分支并复核两份索引。只有正式版更新 Latest，测试版不改正式版索引。

源码镜像只快进主分支。如果待推送的通道索引与 CNB 有差异，先通过 `mirror-updates` 同步对应附件。首次测试版发布前不创建占位索引。历史标签可以补齐附件，不回退当前通道。镜像失败时只重跑失败的镜像任务，热修复重试需保留原运行传入的旧标签对象和安装包摘要。无需重发软件。

- GitHub 源：`Pudding-Player/Pudding`；通过 `raw.githubusercontent.com` 读取主分支 `.github/updates/<stable|test>.json`。
- CNB 源：`pudding-player/Pudding`；通过 `/-/git/raw/main/.github/updates/<stable|test>.json` 读取同一份索引，安装包从 CNB 的对应版本下载。
- Releases 只保留真实软件版本及其安装包、SHA-256 和版本清单。版本号、体积和 SHA-256 必须与实际附件一致。日常同步不删除旧标签或历史发布。
- GitHub Actions Secret `CNB_RELEASE_TOKEN` 仅用于当前 CNB 仓库的代码与发布写入，不进入代码、清单或客户端。令牌由仓库管理员维护，轮换后无需重新发布客户端。

启用静默更新时，宿主启动约五秒后在后台检查更新，之后每小时检查一次。自动线路并行读取 GitHub、CNB 和原有兼容源，先选择最高版本；同版本的大小与哈希一致时，读取有限下载样本选择线路。下载失败可切换另一线路，只有大小与 SHA-256 完全匹配的包才能进入“已准备好”。待更新清单和缓存包保存在用户数据中，重启后会重新校验并复用。检查和下载不弹出模态窗口；下载完成后可手动“重启更新”，运行中任务仍由宿主阻止中途安装。

“设置 → 关于 → 软件更新”可选择正式版或测试版渠道、自动 / GitHub / CNB 下载线路，以及静默更新。界面说明为“后台下载更新，下次打开时自动使用新版”。完全退出软件时，宿主停止任务和后台下载，若存在已校验的待更新包则调用 `--apply-update <PID> --no-relaunch`；安装器等待原进程退出后更新原安装目录，保留用户配置与数据库，不重新打开软件。收起到托盘不触发安装。若退出前尚未发起安装，下次打开会在主界面和后台任务创建前恢复应用更新；已尝试但未完成的更新保留手动重试入口，避免重复自动安装。手动“重启更新”不传 `--no-relaunch`，安装后立即启动新版本。未登记的开发目录不能通过这些入口覆盖正式安装。

- 官网（Vercel）使用 `https://pudding.restless-nh3.com`。 [官网仓库](https://github.com/zaodonganqi/pudding-website)
- 更新与统计 API 由 Cloudflare Worker `https://sleepy-doll-api.restless-nh3.com` 提供。新官网的 `/api/*` 由 Vercel 转发，旧域名的 `/api/*` 直接交给同一 Worker，供旧版客户端读取更新清单。旧域名的网页请求由 Cloudflare 永久跳转到新官网，保留原路径和查询参数。
- 安装包：`https://sleepy-doll-download.restless-nh3.com/releases/<版本>/Pudding-<版本>-setup.exe`；历史 `Sleepy-Doll` 文件名继续兼容。
- R2 桶：`sleepy-doll-releases`，Standard 存储。
- Worker：`sleepy-doll-distribution`。
- GA4：独立的 Pudding 媒体资源，衡量 ID `G-PBWX0V3ESR`。

正式版日志从 `1.0.0` 开始，保留历史版本的实际通道。本地构建读取 `release-channel.json`，手动发布采用 Actions 选择的通道，选择只在当次构建中生效。完整版本号不能跨通道重复使用。首发测试可用 `1.0.0-rc.1` 等独立版本，为正式首发保留 `1.0.0`。

- `stable`：正式通道，GitHub Release 取消 Pre-release 并标记 Latest，不接受带预发布后缀的版本。
- `test`：测试通道，GitHub Release 标记 Pre-release，不标记 Latest。
- 支持 BetterGI 使用的 SemVer 后缀，例如 `0.2.0-alpha.1`，也支持 `-beta.1`、`-rc.1`。这些仅是命名示例，不指定下一稳定版的版本号。
- 同一基础版本按 `alpha.2 < alpha.10 < beta.1 < rc.1 < 无预发布后缀的版本` 比较；构建标识 `+build` 在主版本和预发布标识相同时按点分段、以 ASCII 字典序比较，与 BGI 的 Semver 3 CompareSortOrderTo 一致。

## 发布步骤

1. 同步修改 `Cargo.toml` 和 `package.json` 的产品版本。
   在 `release-channel.json` 选择 `stable` 或 `test`；带 Alpha、Beta、RC 后缀的版本必须选择 `test`。
2. 有更新说明时添加 `web/src/app/release-notes/changelog-<版本>.md`，构建自动读取当前版本；修复版可不提供说明，发布清单和 GitHub Release 保持空正文，客户端不展示空日志。
3. 提交源码，推送分支，等待检查成功。
4. 手动运行 `release` 并明确选择通道。可直接选择发布分支，由 GitHub 为该提交创建对应标签。若选择已有标签，必须与源码版本和提交一致。单独推送标签不会发版。
5. 安装包、SHA-256 和版本清单写入 `dist/`。工作流上传安装包并从公开地址取回校验。
6. 部署 Worker，发布 GitHub Release，写入对应的 R2 通道清单，核对公开下载后同步 GitHub 与 CNB 更新源。确认同一次运行中镜像任务也通过。

检查失败、上传失败或公开下载校验失败时不切换通道。同版本重复运行只接受相同安装包内容。发布全局串行执行，旧版本不能覆盖更新通道里的较新版本。

安装包上传并校验、分发服务部署均已完成，但 GitHub 发布或通道切换失败时，可手动运行 `release`，填写原 `uploaded_run` 和 `uploaded_sha256` 续接。流程会核对原检查结果、构建提交、版本标签、清单与公开下载字节，只复用原包，不重新构建或覆盖不同内容；不满足这些条件时拒绝续接。

### 明确授权的同版热修复

只有用户明确要求覆盖已发布包体时，使用 `replace-release` 工作流；普通 `release` 仍禁止不同内容覆盖同版本。提供精确的产品源码提交 `source_commit`、当前正式包的 SHA-256 和本次修复说明 `note`，工作流在单一检出目录构建该提交，只从工具提交加载覆盖脚本，不混入本机未提交的功能开发。

覆盖前核对原包、校验文件、归档清单、GitHub 资产和存储容量，仅暂停目标版本的下载。同步替换 R2 与 GitHub 资产、正式清单并验证公开下载的新 SHA-256 后，以原引用校验更新版本标签到产品修复提交；失败恢复原资产、清单和标签，恢复不完整时保持下载暂停并报告。GitHub Actions 使用自身令牌更新标签，避免再次触发普通发布。

同版热修复不改变版本比较结果：已安装该版本的客户端不会因包体变化再次提示版本升级，需要重新安装；旧版客户端检查更新会取得替换后的安装包与校验值。

GitHub Actions 需要配置 `R2_ACCESS_KEY_ID`、`R2_SECRET_ACCESS_KEY`、`CLOUDFLARE_API_TOKEN`、`GA_MEASUREMENT_ID`、`GA_API_SECRET` 和 `CNB_RELEASE_TOKEN`。CNB 凭据仅用于目标镜像仓库的代码、标签和发布写入。凭据不进入源码、安装包或发布清单。

配置迁移只传输使用目标仓库公钥加密的密文，不把明文写入本地文件或日志。部署入口保留远端运行变量与现有 secrets，临时配置、Wrangler bundle、缓存与日志统一写入 `target/.tmp/cloudflare-deploy/`，结束时通过工程清理入口移除。可用 `node scripts/deploy-cloudflare.mjs --dry-run` 只校验和打包 Worker，不进行线上部署。

## 独立适配插件

四个桥仓按 `scripts/bridges.lock.json` 锁定。BetterGI、三月七、绝区零一条龙和 MaaEnd 插件均随 Pudding 0.4.0 安装，也可独立更新。桥仓维护自己的版本与更新地址。`.pudding-plugin/manifest.json` 的 `versionUrl` 指向 CNB 主分支 `.github/updates/plugins/<ID>.json`。桥仓的 `version.json` 继续服务旧版插件，`releaseUrl` 指向对应 CNB 标签，`downloadUrl` 指向插件 ZIP。

1. 在对应桥仓同步修改清单和 `version.json`，更新版本、下载地址、适配资料与简短说明。外置提供程序的 Cargo 版本和锁文件同时更新。推送后运行 `pnpm run bridges:lock`，审阅主仓固定提交。
2. 本地执行 `pnpm run bridges:build` 和 `scripts/package-adapters.ps1 -Action Build -IncludeBundled`，再用 `-Action Check` 核对 `dist/plugins/<ID>/` 下的文件与 SHA-256。省略 `-IncludeBundled` 会跳过随主程序安装的插件。本机目录标记 `published:false`。
3. 主仓推送通过检查后，在 `main` 手动启动 `release-bridges`，选择单个 ID 或 `all`。Windows 从锁定提交构建，插件包只收录交付清单中的文件。发布作业在 CNB 主仓创建 `<ID>-v<插件版本>` 标签，标签指向记录桥版本的主仓提交，发布索引另存桥仓完整提交。
4. 每个标签分别提供插件 ZIP、原始上游源码 tar.gz、各自的 SHA-256 文件和 `version.json`。插件包不包含第三方程序、第三方源码或用户数据。全部插件 ZIP、校验文件和版本清单匿名回读核对后，一次提交所选插件索引，再同步 CNB 并回读。源码附件随后单独同步并复核，镜像未就绪时客户端按清单回退到上游固定提交。既有标签和附件不覆盖，后续更新使用新插件版本。上传中断可重跑失败作业。若分发脚本已修订，在原构建产物保留期内填写 `package_run` 续接原运行 ID。工作流要求同一主仓、同一手动工作流、原构建成功、原提交仍在主分支历史中且桥锁定清单不变。
5. 插件分发不发布 Windows 主程序，不切换 `stable` 或 `test`，不设置主程序 Latest。插件详情中的「检查更新」读取所选插件的版本清单。「查看新版」打开 CNB 发布页。独立插件先停用，再导入新版目录。随包的 BetterGI 使用发布页说明更新。

## 代码签名政策

Pudding 正在准备申请 [SignPath Foundation](https://signpath.org/) 的开源项目签名计划。Pudding 0.4.0 的 Windows 安装包未签名。计划获批并启用后，[SignPath.io](https://signpath.io/) 将免费提供代码签名服务，SignPath Foundation 将提供证书。

- 签名范围仅包括 GitHub 托管运行器从本仓库公开源码构建的 Pudding Windows 主程序和安装器。
- [项目维护者](https://github.com/orgs/Pudding-Player/people)负责源码提交和外部贡献审核。[组织所有者](https://github.com/orgs/Pudding-Player/people?query=role%3Aowner)逐次批准正式签名请求。参与签名的账户须启用双因素认证。
- 签名和时间戳验证通过后，再从最终安装包生成 SHA-256 校验文件和发布清单。

各版本安装包见 [GitHub 发布页](https://github.com/Pudding-Player/Pudding/releases)。客户端的数据使用与统计开关见[隐私政策](privacy.md)。

## Windows 自签名

本机首次执行 `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/sign-windows.ps1 -Action Initialize`，创建 RSA 3072 / SHA-256 代码签名证书。证书固定保存在当前用户 Windows 证书库 `Cert:\CurrentUser\My`，私钥不可导出，不写入仓库、安装载荷或发布清单。重复执行复用原证书；公开证书导出到 `target/release/Pudding.cer`，仅含公钥。不要删除或重建证书来处理普通构建失败。

之后 `npm run dist` 自动复用名为 `Pudding Code Signing` 的证书：先签名暂存的主程序及桥 EXE/DLL，再压缩进安装载荷；最后签名安装器，再计算 SHA-256、体积与本地未发布清单。签名采用 DigiCert RFC 3161 时间戳，网络失败、证书失效、签名缺失或摘要不匹配均中止组包。构建缓存中的主程序与桥保持原样。`-Action Verify -Path <target 内的 EXE/DLL>` 可复核文件签名与当前签名身份。

本机回归入口：`powershell -NoProfile -ExecutionPolicy Bypass -File scripts/sign-windows.test.ps1`。它使用已构建的桥 EXE 验证签名、时间戳、篡改拒绝、无签名拒绝、指定证书失败和源码范围拒绝；临时文件只放在 `target/.tmp/windows-signing/` 并在结束时清理，不创建证书或安装可信根。

可以通过 `PUDDING_SIGN_CERT_SHA1` 指定当前用户证书库中的其他代码签名证书；变量中的 SHA-1 只是证书指纹，文件摘要仍是 SHA-256。指定了无效证书时禁止回退为无签名包。未配置签名证书的机器（包括目前的 CI）会明确打印无签名构建提示。CI 需要单独配置可用于该 runner 的固定签名身份；本机不可导出私钥不会自动上传，也不在 CI 每轮生成新身份。

自签名不等于受 Windows 公共信任：本流程不自动安装可信根、不修改目标机器的信任设置。未单独信任公钥的电脑上可能显示未知发布者／信任警告；签名脚本只放行 Windows 校验的成功结果或自签名证书的“不受信任根”错误 `0x800B0109`，其余错误全部拒绝。后者只能说明签名完整性通过，不能宣称系统已信任。PowerShell 可能把该信任错误显示为 `NotTrusted` 或 `UnknownError`，不能只凭这个概括状态判断签名。需要目标电脑信任时，先通过独立渠道核对证书指纹，再由使用者决定是否导入。自签名本身也不建立 SmartScreen 信誉。参见 [Microsoft SignTool 文档](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool) 与 [证书信任说明](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_signing)。

本地重签会改变安装包哈希，必须连同校验文件与未发布清单一起重新生成；不能直接覆盖线上同版本资产，线上替换仍遵守前述同版热修复流程。

## 客户端行为

安装器使用 Slint 原生界面，启动时请求管理员权限并居中显示。缺少 WebView2 或版本低于要求时，调用微软 Evergreen 安装程序进行整机安装或升级，完成后重新检测；下载失败页提供官方下载链接与重试。安装器本身不依赖 WebView2。

默认安装目录为固定 D 盘上的 `D:\Pudding`；没有固定 D 盘时使用 `%LOCALAPPDATA%\Programs\Pudding`。安装器自动读取旧名 `Sleepy Doll`、`Sleepy-Doll` 的卸载登记，并检查默认位置与安装目标旁的旧安装；标准旧目录替换为同一父目录下的 `Pudding`，自定义安装位置原地接管，不追加一层子目录。

迁移由安装器完成，无需先启动旧版或手动导出。旧版主进程正常退出后，安装器复制并逐文件校验旧目录中的配置、数据库及 WAL/SHM、会话、附件、收藏、用户技能与扩展；漫游目录及旧桥 `bridge/user` 数据也纳入迁移。旧用户目录 `.sleepy-doll` 改为 `data`，数据库、运行锁、附件目录和扩展清单目录切换为 Pudding 命名。JSON 中位于迁移范围内的绝对路径和旧相对目录引用同步更新，外部工具与自定义外部数据路径保留。Windows 定时任务仅在原 XML 摘要与数据库登记相符时迁往新任务目录，并更新程序、配置入口及登记摘要。

新程序、数据及外壳集成完成后，旧快捷方式和卸载登记由 Pudding 接管，安装器退出后自动删除已迁移的旧安装及旧漫游目录。源目录保留到新安装就绪；链接路径、正在写入的数据、新旧同名文件内容冲突或被外部改过的系统任务会中止迁移，不能以覆盖新数据或删除旧数据解决。失败时保留旧数据，并显示具体路径；清理遇到占用会自动重试，超时显示残留位置。直接运行未安装的 Pudding 仍沿用首次启动的只读兼容导入，不会替用户删除旧安装。

桌面程序启动后后台检查更新，手动检查位于设置页「关于」标签（UI 入口：`web/src/pages/settings/AboutPage.tsx` + `web/src/app/ReleaseSettings.tsx`）。只接受 HTTPS 固定下载域名、正确版本路径和 SHA-256；当前 Pudding 与历史 Sleepy-Doll 文件名均须与清单版本逐项匹配。下载安装包位于用户目录的 `data/updates/`；安装前再次校验。

设置页提供正式版和测试版渠道选择；渠道、下载线路和静默更新偏好由宿主保存。新安装默认使用构建自身的通道，已有用户保存的通道选择保留。切换渠道会丢弃先前渠道的待更新选择，避免安装到错误渠道；仅提供比当前版本更高的更新，不自动降级。正式通道只读取 stable 清单，测试通道只读取 test 清单，两者不静默互换。官网的主下载选择稳定版，测试版使用独立入口，稳定版缺失时不会悄悄改下载测试包。更新区不显示更新记录或状态图标。

安装更新要求当前程序位于注册安装目录，且没有正在执行的任务。安装器等待原进程退出，再调用原位置更新逻辑并重新启动。未登记的便携目录通过安装器更新。配置、会话和原有快捷方式保留。

安装包按插件 ID 比较随包与已装清单中的 `version`。已装版本较低时自动升级，同版或更高版本保留。缺少的随包插件直接安装。

同版本仍按原位置更新处理。卸载删除程序及安装目录中的用户数据，同时清理旧版 `bridge/user/` 和漫游回退目录，不提供保留数据选项。

安装缓存位于安装器所在目录的 `.cache/setup/`。验证工具的临时目录必须指向项目 `target/` 下的任务目录。

## 基础统计与数据边界

新安装可在安装器取消勾选「发送匿名使用统计」。首次生成偏好时，客户端采用安装选项，已有偏好和静默更新继续沿用用户保存的选择。设置页可随时更改。事件范围与接收方见[隐私政策](privacy.md)。

客户端通过官方 gtag.js 直连独立的 Google Analytics 数据流，不持有 GA 服务端密钥；关闭后重启不会加载统计脚本。事件队列有上限和过期时间，离线或加载失败不影响产品功能。官网与 Worker 使用各自的同意和事件校验流程；服务端密钥只放在部署环境。

客户端、官网和旧版兼容事件须分别分析。启动次数不等于活跃用户，下载点击不等于完成下载，下载校验通过不等于安装完成。测试运行也可能产生事件，不能当作真实用户增长。部署使用的数据流、资源编号与控制台报表属于运营配置，不作为仓库中的现状快照维护。

## 验收

GitHub 构建、公开下载哈希、软件更新状态和 GA4 实际事件分别核验。国内连通性需要关闭代理后实测；成功的单条线路不能代表所有地区和运营商。安装更新应在隔离 Windows 环境验证原位置安装、重启及配置、数据库、桥令牌的保留。曾经固定验证 0.0.0 → 0.0.1 的一次性工作流已移除；当前仓库没有自动执行最新版桌面更新全流程的 CI 任务，不能用历史结果代替本次版本验收。

官网 main 提交由 Vercel 自动构建。分发服务单独通过手动运行 `deploy-service` 部署，修改官网或 API 无需重新发布安装包。正式域名使用 Vercel 提供的 DNS-only CNAME，API 和下载分别使用一级子域名，避免多级通配证书问题。

## 下载费用保护

安装包下载由 Workers Free 的 `sleepy-doll-distribution` 读取私有 R2 桶，下载域名和版本路径不变。桶的 R2 自定义公共域名和 r2.dev 均关闭；下载域名作为 Worker Custom Domain 使用。

- 保持 Workers Free。本部署按每日 100,000 次动态请求预算设计；平台实际额度与计费以账号和当前服务条款为准，不能把本文当作实时额度证明。
- 每个下载 GET/HEAD 最多执行一次 R2 get/head，不列目录、不重试；命中缓存则不读取 R2。更新清单每次请求也只读取一次。
- 下载仅接受规范版本路径和 GET/HEAD，不接受查询参数或多段 Range。每 IP 每分钟 120 次下载请求的绑定限流是辅助保护，计数按 Cloudflare 本地执行位置维护，不是精确全球计费限额。
- 在以上条件下，跨 UTC 日边界的 31 天窗口最多覆盖 32 个每日额度，公网 Worker 请求最多对应约 320 万次 R2 读取，低于 Standard 每月 1,000 万次 Class B 免费额度。CI、管理工具及其他桶的操作另计。
- Actions 发布前完整分页核对桶容量、存储类别和预计新增容量。超过 8,000,000,000 字节或存在非 STANDARD 对象即停止发布，不删除已有文件，不改变发布通道。上传明确使用 STANDARD。
- 如需手动暂停，在 Worker 的 Secrets 中设置 `DOWNLOADS_DISABLED=true`；仅暂停下载，GA 与更新检查仍由原接口提供。删除该 Secret 或设置 false 后恢复。

可在 Workers 的 Metrics 查看请求和错误，在 R2 统计页查看读取操作与存储。预算邮件有延迟，不参与请求放行决策。免费请求额度耗尽或受到攻击时，下载和更新检查可能暂时不可用，官网仍提供 GitHub Releases 备用下载。

保护范围是本发布链路的公网读取与受控 CI 上传；不保证整个账号零账单。升级 Workers Paid、启用付费产品、上传到其他桶或泄露管理凭据会改变这个边界。

下载域名另有免费 WAF 自定义规则 `Pudding - canonical download requests`：在 Worker 前阻断查询参数、GET/HEAD 以外的方法和非 `/releases/` 路径，减少明显异常请求消耗 Worker 免费额度。该规则由部署方在控制台管理：限定下载主机、GET/HEAD、空查询串及 `/releases/` 路径。规则 ID、启用状态和当前 token 权限应在部署现场核对，不在源码中维护控制台快照。规则不使用验证码，避免阻断软件内下载。
