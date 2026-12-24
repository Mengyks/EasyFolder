# EasyFolder 交接报告（M3 完成节点）

> 日期：2026-12-23 · 交付范围：M0 → M3 · 下一里程碑：M4（托盘 / 重命名 / Toast / 原生选择器）
> 权威契约：[02-architecture-and-contracts.md](./02-architecture-and-contracts.md) · 产品行为：[01-product-spec.md](./01-product-spec.md)
> 历史实施记录：[decisions.md](./decisions.md) · 预研：[spikes/S5.md](./spikes/S5.md) / [spikes/S2-S3.md](./spikes/S2-S3.md)

## 1. 当前交付状态

| 模块 | 状态 | 说明 |
|---|---|---|
| **M0** 基础骨架与配置 | ✅ 完成 | Tauri 2 工程、ConfigStore（原子写 / 备份恢复 / 去抖 / 迁移）、共享类型、IPC 注册框架、单实例、日志、窗口 helper、Mock 夹具 |
| **M1** 引用与启动核心 | ✅ 完成 | 文件夹 CRUD、引用添加管线（`.lnk`/`.url` 缓存复制与解析）、去重、图标异步缓存、启动 / 打开位置、失效评估、撤销（TTL 5s + 孤儿清理）；S5 预研通过 |
| **M2** 原生桌面磁贴层 | ✅ 完成 | 每显示器原生分层覆盖窗口、绘制、命中 / 拖动 / 右键菜单、OLE 拖放、Z 序按需修正、多显示器 / DPI 代码；S2/S3 结构与单屏 200% 运行验证通过（动态壁纸共存等需真机人工验收） |
| **M3** 弹窗 | ✅ 完成 | Rust 弹窗窗口管理器（状态机 / 定位 / 尺寸记忆 / 最大化 / 失焦延迟关闭 / 模态抑制 / 最小化拦截）+ Vue 弹窗 UI（标题栏、网格、空状态、右键菜单、内部拖拽排序、外部拖入、内联 Toast 与撤销、键盘操作、缩放手柄） |
| **M4** 托盘 / 重命名 / Toast / 原生选择器 | ⏳ 待开工 | 目前 M0 托盘空壳（仅「退出」）、重命名/Toast 占位窗口、`pick_and_add` 占位 |
| **M5** 应用选择器（1.1） | ⏳ 待开工 | 1.1 命令返回 `INTERNAL`，`app-picker` 窗口未创建，菜单项预留 |
| **M6** QA / 打包 / 共存验收 | ⏳ 待开始 | 未签名 NSIS 安装包可产出；人工验收清单见 docs/09 |

**最近一次验证（Windows 11 24H2 x64，单显示器 200% 缩放）**

- `cd src-tauri && cargo test`：**110 passed / 0 failed**（M0–M3 全部纯逻辑与状态机测试）。
- `pnpm typecheck`：通过；`pnpm build`：通过（dist ≈ 118 kB JS + 12 kB CSS）。
- `pnpm tauri build`：通过；产物 `src-tauri/target/release/bundle/nsis/EasyFolder_0.1.0_x64-setup.exe`（约 2.30 MiB，未签名）。
- 运行时冒烟：M3 弹窗打开 / 切换 / 关闭 / 最大化 / 还原 / Esc / 系统最小化拦截 / WM_CLOSE 均通过（详见 §4）；M2 覆盖层样式、Z 序、区域、首启落点、tilesVisible 切换通过；release 二进制内嵌前端资源可正常加载渲染。

## 2. 工程结构与关键文件

