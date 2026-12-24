# 07 托盘、重命名小窗、提示条与选择器（M4 Tray / Transient UI）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 路线 B 自绘桌面图标）
> 对应模块：M4
> 依赖：[03 M0](./03-foundation-config.md)、[04 M1](./04-reference-launch-core.md)；Tauri 窗口通过 `popup` 窗口管理器协作（[06](./06-popup-window.md)）；锚点来自 [05 桌面覆盖层](./05-desktop-tile-layer.md)；契约见 [02](./02-architecture-and-contracts.md)。

## 1. 范围

M4 负责除弹窗与桌面覆盖层之外的所有系统级入口与临时小窗：

1. 系统托盘：图标、左键切换覆盖层显示 / 隐藏、右键菜单；「新建简易文件夹」创建桌面真实文件夹 + 元数据。
2. 开机自启（`HKCU\...\Run`）与菜单状态同步。
3. 首次启动引导提示。
4. 重命名小窗（Tauri label `rename`）与覆盖图标高亮联动；重命名真实文件夹目录。
5. 桌面提示条（Tauri label `toast`），承载覆盖图标拖放添加结果、迁移/恢复错误、首次引导、删除失败等（**不提供应用内撤销按钮**）。
6. 原生文件 / 文件夹选择器（`pick_and_add`）与弹窗自动关闭抑制；确认后在真实文件夹内创建快捷方式。
7. 全局设置窗口（Tauri label `settings`）：从托盘「设置…」或弹窗标题栏齿轮打开；修改全局主题（跟随系统 / 浅色 / 深色 / 景深 / 透明）、弹窗边角（圆角 / 直角）、文件夹内图标大小（32–72 px）、专属文件夹图标开关、开机自启、恢复默认外观；设置持久化到 `config.json` 并实时同步到所有窗口与桌面文件夹。

**非目标**：不实现覆盖层绘制 / 点击 / 拖动 / 网格（Desktop / Native）；不实现弹窗 UI 与弹窗内提示条（M3）；不实现应用选择器（M5）；不实现文件夹扫描 / 元数据 / 回收站删除 / 快捷方式核心逻辑（core）。

## 2. 窗口与预创建

| 窗口 | Tauri label | 初始尺寸（DIP） | 可缩放 | 预创建 |
|---|---|---|---|---|
| 重命名小窗 | `rename` | 340 × 160 | 否 | 启动时创建并隐藏 |
| 提示条 | `toast` | 360 × 56（single）；360 × 112（onboarding） | 否 | 启动时创建并隐藏 |
| 设置窗口 | `settings` | 720 × 680 | 否 | 首次 `open_settings` 时在后台线程按需创建并显示；关闭仅隐藏，复用；不置顶、不因失焦关闭 |

- 三者共用 M0 公共窗口 helper：`decorations:false`、`transparent:true`、`skipTaskbar:true`、`WS_EX_TOOLWINDOW`（不进任务栏 / Alt+Tab）、初始 `visible:false`；重命名小窗与提示条显示期间临时开启 `alwaysOnTop`，隐藏时取消；设置窗口不置顶。
- 隐藏不销毁，复用同一个 WebView2 实例；页面监听 `rename:open` / `toast:open` / `toast:close` / `settings:changed` 事件。设置窗口首次创建通过后台线程调用 `create_tool_window`，避免在 UI 线程同步创建 WebView2 导致事件循环阻塞。
- 设置窗口打开时居中于主显示器工作区；`Esc` 或右上角关闭按钮调用 `close_settings` 隐藏。所有窗口挂载前读取 `get_settings` 应用全局外观，之后监听 `settings:changed` 实时刷新。
- 窗口定位由 Rust 完成，基于覆盖图标锚点 `tile_rect(folderId)`（DIP，EasyFolder 覆盖图标矩形）与显示器工作区；定位结果夹在工作区内，**不遮挡任务栏**。`tile_rect` 不可用（图标临时无效）时回退到工作区固定位置。
- 不在配置中记住任何位置；每次显示按锚点重新计算。

