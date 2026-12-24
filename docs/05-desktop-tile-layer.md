# 05 原生桌面覆盖层（Desktop / Native Layer，路线 B）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 路线 B 自绘桌面图标）
> 对应模块：Desktop / Native（原 M2 覆盖层职责扩展为桌面集成层）
> 依赖：[03 M0](./03-foundation-config.md)、[04 M1](./04-reference-launch-core.md)；Z 序与桌面图标层契约见 [02](./02-architecture-and-contracts.md) §4 / §6；交接决策见 [handoff-folder-repositioning.md](./handoff-folder-repositioning.md)；预研 [spikes/S-B1-B6.md](./spikes/S-B1-B6.md)。

## 1. 目标与非目标

**目标**：EasyFolder 是桌面上的真实文件夹。运行期间，用 Rust 原生覆盖层在**真实文件夹图标的桌面位置绘制桌面图标级 EasyFolder 外观**（同位置、同尺寸、同标签风格、同网格占位，带 EasyFolder 标识），接管点击 / 拖动 / 右键 / 接收拖放；读取资源管理器真实桌面布局（`IShellWindows → IShellView → IFolderView2`），运行时临时隐藏 EasyFolder 自己的真实桌面图标并在退出/隐藏/崩溃恢复时还原；拖动松手吸附资源管理器桌面网格并把真实图标位置同步写回；继续遵守 Z 序原则（桌面宿主之上、普通窗口之下、永不置顶）并与动态壁纸软件共存。

**非目标**：

- 不创建任何 WebView2 / Tauri 窗口，不负责弹窗、重命名小窗、提示条（M3 / M4）。
- 不管理文件夹元数据、快捷方式创建/解析/去重、回收站删除与旧数据迁移（core）；覆盖层只读 core 快照并调用 core / desktop 接口。
- 不进入或修改桌面窗口树、不接管桌面空白右键、不提供嵌套 EasyFolder。
- 不隐藏或移动**其它**桌面图标；不修改桌面图标设置（图标大小、自动排列等）。
- v1.0 不做自定义颜色 / 图标 / 尺寸设置。

## 2. 窗口拓扑与 Win32 基线

| 项 | 约定 |
|---|---|
| 窗口数量 | 每个**有 EasyFolder 图标的显示器**一个原生覆盖窗口；显示器移除时销毁重建。另有一个按需复用、空闲隐藏的拖动 ghost 小窗口（见下） |
| 窗口类型 | 顶层弹出窗口 `WS_POPUP`；扩展样式 `WS_EX_TOOLWINDOW`、`WS_EX_LAYERED`、`WS_EX_NOACTIVATE`；**绝不设置 `WS_EX_TOPMOST`** |
| 拖动 ghost 窗口 | 拖动开始时按需创建并复用的 1 个小型分层窗口（复用窗口类 `EasyFolder.TileOverlay`，尺寸 = 一个图标格约 `pitchX × (icon + 标签)` 物理像素），显示图标 + 徽标 + 标签的离屏精灵；拖动中每帧只用 `SetWindowPos` 跟随光标，跨显示器几何变化时重绘该小表面；结束 / 取消立即隐藏。不注册拖放、不抢焦点，始终放在覆盖层带内（覆盖层之上、普通窗口之下），同样不置顶、不进任务栏 / Alt+Tab |
| 所属 / 父窗口 | 无所有者、无父窗口，**不 `SetParent` 到 `Progman` / `WorkerW`** |
| 窗口矩形 | 恰好等于该显示器**工作区**（物理像素，不含任务栏 / 停靠栏）。覆盖层不覆盖任务栏，任务栏区域天然不拦截 |
| 绘制 | 分层窗口每像素 alpha（`UpdateLayeredWindow` 或等价 DirectComposition / WIC 方案）；未绘制区域完全透明。静态图标按状态缓存为“图块精灵”（图标 + 徽标 + 标签 + 状态底板），重绘只做清屏 + 拷贝精灵，不再逐帧调用 GDI+ 文本 |
| 点击穿透 | 用窗口区域（`SetWindowRgn`，各覆盖图标矩形并集，**仅静态图标，不含拖动 ghost**）或 `WM_NCHITTEST` 返回 `HTTRANSPARENT`：只有覆盖图标占位接收鼠标 / 触摸；空白处点击、滚轮、拖放全部穿透。**不要**给整窗加 `WS_EX_TRANSPARENT` |
| DPI | Per-Monitor V2；覆盖窗口按所属显示器的缩放换算 DIP → 物理像素；监听缩放 / 分辨率 / 工作区变化并重建 |
| 任务栏 / Alt+Tab | `WS_EX_TOOLWINDOW` + 无任务栏按钮，确保不出现 |
| 激活 | `WS_EX_NOACTIVATE`：单击覆盖图标不激活覆盖窗口；打开弹窗时再把焦点交给弹窗。右键原生菜单可临时激活菜单 |
| COM / STA | 桌面视图读取、位置写回、视图刷新在 COM STA 池执行，不在窗口消息线程阻塞调用 Shell |

