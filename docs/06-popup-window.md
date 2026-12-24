# 06 弹窗（M3 Popup）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 路线 B 自绘桌面图标）
> 对应模块：M3
> 依赖：[03 M0](./03-foundation-config.md)、[04 M1](./04-reference-launch-core.md)；定位锚点来自 [05 桌面覆盖层](./05-desktop-tile-layer.md)；契约见 [02](./02-architecture-and-contracts.md)。
> 定位重构后：弹窗展示**真实文件夹内条目**，`folderId = .easyfolder\meta.json 的 id`，锚点为 **EasyFolder 覆盖图标矩形**，尺寸写入 `meta.json.popup`。

## 1. 范围与分工

| 部分 | 技术 | 负责内容 |
|---|---|---|
| 弹窗窗口管理器 | Rust（`windows/popup*.rs`）+ Tauri 窗口 | 预创建 / 复用隐藏窗口、定位、尺寸记忆、最大化 / 还原、拖动与缩放配合、失焦关闭 / 延迟关闭 / 抑制关闭、切换文件夹、拦截最小化与系统关闭、`WS_EX_TOOLWINDOW` |
| 弹窗 UI | Vue 3 + TS + Pinia（`src/popup/**`） | 标题栏（含设置入口）、最大化 / 关闭按钮、网格、空状态、选中 / 双击启动、右键菜单、内部拖拽排序、外部拖入、「+」菜单、内联提示条、键盘操作、全局主题 / 圆角 / 图标大小适配 |

**非目标**：不实现托盘、重命名小窗、桌面级 Toast、应用选择器本体、设置窗口本体（M4 / M5）；不做搜索、批量多选；不做原生窗口树操作（Desktop 层）。全局外观（主题 / 边角 / 格内图标大小）由设置窗口与 `settings:changed` 驱动，弹窗只消费。

窗口 label 固定为 `popup`，Tauri 实例只有一个，启动时预创建并隐藏，**隐藏不销毁**，主进程退出时才销毁。

## 2. 窗口管理器（Rust）

### 2.1 窗口属性

- Tauri：`decorations:false`、`transparent:true`、`skipTaskbar:true`、`visible:false`、`resizable:true`、`minimizable:false`、`maximizable:false`（最大化由自绘按钮 + 本模块实现）、`shadow` 可按系统能力启用；Win32 追加 `WS_EX_TOOLWINDOW`。显示期间由管理器开启 `alwaysOnTop`，隐藏时立即取消。
- 不进入桌面窗口树；不修改桌面宿主。弹窗是普通顶层工具窗，只因“激活期间置顶 + 失焦即关”而短暂盖在普通窗口之上。
- 拦截系统最小化：`WM_SYSCOMMAND` 的 `SC_MINIMIZE` 直接吞掉；无系统菜单；`Win+↓` 不产生最小化状态（验收：窗口不消失、不最小化到任务栏）。
- 拦截系统关闭：`Alt+F4` / `CloseRequested` 转为隐藏弹窗（等同 `close_popup`），不允许销毁窗口实例。
- 创建后等待 WebView 加载完成（`on_page_load` 或前端 ready 信号）才允许打开；首个 `popup:open` 在加载完成后发送。

### 2.2 状态与内部字段

```text
HIDDEN ⇄ OPENING → OPEN ⇄ MAXIMIZED
                     │
                     └→ CLOSING → HIDDEN
```

管理器内部维护（不持久化）：

| 字段 | 说明 |
|---|---|
| `state` | `HIDDEN / OPENING / OPEN / MAXIMIZED / CLOSING` |
| `current_folder_id` | 当前展示的文件夹（`meta.json id`） |
| `custom_size` | 当前文件夹自定义尺寸（DIP）；最大化前的尺寸 |
| `pre_max_rect` | 最大化前的窗口尺寸与屏幕位置（物理像素），用于还原 |
| `modal_suppression_count` | 子系统窗口（原生文件 / 文件夹选择器、`app-picker`）打开期间 > 0；只允许成对增减，泄漏视为 bug |
| `deferred_close` | 失焦时因左键按下或外部拖拽而延迟的关闭状态 |
| `external_drag_active` | 前端通过 `popup_external_drag` 报告的 OS 拖拽进入状态 |
| `pending_switch_folder_id` | 延迟关闭期间点击另一个 EasyFolder 图标时请求切换的目标文件夹 |
| `launch_in_flight` | 可选；防止重复关闭 / 重入 |