```text
EasyFolder/
  docs/                       01–09 文档、decisions.md、handoff-M3.md、spikes/{S5,S2-S3}.md
  scripts/gen-assets.mjs      生成应用图标与占位 PNG
  src/                        前端（Vue 3 + TS + Vite + Pinia）
    shared/{types,ipc,copy,windowLabels,mountWindow}.ts、styles/tokens.css
    popup/                    M3 弹窗 UI（已完成）
    rename/ toast/ app-picker/ 占位根组件（M4/M5 替换）
    dev/ContractHarness.vue   纯浏览器契约测试台
  src-tauri/src/
    lib.rs                    启动编排、命令清单、托盘空壳、退出 flush、CloseRequested 路由
    state.rs                  AppState：store / events / com / undo / icons / 各模块 hook 与句柄
    logging.rs、single_instance.rs
    core/                     M0+M1：model/config/store/errors/events/folders/references/icons/launch/undo/validate
    desktop/                  M2：mod/monitor/layout/render/surface/zorder/drop/ui
    windows/                  popup_geometry.rs（M3 纯几何）、popup.rs（M3 状态机）、mod.rs（helper/labels）
    ipc/commands.rs           02 §7.2 全部命令注册（见 §3.3 状态表）
    util/                     time / paths / win / com(STA 池)
  tests/fixtures/             夹具 config.json + icons + links
```

## 3. 已实现能力与命令状态

### 3.1 M3 新增（弹窗）

**Rust 窗口管理器**（`src-tauri/src/windows/popup.rs`、`popup_geometry.rs`）

- 单例复用 `popup` 窗口（M0 预创建隐藏，隐藏不销毁），状态机 `HIDDEN ⇄ OPENING → OPEN ⇄ MAXIMIZED → CLOSING → HIDDEN`。
- 打开位置：优先拿到 M2 `DesktopService::tile_rect(folder_id)` + 该显示器工作区，弹窗放在磁贴下方 8 DIP、左边对齐磁贴；下方放不下翻到上方 8 DIP；水平夹在工作区内；无锚点时居中。**不记忆位置**，每次从隐藏打开重新计算。
- 尺寸：按文件夹 `FolderInfo.popup`（首次默认 400×340 DIP）夹到 `[320, 工作区宽] × [260, 工作区高]`；用户缩放后 200ms 去抖写入 `folders::set_popup_size`（ConfigStore 自身再 200ms 去抖），关闭/切换/最大化前会立即 flush 待提交尺寸；最大化状态不写尺寸。
- 最大化 / 还原：进入时记录 `pre_max_rect`（物理像素）并铺满**弹窗当前所在显示器**工作区（不遮任务栏）；还原回 `pre_max_rect`（显示器拓扑变化时夹回工作区）；最大化期间忽略 resize 持久化；关闭时不持久化最大化状态。
- 状态切换：同一文件夹再次打开 → 关闭；打开另一文件夹 → **原地切换**（不隐藏/不重新 show，仅重设尺寸/位置、聚焦，发 `popup:open` + `popup:state {maximized:false}`，从最大化切换会退出最大化并回到该文件夹自定义尺寸）。
- 关闭规则（`on_focus_changed` / `on_focus_lost` + 独立 worker 线程）：
  1. `modal_suppression_count > 0` 忽略失焦；`external_drag_active` 忽略失焦。
  2. 左键按下时失焦 → 25ms 轮询按键状态 → 释放后进入 140ms 宽限期 → 宽限期内 `popup_external_drag(active:true)` / 来自弹窗的 `add_paths`（IPC 层调用 `note_popup_activity`）/ 切换到另一文件夹会取消关闭；到期仍满足条件才关闭。
  3. 左键未按下 → 立即关闭。
  4. 关闭动作：隐藏窗口、取消 `alwaysOnTop`、取消置顶、清空所有延迟状态、flush 待提交尺寸；不销毁 WebView。