**禁止事项**（来自 02 §4.2，违反即返工）：不发送 `0x052C`、不查找 / 创建 / 重挂 `WorkerW`、不触碰 `SHELLDLL_DefView` / `SysListView32` 进行产品实现（不使用 `IShellFolderView` / `SFVM_*` / `LVM_*` 写入）、不修改其它桌面项或其它进程窗口 Z 序、不用全局低级鼠标 / 键盘钩子、不周期性无条件 `SetWindowPos`、不用 `FWF_NOICONS` 等影响全部图标的开关。

## 3. 对 core 的接口

Desktop / Native 层只通过下列接口与 core 协作（签名可按实际命名调整，语义不变）：

```rust
// 读：启动时全量 + 订阅 DomainEvent 增量
fn snapshot_easyfolders() -> Vec<EasyFolderTileSnapshot>;

struct EasyFolderTileSnapshot {
    folder_id: String,               // meta.json id
    name: String,                    // 真实文件夹名
    // 图标位置/矩形由桌面集成层从真实桌面视图读取（GET ItemPosition + imageSize），
    // 不来自 core 配置；core 只提供身份、名称、图标缓存（若已提取）等
}

// 动作：覆盖层 → core / desktop
fn handle_tile_click(folder_id: &str);            // 打开 / 切换 / 同文件夹则关闭弹窗（M3 协调器）
fn request_rename(folder_id: &str);               // 打开重命名小窗（M4）
fn request_delete(folder_id: &str);               // 真实文件夹移入回收站（core）+ 移除覆盖层；无撤销 Toast
fn add_paths_from_desktop(folder_id: &str, paths: Vec<PathBuf>) -> AddResult; // core 在真实文件夹内创建/复制快捷方式
fn move_desktop_item(folder_id: &str, target: GridPos) -> Result<(), MoveError>; // SelectAndPositionItems + SaveViewState
fn set_tile_highlight(folder_id: &str, on: bool); // 重命名 / 新建 / 联动高亮
fn set_tiles_visible(visible: bool);              // 显示/隐藏覆盖层，并联动真实桌面图标隐藏/恢复
```