### 2.3 打开 / 切换 `open_popup(folder_id)`

由 EasyFolder 覆盖图标单击触发（Desktop 层 → core 协调器 → M3）：

1. 若弹窗可见且 `current_folder_id == folder_id`：等同关闭（`close_popup()`）。
2. 若弹窗可见且是其它文件夹：**原地切换**——取消任何 `deferred_close`，更新 `current_folder_id`，按新文件夹尺寸与锚点重新定位 / 改尺寸（若之前在最大化，切换到新文件夹时退出最大化并回到自定义尺寸），保持窗口可见并聚焦，广播 `popup:open { folderId }`。不隐藏再显示，避免闪烁。
3. 若隐藏：进入 `OPENING`：
   - 读取文件夹 `meta.json.popup` 尺寸（DIP），夹到 `[320, 260] × [workArea.width, workArea.height]`（以覆盖图标所在显示器工作区为准；缺失/越界用默认 400×340）。
   - 计算位置（物理像素 → 设窗口矩形）：优先在 **EasyFolder 覆盖图标矩形**下方 8 DIP，左边与图标左侧对齐；下方空间不足则放图标上方 8 DIP；水平方向夹在工作区内。锚点取 Desktop 层的 `tile_rect(folder_id)`（覆盖图标矩形），不可用时居中于主屏。
   - 设尺寸、设位置、开启置顶、`show`、聚焦；状态 → `OPEN`；记录 `custom_size`；广播 `popup:open` 与 `popup:state { maximized:false }`。
4. 若 `folder_id` 不存在（不是带有效 `.easyfolder\meta.json` 的桌面文件夹，或已被删除）：不显示，记录日志，不弹窗。

**位置不记忆**：每次从 HIDDEN 打开都重新按第 3 步贴覆盖图标定位。

### 2.4 尺寸与最大化

- 调整大小：Rust 提供窗口可缩放（Tauri 边缘缩放或前端 `startResizeDragging` 八个方向手柄；以 S1 验证可行的方式为准），最小 320 × 260 DIP，最大为当前显示器工作区。缩放过程中由 Rust 监听窗口尺寸 / 移动事件；**停止变化约 200ms 或缩放结束后**把当前逻辑尺寸（DIP）经 core 写入该文件夹 `.easyfolder\meta.json` 的 `popup.width/height`（按元数据 id 识别），更新 `custom_size`。最大化状态下不写入。写入失败记录日志，不打断弹窗操作。
- 关闭弹窗 / 退出时强制 flush 未落盘的 `popup` 尺寸。
- 最大化 `toggle_popup_maximize`：
  - 进入：若当前不是最大化，记录 `pre_max_rect`；矩形设为弹窗**当前所在显示器的整个工作区**（物理像素；多显示器取窗口中心所在显示器）；状态 → `MAXIMIZED`；返回 `{ maximized:true }` 并广播 `popup:state`。
  - 还原：恢复 `pre_max_rect`（若显示器拓扑变化导致越界则夹到原工作区）；状态 → `OPEN`；返回 `{ maximized:false }` 并广播 `popup:state`。
  - 最大化期间：禁止标题栏拖动（由前端禁用 drag 区或管理器拦截移动）与边缘缩放；双击标题栏 / 按钮只做还原。
- 关闭时若处于最大化：直接隐藏；不把最大化状态或最大化后的尺寸写入元数据；下次打开用 `meta.popup` 的 `custom_size` 贴覆盖图标定位。
- 拖到另一台显示器后最大化：使用新显示器的工作区；还原回到该显示器上的 `pre_max_rect`。
- 缩放变化：保持逻辑 DIP 尺寸，重新夹紧；最大化时重新铺满新的工作区。

### 2.5 拖动