- 触发关闭的其它入口：关闭按钮 / Esc（前端调 `close_popup`）、`launch_item` 成功后由 M1 调 `AppState::close_popup_if_registered`（M3 启动时注册为 `PopupManager::close_popup`）、当前文件夹被删除（`FolderDeleted` 事件线程）、`Alt+F4` / `WM_CLOSE`（Tauri `CloseRequested` 与 lib.rs 全局窗口事件双重拦截 → 转 `close_popup`）。
- 拦截系统最小化：`SetWindowSubclass` 拦截 `WM_SYSCOMMAND` 的 `SC_MINIMIZE` 直接吞掉（`Win+↓` 不会最小化）；窗口无系统菜单、无最小/最大化盒（M0 helper 清除样式）。
- 工具窗口样式：M3 实测发现 Tauri 在 `show()` / `set_always_on_top()` 后会恢复 `WS_EX_APPWINDOW`/去掉 `WS_EX_TOOLWINDOW`，`TauriPopupBackend` 在每次 `show`/`always_on_top`/`focus` 后重新调用 `apply_tool_window_styles` 以确保「不进任务栏 / Alt+Tab」。**后续改动窗口显示逻辑时请保持这一修复。**
- 窗口最小尺寸：`set_min_size(LogicalSize(320,260))`；超出工作区的 resize 在 `on_window_resized` 中立即夹回；前端提供 8 个方向透明手柄调用 `startResizeDragging`。
- 页面就绪：`windows::precreate_core_windows` 给 popup 挂 `on_page_load(PageLoadEvent::Finished)` 回调 → `AppState::mark_popup_page_loaded()`（若 manager 尚未创建先记标志，创建后补调 `on_page_loaded`）；未就绪时的 `open_popup` 会暂存 `pending_open`，就绪后执行；首个 `popup:open` 在加载完成后才发送。
- 模态抑制接口（供 M4/M5）：`PopupManager::begin_modal_suppression()` / `end_modal_suppression(focus_popup: bool)` / `refocus_popup()`；`end` 在计数归零时：`focus_popup=true` 重新聚焦弹窗并保持打开；`false` 正常关闭弹窗（不抢焦点）。
- 事件：`popup:open {folderId}`、`popup:state {maximized}` 通过 `emit_to("popup", ...)` 发送；前端事件监听在隐藏期间保持有效。`folder:updated` 仍由 M1 发送，M3 前端去抖 50ms 后重拉 `folder_detail`。

**Vue 弹窗 UI**（`src/popup/`）

- `PopupRoot.vue`：事件注册（`popup:open` / `popup:state` / `folder:updated`）、`getCurrentWindow().onDragDropEvent` 外部拖入、全局 Esc（优先关菜单再关弹窗）、点击外部关闭菜单、8 方向缩放手柄。
- `stores/folder.ts`：Pinia store——`openFolder` / `reloadFolder` / 50ms 去抖刷新、选择态、`launchItem`（600ms 防重复 + 错误码映射：`LAUNCH_CANCELLED` → `popup.toast.launch_cancelled`；`TARGET_MISSING` → `item.missing` + 刷新；`LAUNCH_FAILED` → `popup.toast.launch_failed`）、`removeItems`（内联 Toast + 撤销令牌）、`reorderItems`、`addPaths` / `pickAndAdd` 结果映射、`undoToast`、`toggleMaximize`、菜单状态。
- `TitleBar.vue`：名称单行省略 + `title`；拖动区 `startDragging()`（最大化时禁用）；双击拖动区切换最大化；`+` 菜单（v1.0 仅「添加文件…」「添加文件夹…」，预留 1.1「添加应用…」位置）、最大化/还原、关闭；无最小化按钮。
- `FolderGrid.vue` + `FolderItem.vue`：空状态（插图、文案、`添加文件…` / `添加文件夹…`）；`auto-fill minmax(84px,1fr)` 网格、48 DIP 图标、2 行省略标签、缺失项灰化 + 红色角标 + `title` 无障碍文案；单击选中、双击启动；`pointer events` 内部拖拽排序（6px 阈值、半透明浮起影像、插入指示线、乐观更新 + 失败回滚、抑制点击/双击/右键）；键盘：方向键/Home/End 移动选中、Enter 启动、Delete 移除、PageUp/PageDown 滚动，`role=grid/gridcell` + `aria-selected`。
- `ContextMenu.vue`：自定义 HTML 菜单，视口内夹紧；项目菜单（打开 / 打开所在位置[shellApp 禁用] / 分隔线 / 从文件夹移除）；空白菜单（添加文件… / 添加文件夹…）；方向键/Home/End/Esc/Tab 处理；滚动/点击外部关闭。
- `DropOverlay.vue`：外部拖入高亮边框 + 「松手添加到「{name}」」提示。
- `InlineToast.vue`：单实例底部提示条，info/error 5000ms（撤销成功 1500ms、过期提示 2500ms）；新提示替换旧提示时先 `dismiss_action` 旧令牌；撤销按钮消费令牌后刷新列表；错误 Toast 带红色强调条。
- 外部拖入流程：`onDragDropEvent` enter/over → `popup_external_drag(true)` + 显示 Overlay；leave → 隐藏 + `popup_external_drag(false)`；drop → `add_paths(folderId, paths, "popup-drop")` → 结果 Toast → 最后 `popup_external_drag(false)`。