- 订阅 core 领域事件：`FoldersChanged`、`FolderRenamed`、`FolderDeleted`、`ItemsChanged`、`IconReady`、`ValidityChanged`、`SettingsChanged`（`tilesVisible`）。收到后从 core 取最新快照并只重绘受影响图标；不再依赖 `TileMoved` / `tile.x/y` 配置。
- 拖放添加后的提示条不自己绘制：把 `AddResult` 交给 M4 的 Toast 服务 / core 的 `ToastRequested` 事件（`toast.added_to_tile`、`toast.duplicate_only`、`toast.nested_folder`、`toast.shortcut_add_failed` 等，见 07 文档）。
- Desktop / Native 层对外提供（供 core / M3 / M4 调用）：
  - `monitor_work_area(monitor_id) -> Option<MonitorWorkArea>`、`monitor_at_point(physical_x, physical_y) -> Option<monitor_id>`、`primary_monitor_id() -> String`。
  - `tile_rect(folder_id) -> Option<Rect>`（DIP，相对工作区）：**EasyFolder 覆盖图标矩形**（由桌面 `GetItemPosition` + `imageSize` 换算），弹窗 / 重命名 / Toast 定位的锚点。
  - 桌面布局快照：`icon_size_dip`（`GetViewModeAndIconSize`）、`grid_pitch_px`（`GetSpacing`）、`view_flags`（`GetCurrentFolderFlags`）、`sort_columns`、每个 EasyFolder/桌面项的位置与 pidl。
  - `hide_real_icons(folder_ids)` / `restore_real_icons(folder_ids)`：仅对 EasyFolder 文件夹临时设置/清除 `HIDDEN|SYSTEM` 属性并触发视图重过滤；恢复后按保存位置回写（见 §8）。
  - `move_desktop_item`（位置回写）与 `sync_layout`（外部/显示/DPI/Explorer 重启后重读布局）。
  - `monitor_id` 生成规则：优先显示器设备接口路径（稳定）；不可得时退回设备名（如 `\\.\DISPLAY1`）；对上层不透明。

## 4. 坐标、尺寸与绘制

- **不使用固定 96×116 磁贴 / 九宫格预览**。覆盖图标严格跟随资源管理器桌面图标：
  - 图标尺寸：`imageSize`（DIP，`GetViewModeAndIconSize`）× 显示器 `scale` → 物理像素（本机 33 DIP @200% = 66px）；
  - 图标位置：`IFolderView::GetItemPosition(pidl)`，为图标位图左上角物理像素（与桌面 ListView 的 `LVM_GETITEMPOSITION` 一致）；
  - 网格步长：`IFolderView::GetSpacing()`，物理像素（本机 150×166）；位置公式 `((pitchX - iconPx)/2 + col×pitchX, y0 + row×pitchY)` 仅用于拖动目标计算与绝对定位兜底，显示位置始终以 `GetItemPosition` 为准。
- **图标图像**：用 `IShellItemImageFactory::GetImage(SIZE{iconPx, iconPx}, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)` 按实际物理像素提取 EasyFolder 文件夹图标（带 alpha），叠加 EasyFolder 小徽标（右下角，DPI 缩放）；按 `(路径/类型, iconPx, scale)` 缓存。提取失败用内置文件夹占位图。`SHGetImageList` 尺寸不精确匹配（如 SHIL_LARGE=64 vs 66），只作后备。
- **标签**：字体使用 `SystemParametersInfoW(SPI_GETICONTITLELOGFONT)` 返回的 `Microsoft YaHei UI` / `lfHeight=-12`（DIP）/ 字重 400（`SystemParametersInfoForDpi` 不可用时按 scale 换算像素字号）；行高约 16.5 DIP；最多 2 行，超出居中省略；标签顶部 = 图标顶 + `iconPx` + 4 DIP；标签最大宽度 = 网格步长 - 约 2 DIP；颜色 / 阴影尽量匹配资源管理器桌面标签（Windows 11 默认桌面标签样式，实现阶段用真机截图微调）。文字用 GDI+ 测量与绘制，换行结果缓存。
- **视觉状态**：
  - 默认：与桌面图标一致的文件夹图标 + EasyFolder 徽标；
  - 悬停：轻微提亮 / 徽标高亮（不改变占位与命中）；按下：轻微反馈；
  - 新建高亮（约 0.6 秒脉冲）、重命名高亮（持续到小窗关闭）、外部拖入目标态（高亮描边 + “+” 徽标）；
  - 拖动浮起：图标 + 标签跟随光标绘制在**独立的小型 ghost 窗口**（半透明，同 `render_overlay` 精灵，不改变基础覆盖层窗口位置）；拖动开始时基础覆盖层只重绘一次以移除原位置图标，拖动中不再重绘基础覆盖层、不再调用 `SetWindowRgn`；松手 / 取消立即隐藏 ghost 并在同一帧把图标画到最终位置。
  - 动画仅做重绘（且拖动进行中跳过基础覆盖层动画提交），不移动基础覆盖层 Win32 窗口。