- 前端在标题栏空白区调用 `getCurrentWindow().startDragging()`（或 `data-tauri-drag-region`，以 S1 验证为准）；双击同一区域调用 `toggle_popup_maximize`。
- 用户可把弹窗拖到任意位置、任意显示器；位置仅在本次打开期间有效，不使用 Windows 保存的窗口位置，也不写入任何配置。
- 最大化期间不响应拖动。

### 2.6 关闭状态机（核心）

关闭入口与统一动作 `close_popup()`：隐藏窗口、取消置顶、状态 → `HIDDEN`、清空 `deferred_close / pending_switch / external_drag_active`，不销毁 WebView，flush 未落盘的弹窗尺寸。

| 触发 | 行为 |
|---|---|
| 点击关闭按钮 / 前端 `close_popup` | 直接 `close_popup()` |
| `Esc`（无菜单打开时） | 前端调用 `close_popup`，同左 |
| 启动成功（`launch_item` 返回成功） | 后端在命令完成时调用 `close_popup()`；前端无需再调用 |
| 启动被取消 / 失败 | 不关闭；前端显示内联提示 |
| 当前文件夹被删除 / 移出桌面（外部删除或应用内删除） | 后端订阅目录监听 / 删除事件，立即 `close_popup()` |
| `Alt+F4` / 系统关闭请求 | 转为 `close_popup()` |
| 窗口失焦（`WM_ACTIVATE` → `WA_INACTIVE`） | 进入下面的失焦判定 |

**失焦判定顺序**（每次失焦事件触发时）：

1. `modal_suppression_count > 0`：忽略本次失焦，保持打开。选择器 / 文件对话框结束时调用方按第 2.6 节末尾的焦点规则调用 `end_modal_suppression(focus_popup)`：焦点能回来就重新激活弹窗，用户已切到其它应用则让弹窗正常关闭。
2. 左键当前按下（`GetAsyncKeyState(VK_LBUTTON)` 高位为 1）：进入 `deferred_close`，启动短周期检测（约 25–30ms 轮询按键状态；非全局钩子，仅在延迟期间存在）。
   - 期间收到前端 `popup_external_drag { active: true }`（Tauri OS 拖入进入弹窗）→ 取消 `deferred_close`，标记 `external_drag_active = true`，弹窗保持打开；`active:false`（离开或放置结束）后，若弹窗仍可见且无按键按下，**不因这次失焦再关闭**，等下一次性失焦事件再判断。
   - 期间收到另一 EasyFolder 覆盖图标的 `open_popup(B)` → 取消 `deferred_close`，执行切换。
   - 检测到左键释放后，再等待一个短暂宽限（约 120–150ms，覆盖“松开瞬间才到达的 DragEnter / Drop 事件”）；宽限内若收到 `popup_external_drag { active: true }`、来自弹窗的 `add_paths` / `pick_and_add`（选取了项目）或 `open_popup` 则取消关闭；否则 `close_popup()`。
3. 左键未按下：直接 `close_popup()`（点击任务栏、其它窗口、桌面空白处）。

说明：

- 在弹窗内点击、滚动、拖拽排序、打开右键菜单、点击内联提示条按钮都不会使窗口失焦，不触发该逻辑。
- 打开原生文件 / 文件夹选择器（`pick_and_add`）与 `app-picker`（`open_app_picker` → 关闭）必须成对调用内部 `begin_modal_suppression()` / `end_modal_suppression(focus_popup)`。结束时：
  - 若焦点可以回到弹窗体系（选择器取消 / 确认完成、原生对话框返回且没有切走）→ `focus_popup = true`，将弹窗重新 `SetForegroundWindow`，保持打开且可继续操作。
  - 若用户在选择器 / 对话框期间已明确点击切换到其它应用窗口 → `focus_popup = false`，不抢回焦点；弹窗按一次普通失焦执行 `close_popup()`（若原生对话框是用户点击其它窗口而被动取消，同样适用）。
  `app-picker` 自身为置顶并拥有弹窗，保证显示在弹窗之上。
- `popup_external_drag` 是内部 IPC 命令（见 02 第 7.2 节）：前端在 Tauri `onDragDropEvent` 的 enter/over 时传 `active:true`，在 leave / drop 处理完成后传 `active:false`。如果 Rust 侧已经直接收到 Tauri 窗口拖放事件，也应在同一状态机中取消延迟关闭，但前端命令必须保持可用。