## 3. 系统托盘

### 3.1 图标与交互

- 图标：随安装包内置；悬停提示 `EasyFolder`（`tray.tooltip`）。
- **左键单击**：切换 `settings.tilesVisible`（经 core 持久化并广播），通知 Desktop 层显示 / 隐藏覆盖层与真实桌面图标（隐藏时真实图标恢复可见）；不打开任何窗口。
- **右键**：弹出菜单（原生托盘菜单，文案 key 见 01 第 11 节）：
  1. `新建简易文件夹`（`tray.new_folder`）
  2. 分隔线
  3. `显示桌面磁贴`（`tray.show_tiles`，复选，反映 `tilesVisible`）
  4. `开机自启`（`tray.autostart`，复选，反映实际注册表状态）
  5. `设置…`（`tray.settings`，打开全局设置窗口）
  6. 分隔线
  7. `退出`（`tray.quit`）

### 3.2 菜单动作

- **新建简易文件夹**：调用 core `create_folder()`；core 在桌面顶层创建真实文件夹（默认名 `新建文件夹`，与桌面任意项重名时按 Windows 习惯 `新建文件夹 (2)`…递增，不覆盖已有项）+ 隐藏 `.easyfolder\meta.json`，设置 `tilesVisible=true`，并让 Desktop 层读取新图标位置绘制覆盖图标；覆盖图标短暂高亮。M4 不弹重命名框、不弹 Toast（首次引导除外）。
- **显示桌面磁贴**：切换 `tilesVisible`，更新 core 配置并广播；Desktop 层据此隐藏覆盖层并**恢复真实桌面文件夹图标可见性与位置**（`tilesVisible=false`），或读取位置、临时隐藏真实图标并显示覆盖层（`tilesVisible=true`）；菜单勾选即时刷新。左键单击走同一逻辑。
- **开机自启**：见第 4 节。
- **设置…**：调用 `windows::settings::open` 显示设置窗口（已创建则居中/显示/聚焦复用）；窗口内直接修改设置，调用 `update_settings`（写入 `config.json`，必要时同步注册表/文件夹图标，并广播 `settings:changed`）。
- **退出**：见第 7 节。

### 3.3 状态同步

- 托盘菜单的勾选状态由 Rust 状态驱动（`tilesVisible`、实际自启动状态）；菜单打开 / 状态变化后更新。M4 订阅 core 的设置变更事件，避免左键切换后菜单勾选滞后。
- 菜单对象在启动时创建一次，不随文件夹增删重建。

## 4. 开机自启与启动恢复