- 空文件夹同样显示 EasyFolder 覆盖图标（普通文件夹图标 + 徽标 + 名称），可点击打开空弹窗。

## 5. 鼠标与菜单交互

### 5.1 左键：点击与拖动

```text
IDLE
  ├─ 左键按下覆盖图标 → PRESSED（记录起点与 folderId，捕获鼠标）
  │     ├─ 移动 < 5 DIP 且抬起仍在同一图标内 → CLICK → handle_tile_click(folder_id)
  │     ├─ 移动 ≥ 5 DIP → DRAGGING（浮起图标跟随光标；若弹窗可见则关闭弹窗）
  │     │     ├─ 松手 → 计算最近空闲网格位（见 §5.3）→ move_desktop_item → 更新覆盖层
  │     │     ├─ Esc / 丢失捕获 → 取消拖动，恢复原位，不写布局
  │     │     └─ 跨显示器：按光标所在显示器工作区夹紧，可在另一显示器覆盖层绘制
  │     └─ 抬起在图标外 / 丢失捕获 → 取消，不触发点击
  └─ 空白处按下：不命中覆盖图标，窗口区域外穿透到桌面
```

- 默认打开手势：**左键单击**（集中配置/常量，后续可切换双击）。右键弹出原生菜单。
- 点击覆盖图标不激活覆盖窗口、不抢焦点；右键菜单可临时激活原生菜单。
- `handle_tile_click(folder_id)` 语义（core / M3 协调器）：弹窗不可见 → 打开；可见且是其它文件夹 → 原地切换；可见且是同一文件夹 → 关闭弹窗。
- 图标不能作为拖拽源放入另一个 EasyFolder / 弹窗（不开始 OLE 拖拽）。

### 5.2 右键菜单

- 在覆盖图标处弹出原生 Win32 菜单（`TrackPopupMenuEx`，`TPM_RIGHTBUTTON | TPM_RETURNCMD`，不阻塞消息循环；`SetForegroundWindow` 处理菜单消失），项顺序与文案见 01 第 5.2 / 11 节：`打开`、`重命名`、`删除简易文件夹`（最后一项危险样式可接受原生默认样式）。
- 选择结果：`打开` → `handle_tile_click`；`重命名` → `request_rename(folder_id)`；`删除简易文件夹` → `request_delete(folder_id)`（真实文件夹移入回收站，无应用内撤销）。
- 右键按下本身不移动图标；弹出菜单前清除悬停态残留。空白区域右键不处理，让桌面菜单正常弹出。

### 5.3 拖动吸附与位置回写

