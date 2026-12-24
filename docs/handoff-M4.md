# EasyFolder 交接报告（M4 完成节点）

> 日期：2026-12-23 · 交付范围：M0 → M4 · 下一里程碑：M5（1.1 应用选择器）
> 权威契约：[02-architecture-and-contracts.md](./02-architecture-and-contracts.md) · 产品行为：[01-product-spec.md](./01-product-spec.md)
> M4 模块文档：[07-tray-dialogs-toast.md](./07-tray-dialogs-toast.md) · 前一节点：[handoff-M3.md](./handoff-M3.md) · 实施记录：[decisions.md](./decisions.md) §12

## 1. 当前交付状态

| 模块 | 状态 | 说明 |
|---|---|---|
| **M0** 基础骨架与配置 | ✅ 完成 | 同 M3 交接 |
| **M1** 引用与启动核心 | ✅ 完成 | 同上 |
| **M2** 原生桌面磁贴层 | ✅ 完成 | 同上；新增 `DesktopService::shutdown()`（退出时隐藏覆盖层） |
| **M3** 弹窗 | ✅ 完成 | 同上 |
| **M4** 托盘 / 重命名 / Toast / 原生选择器 | ✅ **本次完成** | 完整 6 项托盘菜单 + 左键切换；开机自启注册表同步；首次引导/恢复提示 Toast；ToastService 与删除撤销流程；重命名小窗 Rust 管理器 + Vue UI；原生文件/文件夹选择器 `pick_and_add` 与模态抑制；协调退出 |
| **M5** 应用选择器（1.1） | ⏳ 待开工 | 4 个 1.1 命令仍返回 `INTERNAL`，`app-picker` 窗口未创建，菜单入口已预留 |
| **M6** QA / 打包 / 共存验收 | ⏳ 待开始 | 可产出内嵌前端的 release 与未签名 NSIS 安装包 |

**最近一次验证（Windows 11 24H2 x64，单屏 200% 缩放）**

- `cd src-tauri && cargo test`：**136 passed / 0 failed**（新增 26 项 M4 纯逻辑/状态机测试）。
- `pnpm typecheck`、`pnpm build`、`pnpm tauri build`：通过；`dist` ≈ 122 kB JS + 16 kB CSS；NSIS `src-tauri/target/release/bundle/nsis/EasyFolder_0.1.0_x64-setup.exe`（约 2.34 MiB，未签名）。
- 运行时冒烟（`pnpm tauri build` 产物，真实桌面）：首次引导 Toast、`--autostart` 无提示、配置恢复 Toast、重命名小窗（定位/全选/失焦关闭/保存/重名错误）、删除文件夹 Toast + 撤销、原生选择器打开/取消/模态抑制/焦点回归均已验证；详见 `decisions.md` §12.3。

> 构建提醒：单独 `cargo build --release` 不带 Tauri CLI 时为 dev 模式（加载 `devUrl=http://127.0.0.1:1420`）；要得到内嵌前端的独立 release / 安装包必须运行 `pnpm tauri build`（自动启用 `tauri/custom-protocol`）。

## 2. M4 新增 / 修改文件

```text
src-tauri/src/
  tray.rs                 托盘 6 项菜单 + 左键切换 + 设置同步 + quit_app 协调退出
  autostart.rs            HKCU Run 读写/校准 ("<exe>" --autostart)
  copy.rs                 Rust 侧文案表（与 src/shared/copy.ts 同步）
  windows/
    transient_geometry.rs 重命名/Toast 定位纯几何 + DIP↔像素
    toast.rs              ToastService + ToastBackend + 页面就绪/计时/撤销/删除流程
    rename.rs             RenameManager + RenameBackend + 文件夹删除事件监听
    picker.rs             IFileOpenDialog (STA) + 模态抑制 + 前台切换判定 + 退出取消
    mod.rs                precreate_core_windows 增加 rename/toast 页面加载钩子
  state.rs                toast_service / rename_manager / tray_controller 句柄、页面就绪标志、picker 单飞
  lib.rs                  启动编排、CloseRequested 路由、rename Focused(false)
  ipc/commands.rs         pick_and_add 实现；rename_folder 成功后关闭小窗；undo_action 通知 ToastService
  desktop/{mod.rs,ui.rs}  shutdown() / WM_APP_SHUTDOWN 隐藏覆盖层
src/
  rename/RenameRoot.vue   重命名小窗 UI
  toast/ToastRoot.vue     Toast UI（single / onboarding / error / 撤销按钮）
  shared/copy.ts          补充 rename.error.failed / toast.undo_failed
src-tauri/capabilities/default.json  增加 core:window:allow-close
```