### 2.7 与其他模块的协作接口

- 供 Desktop 层 / core 调用：`open_popup(folder_id)`、`close_popup()`、`is_visible() -> Option<folder_id>`。
- 供 M4 / M5 调用：`begin_modal_suppression()` / `end_modal_suppression(focus_popup: bool)`（成对、内部、计数）；`refocus_popup()`。
- 订阅 core 领域事件：`FolderDeleted(folder_id)`（当前文件夹则关闭）、`FolderRenamed`（更新当前文件夹标题 / 内容，前端收到 `folder:updated` 后刷新；管理器无需关窗）、`FoldersChanged`、目录监听引起的 `folder:updated`（`reason = external`）。
- 监听窗口消息：`WM_ACTIVATE`、`WM_SYSCOMMAND`、尺寸 / 移动、显示器变化；`CloseRequested` 事件拦截。

## 3. 弹窗 UI（Vue）

### 3.1 视觉基线

- 尺寸：默认 400 × 340 DIP；最小 320 × 260 DIP；裁剪溢出；无系统边框。窗口边角由全局设置 `settings.popupCorners` 控制：`rounded` = 12 DIP 圆角（默认），`square` = 0（直角）。
- 主题由全局设置 `settings.theme` 控制（`system | light | dark | depth | transparent`，默认 `system` 按 `prefers-color-scheme` 解析）。`light` / `dark` 沿用下表；`depth`（景深）为半透明深蓝玻璃质感 + 柔和光斑渐变；`transparent`（透明）为更通透的桌面融合（低不透明度底 + 文字阴影/描边，保持可读性）。所有窗口通过 `<html data-theme>` 切换 token，`src/shared/appearance.ts` 在挂载前读取 `get_settings` 并监听 `settings:changed` 实时刷新。
- 颜色 token（`src/shared/styles/tokens.css`，浅色 / 深色；另有 `depth` / `transparent` 变体）：

| token | 浅色（light） | 深色（dark） |
|---|---|---|
| `--ef-bg` / `--ef-window-bg` | `#f7f7f9` | `#202024` |
| `--ef-panel` | `#ffffff` | `#2a2a30` |
| `--ef-surface-hover` | `rgba(0,0,0,0.06)` | `rgba(255,255,255,0.08)` |
| `--ef-surface-selected` | `rgba(0,120,212,0.14)` | `rgba(10,132,255,0.28)` |
| `--ef-text` | `#1c1c1e` | `#f5f5f7` |
| `--ef-text-secondary` | `#6b6b70` | `#a1a1aa` |
| `--ef-border` | `rgba(0,0,0,0.08)` | `rgba(255,255,255,0.10)` |
| `--ef-accent` | `#0a84ff` | `#4da3ff` |
| `--ef-danger` | `#c42b1c` | `#ff6b6b` |

- 字体：`Segoe UI Variable` / `Microsoft YaHei UI`，标题栏 14 px / 600，项目标签 12 px / 400，行高 16 px。
- 布局：标题栏高 40 DIP；内容区内边距 12 DIP；网格单元宽度随图标大小自适应（`calc(var(--ef-grid-icon) + 36px)`），图标边长取全局设置 `settings.gridIconSize`（32–72 DIP，默认 48），单元间距 8 DIP；滚动条为细样式并预留空间，避免内容横向跳动。

### 3.2 组件结构（建议）

```text
src/popup/
  PopupRoot.vue          事件监听、invoke 封装、窗口级快捷键
  stores/folder.ts       Pinia：folderId/name/items/selectedId/maximized/launchingId/inlineToast/contextMenu
  components/
    TitleBar.vue         名称、设置（齿轮）、+、最大化/还原、关闭；拖动区；双击最大化
    FolderGrid.vue       空状态 / 网格、选中、双击、键盘导航、内部拖拽排序
    FolderItem.vue       图标、名称、失效态、选中/悬停/拖拽态
    ContextMenu.vue      项目 / 空白处右键菜单，定位夹在窗口内
    DropOverlay.vue      OS 拖入高亮与提示
    InlineToast.vue      底部提示条（无撤销按钮）
```