1. 拖动结束：按当前显示器 `GetSpacing` 与 `imageSize × scale` 推导网格原点（或取任一现有桌面项 `GetItemPosition` 作为锚点），计算离光标最近的网格位置。
2. 读取全部桌面项位置（`Items(SVGIO_ALLVIEW)` + `GetItemPosition`），**若目标格已被占用，选择最近空闲网格位**（否则 Explorer 会把原占用图标挤走；禁止占用他项格子）。
3. 按目标显示器工作区（扣除任务栏）夹紧，支持跨显示器。
4. 调用 `IFolderView::SelectAndPositionItems(1, &pidl, &POINT{targetX, targetY}, SVSI_POSITIONITEM)`（坐标 = 目标图标位图左上角物理像素；Explorer 会吸附最近网格位）；随后 `IShellView::SaveViewState()` 持久化（`HKCU\...\Shell\Bags\1\Desktop\IconLayouts`，已实测跨 Explorer 重启保持）。
5. 以 `GetItemPosition` 读取最终位置同步覆盖层与 `meta.json.desktopFallback`（由 core 写入，可选）；若失败重读真实位置并记录日志。
6. **降级**：`FWF_AUTOARRANGE` 置位或 `GetSortColumnCount() > 0` 时跳过位置写回（记录日志），覆盖层始终跟随真实位置；取消拖动（Esc / 失去捕获）不写布局。
7. 松手渲染顺序：先更新最终位置状态再重绘，禁止用旧快照重绘旧位置（避免 §13 的残影问题）。
8. **松手位置与异步写回（2026-12-23）**：
   - 松手位置用释放时的 `GetCursorPos` 重新计算 `release_float = cursor - grab_offset`，不依赖最后一次已处理的 `WM_MOUSEMOVE` 的 `float_abs`（消息滞后时避免落点与手的位置不一致）。
   - UI 线程不再同步执行 Shell 写回：先用缓存的桌面占用格 + 当前 EasyFolder 位置计算最近空闲格，立即更新 `positions`、重建 tiles、同步命中区域并重绘（视觉瞬时吸附）；随后把“读取最新布局 + 重新计算最近空闲格 + `move_item` 写回”交给 STA 池异步执行，完成后通过 `WM_APP_DROP_DONE` + 队列把结果回投 UI 线程。成功且落点与预览一致时不触发全量 `refresh_inner`（仅写回 `desktopFallback` 并刷新隐藏快照位置）；落点不同、降级、失败或无空闲格时才做轻量重绘或全量刷新。
   - 写回任务在途期间（`drop_in_flight`）以及拖动期间，`TIMER_REFRESH` / `TIMER_SYNC` / `sync_layout_if_changed` 延后到拖动与写回结束再补做，避免 UI 线程阻塞读取布局或与 Shell 写回并发冲突。
   - `move_item` 用 `GetItemPosition` 轮询（达到目标或连续两次稳定即返回）替代固定 `sleep(80ms)`；隐藏项重新隐藏 + `SHChangeNotify` 之后、`SetRedraw(true)` 之前轮询确认该条目已从视图枚举消失（有界等待），避免恢复重绘时 Explorer 画出原生文件夹图标闪影。

## 6. 外部拖放（OLE `IDropTarget`）

覆盖窗口（或其输入代理窗口）注册 `RegisterDragDrop` 并实现 `IDropTarget`；OLE 在 STA 线程初始化。行为：

- **`DragEnter` / `DragOver`**：
  - 光标位于某个 EasyFolder 覆盖图标内且数据是文件列表（`CF_HDROP`，可解析出 1 个以上路径）→ 该图标进入外部拖入目标态（高亮 + “+”）；`*pdwEffect = (*pdwEffect & DROPEFFECT_COPY) ? DROPEFFECT_COPY : DROPEFFECT_LINK`；若源既不允许 COPY 也不允许 LINK（只允许 MOVE），返回 `DROPEFFECT_NONE`。
  - 空白区域不在此窗口命中（窗口区域 / 命中测试已穿透），若收到则返回 `DROPEFFECT_NONE`。
- **`DragLeave`**：清除目标态。
- **`Drop`**：清除目标态；取出 `CF_HDROP` 路径列表；调用 `add_paths_from_desktop(folder_id, paths)`（core 在真实文件夹内创建/复制快捷方式，方式 A）；**不打开弹窗**；把 `AddResult` 交给 Toast 服务显示结果（`toast.added_to_tile` 等，无撤销）。鼠标效果保持 COPY / LINK，确保资源管理器不会移动或删除原文件。
- 多选拖入按输入顺序处理；重复 / 不支持 / 嵌套 EasyFolder / 失败规则由 core 返回，覆盖层只做提示映射与展示。
- 仅处理文件系统路径；拖入对象若系统只提供虚拟 Shell 项（无 `CF_HDROP` 路径），返回 `DROPEFFECT_NONE` 或拒绝并在 Drop 时提示 `toast.unsupported_item`。
- 拖入期间不触发覆盖图标自身拖动；拖入完成后不改变图标位置。
- 已知平台限制：来自管理员权限进程的拖拽被 UIPI 阻止，应用层收不到，不做绕过。