## 3. M4 对外/内部接口速查（M5 可能会用）

- `AppState`（`src-tauri/src/state.rs`）新增：
  - `toast_service() -> Option<&Arc<ToastService>>`、`rename_manager()`、`tray_controller()`
  - `mark_toast_page_loaded()` / `mark_rename_page_loaded()`（由页面加载钩子调用，可早于服务注册）
  - `try_begin_picker()` / `end_picker()` / `is_picker_active()`（单飞标志）
  - 既有：`popup_manager()`（模态抑制）、`desktop_service()`、`app_handle()`、`undo`、`store`、`events`。
- `windows::toast`：
  - `ToastService::show(payload, anchor: Option<Rect>)`；`single_payload(...)`、`error_payload(msg, ms)`、`onboarding_payload()`；`delete_folder_with_toast(state, folder_id)`；`tile_anchor_rect(state, folder_id)`（M2 `tile_rect` → 配置 tile 回退）。
  - 订阅 `DomainEvent::ToastRequested { payload, anchor }` 并显示；弹窗内联提示仍由 M3 负责，不经过 ToastService。
- `windows::rename`：`RenameManager::open(folder_id)` / `close(reason)` / `close_if_folder(folder_id, reason)` / `on_page_loaded()`；磁贴右键经 `AppState::request_rename` hook 进入。
- `windows::picker::pick_and_add_blocking(&Arc<AppState>, folder_id, mode)`：在 COM STA 线程调用；`IFileOpenDialog` 完成后直接调用 `references::add_paths(origin = file-dialog | folder-dialog)`，返回 `PickAndAddResult`；`cancel_active_for_shutdown(&AppState)` 供退出路径取消对话框。
- 托盘：`tray::setup(&AppHandle, &Arc<AppState>)`、`tray::quit_app(&AppHandle)`。
- 文案：Rust 侧 `crate::copy::*`；M4 新增 key `rename.error.failed`、`toast.undo_failed` 已同步 01 §11 / copy.ts / copy.rs（02 §7 命令与事件清单未变）。

## 4. 关键实现约定（后续改动请保持）

1. **弹窗样式修复**：继续在每次 `show` / `set_always_on_top(false/true)` / `focus` 后调用 `apply_tool_window_styles`（toast/rename 后端均已如此）。
2. **Toast 不抢焦点**：toast 显示/隐藏使用 Win32 `SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE | SWP_SHOWWINDOW)` + `ShowWindow(SW_SHOWNOACTIVATE)` / `HWND_NOTOPMOST + SWP_HIDEWINDOW`，不要改回 Tauri `show()`。onboarding 112 DIP 尺寸通过同一路径调整。
3. **页面就绪**：rename/toast 与 popup 一样使用 `on_page_load(Finished)` 回调 → `AppState::mark_*_page_loaded()`；未就绪的请求排队并 `on_page_loaded` 补发；toast 首次补发后 150ms 再重发一次 `toast:open`（前端幂等）以消除启动期 `listen()` 注册竞态。
4. **重命名关闭路径统一走 `RenameManager::close`**：`CloseRequested`（取消/✕/Esc 经由前端 `getCurrentWindow().close()`）→ lib 路由；失焦 → `WindowEvent::Focused(false)` 路由；保存成功 → `rename_folder` 命令按 folderId 关闭；文件夹删除 → 事件线程关闭。任何新关闭路径都必须经过 `close()` 以清除磁贴高亮。前端已申请 `core:window:allow-close`。
5. **模态抑制**：M5 打开 `app-picker` 时复用 M3 `begin_modal_suppression` / `end_modal_suppression(focus_popup)`；M4 的 `ModalSuppressionGuard` + `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` + `GetForegroundWindow` 判定可作为参考（用户期间切到其它进程窗口 → `focus_popup=false`）。退出时需先关闭 picker 再结束抑制。
6. **单飞与并发**：`pick_and_add` 并发调用返回 `{cancelled:true}`（忽略），不叠加对话框；M5 `open_app_picker` 也建议做单例/防重复打开。
7. **注册表校准**：启动时 `autostart::sync_config_with_registry` 在托盘创建前执行；切换失败恢复勾选并显示 `toast.autostart_failed`。
8. **退出顺序**：`tray::quit_app` 已包含 rename/toast 隐藏、picker 取消等待、`app-picker`（若存在）隐藏、popup 关闭、M2 覆盖层隐藏、flush、移除托盘图标、`app.exit(0)`；M5 不需要改退出主流程（picker 窗口存在时会被自动隐藏）。

