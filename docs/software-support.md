# 软件连接与源码查阅

BetterGI 随安装包提供。三月七、绝区零一条龙和 MaaEnd 从各自的独立插件目录导入。三者使用 Pudding 自有桥连接软件本体，连接步骤见各包 README。

## 用户入口

Pudding 统一管理侧栏底部的连接插槽。每个已连接的软件插件占一个图标位，断开或停用时移出。点图标会定位到「设置 → 连接」中对应的软件。加号用于查看待连接的软件，全部已连接或还没有启用软件插件时进入插件管理。

「设置 → 连接」按软件从上到下展示。每个软件都有自己的标题和连接状态卡片。连接后，卡片会显示插件返回的软件版本。「配置恢复」和「插件功能」仅出现在提供相应操作的软件下方。

在「工具与扩展 → 插件」中选择软件，点「软件连接」一行右侧的「连接设置」。也可以在「设置 → 连接」中点对应软件卡片里的「连接设置」。两个入口读写同一份本机偏好。插件停用、未连接、正在重连或正在下载源码时都能修改和保存。保存不会启用插件、启动软件、发起连接或下载源码。

四个插件使用同一套设置，偏好按插件分别保存。三月七、绝区零一条龙和 MaaEnd 的独立 HTTP 模式默认在启用后随 Pudding 尝试接入。关闭自动连接后，下次启动 Pudding 会等待手动连接。这三个插件当前需要手动启动和退出软件。启动、后台启动和退出偏好可以提前保存，插件提供相应操作后才能执行。

- **自动连接**决定打开 Pudding 时是否发起连接。关闭后仍可手动连接。
- **软件未运行时启动**适用于手动连接和启动时自动连接。支持后台启动的插件可单独设置是否显示新窗口，已有窗口不受影响。
- **后台启动**开启后，BetterGI 插件只在本次启动时将主窗口收至托盘。双击 BetterGI 托盘图标可以重新打开窗口。连接已经运行的 BetterGI 时不会收起它。
- **自动重连**只在软件重新可用时尝试恢复连接，不负责启动软件。插件明确报告用户已断开时不发起重连。
- **关闭由 Pudding 启动的软件**只作用于本轮由 Pudding 打开的软件。

打开「工具与扩展 → 插件」，选择具体软件。点击「下载源码」后核对仓库、版本、提交和下载大小，确认才开始下载。可以在详情里查看进度、取消或重试。插件没有提供源码时隐藏这个区域。没有安装源代码也可以使用插件。