## 7. Z 序管理器与桌面宿主

### 7.1 职责

让全部覆盖窗口始终位于**桌面宿主正上方、普通窗口正下方**（桌面可见时在桌面图标之上；有普通窗口覆盖时被普通窗口自然盖住）。只移动自己的覆盖窗口。

### 7.2 桌面宿主的确定（预研 S2）

- Windows 11 24H2+ 的桌面窗口层级与旧版不同（`Progman` 可能带 `WS_EX_NOREDIRECTIONBITMAP`，桌面图标视图与背景 `WorkerW` 结构变化）。识别逻辑全部封装在 `desktop/zorder.rs`，便于系统更新后单独修复；测试模式 / 调试日志记录宿主句柄、类名、样式。
- 只读识别宿主：通过 `FindWindow` / `EnumWindows` / `GetWindow` 读取类名、样式与子窗口关系，**不修改**宿主及其子树。不得依赖“向 Progman 发消息让它创建 WorkerW”的旧技巧。S2 实测本机 `Progman` 可见且含 `SHELLDLL_DefView`，可用；`SetWindowPos` 插入到宿主紧邻上方窗口（宿主 `GW_HWNDPREV`）之后覆盖层紧贴宿主上方。

### 7.3 修正策略

- 将覆盖窗口放到桌面宿主之上、紧邻桌面宿主（`SetWindowPos` 使用宿主上方窗口作为参照，不传 `HWND_TOPMOST`），保证所有普通窗口仍在其上方。
- **触发时机**（事件驱动 + 去抖 60–100ms）：覆盖层创建 / 显示；桌面成为前台或 `Win+D` / 显示桌面（只读 `SetWinEventHook` 或 `WM_SETTINGCHANGE` / 自定义消息）；Explorer 重启（宿主/视图句柄失效或桌面重新创建）；显示设置、DPI、任务栏工作区变化（`WM_DISPLAYCHANGE` / `WM_SETTINGCHANGE`）；覆盖层从隐藏恢复；覆盖图标位置变化或新建。
- 每次触发后先检查：桌面是否可见、覆盖窗口是否被桌面宿主遮挡或相对顺序错误；只有需要时才修正。无周期轮询；修正后打印 debug 日志。
- Explorer 重启：覆盖窗口是独立顶层窗口，进程内继续存在；宿主/视图失效时等待新的桌面宿主与 Shell 视图出现（事件触发 + 有限退避重试，禁止热循环），重新获取 `IFolderView2`、重读布局、重新应用隐藏状态并对齐覆盖层；`SHELLDLL_DefView` / `SysListView32` 不作为产品依赖。
- 工作区 / 显示器变化：重新枚举显示器，更新 / 创建 / 销毁覆盖窗口，重新读取桌面布局参数并夹紧到工作区。
- 虚拟桌面 / 任务视图：v1.0 不做虚拟桌面绑定（覆盖层在所有虚拟桌面可见）；切换后重新执行一次按需修正。若工具窗口会被任务视图展示或行为异常，按 S2 结论处理。
- 全屏应用 / 游戏：覆盖层不是置顶窗口，天然被盖住；不得为“找回图标”而抬升自身到普通窗口之上。

### 7.4 与动态壁纸软件共存

- EasyFolder 只修改自己的覆盖窗口与 EasyFolder 自身桌面项的隐藏属性/位置；对方（用户的动态壁纸软件）只修改它自己的壁纸窗口与必要的桌面树节点。任何一方都不得扫荡其它窗口的 Z 序。
- 若共存测试中壁纸消失 / 被覆盖图标盖住 / 两者轮流抢 Z 序：查 debug 日志确认是谁在动；涉及对方的逻辑由对方工作区修正（跳过 EasyFolder 窗口类，或只操作自己的窗口）；EasyFolder 不以更高频率抢回。
- 验收步骤见 09 第 4 节，必须用用户实际的动态壁纸软件做联调。