## 5. 已知限制 / 待人工验收

- **未自动化交互**：托盘图标点击与菜单项（新建简易文件夹 / 显示桌面磁贴 / 开机自启复选 / 退出全程）需要真机手测；`autostart::set_enabled` 的真实注册表写入/删除仅做了命令行格式单元测试（启动校准读取已验证不会误改真实配置）；原生选择器「确认选择真实文件/文件夹并加入」路径未自动化（取消、焦点回归、抑制计数已验证；`references::add_paths` 由 M1 单测覆盖）。
- **重命名**：中文 IME 组合输入、拼音候选、Enter 在组合中不提交等需要真机手测（前端已按 `compositionstart/end` + `isComposing`/`keyCode 229` 处理；ASCII 粘贴 + Enter 保存、重名错误保持窗口已验证）。
- **多显示器 / 混合 DPI**：Toast/重命名定位使用 `tile_rect` 所属显示器工作区与缩放；当前仅在单屏 200% 验证。
- **恢复提示与引导同发**：损坏配置会同时满足首次引导条件，ToastService 单实例下由 `toast.config_recovered` 覆盖引导提示（引导已由 core 置 `onboardingDone=true`，不重复）。
- **M5 入口**：`TitleBar.vue` / `ContextMenu.vue` / `FolderGrid.vue` 的「添加应用…」注释位置、`src/shared/ipc.ts` 1.1 封装、`windows::labels::APP_PICKER` 与 `APP_PICKER_SIZE` 保持原样，未触碰。

## 6. 常用命令

```powershell
pnpm typecheck
pnpm build
pnpm tauri build                       # 内嵌前端 release + NSIS（必须用于交付/独立运行冒烟）
cd src-tauri; cargo test               # 136 项
$env:EASYFOLDER_FIXTURES = "1"; src-tauri/target/release/easyfolder.exe --fixtures --debug
```

- 数据目录：真实 `%LOCALAPPDATA%\EasyFolder`（隔离冒烟可用子进程环境变量 `LOCALAPPDATA=<temp>`）；夹具 `%TEMP%\EasyFolder-fixtures`。
- 日志：`<dataDir>\logs\easyfolder.log`；`--debug` 开启 debug（M4 新增 tray/toast/rename/picker 日志）。

## 7. 后续定位调整（2026-12-23，M4 完成之后）

- 产品定位已更正为 **固定桌面网格 + 现有弹窗**：磁贴像普通桌面图标一样占据固定网格位置（边距 16 DIP，水平步长 112 DIP、垂直步长 132 DIP），**不再支持自由拖动/跨屏拖动**；新文件夹从主屏左上角起按列向下、再下一列取第一个空网格位；旧配置的非网格/冲突坐标在启动时对齐到最近空网格位并写回配置；点击磁贴仍打开 M3 弹窗。详见 `decisions.md` §13。
- `desktop/ui.rs` 已移除 `DragState` 与拖动浮起绘制；`WM_MOUSEMOVE` 超过 5 DIP 只取消按压态；`WM_LBUTTONUP` 仅在同一磁贴内抬起才触发点击。原「拖动磁贴残影」问题随拖动移除消失。
- `desktop/layout.rs` 新增 `grid_slots` / `first_free_slot` / `nearest_free_slot`，`resolve_tiles` 与 `DesktopService::suggest_tile_slot` 改为固定网格语义；`DesktopService::start` 持久化对齐结果；`FALLBACK_TILE_SLOT` 改为 `(16,16)`。
- 文档已同步：`docs/01-product-spec.md`、`docs/05-desktop-tile-layer.md`、`docs/decisions.md` §13、README；`onboarding.line2` 文案改为「单击打开 · 右键重命名或删除」。
- 注意：`handoff-M3.md` / `decisions.md` §10–§12 中关于“磁贴拖动 / 8 DIP 自由吸附 / 跨屏拖动 / 拖动开始关闭弹窗”的描述属于历史记录，以本节和 `decisions.md` §13 为准。
- 验证基线：`cargo test` 138 passed；`pnpm tauri build` 通过；首次启动落点 `(16,16)`、旧配置对齐写回、夹具四磁贴网格列排布、拖动不移动磁贴、单击打开弹窗均已实机冒烟。