### 3.2 IPC 命令状态（M3 后）

| 命令 | 状态 |
|---|---|
| `folder_detail`、`rename_folder`、`remove_items`、`reorder_items`、`add_paths`、`launch_item`、`open_item_location`、`undo_action`、`dismiss_action` | ✅ M1 实现 |
| `close_popup`、`toggle_popup_maximize`、`popup_external_drag` | ✅ **M3 实现**（未初始化 manager 时 `close_popup` / `toggle_popup_maximize` 返回 INTERNAL 占位错误） |
| `pick_and_add` | ⏳ M4 占位（返回 INTERNAL；前端已接好调用与结果处理） |
| `open_app_picker`、`list_picker_apps`、`add_picker_apps`、`close_app_picker` | ⏳ M5（1.1）占位 |

### 3.3 M2 / M1 关键接口速查（M4 / M5 会用到）

- `AppState`（`src-tauri/src/state.rs`）：
  - `store()` / 字段 `store: Arc<ConfigStore>`、`events: EventBus`、`data_dir`、`com: StaPool`、`undo: UndoService`、`icons: IconService`。
  - `desktop_service() -> Option<&Arc<DesktopService>>`：`tile_rect(folder_id) -> Option<Rect>`、`monitor_work_area(monitor_id)`、`monitor_at_point(x,y)`、`primary_monitor_id()`、`set_tile_highlight(folder_id, on)`、`pulse_tile(folder_id)`、`request_refresh()`。
  - `popup_manager() -> Option<&Arc<PopupManager>>`：`begin_modal_suppression()` / `end_modal_suppression(focus_popup)` / `refocus_popup()`。
  - `app_handle() -> Option<&AppHandle>`（`windows::emit_to_window` / `emit_to` 发送前端事件用）。
  - 已注册的 hooks：`popup_close_hook`（M1 launch 成功）、`popup_coordinator`（M3 已设）、`rename_request_hook`（**M4 待注册**）、`delete_request_hook`（**M4 待注册**）、`desktop_hooks`（M2 已设）。
- 领域事件（`DomainEvent`，`EventBus::subscribe()` 可阻塞接收）：
  - M1/M2 发布的 `ItemsChanged` / `FolderDeleted` / `FolderRestored` / `FolderRenamed` / `TileMoved` / `IconReady` / `ValidityChanged` / `SettingsChanged`。
  - **桌面 Toast 请求**：`DomainEvent::ToastRequested { payload: ToastPayload, anchor: Option<Rect> }`。M2 磁贴拖入结果与 M3 的 `drop_*`（M2 持有拖放路径时在 `desktop/ui.rs` 里发布）会发布该事件；`ToastPayload` 字段与 02 一致（`toastId/layout/message/actionLabel/actionToken/tone/durationMs`），`anchor` 为磁贴 DIP 矩形（相对其显示器工作区）。**M4 的 ToastService 应订阅此事件并负责实际显示 `toast` 窗口**（当前无订阅者，仅 debug 日志）。
- 文件夹服务（`core::folders`）：`create_folder(&AppState)`、`rename_folder(&AppState, folder_id, name)`、`delete_folder(&AppState, folder_id) -> DeleteFolderOutcome { undo_token, folder }`、`reorder_items`、`move_tile`、`set_popup_size`、`ensure_first_run_folder(&AppState, FirstRunMode)`、`folder_detail`。
- 引用服务（`core::references`）：`add_paths(&Arc<AppState>, folder_id, paths: Vec<String>, origin: ItemOrigin) -> Result<AddResult, AppError>`、`remove_items`、`evaluate_status`。