## 8. 显示 / 隐藏、真实图标恢复、多显示器与 DPI

- **`tilesVisible=true`（显示）**：读取当前桌面布局 → 对每个 EasyFolder 文件夹临时设置 `HIDDEN|SYSTEM` 并触发视图重过滤（真实图标隐藏）→ 显示覆盖层（按真实位置绘制）→ 触发 Z 序修正。若 `ShowSuperHidden=1` 导致隐藏失效，走降级（见下）。
- **`tilesVisible=false`（隐藏）**：隐藏覆盖层停止命中与拖放 → 清除所有 EasyFolder 文件夹的 `HIDDEN|SYSTEM`（恢复原始属性位）→ 触发视图重过滤 → 对每个 EasyFolder 项用保存的位置执行 `SelectAndPositionItems` + `SaveViewState()`（`SetRedraw(false/true)` 包裹避免闪动）→ 真实桌面文件夹图标恢复可见且位置保持。无“无图标”或双图标。
- **退出**：同隐藏流程（恢复真实图标与位置）后再 flush 并退出。**崩溃/强制结束**：文件夹保留隐藏属性；下次启动扫描包含隐藏目录，执行恢复流程（还原属性 → 等待出现 → 按 `meta.json.desktopFallback` 恢复位置 → 进入当前显示状态）。
- **新建**：真实文件夹由 core 在桌面创建；覆盖层读取其桌面位置并显示（若之前隐藏则自动 `tilesVisible=true`）。
- **外部变化**：监听 `FOLDERID_Desktop` 目录事件（`ReadDirectoryChangesW`，仅顶层）去抖后重扫 + 重读布局，同步外部新建 / 改名 / 删除 / 移动；忽略自身属性/快捷方式写入引起的事件。资源管理器内用户拖动/自动排列导致的位置变化通过重新读取对齐。
- **多显示器**：每显示器一个覆盖窗口，窗口矩形 = 该显示器工作区物理像素；坐标从桌面视图窗口（虚拟屏幕）映射到各显示器工作区（单屏已预研，多屏在阶段 2/3 真机补验）。拖动跨屏时按目标显示器工作区夹紧。
- **DPI / 图标大小变化**：重新读取 `GetViewModeAndIconSize` / `GetSpacing` / `GetCurrentFolderFlags` / 所有位置，重算图标像素尺寸与网格；重建覆盖表面与命中区域；标签按新 scale 重绘。
- **降级策略**：
  - `ShowSuperHidden=1`：不隐藏真实图标，覆盖层不绘制第二个图标，仅在真实图标矩形上保留透明命中区域（接管点击 / 右键 / 拖动；拖动通过 `SelectAndPositionItems` 移动真实图标）；记录日志。
  - `FWF_AUTOARRANGE` / 按名称排序：位置写回降级（不强行拖动保存位置），覆盖层跟随真实位置；记录日志。
- 覆盖窗口隐藏 / 销毁时注销 `RevokeDragDrop`，避免悬挂引用。

## 9. 性能与日志

- 目标：空闲 CPU ≈ 0%（无动画不重绘）；悬停 / 动画只重绘脏区域；覆盖窗口常驻内存 < 30 MB；图标位图按 `(图标, iconPx)` 缓存复用；桌面布局只在事件/拖动/显示变化时重读，不周期轮询。
- 拖动热路径（2026-12-23 起）：每个 `WM_MOUSEMOVE` 只移动 ghost 小窗口（`SetWindowPos`，约 150×140 px 表面），不重绘整屏、不整屏 `UpdateLayeredWindow`、不重建 `SetWindowRgn`；同几何情况下仅首帧渲染一次 ghost 精灵。悬停 / 按下 / 拖入目标 / 重命名高亮等状态切换只切换缓存精灵（每种状态首次渲染一次）。
- 日志（debug）：显示器拓扑变化、覆盖窗口创建 / 销毁、Z 序触发与修正原因、拖放结果、宿主切换、隐藏/恢复流程、位置回写与降级原因（auto-arrange / sort / ShowSuperHidden / 写回失败）。避免逐帧日志。每次拖动结束时汇总一行 `desktop: drop <id> cursor=… last_float=… release_float=… moves=N avg_move_us=X`；每次异步写回任务结束记录 `desktop: drop write-back job finished in N ms`。
- 错误恢复：覆盖窗口创建失败记录错误并继续运行其它显示器；单个图标加载失败用占位图；隐藏/位置恢复失败保留日志并在下次启动重试，不崩溃。