- 注册表位置：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`，值名 `EasyFolder`，值数据为 `"<当前 exe 绝对路径>" --autostart`（路径带引号）。不写 HKLM，不需要管理员。
- 启动时读取实际注册表状态，与配置 `settings.autostart` 对齐：以注册表为准更新配置（值存在即视为启用；exe 路径变化在下次切换时重写为当前路径）。
- 切换「开机自启」：勾选 → 写入 / 覆盖值；取消 → 删除值。写注册表成功后再更新 core 配置与菜单勾选；失败（极少见）保持原状态并显示错误 Toast（`toast.autostart_failed`）。
- `--autostart` 启动：不显示弹窗、重命名框、Toast（配置损坏的致命提示除外），不主动抢焦点；首次初始化和覆盖层显示照常；启动扫描需处理上次崩溃遗留的 `HIDDEN|SYSTEM` 属性文件夹（恢复属性与 fallback 位置后再按 `tilesVisible` 进入运行态）。
- 登录启动时如上次异常退出：Desktop/core 启动恢复流程确保不留下永久隐藏的桌面图标。

## 5. 首次启动与引导

- 启动编排（03 第 7 节）在 Desktop 层就绪后调用 core `ensure_first_run_folder(mode = interactive | autostart)`：
  - 在桌面顶层创建真实文件夹「新建文件夹」+ `.easyfolder\meta.json`；返回 `Created { folder_id, show_onboarding: bool }`。`show_onboarding` 为真时调用本模块 Toast 服务显示引导：`layout:"onboarding"`，标题 `onboarding.title`，两行 `onboarding.line1` / `onboarding.line2`，`tone:"info"`，`durationMs: 8000`，无按钮。
  - 引导 Toast 定位：覆盖图标上方 8 DIP（上方不够则下方），水平居中于图标，夹在工作区内；不抢焦点。
  - `firstRunDone` 与 `onboardingDone` 由 core 在创建默认文件夹的同一事务中置真并返回 `show_onboarding`；M4 只按返回值展示，不重复写配置，即使用户立即关掉或展示失败也不再重复引导。
  - `--autostart` 或夹具模式不显示引导（由 core 返回 `show_onboarding:false` 控制）。
- 用户首次与覆盖图标交互（点击 / 拖动 / 拖入）时可立即隐藏引导（可选加分项，不影响验收）。
- 配置 / 迁移恢复提示（`recovery_notice`）：启动完成后显示 `tone:"error"` 的单行 Toast——从备份恢复用 `toast.backup_restored`，回退默认设置用 `toast.config_recovered`，旧配置部分迁移失败用 `toast.migration_partial`；锚定主屏右下角工作区上方，持续 8000ms。多处错误只展示第一条，其余写日志。

## 6. 重命名小窗

### 6.1 打开流程

1. 用户在覆盖图标右键菜单选择「重命名」→ Desktop 层调用 core `request_rename(folderId)` → M4 收到内部请求。
2. M4 从 core 取文件夹当前名称，取覆盖图标锚点 `tile_rect(folderId)`，计算窗口位置：
   - 尺寸 340 × 160 DIP；优先放在覆盖图标下方 8 DIP，水平居中于图标；下方超出工作区则放到上方 8 DIP；四周夹在工作区内。
   - 通知 Desktop 层将对应覆盖图标置为重命名高亮（`set_tile_highlight(folderId, true)`）。
3. 显示 `rename` 窗口并聚焦；通过 `rename:open { folderId, currentName }` 告知前端；临时开启 `alwaysOnTop`。
4. 同一时间只重命名一个文件夹；若窗口已打开时又收到新请求，直接切换到新目标（旧目标取消高亮）。

### 6.2 小窗 UI 与校验

```text
┌─ 重命名简易文件夹 ────────────── ✕ ┐
│  [ Visual Studio Code            ]  │
│  1–24 个字符                        │
│                      [ 取消 ] [ 确定 ] │
└─────────────────────────────────────┘
```

- 打开时输入框自动聚焦，文本**全选**，直接输入即替换；保留标准光标、选择、剪贴板与中文输入法（WebView2 原生行为）。
- 输入框 `maxlength` 不作为唯一约束；实时用 JS 计算去首尾空白后的 Unicode 字符数（与后端 `chars().count()` 一致）与控制字符；输入过程中的校验：
  - 去空白后为空 → 提示 `rename.error.empty`，`确定` 禁用。
  - 超过 24 字符 → 提示 `rename.error.too_long`，`确定` 禁用。
  - 含 `< > : " / \ | ? *`、控制字符 / 换行、系统保留名（`CON`、`PRN`、`AUX`、`NUL`、`COM1`–`COM9`、`LPT1`–`LPT9`，大小写不敏感）、以空格或点结尾 → 提示 `rename.error.invalid_name`，`确定` 禁用；换行/控制字符输入时替换为空格或直接过滤。
  - 其余显示提示 `rename.hint`。
  - 注意：UI 的 1–24 字符上限只约束应用内重命名；用户在资源管理器里改成更长的名称仍可正常显示与同步。