## 4. M3 运行时验证记录（本机实测）

环境：Windows 11 24H2，单显示器 200% 缩放（工作区 DIP 1280×752，物理 2560×1504）。夹具模式 4 个磁贴。使用 `PostMessage` 向 M2 覆盖窗口发送左键按下/抬起（坐标由真实 `SetCursorPos` 设置）以及少量真实 `mouse_event/keybd_event` 模拟 UI 操作。

| 场景 | 实测结果 |
|---|---|
| 点击夹具磁贴「开发工具」（2222） | 弹窗打开 `rect=(1280,0)-(2120,720)`，即 420×360 DIP @ (640,0) DIP；日志 `opened folder 22222...`；样式 `topmost=true, tool=True(WS_EX_TOOLWINDOW), app=False`；`Focused(true)` 收到 |
| 再点击「学习资料」（3333） | 同一 HWND 原地切换：`rect=(1664,0)-(2544,760)`（440×380 DIP），日志 `switched to folder 33333...`（无 hide/show） |
| 再点同一磁贴（3333） | 弹窗隐藏，日志 `closed (was Open)`；`visible_folder()=None` |
| 重新打开后发送 `WM_SYSCOMMAND SC_MINIMIZE` | 被吞掉，弹窗保持可见，日志 `swallowed SC_MINIMIZE` |
| 发送 `WM_CLOSE`（等价 Alt+F4 / CloseRequested） | 弹窗隐藏而非销毁，日志 `closed (was Open)` |
| 通过真实鼠标点击最大化按钮 | 弹窗铺满当前显示器工作区 `(0,0)-(2560,1504)`，日志 `maximized to (0,0) 2560x1504` |
| 点击还原按钮 | 恢复 `(1280,0)-(2120,720)`（最大化前矩形），日志 `restored to (1280,0) 840x720` |
| 按 Esc | 弹窗隐藏；日志 `closed (was Open)`（Esc → 前端 IPC `close_popup`） |
| 焦点丢失（左键按下时） | 日志显示 `Focused(false) ... left_down=true` → deferred close → release → grace → 若重新聚焦则 `Focused(true) ... canceled deferred close`；若未恢复则 grace 到期关闭（状态机单元测试覆盖全部路径） |
| release 二进制（内嵌前端，无 Vite） | 点击磁贴打开弹窗并正确渲染「开发工具 / 记事本」界面（截图核验） |
| 截图核验 UI | 标题栏 40 DIP、+ / 最大化 / 关闭按钮、网格 48 DIP 图标、2 行省略标签、缺失项灰化 + 红色角标、空状态样式均符合预期 |

> 测试辅助脚本为临时脚本，验证后已清理，未提交到仓库。

## 5. M3 已知限制 / 待人工验收

- **未做自动化交互验证**：从桌面/资源管理器拖入弹窗（Tauri `onDragDropEvent` + `popup_external_drag` + 内联 Toast）、右键菜单、键盘导航、内部拖拽排序、边缘缩放手柄（`startResizeDragging`）的实际手感与边界；这些逻辑已实现并通过 `vue-tsc`、纯逻辑 / 状态机测试与截图基础核验，建议在 M4 接入前按 docs/06 §6 做一轮真机手测。
- **原生选择器**：空状态 / 「+」/ 空白右键的「添加文件…」「添加文件夹…」当前调用 `pick_and_add` 会得到 `INTERNAL` 占位错误并显示内联错误 Toast；M4 完成选择器后自动生效，无需改前端。
- **1.1 应用选择器入口**：已在 `TitleBar.vue` / `ContextMenu.vue` / `FolderGrid.vue` 预留注释位置，v1.0 不显示。
- **多显示器 / 混合 DPI**：弹窗定位使用 M2 的显示器工作区与缩放（物理像素计算），当前测试机单屏 200%；多屏（含跨屏拖动弹窗后最大化/还原、显示器断开）需真机回归。
- **最大化时标题栏拖动**：前端在 `store.maximized` 时禁用 `startDragging`；Rust 侧未额外拦截窗口移动（正常无系统标题栏不会触发）。双屏手工测试时留意。
- **`--fixtures` 模式**：夹具配置的 4 个文件夹 `monitorId` 为占位值，M2 会把磁贴临时排布在主屏；弹窗打开后定位到对应的临时磁贴位置（已验证）。
- **调试开发**：`cargo build` 的 debug 可执行文件会加载 `devUrl=http://127.0.0.1:1420`，直接运行需要先 `pnpm dev`（或用 `pnpm tauri dev`）；**release 构建内嵌 dist 资源可独立运行**。