## 10. 预研与验收清单

预研（先做）：S-B1–S-B6 已完成并记录于 [spikes/S-B1-B6.md](./spikes/S-B1-B6.md)；S2/S3 结论保留于 [spikes/S2-S3.md](./spikes/S2-S3.md)。

功能验收（基础定位，对应交接 §10）：

- [ ] 启动后扫描桌面带 `.easyfolder\meta.json` 的文件夹；覆盖图标出现在真实桌面文件夹图标的同一位置，尺寸与当前桌面图标一致（大/中/小图标切换后保持），标签样式一致/近似，带 EasyFolder 标识，无双图标/重影。
- [ ] 单击覆盖图标打开弹窗（默认单击）；弹窗开着时单击同一图标关闭、单击另一图标原地切换；点击图标不抢焦点。
- [ ] 拖动覆盖图标：跟手、松手吸附资源管理器网格、不越界不遮任务栏、支持多显示器；目标格被占时选择最近空闲格不挤走其它图标；无旧位置残影；退出应用后真实文件夹图标仍在拖动后的位置；Explorer 重启 / Win+D / DPI 变化后恢复正确。
- [ ] 缩放 / 图标大小 / 隐藏文件 / 自动排列 / 按名称排序 / `ShowSuperHidden=1` 共存下行为明确、无残留隐藏状态、日志可追踪降级。
- [ ] 右键原生菜单：打开 / 重命名 / 删除简易文件夹正常；空白处右键仍是桌面菜单。
- [ ] 从桌面 / 资源管理器拖入快捷方式 / 文件 / 文件夹到覆盖图标：显示 COPY / LINK 效果、图标高亮；真实文件夹内生成/复制正确 `.lnk`/`.url`，原文件不动；重复 / 部分失败 / 虚拟 Shell 项 / 嵌套 EasyFolder 提示正确；桌面 Toast 不带撤销。
- [ ] 新建真实文件夹后覆盖层同步出现并短暂高亮；外部新建/改名/删除/移动同步覆盖层。
- [ ] 托盘隐藏 / 显示：隐藏时覆盖层消失且真实桌面图标恢复可见；显示时真实图标隐藏、覆盖层出现；不出现“无图标”或双图标。
- [ ] 退出应用：覆盖层消失、真实桌面图标可见、位置保持、配置/元数据 flush、托盘移除；`--autostart` 不显示弹窗/Toast、不抢焦点。
- [ ] 崩溃 / 强制结束（隐藏属性残留）后再次启动能恢复真实图标可见性并按 fallback 恢复位置；不留下永久隐藏的桌面图标。
- [ ] 普通最大化窗口盖住覆盖层；Win+D 后覆盖层回到桌面宿主上方、普通窗口下方；全屏游戏不被覆盖层打扰。
- [ ] 资源管理器重启后覆盖层仍可见、Z 序正确、无重复窗口泄漏；视图句柄变化后重新同步位置与隐藏状态。
- [ ] 多显示器：显示器断开/恢复、分辨率/缩放/任务栏位置变化后位置与命中正确，无崩溃。
- [ ] 24 小时挂机 / 反复 Win+D、切换壁纸：空闲 CPU ≈ 0%，无 Z 序往返日志风暴，无 GDI / 窗口句柄泄漏。
- [ ] 与用户的动态壁纸软件共存测试全部通过（见 09 第 4 节）。