### 3.3 标题栏

- 从左到右：文件夹名称（占主要宽度，单行省略，`title` 完整名，不可编辑）、设置按钮（齿轮，提示 `popup.settings`，调用 `open_settings`）、`+` 按钮（28 × 28 可点击区，提示 `popup.add`）、最大化 / 还原按钮、关闭按钮（各 36 × 32 可点击区，内联 SVG，悬停底色，关闭按钮悬停红底）。
- **没有最小化按钮**。
- 名称右侧到按钮左侧的空白为拖动区：`mousedown` 左键且非最大化时调用 `startDragging()`；双击切换最大化（需阻止系统默认双击最大化行为）；最大化时禁用拖动。注意可点击按钮、`+` 区域不能触发拖动。
- `+` 菜单（点击后在按钮下方弹出，点击外部 / `Esc` 关闭）：`添加文件…` → `pick_and_add({mode:"files"})`；`添加文件夹…` → `pick_and_add({mode:"folders"})`；1.1 增加 `添加应用…` → `open_app_picker({folderId})`。菜单打开时按 `Esc` 只关菜单。

### 3.4 状态与数据流

1. 挂载后注册：`popup:open`、`popup:state`、`folder:updated`；监听 `onDragDropEvent`；加载完成后通知 Rust 就绪（若 M0 约定 ready 信号）。
2. 收到 `popup:open { folderId }`：记录 `folderId`（= 元数据 id），设置 `maximized=false`，调用 `folder_detail({folderId})` 填充 store；清空选中、右键菜单、内联提示；重置滚动到顶部。
3. 收到 `folder:updated`：若 `folderId` 匹配，去抖 50ms 后重新调用 `folder_detail`（保持当前选中 id 若仍存在；新项默认不选中；保持滚动位置尽量稳定）。`reason` 为 `rename` / `external` 时名称与条目随之更新；`delete` 时关闭弹窗（由后端触发 `close_popup`，前端忽略后续刷新）。
4. 收到 `popup:state { maximized }`：更新按钮图标 / 无障碍标签与状态；最大化时网格自适应即可。
5. 每次打开时不自动选中任何项；键盘 `Tab` 焦点进入网格后方向键才移动选中项（避免打开弹窗就出现醒目的选中框）。鼠标点击后才显示选中态。

### 3.5 网格与项目

- 内容来自 `FolderDetail.items`（真实文件夹顶层条目，排除 `.easyfolder`）：`.lnk` / `.url`（`kind="link"`）、普通文件（`file`）、文件夹（`folder`）；外部对真实文件夹的直接修改由目录监听广播 `folder:updated`（`reason:"external"`）刷新。
- 网格：`display:grid`，列宽自适应（`repeat(auto-fill, minmax(84px, 1fr))` 或等价），每个单元包含 48 DIP 图标与最多 2 行标签；内容超出纵向滚动。
- 图标 `<img draggable="false" :src="item.iconUrl">`；失效项灰化（`filter: grayscale(1); opacity: .55`）并在图标右下角显示小角标；状态文案用 `title` 与无障碍标签（`item.missing` / `item.app_missing`）。
- 单击：选中；双击：启动。双击判定按浏览器原生 `dblclick`，同时 `launchingId` + 600ms 时间戳防抖避免三次点击触发两次启动。
- 启动：`launch_item({folderId, itemId})`（`itemId` = 条目文件名）：
  - 成功：后端关闭弹窗；前端无需额外动作。
  - `LAUNCH_CANCELLED`：内联提示 `popup.toast.launch_cancelled`（info），不刷新也不关窗。
  - `TARGET_MISSING` / `LAUNCH_FAILED`：内联提示错误文案，并重新调用 `folder_detail` 刷新失效态。