## 6. 给 M4 的交接（下一步，最优先）

M4 负责剩余 1.0 体验闭环。建议按以下顺序实现并接入既有接口：

1. **托盘完整化**（替换 `lib.rs::setup_tray_shell`）：
   - 菜单 6 项（顺序/文案按 01 §10）：新建简易文件夹（调 `folders::create_folder`，M2 会自动检测新文件夹并 0.6s 脉冲；若 `tilesVisible` 原为 false，M1 已自动置真并发 `SettingsChanged`，同时建议调 `desktop_service.pulse_tile(new_id)`）→ 分隔 → 显示桌面磁贴（复选，读写 `settings.tilesVisible`，更新配置并广播 `DomainEvent::SettingsChanged`，M2 据此隐藏/显示覆盖层）→ 开机自启（复选，读写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\EasyFolder`，启动时以注册表状态校准 `settings.autostart`）→ 分隔 → 退出（隐藏窗口、flush、`app.exit(0)`；当前 `quit_app` 已做 flush，可复用并扩展停止 `app-picker`/选择器等）。
   - 托盘左键单击：切换 `tilesVisible`（等同勾选「显示桌面磁贴」），不打开窗口。
2. **首次启动引导 & 配置恢复 Toast**：
   - `lib.rs` 的 `ensure_first_run_folder` 成功后已有 `outcome.show_onboarding`（当前仅日志）；改为调用 ToastService 显示 `onboarding` 布局（标题 `onboarding.title` + 两行 `onboarding.line1/line2`，`tone: info`，`durationMs: 8000`，锚点用 `desktop_service.tile_rect(folder_id)` 上方/下方夹紧）。`--autostart` 与夹具模式不显示。
   - `AppState::recovery_notice`（`BackupRestored` / `FallbackDefault` / `UnsupportedVersion`）→ 启动完成后 `tone:error` Toast（`recovery_notice.copy_key()` 返回 `toast.backup_restored` / `toast.config_recovered`），锚定主屏右下角，8000ms；多处只显示第一条。
3. **Toast 窗口 (`toast`) 与 ToastService**：
   - M0 已预创建隐藏 `toast` 窗口（360×56；onboarding 需 360×112，可由 M4 调整窗口尺寸）；实现单实例 ToastService：订阅 `EventBus` 的 `DomainEvent::ToastRequested { payload, anchor }`（与 `popup:open` 等独立），单条替换时先对旧 `actionToken` 调 `undo::dismiss_action`，按 `anchor` 计算位置（磁贴上方 8 DIP / 下方 / 水平居中夹紧；无 anchor 主屏右下角 16 DIP），以不抢焦点方式显示（`ShowWindow(SW_SHOWNOACTIVATE)` 或等效）、临时 alwaysOnTop、启动后端计时器到点发 `toast:close` 并隐藏；前端 `toast` 窗口接收 `toast:open` / `toast:close`，撤销按钮调 `undo_action`；`UNDO_EXPIRED` 用 `toast.undo_expired` 替换。
   - 注意 `toast` 窗口的 `CloseRequested` 当前由 lib.rs 全局统一 `prevent_close()+hide()`；如需清理计时器请在 M4 窗口事件或全局分支处理。
   - 删除文件夹流程：注册 `AppState::set_delete_request_hook` → 从 `desktop_service.tile_rect(folder_id)` 取锚点 → `folders::delete_folder` → 以 `toast.folder_deleted`（含撤销 token）调 ToastService；已被删除时按 `NOT_FOUND` 静默。
4. **重命名小窗 (`rename`)**：
   - 注册 `AppState::set_rename_request_hook`；打开时用 `desktop_service.tile_rect(folder_id)` 定位（磁贴下方 8 DIP 居中，空间不足翻上方，夹在工作区；尺寸 340×160）；显示/聚焦 `rename` 窗口并发 `rename:open {folderId, currentName}`；调 `desktop_service.set_tile_highlight(folder_id, true)`；任何关闭路径调 `set_tile_highlight(folder_id, false)`；提交调 `folders::rename_folder`（后端校验并广播）。前端实现 Vue 重命名 UI（01 §6.2 / 07 §6.2）。
5. **原生文件/文件夹选择器 `pick_and_add`**：
   - M4 实现 IPC；流程：`state.popup_manager().begin_modal_suppression()` → 在 STA 线程显示 `IFileOpenDialog`（owner 为 popup HWND；files/folders 过滤与多选按 07 §9）→ 确认则调用 `references::add_paths(&state, folder_id, paths, origin = file-dialog|folder-dialog)`（返回 `AddResult`，前端已实现结果 Toast/撤销与刷新）；取消返回 `{cancelled:true}`；`finally` 调用 `end_modal_suppression(focus_popup)`——焦点可回到弹窗体系则 `true`（M3 会重新聚焦弹窗），用户已切到其它应用窗口则 `false`（M3 会关闭弹窗）。用 RAII guard 保证成对调用；不要阻塞窗口消息线程（`windows::com::StaPool` 可用，异步返回）。
   - 注意 `pick_and_add` 占位现在返回 INTERNAL，前端空状态 / 「+」/ 空白右键均调用它，接通后即自动可用。
6. **可能顺手清理**：`lib.rs` 的 `AppState::recovery_notice` 日志、`setup_tray_shell` 最小菜单、`rename/toast` 占位 Vue 组件均待 M4 替换；`windows::precreate_core_windows` 已预创建 `rename`/`toast`，`labels` 常量在 `windows::labels` 与 `src/shared/windowLabels.ts` 保持同步。

## 7. 给 M5（1.1）的交接

- **窗口**：`app-picker`（`windows::labels::APP_PICKER = "app-picker"`，`APP_PICKER_SIZE = (440, 560)`）v1.0 不创建；1.1 启动时用 `windows::create_tool_window(app, labels::APP_PICKER, "index.html", ToolWindowOptions::new(APP_PICKER_SIZE, false))` 预创建隐藏窗口（capabilities 已包含该 label）；前端 `src/app-picker/AppPickerRoot.vue` 占位待替换；`src/shared/ipc.ts` 已封装 `openAppPicker / listPickerApps / addPickerApps / closeAppPicker` 与 `onAppPickerOpen`。
- **命令**：`ipc/commands.rs` 中 4 个 1.1 命令现在返回 `INTERNAL (M5 (v1.1))`，M5 替换实现；`open_app_picker` 需 `popup_manager.begin_modal_suppression()`、置顶显示 picker 并 `emit_to("app-picker","app-picker:open",{folderId})`；`close_app_picker`/`add_picker_apps` 成功路径调用 `end_modal_suppression(focus_popup)`（焦点判断同 M4 选择器：若用户已切到其它应用窗口则 `false`，否则 `true`），并在弹窗被关闭/文件夹删除时先关 picker 再结束抑制。
- **`shellApp` 启动**：M1 的 `launch::launch_request_for_item` 对 `ItemKind::ShellApp` 目前返回 `TARGET_MISSING`（并标记运行时失效），M5 提供真实激活实现（`shell:AppsFolder` / `ApplicationActivationManager`）后替换该分支并清除/设置 `AppState::invalid_app_items`（已有 `mark_invalid_app_item` / `clear_invalid_app_item` / `is_invalid_app_item`）。
- **入口**：`TitleBar.vue` 的 `+` 菜单、`ContextMenu.vue` 空白菜单、`FolderGrid.vue` 空状态按钮均已在注释中标出 1.1「添加应用…」插入位置，并已有对应 copy key（`popup.action.add_apps`）。
- **数据模型**：`ItemRef.kind = "shellApp"`、`app_id`、`origin: "app-picker"` 在 M0 模型 / ConfigStore / fixture（folder `44444444-...`）中已保真往返；`folder_detail` 对 shellApp 返回 `status: unknown`（运行时失效后 `missing`），图标占位为 app 占位图。

## 8. 给 M6 / QA 的交接

- 自动化：`cd src-tauri && cargo test`（110 项）、`pnpm typecheck`、`pnpm build`、`pnpm tauri build`。
- 已自动化覆盖：M0 配置存储全部恢复/去抖/并发；M1 添加去重/撤销/过期/图标/启动请求参数替身/错误映射/真实 `.lnk` 解析；M2 布局/渲染像素/区域/显示器/宿主识别/点击语义；M3 几何与全部状态机（打开/切换/最大化/还原/失焦延迟/宽限/外部拖拽/活动取消/模态抑制/尺寸去抖持久化/删除当前文件夹关闭）。
- 需按 docs/09 做真机人工验收的重点：
  1. 用户动态壁纸软件共存 C1–C14、`Win+D`、Explorer 重启、任务视图 / 虚拟桌面、多显示器混合 DPI（docs/05、09 §4）。
  2. 真实鼠标/键盘/拖放交互：磁贴点击/拖动/右键/跨屏；弹窗内部拖拽排序、右键菜单、键盘、外部拖入、缩放手柄、最大化/还原跨屏；从资源管理器多选拖入磁贴与弹窗。
  3. M4 完成后的托盘 6 项、自启动注册表、重命名中文 IME、原生选择器抑制、Toast 时序/不抢焦点。
  4. M5 的 `shell:AppsFolder` 枚举/启动/卸载失效（1.1）。
  5. 打包：干净 Win11 24H2+ 未签名 NSIS 安装/升级/卸载冒烟；卸载保留 `%LOCALAPPDATA%\EasyFolder` 说明。
- 已知平台限制（写入发布说明）：管理员窗口拖入被 UIPI 拦截；无实时文件监听；v1.0 无应用选择器；`monitor_id` 目前用显示设备名 `\\.\DISPLAYn` 作回退；磁贴/弹窗部分动画为简化版（悬停提亮未放大、按下加深未缩小）。

## 9. 常用命令与调试

```powershell
# 前端 / 构建
pnpm install
pnpm typecheck
pnpm build
pnpm tauri dev                         # 开发（Vite + Tauri，热更新）
$env:EASYFOLDER_FIXTURES = "1"; pnpm tauri dev   # 夹具模式

