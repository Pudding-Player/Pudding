# 软件连接与源码查阅

BetterGI 随安装包提供。三月七、绝区零一条龙和 MaaEnd 从各自的独立插件目录导入。三者使用 Pudding 自有桥连接软件本体，连接步骤见各包 README。

## 用户入口

打开「工具与扩展 → 插件」，选择具体软件。点击「下载源码」后核对仓库、版本、提交和下载大小，确认才开始下载。可以在详情里查看进度、取消或重试。插件没有提供源码时隐藏这个区域。没有安装源代码也可以使用插件。

用户停用插件时仍可下载源码，启用后 AI 才能查阅。独立桥离线时可继续查阅已下载的文件。源码保存在本机，读取的片段会发送给当前模型。软件连接、插件加载、源码下载是不同状态。

## 插件提供官方源码

在插件清单顶层添加可选的 `officialSource`。由插件作者核对正式发布使用的分支、标签和提交，填写 GitHub 仓库名 `repository`、40 位小写提交号 `revision`、显示版本 `version`、日期 `publishedAt`（YYYY-MM-DD），以及该提交在 `https://codeload.github.com/<owner>/<repo>/tar.gz/<revision>` 上实际返回的 `bytes` 和 `sha256`。源码提交随插件清单维护，客户端不追随可移动的分支头。归档字节变化时需由维护者重新检查并更新摘要。

客户端仅在用户确认后下载，核对长度和 SHA-256，剥离仓库顶层目录，忽略链接、二进制文件及超过 8 MB 的单文件。UTF-8 文本按摘要存入 `user/data/software-support/sources/`。不运行仓库中的代码，不附带软件本体或开发机检出。Agent 通过 `software_source.list`、`software_source.search` 和 `software_source.read` 获取目录、带行号的匹配及相对路径对应的文本。调用软件要按插件实际契约和当前状态核实。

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