- 内部拖拽排序：在项目上按住左键移动超过 6 DIP 进入拖拽；拖拽期间显示半透明拖拽影像与插入指示线，不显示选中态；松手若顺序变化则乐观更新本地顺序并调用 `reorder_items({folderId, orderedIds})`（`orderedIds` 为条目文件名；失败则回滚并重新拉取）；写入 `meta.json.itemOrder`；不得触发启动、右键菜单或外部 drop。使用 pointer events + `setPointerCapture`（捕获在条目元素上，指针移出弹窗仍能收到 `pointerup`），不用 HTML5 Drag and Drop（避免与 OS 文件拖放混淆）。
- **拖出到桌面（移动）**：拖拽中指针移出弹窗（`pointerup` 的视口坐标在 `[0, innerWidth) × [0, innerHeight)` 之外）即判定为拖到桌面：调用 `move_item_to_desktop({folderId, itemId})`，把真实条目从 EasyFolder 文件夹移到桌面顶层并保持文件名；成功后刷新列表并提示 `popup.toast.moved_to_desktop`；桌面已有同名项目时后端返回 `DUPLICATE_NAME`，保持原条目并提示错误（不覆盖、不删除）。
- **Ctrl + 拖出到桌面**：松手时按住 Ctrl 则调用 `copy_item_shortcut_to_desktop({folderId, itemId})`：文件夹内原条目保留，桌面得到一份快捷方式（`.lnk`/`.url`/`.appref-ms` 复制文件本身；文件/文件夹生成新 `.lnk`；重名使用 `名称 (2)` 后缀）；提示 `popup.toast.shortcut_copied`。
- 移除：右键「从文件夹移除」或 `Delete`（有选中项时）→ `remove_items({folderId, itemIds})` → 后端删除快捷方式 / 将普通文件或文件夹移入回收站；广播 `folder:updated`，前端刷新并显示内联提示「已移除 N 项」（不提供应用内撤销）。原目标不受影响。
- 失效项仍可选中、打开（会报错并提示）、移除；「打开所在位置」对 `kind === "shellApp"` 禁用（除非 1.1 实现定位）。
- 不允许把 EasyFolder 文件夹作为项目加入（真实文件夹内出现含 `.easyfolder` 的目录时也拒绝/忽略，新增入口拒绝）。

### 3.6 空状态

- 居中：通用文件夹占位图形、标题 `popup.empty.title`、说明 `popup.empty.hint`（把桌面图标拖到图标上，或从下面添加）、按钮：
  - v1.0：`添加文件…`（primary）、`添加文件夹…`；点击分别调用 `pick_and_add`。
  - 1.1：增加 `添加应用…`（次按钮），调用 `open_app_picker`。
- 空状态下仍支持外部拖入（整块区域为放置目标）。

### 3.7 外部拖入

- 监听 Tauri `onDragDropEvent`：
  - `enter` / `over`：显示 `DropOverlay`（淡色描边 + “松手添加到「{name}」”提示）；首次进入时调用 `popup_external_drag({active:true})` 取消可能的延迟关闭。
  - `leave`：隐藏覆盖层，调用 `popup_external_drag({active:false})`。
  - `drop`：隐藏覆盖层；取出 `paths`；若为空则调用 `popup_external_drag({active:false})` 并结束；否则调用 `add_paths({folderId, paths, origin:"popup-drop"})`（后端在真实文件夹内创建/复制快捷方式），处理结果并显示内联提示，最后调用 `popup_external_drag({active:false})`。
- 结果提示（无撤销按钮）：
  - `added.length > 0`：`popup.toast.added`（1.1 若全为应用用 `popup.toast.added_apps`）。
  - 仅重复：`这些项目已在文件夹中`（`toast.duplicate_only`）。
  - 仅失败 / 部分失败：按 `added → 重复 → 拒绝` 顺序给出简洁提示；拒绝原因映射 `UNSUPPORTED_ITEM → 暂不支持添加这个系统项目`、`NESTED_FOLDER → 不能把简易文件夹添加到另一个简易文件夹中`、`SHORTCUT_COPY_FAILED → 快捷方式添加失败`、`ACCESS_DENIED / NOT_FOUND → 无法访问该项目`；多项不同原因时显示第一条具体原因或通用失败，不堆叠多条提示。
- 拖入完成弹窗保持打开；不自动滚动到底部（可选轻微提示新增数量）。

### 3.8 右键菜单