软件名、简介和图标由插件提供。[清单的可选字段 icon](extensions.md#插件图标) 指向本地图片。图标可以在停用或离线时显示，不需要下载源码。

下载前后都可在软件详情里关闭「允许 AI 查阅」。开关针对当前软件，重启和更新插件后保持不变，关闭后源码文件仍在本机。点击源码旁的删除图标并确认，可移除这一份缓存。删除不会移除软件或插件，也不会抹去已有对话中的片段。其他已下载版本可从「其他版本」逐份删除。

用户停用插件时仍可下载源码，启用后 AI 才能查阅。独立桥离线时可继续查阅已下载的文件。源码保存在本机，读取的片段会发送给当前模型。软件连接、插件加载、源码下载是不同状态。

## 连接三月七小助手

三月七小助手使用图形界面桥。打开软件后，Pudding 需要通过桥服务完成握手并读取当前实例的状态，才会显示已连接。桥服务不可用时保留未连接状态，不会切换到命令行模式。任务目录只能说明软件登记了哪些任务。判断能否配置某项任务，还需要核对任务详情和对应的可写设置。

## 一条龙与 MaaEnd 本机直连

Pudding 可以直接启动插件随附的本机提供者，通过标准输入输出交换 MCP 消息。每个提供者都向实际运行的软件查询状态。软件关闭或服务不可用时，连接卡片会显示未连接，本机设置仍可保存。

| 插件 | 如何接入 | 可用功能 |
| --- | --- | --- |
| 绝区零一条龙 | 在一条龙的开发工具中启动本机后端服务，端口 23001 | 只读查询服务就绪状态、应用和操作目录 |
| MaaEnd | 在 MaaEnd 中开启本机 Web 服务，端口 12701，点击连接时由插件注入原生本体桥 | 查询任务目录和实例，按原桥契约管理配置、队列和任务；经宿主内注入桥调用已加载的 MaaFramework 系列 C API 与已映射的桌面命令。连接软件不自动启动或重启任务 |

MaaEnd 的 `api.search` 支持 `group=settings` 检索任务、全局、应用与实例设置；`appSettings` 和 `instanceSettings` 可分别查应用与实例字段。字段写入按读取修订保存并回读，实例身份及任务条目使用各自专用入口。资源加载、截图、截图订阅与空闲实例手动点击经插件映射到正式本机服务。`group=runtime` 同时列出桌面命令和注入桥的 MaaFramework C API 目录（`maafw.*`）：桥由插件在连接时注入正在运行的宿主进程，只暴露宿主当前已加载动态库中可 JSON 调用的登记导出，句柄和事件仅在当前连接内有效；未映射的 `metadataOnly` 桌面命令和需要进程内回调代码的函数仍只供查阅。

这两个插件的本机直连和独立 HTTP 版共用插件 ID，按需选择其一。需要在本机组装时，先按各桥仓 `plugins/<ID>/direct/README.md` 编译，再在主仓运行相应的组装命令。

```powershell
pnpm exec node scripts/package-direct-plugin.mjs zzz
pnpm exec node scripts/package-direct-plugin.mjs maaend
```

从「工具与扩展 → 插件」导入 `target/.tmp/software-connections/packages/<ID>`，启用后在「设置 → 连接」查看实际状态。已安装同 ID 的用户插件时先停用，再导入。导入完成后可清理组装目录。

## 由插件管理源码版本和线路

插件清单顶层的可选字段 `officialSource` 绑定一个不可变的源码归档。插件作者选择与软件正式包相符的源码提交。需要跟踪开发分支时，发布插件前将分支解析到具体提交。升级、回退插件都会重新按该版本的清单选择源码，已下载的相同摘要可以复用。

| 字段 | 用途 |
| --- | --- |
| `repository` | 给用户看的仓库名称，下载器不会拿它拼地址 |
| `version`、`revision`、`publishedAt` | 源码显示版本、40 位小写提交号、日期 YYYY-MM-DD |
| `bytes`、`sha256` | 一份 tar.gz 归档的准确字节数和小写摘要 |
| `urls` | 按优先级排列的 1 至 6 个 HTTPS 地址。可单独使用 CNB 或自有分发站，也可配置多个镜像 |

四个插件把 CNB 版本附件列为首选，固定提交的上游归档作为备用。首选位置采用 `pudding-player/Pudding` 仓的独立标签 `<插件 ID>-v<插件版本>` 和附件 `<插件 ID>-<插件版本>-source.tar.gz`。插件版本来自各自清单，与 Pudding 安装包版本无关。附件发布前首选地址可能返回 404，此时客户端自动尝试下一条线路。不得使用分支最新归档或将不同提交塞到同一版本下。修改上游提交、归档字节或镜像声明后，由插件作者设置并发布新的插件版本。

### 准备分发附件

在 Pudding 根目录运行以下命令可按清单准备一份附件、校验文件和源码元数据，供人工触发的发布任务使用。

```powershell
pnpm exec node scripts/software-support-release.mjs plugin-source bridges/maaend/plugins/maaend target/.tmp/plugin-source/publish
```

上传要使用原始归档，重新压缩会改变摘要。发布方在目标渠道匿名回读并核对字节数与 SHA-256 后再宣告上线。准备命令本身不发布。插件包和主安装包都不携带第三方源码。

用户确认后，客户端按顺序尝试清单中的线路，每条线路都重新校验大小和 SHA-256。下载中断或内容不一致会切换下一条线路，取消则停止。归档包含一层根目录，客户端去掉这层目录，忽略链接、二进制文件及超过 8 MB 的单文件。UTF-8 文本按摘要存入 `user/data/software-support/sources/`。仓库文件只作为参考，客户端不执行其中的脚本。Agent 通过 `software_source.list`、`software_source.search` 和 `software_source.read` 获取目录、行号及相对路径对应的文本，实际操作仍按插件公开的契约和软件当前状态核实。

## 可选的签名目录

**连接包**由每座桥仓构建，包含桥、基础 Skill 和插件清单。当前安装包内置 BetterGI 连接包，之后可独立更新。桥和 Skill 共用一份发布清单与版本，客户端验证整个包后写入本地更新指针，校验失败时保留当前版本。重新启动 Pudding 时加载更新后的清单及 Skill。已注入宿主的旧桥需要按各适配器的生命周期释放，才会载入新二进制。

签名目录可按软件的构建身份提供精确匹配的源码。连接组件版本决定可用范围。已下载且构建匹配的签名附件优先，匹配失败时只取本插件固定的源码，并明确标记为版本参考。缺少签名目录时仍可使用插件提供的官方源码。

## CNB 发布骨架

```mermaid
flowchart LR
    A[上游发行] --> B[定时同步到各 CNB Fork]
    B --> C[发布仓核对构建身份]
    C --> D[导出源码与许可证]
    R[BetterGI 桥版本发布] --> S[打包桥与基础 Skill]
    D --> E[上传按摘要寻址的制品]
    S --> E
    E --> F[公开地址回读校验]
    F --> G[签名并发布目录]
    G --> H[客户端按软件与构建匹配]
```

维护仓保管软件来源清单并运行 `.cnb.yml`。CNB 定时任务同步白名单分支与标签到 Fork 的镜像引用，保留维护分支。可用 CNB Git Sync 执行同步。连接制品由各桥仓的已有构建入口产生，发布仓从指定版本和提交收取制品。源码制品由发布仓显式匹配和导出。上游脚本、构建配置和源码按数据处理，发布凭据只交给受控发布步骤。CNB 定时任务的令牌默认限制在当前仓库，跨仓需要同组织的配置或限定到相关仓库的凭据。[CNB 定时任务](https://docs.cnb.cool/zh/build/crontab.html) · [CNB Git Sync](https://docs.cnb.cool/zh/guide/migration-tools.html)

| 阶段 | 输入 | 成功输出 | 失败去向 |
| --- | --- | --- | --- |
| `sync` | 软件 ID、上游地址、Fork 地址、跟踪规则 | 同步后的精确提交和发行候选 | 记录来源及失败原因，现有发布目录继续服务 |
| `resolve` | 官方发行资源、源码映射、构建指纹规则 | 软件构建与源码提交的唯一映射及证据 | 标为待确认，跳过该构建 |
| `pack` | 固定源码提交或已验证的连接包构建 | 归档、字节数、SHA-256 和兼容清单 | 保留前一版已发布记录 |
| `upload` | 制品及摘要 | 从客户端实际下载地址回读校验成功 | 可重跑并复用相同摘要的制品 |
| `publish` | 可下载制品和上一份目录版本 | 按递增序号更新签名目录 | 出现并发提交时重读基线后合并重试 |

维护仓的 `.cnb.yml` 可使用以下同步入口。示例每天北京时间 05:30 和 17:30 检查上游。运行环境需要 Node 22、Git、现有源码检出和仅能写入指定 Fork 的凭据。按 CNB 的 Git HTTPS 凭据配置注入访问，仓库地址不含令牌。

```yaml
main:
  "crontab: 30 5,17 * * *":
    - name: sync-software-sources
      docker:
        image: node:22-bookworm
      stages:
        - name: sync-tracked-refs
          script: node scripts/software-support-release.mjs sync software.json
```

`software.json` 是数组。每项记录 `appId`、`directory`（已有检出根）、`upstream`、`fork`（CNB HTTPS Git 地址）、`branches`（逐个列出）和 `releaseTagPrefix`。脚本只写 Fork 的 `upstream/` 分支和标签。`--dry-run` 可核对来源和跟踪项，保留本地与远端引用。

维护者核对正式发行二进制的实际构建身份与源码提交后，用 `node scripts/software-support-release.mjs pack <release.json> <检出或组装根> <archive.tar.gz> <https-url> <entry.json>` 打包。`release.json` 带 `appId`、`kind`（`source` 或 `connection`）及下面示例中的相应版本字段，`artifact` 由脚本根据归档生成。维护者在同一个受控发布任务上传新制品，再用 `node scripts/software-support-release.mjs catalog <上一份签名目录.json> <新序号> <signed-output.json> <entry.json...>` 校验上一份目录、从实际下载地址回读并签名，成功后替换固定目录地址。首次目录以 `{"schemaVersion":1,"sequence":0,"apps":{}}` 为基线。私钥通过 `PUDDING_SUPPORT_SIGNING_KEY` 提供，客户端构建使用 `PUDDING_SUPPORT_CATALOG_URL` 和 `PUDDING_SUPPORT_PUBLIC_KEY`（Base64 编码的 32 字节 Ed25519 原始公钥）。

首版建议用 CNB Release 附件承载归档，签名目录通过发布仓的固定 HTTPS 地址读取。`git:release` 创建版本记录，附件步骤负责上传。上线前用客户端同等的读取权限验证目录和附件 URL，私有 Fork 可保持独立访问权限。若交付地址需要转发，沿用主程序现有分发服务的模式提供制品下载，CNB 保持维护和发布来源。[CNB Release 与附件](https://docs.cnb.cool/zh/build/internal-steps/git/release.html)、[现有分发](distribution.md)

目录结构示意，字段值均为占位。

```json
{
  "schemaVersion": 1,
  "sequence": 42,
  "channel": "stable",
  "apps": {
    "bgi": {
      "connections": [{
        "connectionVersion": "<bridge-and-skill-version>",
        "platform": "windows-x64",
        "puddingCompatibility": "<range>",
        "supportedBuilds": ["<build-id>"],
        "artifact": {"url": "<https-url>", "bytes": 0, "sha256": "<digest>"}
      }],
      "sources": [{
        "buildIdentity": "<build-id>",
        "displayVersion": "0.67.0",
        "sourceRevision": "<full-git-sha>",
        "publishedAt": "2026-11-09",
        "attachmentRevision": 1,
        "sourceFormat": 1,
        "compatibleConnections": "<range>",
        "artifact": {"url": "<https-url>", "bytes": 0, "sha256": "<digest>"}
      }]
    }
  }
}
```

目录签名由客户端内置可信公钥验证。更新使用已验证的最终目录序号。回滚时发布一个新序号并重新指向旧制品，从而保留防降级检查。客户端先校验签名、兼容性和摘要，再在同一数据卷安全解包，最后原子更新活动指针。

## 本机识别与源码读取

| 软件 | 构建识别方式 |
| --- | --- |
| BetterGI | 当前桥返回正在加载的宿主程序集 MVID（`mvid:<guid>`）和程序集版本，发布端通过官方发行二进制确认 MVID 与源码提交的对应关系。 |

签名目录以已连接实例的构建身份为准。版本号相同不代表二进制一致。只有签名目录中的构建身份匹配时，源码工具才返回 `buildMatched: true`。插件固定的上游快照返回 `buildMatched: false`，供查阅功能、参数与实现。源码中的命令和注释没有执行权限。
