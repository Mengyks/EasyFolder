# EasyFolder

Windows 11 桌面上的「简易文件夹」：桌面上一个**真实文件夹**（内含隐藏 `.easyfolder\meta.json` 与指向原目标的 `.lnk` / `.url` 快捷方式），未启动软件时就是普通文件夹；启动 EasyFolder 后，应用在其真实桌面图标位置绘制桌面图标级覆盖图标并接管点击 / 拖动 / 右键；单击打开一个轻量小窗口查看和启动内容，双击项目启动，点窗口外部或按 Esc 立即收起。不移动原文件，不嵌套、不最小化、不进任务栏和 Alt+Tab。

> 当前进度：**M0–M4 已交付**（基线交接见 [docs/handoff-M4.md](./docs/handoff-M4.md)）。**2026-12-23 定位重构**：阶段 0（预研/契约 v0.2）、阶段 1（真实文件夹数据层 + 弹窗前端适配）、阶段 2（桌面图标融合）与**阶段 3 真机验收（核心链路）已完成**（详见 [docs/handoff-folder-repositioning.md](./docs/handoff-folder-repositioning.md)、[docs/handoff-repositioning-phase2.md](./docs/handoff-repositioning-phase2.md)、[docs/qa-phase3-device-report.md](./docs/qa-phase3-device-report.md)、[docs/decisions.md](./docs/decisions.md) §14–§21；`cargo test` 165 passed，`pnpm typecheck/build`、`pnpm tauri build` 通过）。真机验收发现并修复 4 处问题（标签 DPI、`ShowSuperHidden` 降级命中区、自动排列降级、隐藏项冲突 re-home）；阶段 3 遗留的拖动流畅度/残影问题已修复（独立 ghost 窗口、图块精灵缓存、释放光标落点、异步 STA 写回 + 即时落点预览、反隐藏闪影消除；见 [docs/qa-drag-smoothness-report.md](./docs/qa-drag-smoothness-report.md)、[docs/decisions.md](./docs/decisions.md) §20）。**新增**：全局设置窗口（主题：跟随系统 / 浅色 / 深色 / 景深 / 透明；弹窗圆角 / 直角；文件夹内图标大小 32–72 px；专属文件夹图标开关；开机自启；恢复默认外观）与 EasyFolder 专属文件夹图标（由根目录 `FolderIco.jpg` 转换的透明多尺寸 ICO，应用到所有 EasyFolder 真实文件夹；见 [docs/decisions.md](./docs/decisions.md) §21）；弹窗条目支持**拖出弹窗移到桌面**与**复制快捷方式到桌面**（右键菜单或 Ctrl+拖出，见 [docs/decisions.md](./docs/decisions.md) §22）；重启后位置重排与复制快捷方式偶发默认图标问题已修复（见 [docs/decisions.md](./docs/decisions.md) §23）。当前版本：**v0.1.0**。剩余收尾项：干净 Win11 虚拟机安装/卸载冒烟、动态壁纸共存 C1–C14、多显示器/混合 DPI 等（见 `docs/qa-phase3-device-report.md` §4、`docs/qa-drag-smoothness-report.md` §3、`docs/decisions.md` §21.4）；M5（1.1 应用选择器）延后。

## 构建与运行

要求：Windows 11 24H2（x64）、Rust stable（MSVC 工具链）、Node.js 20+ 与 pnpm、WebView2 Runtime。

```powershell
pnpm install
pnpm typecheck
pnpm build
pnpm tauri build   # 产物：src-tauri/target/release/bundle/nsis/EasyFolder_0.1.0_x64-setup.exe
```

- 开发运行：`pnpm tauri dev`
- 隔离夹具模式（不触碰真实桌面）：`pnpm tauri dev -- --fixtures --debug`
- 单元测试：`cd src-tauri && cargo test`
- 若设置了 `CARGO_TARGET_DIR`，产物会生成在对应 target 目录下。

## 从哪里开始