- 自定义 HTML 菜单（非原生），根据鼠标位置定位并在弹窗视口内夹紧；`role="menu"`，打开后焦点在菜单内，`Esc` / 点击菜单外 / 滚动 / 窗口失焦前先关闭。
- 项目菜单：`打开`、`打开所在位置`、分隔线、`复制快捷方式到桌面`、`移到桌面`、分隔线、`从文件夹移除`（危险样式）。点击「打开」等同双击启动；「复制快捷方式到桌面」调用 `copy_item_shortcut_to_desktop` 并保留文件夹内原条目；「移到桌面」调用 `move_item_to_desktop`（等同把条目拖出弹窗）。
- 空白菜单：`添加文件…`、`添加文件夹…`、1.1 增加 `添加应用…`。
- 菜单定位与弹窗滚动：菜单打开时锁定背景滚动或随滚动关闭（简单起见：内容区滚动时关闭菜单）。
- 点击菜单项后先关闭菜单再执行命令。
- 不提供「新建简易文件夹」或任何会创建嵌套 EasyFolder 的菜单项。

### 3.9 内联提示条

- 位置：弹窗底部居中，浮在网格之上（不挤压布局），高约 36–40 DIP，圆角 10 DIP，深色底 / 浅色字（或按主题反色），仅显示文本（**无撤销按钮**；旧 `InlineToast` 的撤销逻辑移除）。
- 同时最多一条；新提示替换旧提示；`info` / `error` 约 3–5 秒自动消失；悬停暂停可选（非必需）。
- 纯前端状态管理：不调用 `undo_action` / `dismiss_action`，不依赖后端令牌。
- 内联提示条不通过 `popup_external_drag` / 窗口失焦影响弹窗；它是弹窗 DOM 的一部分。
- 失败 / 权限类错误（如启动失败、添加失败）同样用内联提示；`UNDO_EXPIRED` 等旧撤销相关文案不再存在。

### 3.10 键盘与无障碍

- `Esc`：优先关闭右键菜单 / `+` 菜单；否则调用 `close_popup()`。
- 网格有焦点时：方向键移动选中项（跨行按列数计算），`Home/End` 首尾，`Enter` 启动选中，`Delete` 移除选中，`PageUp/PageDown` 滚动一屏。
- 关闭 / 最大化 / `+` 按钮为真实 `<button>`，带 `aria-label`（使用 01 第 11 节文案）；网格 `role="grid"`、单元 `role="gridcell"` 或列表语义，选中态 `aria-selected`；图标有替代文本（名称 + 状态）。
- 焦点环可见（`:focus-visible`），不因鼠标点击出现多余焦点框；图标 `user-select: none`。

## 4. IPC 使用清单（与 02 第 7 节对齐）

| 场景 | 调用 |
|---|---|
| 加载 / 刷新内容 | `folder_detail({folderId})` |
| 关闭按钮 / Esc | `close_popup()` |
| 最大化 / 还原 | `toggle_popup_maximize()`；状态由事件 `popup:state` 与返回值同步 |
| 启动 | `launch_item({folderId, itemId})`（itemId = 条目文件名） |
| 打开所在位置 | `open_item_location({folderId, itemId})` |
| 移除 | `remove_items({folderId, itemIds})`（无应用内撤销） |
| 排序 | `reorder_items({folderId, orderedIds})`（写入 `meta.json.itemOrder`） |
| 外部拖入 | `popup_external_drag({active})` → `add_paths({folderId, paths, origin:"popup-drop"})` |
| 「+」/ 空状态添加文件或文件夹 | `pick_and_add({folderId, mode})` |
| 添加应用（1.1） | `open_app_picker({folderId})` |

前端只依赖 02 定义的命令 / 事件与 `src/shared/ipc.ts`；不直接访问文件系统、不调用 Shell。

## 5. 预研关注点（S1 / S4 与本次新增）

- 历史：S1（Tauri 2 无边框透明窗口、边缘缩放、自绘最大化、`WS_EX_TOOLWINDOW`、失焦 + 左键按住延迟关闭）与 S4（OS 拖放 + 选择器抑制）已在 M3/M4 落地，继续保持。
- 本次新增适配：弹窗定位锚点改为 EasyFolder 覆盖图标矩形（`tile_rect` 返回覆盖图标矩形）；`folderId` 来自 `.easyfolder\meta.json`；弹窗内容来自真实目录（外部修改由目录监听触发 `folder:updated`）；尺寸写入元数据而非配置；移除/关闭与桌面图标隐藏/恢复流程不冲突。
- 删除/重命名真实文件夹时弹窗正确关闭或刷新；桌面图标隐藏属性变化不影响弹窗显示。