- 初次输入不显示重名错误；提交时若后端返回 `DUPLICATE_NAME`，在提示区显示 `rename.error.duplicate`，`确定` 保持可用（用户修改后实时清除错误、恢复提示），窗口不关闭。
- `确定` 仅在合法且非提交中可用；`Enter` 等同点击 `确定`（输入法组合中按 Enter 不触发提交）；提交中禁用按钮防止重复调用。
- `取消`、`Esc`、点击小窗外部（失焦）、右上角 `✕`：关闭窗口，不保存，不调用后端。
- 名称未变化时点击 `确定`：直接关闭窗口，不重命名（后端同样返回成功且不写盘）。
- 保存成功：隐藏窗口、取消置顶、取消覆盖图标高亮；core 重命名真实文件夹目录（保留 `meta.json id`），广播 `folder:updated`（`reason:"rename"`）驱动覆盖层与弹窗标题刷新。失败（`IO_ERROR`、`INVALID_NAME`、`DUPLICATE_NAME` 等）：保持窗口打开并显示对应错误提示。
- 外部在资源管理器改名：目录监听同步覆盖层与弹窗；若 `rename` 小窗正打开同一文件夹且名称已变化，可关闭或保持原值（不覆盖用户正在输入的内容，简单处理：不自动刷新输入框）。

### 6.3 关闭与高亮清理

任何关闭路径（保存成功、取消、Esc、失焦、目标文件夹被删除/删除流程触发）都必须：取消防抖计时器、清除 `folderId`、隐藏窗口、关闭置顶、调用 `set_tile_highlight(folderId, false)`（若文件夹已不存在则忽略）。用 RAII / 统一 `close_rename()` 函数保证不泄漏高亮。

## 7. 退出

托盘「退出」→ M4 协调退出：

1. 标记退出中，不再接受新的托盘 / IPC 操作。
2. 若重命名 / Toast 可见：直接隐藏（不保存未提交内容）。
3. 若原生选择器打开：取消它并等待其返回（避免线程悬挂）。
4. 若 `app-picker` 打开（1.1）：关闭。
5. 调用 M3 的关闭接口隐藏弹窗。
6. 调用 Desktop 层退出恢复流程：隐藏覆盖层，**清除所有 EasyFolder 文件夹的临时 `HIDDEN|SYSTEM` 属性并触发视图重过滤，再按保存位置执行 `SelectAndPositionItems` + `SaveViewState()` 恢复真实桌面图标位置**（失败记录日志，不得留下永久隐藏或错位图标）；等待恢复完成（有超时上限，避免退出卡死）。
7. 调用 core `flush()` 提交配置与元数据（弹窗尺寸等）。
8. 移除托盘图标并退出进程。

