<div align="center">

<img src="assets/brand/avatar.svg" width="88" alt="Pudding" />

# Pudding

用自然语言驱动游戏脚本工具的 Windows 桌面助手。

[![License: GPL v3](https://img.shields.io/badge/License-GPL%20v3-blue.svg)](LICENSE) ![Platform](https://img.shields.io/badge/Platform-Windows-0078D6.svg) ![Language](https://img.shields.io/badge/Rust%20%2B%20TypeScript-orange.svg)

[官网](https://pudding.restless-nh3.com) &emsp; [快速开始](#快速开始) &emsp; [文档](docs/README.md) &emsp; [贡献指南](.github/CONTRIBUTING.md)

</div>

## 快速开始

1. 从[官网](https://pudding.restless-nh3.com)下载安装包并安装；缺少 WebView2 时安装器会自动补装。
2. 首次使用须走完 AI 配置教程：通过示例了解服务商、接口、API Key、模型及保存位置，不发送请求、不保存模型配置。宿主只记录教程完成状态；以后可从“设置 → 模型 → 配置教程”重新查看，实际模型由用户另行配置。
3. 在「工具与扩展」启用所需插件，再从软件支持或「设置 → 连接」建立连接。
4. 使用说明见[官网指南](https://pudding.restless-nh3.com/docs/guide)。

## 它能做什么

用自然语言提出目标，Pudding 负责检索资料、配置任务、调用工具和核对结果；游戏操作由接入的脚本工具执行。

| 能力 | 说明 |
| --- | --- |
| 自然语言组织操作 | 在对话中描述目标，助手规划步骤、逐项执行并核对结果 |
| 接入工具 | 通过桥接入游戏脚本工具，支持五种模型协议、技能与插件；通用 Agent 运行时与适配层分离 |
| 快捷与定时任务 | 把常用流程保存为快捷任务，手动或按计划执行，无需再次调用模型 |
| 执行记录和操作审批 | 每次执行留有记录可回看，敏感操作先经确认再提交 |

## 适配的脚本工具

| 工具 | 游戏 | 桥源码 | 状态 |
| --- | --- | --- | --- |
| [BetterGI](https://github.com/babalae/better-genshin-impact) | 原神 | [Pudding-BGI-Bridge](https://github.com/Pudding-Player/Pudding-BGI-Bridge) | 随主程序提供，[CNB 0.1.5](https://cnb.cool/pudding-player/Pudding/-/releases/tag/bgi-v0.1.5) |
| [三月七小助手](https://github.com/moesnow/March7thAssistant) | 崩坏：星穹铁道 | [Pudding-March7th-Bridge](https://github.com/Pudding-Player/Pudding-March7th-Bridge) | 单独导入，[CNB 0.4.0](https://cnb.cool/pudding-player/Pudding/-/releases/tag/march7th-v0.4.0) |
| [ZZZ一条龙](https://github.com/OneDragon-Anything/ZenlessZoneZero-OneDragon) | 绝区零 | [Pudding-ZZZ-Bridge](https://github.com/Pudding-Player/Pudding-ZZZ-Bridge) | 单独导入，[CNB 0.6.0](https://cnb.cool/pudding-player/Pudding/-/releases/tag/zzz-v0.6.0) |
| [MaaEnd](https://github.com/MaaEnd/MaaEnd) | 明日方舟：终末地 | [Pudding-MAAEnd-Bridge](https://github.com/Pudding-Player/Pudding-MAAEnd-Bridge) | 单独导入，[CNB 0.4.0](https://cnb.cool/pudding-player/Pudding/-/releases/tag/maaend-v0.4.0) |

各工具由原项目维护。独立插件需要支持新版清单的 Pudding。下载 Windows x64 插件 ZIP，核对 SHA-256 后解压，在「工具与扩展 → 插件」导入包含 `.pudding-plugin` 的目录。BetterGI 随产品提供，独立更新按发布页说明操作。历史客户端 0.3.0 需要先升级主程序。

<details>
<summary><b>从源码构建</b></summary>

Windows 构建需要 Rust stable、Node.js 22.18+、.NET 8 SDK 和 Visual Studio 2022 C++ Build Tools；主程序运行需要 WebView2 Runtime。

```powershell
git clone --recurse-submodules https://github.com/Pudding-Player/Pudding.git
cd Pudding
pnpm run bridges:fetch
pnpm install --frozen-lockfile
pnpm run dist
```

完整构建在 `dist/` 生成当前版本安装包、SHA-256 校验文件和本地构建清单。`pnpm run desktop` 在 `target/dev/desktop/` 组装并启动开发程序，用户数据不进入交付目录。构建输出和开发数据见[开发文档](docs/development.md#输出与数据)，仓库拆分与完整构建流程见[仓库与构建链路](docs/repositories.md)。

</details>

## 文档

- [文档导航](docs/README.md) —— 配置与数据、运行内核、扩展开发、快捷任务、发布与更新
- [仓库与构建链路](docs/repositories.md) —— 桥仓锁定、本地开发环境与正式构建
- [BGI 桥说明](https://github.com/Pudding-Player/Pudding-BGI-Bridge/blob/main/bgi-bridge/README.md) &emsp; [宿主契约](docs/bgi/host-contracts.md) &emsp; [配置恢复](docs/bgi/config-recovery.md)
- [贡献指南](.github/CONTRIBUTING.md) &emsp; [安全说明](.github/SECURITY.md)

## Code signing policy

Pudding 正在准备申请 [SignPath Foundation](https://signpath.org/) 的开源项目签名计划。获批启用后，代码签名由 [SignPath.io](https://signpath.io/) 免费提供，证书由 SignPath Foundation 提供。

- 签名范围为从本仓库公开源码在 GitHub 托管运行器上构建的 Pudding Windows 主程序和安装器。
- [项目维护者](https://github.com/orgs/Pudding-Player/people)负责源码提交和外部贡献审核，[组织所有者](https://github.com/orgs/Pudding-Player/people?query=role%3Aowner)逐次批准正式签名请求。参与签名的账户须启用双因素认证。
- 签名和时间戳验证通过后，从最终安装包生成 SHA-256 和发布清单。现有发布的签名状态以下载的文件为准。 [下载 Windows 安装包](https://github.com/Pudding-Player/Pudding/releases/latest)
- 客户端的数据使用与统计开关见[隐私政策](docs/privacy.md)。

## 许可

本项目以 [GPL v3](LICENSE) 发布，Copyright © 2026 Pudding contributors。BetterGI 等宿主工具、第三方依赖与外部资源是独立项目，分别遵循其原许可与资源使用条件。

## 共享 UI

[Pudding UI](https://github.com/Pudding-Player/Pudding-UI) 独立维护组件源码。主仓在 packages/ui 固定子模块提交，构建时先编译 @pudding/ui，再打包主窗口与托盘。已有检出执行 git submodule update --init packages/ui 获取固定版本。独立预览和 [Moduloom 框架](https://github.com/Moduloom/moduloom) 接入说明见 UI 仓库。