- **总览与模块分工**：[docs/README.md](./docs/README.md)
- **定位重构交接（权威决策）**：[docs/handoff-folder-repositioning.md](./docs/handoff-folder-repositioning.md)
- **定位重构阶段 0 + 阶段 1 交接报告**：[docs/handoff-repositioning-phase1.md](./docs/handoff-repositioning-phase1.md)
- **定位重构阶段 2 交接报告（桌面图标融合）**：[docs/handoff-repositioning-phase2.md](./docs/handoff-repositioning-phase2.md)
- **阶段 3 真机验收报告**：[docs/qa-phase3-device-report.md](./docs/qa-phase3-device-report.md)
- **拖动流畅度与残影修复报告**：[docs/qa-drag-smoothness-report.md](./docs/qa-drag-smoothness-report.md)
- **修复记录：重启后位置重排 & 复制快捷方式图标丢失**：[docs/handoff-restart-reorder-and-copy-icon.md](./docs/handoff-restart-reorder-and-copy-icon.md)（修复实施见 [docs/decisions.md](./docs/decisions.md) §23）
- **定位重构预研结论（S-B1–S-B6）**：[docs/spikes/S-B1-B6.md](./docs/spikes/S-B1-B6.md)
- **实施记录与阶段 0 定稿**：[docs/decisions.md](./docs/decisions.md)（M0–M4 记录 §1–§13，预研 §14，阶段 0 §15，阶段 1 §16，阶段 2 §17，阶段 3 准备 §18，真机验收与修复 §19，拖动流畅度与残影修复 §20）
- **M4 完成节点交接报告**：[docs/handoff-M4.md](./docs/handoff-M4.md)
- **M3 完成节点交接报告**：[docs/handoff-M3.md](./docs/handoff-M3.md)
- **S5 快捷方式缓存预研结论**：[docs/spikes/S5.md](./docs/spikes/S5.md)（快捷方式语义仍有效，存储改为真实文件夹内快捷方式）
- **S2/S3 原生覆盖层与 Z 序预研结论**：[docs/spikes/S2-S3.md](./docs/spikes/S2-S3.md)

模块开发文档：

| 模块 | 文档 |
|---|---|
| M0 基础骨架与配置 | [docs/03-foundation-config.md](./docs/03-foundation-config.md) |
| Core 真实文件夹与快捷方式 | [docs/04-reference-launch-core.md](./docs/04-reference-launch-core.md) |
| Desktop 原生桌面覆盖层（路线 B） | [docs/05-desktop-tile-layer.md](./docs/05-desktop-tile-layer.md) |
| M3 弹窗 | [docs/06-popup-window.md](./docs/06-popup-window.md) |
| M4 托盘 / 重命名 / 提示 / 选择器 | [docs/07-tray-dialogs-toast.md](./docs/07-tray-dialogs-toast.md) |
| M5 应用选择器（1.1） | [docs/08-app-picker-v1.1.md](./docs/08-app-picker-v1.1.md) |
| 测试、验收与发布 | [docs/09-qa-release.md](./docs/09-qa-release.md) |

## 已冻结的关键结论（定位重构后 v0.2）

- 仅支持 **Windows 11 24H2（build 26100）及以上**，x64；不做 Windows 10 / 23H2 兼容。
- 技术栈：**Tauri 2 + Rust**（原生桌面覆盖层、core、窗口管理）+ **Vue 3 + TypeScript + Vite + Pinia**（弹窗、重命名框、提示条、1.1 应用选择器）。
- 真实文件夹模型：桌面顶层带有效 `.easyfolder\meta.json` 的文件夹是 EasyFolder；`folderId` = 元数据 `id`，内容由真实目录决定；`config.json`（version 2）只保存应用设置。
- 方式 A（快捷方式）：添加文件/文件夹应用时在真实文件夹内生成或复制 `.lnk` / `.url` 指向原目标；原文件不移动、不删除；软件未运行时像普通文件夹一样使用。
- 路线 B（覆盖层）：运行期在真实桌面图标位置绘制同位置/同尺寸/同标签的桌面图标级外观 + EasyFolder 徽标；临时隐藏 EasyFolder 自身真实图标（`HIDDEN|SYSTEM` + 视图重过滤），退出/崩溃恢复；不使用预览磁贴。
- 拖动：桌面图标级拖动，松手吸附资源管理器真实网格（选最近空闲格）、写回真实图标位置并持久化；`ShowSuperHidden=1` / 自动排列 / 排序时按降级策略处理。
- 弹窗：单例复用、默认 400×340 DIP、可缩放、无最小化、不进任务栏/Alt+Tab、点击外部关闭（拖入时延迟宽限）；尺寸写入 `meta.json.popup`；内容为真实文件夹条目。
- 删除：真实文件夹整体移入回收站；无应用内撤销 Toast；不提供应用内撤销体系。
- 桌面右键「新建」/ 个性化暂不做；创建入口保留首次启动默认文件夹 + 托盘「新建简易文件夹」。
- 开始菜单 + 商店应用选择器放在 **v1.1**；v1.0 数据模型保留 `shellApp` 类型。

## 给各工作区

1. 先读 `docs/README.md` 第 4 节认领模块，再读 01、02 与自己的模块文档（v0.2 已按定位重构更新）。
2. `01` / `02` 为权威契约：产品行为以 01 为准，类型 / JSON / IPC / 窗口名 / 错误码以 02 为准；改变契约先在 02 提出并同步共享类型。
3. 高风险预研项 S-B1–S-B6 已通过（见 `docs/spikes/S-B1-B6.md`）；阶段 0–2 已完成，接下来是阶段 3 真实桌面 QA 与发布收尾；与用户的动态壁纸软件共存验收（09 第 4 节）是发布门禁。
4. 阶段 2 的真实图标隐藏/恢复/拖动回写逻辑已实现并通过自动化测试与 `--fixtures` 冒烟，但在真实桌面上的交互验收（含旧配置迁移）留待阶段 3 在确认后执行。