退出不删除 EasyFolder 文件夹及其中的快捷方式/普通文件；不移动原文件；没有 `links/` 缓存清理；无撤销令牌残留。`icons\` 图标缓存可保留，孤儿在下次启动清理。

## 8. 桌面提示条（Toast）

### 8.1 职责与触发场景

`toast` 窗口只用于**弹窗未打开**时的桌面级提示（**无撤销按钮**）：

| 场景 | 文案 | 时长 | tone | 锚点 |
|---|---|---|---|---|
| 覆盖图标拖放添加成功（至少 1 项） | `toast.added_to_tile`（已添加 {count} 项） | 5000ms | info | 该覆盖图标上方 / 下方 |
| 覆盖图标拖放全部重复 | `toast.duplicate_only` | 3000–5000ms | info | 该覆盖图标 |
| 覆盖图标拖放部分重复且有新增 | 以新增成功提示为主（`toast.added_to_tile`），可选附加 `toast.duplicate_partial` 作为次级信息；不同时弹两条 | 5000ms | info | 该覆盖图标 |
| 覆盖图标拖放仅失败 | 按拒绝码映射（`toast.unsupported_item` / `toast.nested_folder` / `toast.shortcut_add_failed` / `toast.access_denied`） | 4000ms | error | 该覆盖图标 |
| 删除文件夹移入回收站失败 | `toast.folder_delete_failed` | 4000ms | error | 该覆盖图标 |
| 旧配置部分迁移失败 | `toast.migration_partial` | 8000ms | error | 主屏右下工作区内 |
| 首次引导 | `onboarding.title` + 两行 | 8000ms | info | 新覆盖图标 |
| 启动恢复错误 / 自启动写入失败等 | 对应文案 | 8000ms | error | 主屏右下工作区内 |

- 文件夹删除成功不弹撤销 Toast（真实文件夹移入回收站，用户用系统回收站恢复）。
- 弹窗打开时的添加 / 移除 / 错误提示全部由 M3 内联提示条负责，**不得**同时触发桌面 Toast，避免抢焦点和重复提示。

### 8.2 Rust ToastService

- 单例服务，持有：当前 `toastId`、隐藏计时器、锚点矩形快照。**同一时间只显示一条**。
- `show(payload, anchor)`：
  1. 若已有活动 Toast：取消其计时器，用新内容直接替换（发送新的 `toast:open`，不需要先关闭窗口）。
  2. 计算窗口位置：single 尺寸 360 × 56 DIP、onboarding 360 × 112 DIP；按锚点上方 8 DIP 优先，上方放不下则下方 8 DIP，水平居中于锚点，夹在工作区；无锚点（如恢复错误）放在主屏工作区右下角、距边缘 16 DIP。
  3. 以**不抢焦点**方式显示：`ShowWindow(SW_SHOWNOACTIVATE)` / 等效 API，临时 `alwaysOnTop`，不调用 `SetForegroundWindow`。前端可能仍认为窗口未激活，这是预期行为。
  4. 启动后端计时器 `durationMs`：到期 → 发送 `toast:close {toastId}`、隐藏窗口、取消置顶。
- 不再有 `actionToken` / `undo_action` / `dismiss_action` 调用；无撤销点击处理。
- 覆盖图标拖放结果（Desktop 层 → M4）：把 `AddResult`、锚点与 folderId 交给 M4 的 `present_tile_add_result(...)`，由 M4 按 8.1 映射选择文案与时长，调用 ToastService。M4 不重复调用 core 添加。
- 竞态：新 Toast 替换旧 Toast 时直接替换内容；旧计时器取消，旧 `toastId` 的迟到关闭事件忽略（按 `toastId` 幂等）。

### 8.3 Toast UI

- 单行布局（360 × 56 DIP）：圆角 10–12 DIP、深色半透明底 + 浅色文字（或跟随系统主题的反色卡片），左侧 14 px 文本单行省略（长文件夹名称省略，`title` 可放全称）；**无按钮**。error 提示左侧加错误图标 / 红色强调条。
- 首次引导布局（360 × 112 DIP）：标题（600 字重）+ 两行说明，无按钮；可带左侧小文件夹图形；不自动抢焦点。
- 底部显示 2 DIP 进度线可选（按 `durationMs` 线性收缩），非必需。
- `role="status"` / `aria-live="polite"`；不拦截键盘、不抢焦点。

## 9. 原生文件 / 文件夹选择器（`pick_and_add`）

- IPC 命令 `pick_and_add({ folderId, mode: "files" | "folders" })` 由 M3 弹窗调用，M4 实现：

| 项 | 约定 |
|---|---|
| 对话框 | `IFileOpenDialog`（COM，STA 线程） |
| 属主 | `popup` 窗口 HWND；模态于弹窗，显示在弹窗之上 |
| `mode = "files"` | `FOS_ALLOWMULTISELECT` + `FOS_FILEMUSTEXIST` + `FOS_PATHMUSTEXIST` + `FOS_FORCEFILESYSTEM`；过滤器：`快捷方式和程序`（`*.lnk;*.url;*.exe`）、`所有文件`（`*.*`）；不选文件夹 |
| `mode = "folders"` | `FOS_PICKFOLDERS` + `FOS_ALLOWMULTISELECT` + `FOS_FORCEFILESYSTEM` + `FOS_PATHMUSTEXIST` |
| 弹窗关闭抑制 | 显示前 `begin_modal_suppression()`；`finally` 中调用 `end_modal_suppression(focus_popup)`：焦点能回到弹窗体系（确认 / 普通取消）时 `focus_popup = true` 并重新激活弹窗；若用户在对话框期间已点击切换到其它应用窗口，则 `focus_popup = false`，不抢焦点，弹窗按普通失焦关闭（见 02 第 9 节） |
| 取消 | 返回 `{ cancelled: true }`；若用户仍在弹窗体系内，弹窗保持打开并恢复焦点；若用户已切换到其它应用窗口，则弹窗随之关闭 |
| 确认 | 调用 core `add_paths(folderId, paths, origin = mode=="files" ? "file-dialog" : "folder-dialog")`，**在真实文件夹内创建/复制快捷方式**（方式 A），返回 `AddResult`；弹窗前端负责提示与刷新（不弹桌面 Toast） |
| 拒绝 | 目标为 EasyFolder 文件夹 → `rejected` 中 `NESTED_FOLDER`；虚拟 Shell 项不可能来自本选择器（FOS_FORCEFILESYSTEM）；单个项目失败体现在 `AddResult.rejected`，不让整个命令失败 |
| 异常 | 对话框创建失败返回 `IO_ERROR` |

- 使用 RAII 守卫保证抑制计数成对；线程切换不能在窗口消息线程同步等待对话框（用异步任务 / 专用 STA 线程，完成后通过事件 / promise 返回 Tauri 命令结果）。
- 选择器期间弹窗可能失焦，但不得关闭；对话框正常关闭后弹窗重新成为前台窗口，右键菜单 / 内联提示状态保持可用（不要求保留滚动位置，但不应重新加载内容）。若用户在选择器期间点击了其它应用窗口，选择器返回后不抢回焦点，弹窗按一次普通失焦关闭。

## 10. 验收清单（M4）

托盘与自启动：

- [ ] 托盘图标出现，悬停提示 `EasyFolder`；左键切换覆盖层显示 / 隐藏；隐藏时真实桌面文件夹图标恢复可见、无“无图标/双图标”；右键菜单 7 项顺序与文案正确（含「设置…」），勾选状态正确。
- [ ] 设置窗口：托盘「设置…」或弹窗标题栏齿轮打开并居中；关闭仅隐藏、再次打开复用；主题（跟随系统 / 浅色 / 深色 / 景深 / 透明）、弹窗边角、文件夹内图标大小、专属文件夹图标、开机自启即时生效并持久化；「恢复默认外观」生效；`settings:changed` 同步到其它窗口。
- [ ] 「新建简易文件夹」在桌面创建真实文件夹 + 隐藏 `.easyfolder\meta.json`（重名按 Windows 习惯递增、不覆盖桌面已有项），覆盖图标出现并短暂高亮；隐藏状态下自动恢复显示；不弹重命名框。
- [ ] 勾选 / 取消「开机自启」正确写入 / 删除 `HKCU\...\Run\EasyFolder`（值为 `"<exe>" --autostart`）；重启应用后菜单勾选与注册表一致；以 `--autostart` 启动不显示任何弹窗 / 重命名框 / 普通 Toast，不抢焦点；崩溃遗留隐藏属性可恢复。
- [ ] 「退出」后进程、托盘、覆盖层、隐藏窗口全部干净结束；真实桌面图标恢复可见且位置保持；配置/元数据已 flush。

首次引导：

- [ ] 首次启动创建桌面真实文件夹并在其覆盖图标附近显示 onboarding 提示条约 8 秒，不抢焦点；`onboardingDone` 置真，后续启动不重复；`--autostart` 和夹具模式不显示。

重命名小窗：

- [ ] 右键覆盖图标「重命名」：小窗出现在覆盖图标下方（空间不足翻到上方）并夹在工作区；输入框聚焦且全选；覆盖图标出现高亮。
- [ ] 中文输入法正常输入、候选、粘贴、全选；`Enter` 保存，`Esc` / `取消` / 点击外部 / `✕` 取消；组合输入中的 Enter 不提交。
- [ ] 空、纯空白、24 / 25 字符边界、连续空格、非法字符 / 保留名 / 结尾空格或点、名称未变、仅大小写不同的重名、完全相同重名、与桌面其它文件/文件夹重名：提示与 `确定` 禁用逻辑正确，后端错误映射正确。
- [ ] 保存成功：真实文件夹目录被重命名、元数据 id 保留；小窗隐藏、高亮清除、覆盖图标与弹窗标题即时更新；重名错误不关窗，修改后可再次提交；连续快速点击 `确定` 只提交一次。
- [ ] 小窗不进任务栏 / Alt+Tab；关闭任何路径后高亮均被清除；对同一个文件夹重复触发重命名不会叠加窗口或高亮泄漏。

Toast / 提示：

- [ ] 覆盖图标拖入成功：Toast 在图标附近、不抢键盘焦点、5 秒自动消失、无撤销按钮；真实文件夹内快捷方式已创建、原文件未动。
- [ ] 全重复 / 部分重复 / 不支持项 / 嵌套 EasyFolder / 创建失败 / 无权限的提示文案与时长正确；错误类 Toast 不显示按钮。
- [ ] 删除文件夹移入回收站成功不弹撤销 Toast；失败显示 `toast.folder_delete_failed`。
- [ ] 后端计时器到点自动隐藏 Toast（即使 WebView 被遮挡 / 计时器节流）；`toast:open` / `toast:close` 驱动前端状态正确；onboarding 布局尺寸与文案正确。
- [ ] 弹窗打开时不出现桌面 Toast（由 M3 内联提示负责）。

原生选择器：

- [ ] 「添加文件…」多选 `.lnk` / `.url` / `.exe` / 普通文件成功：真实文件夹内生成/复制快捷方式（`.lnk`/`.url` 字节复制，其余 `IShellLinkW` 创建 `.lnk`），原文件不动；取消返回 `{cancelled:true}`；选择器打开及取消后弹窗都不关闭。
- [ ] 「添加文件夹…」支持多选文件夹；在真实文件夹内创建指向该文件夹的 `.lnk`；选择 EasyFolder 文件夹被拒绝（`NESTED_FOLDER`）；取消 / 失败后抑制计数归零、弹窗焦点恢复。
- [ ] 选择器中单个文件失败（权限 / 创建失败）返回 `AddResult.rejected`，成功项正常加入；弹窗内提示正确。
- [ ] 快速连续触发 `pick_and_add` 不会叠出多个对话框或泄漏抑制计数（第二次可忽略 / 排队，行为确定）。

## 11. 与其他模块的交接点

- M0：提供窗口 helper、`rename` / `toast` 预创建、单实例唤醒、启动编排中调用首次初始化与恢复提示、退出协调钩子、配置 version 2 与 `config.legacy.json` 备份。
- M1 / core：提供 `create_folder`（真实文件夹 + meta）、`rename_folder`（Windows 命名规则 + 重命名目录）、`delete_folder`（回收站，无撤销）、`remove_items`、`reorder_items`、`add_paths`（真实文件夹内快捷方式）、`launch_item`、`open_item_location`、迁移逻辑；不再提供撤销 token / `links` 缓存清理。
- Desktop（原 M2）：提供 `tile_rect(folderId)`（覆盖图标矩形）、`set_tile_highlight`、隐藏/恢复真实桌面图标、拖动位置回写、布局快照；接收 `request_rename` / `request_delete` / 拖放结果并转交 M4。
- M3：提供 `begin_modal_suppression` / `end_modal_suppression(focus_popup: bool)` / `refocus_popup`；弹窗自己的内联提示不经过 M4。
- M5：打开 / 关闭 `app-picker` 时复用 M3 的抑制接口；M4 只提供托盘与原生文件对话框，不介入应用选择器逻辑。