## 6. 验收清单（M3）

窗口管理（Rust）：

- [ ] 单击 EasyFolder 覆盖图标打开：弹窗出现在覆盖图标下方 8 DIP 且水平夹在工作区内；下方不够时翻到上方；位置不写入配置，重开仍回到图标旁。
- [ ] 弹窗开着时点同一覆盖图标关闭、点另一覆盖图标原地切换（不闪烁、不重新创建窗口）。
- [ ] 调整大小：边缘 / 角落可拖动，最小 320 × 260，最大不超工作区；松手约 200ms 后写入该文件夹 `.easyfolder\meta.json` 的 `popup`；重开保持尺寸；最大化 / 还原不破坏自定义尺寸；关闭时最大化状态不持久化。
- [ ] 最大化铺满弹窗当前所在显示器工作区（不遮任务栏）；拖到另一显示器再最大化作用于新显示器；还原回最大化前位置 / 尺寸。
- [ ] 标题栏可自由拖动到任意位置、跨显示器；无最小化按钮，`Win+↓` / `Alt+Space` / `Alt+F4` 不产生最小化或销毁窗口。
- [ ] 不出现在任务栏与 Alt+Tab；不因点击弹窗内部而失焦关闭；关闭后隐藏不销毁。
- [ ] 点击弹窗外部（左键未按下时）立即关闭；点击外部且左键按住时延迟到释放再关；从桌面 / 资源管理器拖入的过程中不提前关闭；拖入完成后保持打开。
- [ ] 文件 / 文件夹选择器与应用选择器打开期间弹窗不关闭；取消 / 完成后弹窗仍可见并可操作。
- [ ] 启动成功自动关闭；UAC 取消或启动失败不关闭。
- [ ] 当前文件夹被删除 / 移出桌面（应用内或外部）时弹窗关闭。
- [ ] 窗口打开 / 关闭 / 切换 / 尺寸写入 / 延迟关闭 / 抑制计数在 debug 日志中可追踪；连续开关 100 次无窗口 / WebView / 内存泄漏。

UI（Vue）：

- [ ] 空状态显示文案与按钮，v1.0 不含「添加应用…」，1.1 含；按钮调用正确。
- [ ] 内容来自真实文件夹顶层条目（`.lnk` / `.url` / 普通文件 / 文件夹），不显示 `.easyfolder`；外部新增/删除/改名后自动刷新。
- [ ] 网格自动列数、滚动正常；0 / 1 / 多项目、长名称两行省略且悬停显示全名；失效项灰化且不崩溃。
- [ ] 单击仅选中、双击启动；600ms 内重复双击不重复启动；`Enter` / 方向键 / `Delete` 行为符合 3.10。
- [ ] 右键项目 / 空白菜单内容正确、定位不越界、`Esc` 先关菜单再关弹窗；「打开所在位置」对 `shellApp` 禁用；无嵌套创建入口。
- [ ] 内部拖拽排序不触发启动 / 右键 / 外部拖入；松手后顺序写入 `meta.json.itemOrder`，重启应用后保持；失败时回滚。
- [ ] 从桌面 / 资源管理器拖入：高亮覆盖层、添加后保持打开、内联提示正确（无撤销按钮）；真实文件夹内生成/复制快捷方式（原文件不动）；重复 / 不支持 / 嵌套 / 失败提示正确。
- [ ] 「+」菜单与空状态添加文件 / 文件夹：多选、取消、添加成功均正确；添加后保持打开；添加的是真实文件夹内快捷方式。
- [ ] 移除项目删除快捷方式（普通文件/文件夹移入回收站），原目标不受影响；提示条单实例、自动消失、新替旧。
- [ ] 跟随系统深浅色切换即时更新；对比度与可读性正常；`+` 菜单 / 右键菜单 / 提示条在最小尺寸 320 × 260 下不溢出。