# Rust
cd src-tauri; cargo test; cargo check; cargo build --release
cd ..; pnpm tauri build                # NSIS 安装包（未签名）

# 运行 release（内嵌前端，可独立运行）
$env:EASYFOLDER_FIXTURES = "1"; src-tauri/target/release/easyfolder.exe --fixtures --debug
```

- 数据目录：真实 `%LOCALAPPDATA%\EasyFolder`；夹具 `%TEMP%\EasyFolder-fixtures`（每次启动重写夹具文件，绝不碰真实配置）。
- 日志：`<dataDir>\logs\easyfolder.log`（2 MB × 3 轮转）；`--debug` 或 `EASYFOLDER_LOG=debug` 开启 debug（弹窗状态机、Z 序修正、桌面刷新等均有 debug 日志）。
- 夹具 folderId：`11111111-…`（空）、`22222222-…`（1 项 link 记事本）、`33333333-…`（6 项混合含缺失/空图标缓存/超长名）、`44444444-…`（shellApp 计算器）。

## 10. 文档与变更维护

- 本轮新增/修改：`docs/decisions.md`（M0–M3 实施记录）、`docs/spikes/S5.md`、`docs/spikes/S2-S3.md`、本交接报告；`README.md` 进度更新。
- 后续 M4/M5/M6 完成时请继续：① 在 `docs/decisions.md` 追加模块实施记录；② 把实现与文档的差异/预研结论/已知问题写回对应模块文档或本交接文档；③ 不修改 01/02 契约，如需变更按 02 §12 流程同步 `src/shared/types.ts` 与 Rust 类型。
