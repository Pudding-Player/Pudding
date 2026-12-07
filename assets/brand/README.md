# Pudding 品牌资产来源

当前品牌方向（2026-11-08 用户批准）：

- **软件图标**：`avatar.svg` 是各端 Pudding 头像的出图源。曲线按 1254×1254 的原图 `avatar.png` 分区取色，画面右侧穿过刘海的眉线已去掉。
- **应用内头像**：欢迎页、标题栏、账户区、设置和托盘面板共用 Pudding UI 的 `BrandIcon`。独立组件库使用从源图同步的 `packages/ui/src/brand/avatar.svg`。
- **Windows 托盘**：`pudding-tray.ico` 的 16、20 和 24px 分别绘制。更大尺寸直接从同一 SVG 按目标像素导出。桌面壳根据任务栏 DPI 选择图标尺寸。
- **字标**：插画风 Pudding 全名字标（源图 `video/output/pudding-brand/pudding-wordmark-illustrated.png`，2172×724，本地保留），用户 2026-11-09 确认采用；使用副本为 `packages/ui/src/brand/wordmark.png`（256px 高）。2026-11-06 的几何版 `wordmark.svg` 已停用。
- **配色**：奶油 `#FFF6E4 → #F2DFBC`，焦糖 `#FF8A2B → #F56C13` / `#D09B4D → #BD863E`，强调橙沿用 `#FF7A20`。

运行 `python scripts/brand-icons.py` 同步组件库头像、Android 启动图标、Slint 安装界面头像和 Windows 多尺寸 ICO。导出使用 Pillow 以及项目的 Playwright 和 Chrome。ICO 按可见轮廓等比例居中，保留约 1.6% 的安全边距。

头像与字标的完整评审记录（manifest.json、selected-concept.json、插画风字标草稿与大图）保存在本地 `video/output/pudding-brand/`，不入库。修改品牌方向时先更新该目录的批准记录，再同步本目录与使用副本。
