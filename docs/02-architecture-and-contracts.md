# 02 架构与接口契约

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 路线 B 自绘桌面图标）
> 本文是跨模块的**权威契约**：窗口名、磁盘/元数据 Schema、IPC 命令 / 事件、错误码、坐标约定、桌面图标层交互以本文为准。
> 修改契约先改本文，再由集成方同步 `src/shared/types.ts`、Rust 类型与 Mock 夹具。

## 1. 技术基线

| 项 | 约定 |
|---|---|
| 操作系统 | Windows 11 24H2（build 26100）及以上，x64；MSVC 工具链。不做 Windows 10 / 23H2 兼容分支 |
| 桌面框架 | Tauri 2.x；Rust stable；Win32 调用使用 `windows` crate（或等价封装）；需启用 `Win32_System_Variant`、`Win32_System_IO`、`Win32_System_Diagnostics_Debug`、`Win32_UI_Controls` 等 Shell 视图 / 目录监听相关 features |
| 前端基线 | Vue 3 + TypeScript + Vite + Pinia；建议 pnpm。若团队改用 React / Svelte，只替换 `src/` UI 层，Rust 契约与 UI 行为不变 |
| 应用形态 | 无主窗口；托盘常驻；所有 Tauri 窗口由 Rust 在启动时预创建并隐藏，按需显示（不在 `tauri.conf.json` 中分散声明窗口） |
| 数据形态 | **桌面顶层真实文件夹**（带隐藏 `.easyfolder\meta.json`）+ 真实文件夹内 `.lnk`/`.url`/普通文件；`%LOCALAPPDATA%\EasyFolder\` 仅保存应用级设置、日志、图标缓存与旧配置备份 |
| 权限 | `asInvoker`，不请求管理员；不开机提权；不安装服务 / 驱动 / 外壳扩展 |
| 网络 | 不联网，无遥测、无自动更新（v1.0） |
| 包标识 | 暂定 `com.easyfolder.app`，由 M0 初始化时确定并在安装包、日志、配置路径中统一 |

COM 约定：Shell 相关调用（`IShellWindows` / `IFolderView` / `IShellView`、`IShellLinkW`、`IShellItemImageFactory`、`shell:AppsFolder` 枚举、`IFileOpenDialog`、OLE 拖放 `IDropTarget`、`ShellExecuteEx`、`IFileOperation`）必须在初始化了 COM 的线程上执行；窗口线程与 STA 工作线程分开，禁止在 WebView / 窗口消息线程上做阻塞的 Shell 调用或文件 IO。桌面视图的读取 / 位置写回 / 刷新统一在 STA 池执行。

## 2. 架构总览

```text
┌──────────────────────────────── 单一进程 EasyFolder.exe (asInvoker) ────────────────────────────────┐
│                                                                                                     │
│  原生桌面层（M2，Rust）                          Tauri / WebView2 窗口（M3 / M4 / M5）               │
│  ├─ 每显示器一个透明分层覆盖窗口                 ├─ popup       弹窗（复用、常驻隐藏）               │
│  │   · 绘制桌面图标级 EasyFolder 图标            ├─ rename      重命名小窗（复用）                   │
│  │   · 真实图标临时隐藏 / 恢复                   ├─ toast       提示条 / 引导（复用）                │
│  │   · 拖动 + 网格吸附 + 位置回写                └─ app-picker  应用选择器（1.1）                   │
│  │   · 命中测试 / OLE 拖放 / 原生右键菜单                                                             │
│  └─ 桌面集成（Shell 视图布局读取 / 位置写回 / Z 序按需修正）                                          │
│            │ 读快照 / 回调                                          │ IPC（invoke / event）           │
│            ▼                                                       ▼                                 │
│  ┌──────────────────────────── core（M0 + M1，Rust，唯一状态源）────────────────────────────────┐   │
│  │ AppState：应用设置、EasyFolder 注册表、窗口抑制标志、弹窗状态机                               │   │
│  │ 服务：ConfigStore（settings 原子写/恢复）、FolderService（桌面扫描/监听、meta.json、        │   │
│  │       create/rename/recycle delete、旧数据迁移）、ShortcutService（.lnk/.url 创建/复制/解析/  │   │
│  │       去重/启动）、IconService（弹窗图标缓存）、DesktopHooks（由 M2 实现）                     │   │
│  │ 事件总线：DomainEvent → 通知 M2 重绘、向 Tauri 窗口 emit                                      │   │
│  └───────────────────────────────────────────────────────────────────────────────────────────────┘   │
│            │                                                         │                               │
│            ▼                                                         ▼                               │
│  桌面真实文件夹（用户桌面顶层）                     %LOCALAPPDATA%\EasyFolder\                        │
│   <Desktop>\新建文件夹\                             config.json · config.bak.json · config.legacy.json │
│     .easyfolder\meta.json (Hidden+System)           icons\ · logs\                                    │
│     *.lnk / *.url / 普通文件 / 文件夹                                                                 │
└─────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

**状态所有权**：Rust core 是唯一事实来源（文件夹身份来自 `meta.json`，内容来自真实目录）。前端和原生覆盖层只读快照、发命令；所有修改经 core 串行提交后才广播事件。前端允许短暂乐观更新，但必须以 `folder:updated` / `folder_detail` 重取结果为准。

**默认窗口预创建**：`popup`、`rename`、`toast` 在启动后由各自模块创建并隐藏；`app-picker` 从 1.1 起同样在启动时创建并隐藏（1.0 不创建）。事件监听在隐藏状态下保持有效；显示时只做移动 / 改尺寸 / `show` / 聚焦，避免 WebView2 冷启动延迟。

## 3. 窗口清单

| 名称 | Tauri label / 类 | 实现 | 任务栏 | Alt+Tab | 生命周期 | 负责模块 |
|---|---|---|---|---|---|---|
| 桌面覆盖层 | 原生窗口类（`EasyFolder.TileOverlay`），每显示器一个 | Rust + Win32 分层窗口 | 否 | 否 | 应用运行期间存在；随 `tilesVisible` 显示 / 隐藏 | M2 |
| 弹窗 | `popup` | Tauri WebView2 + Rust 窗口管理 | 否 | 否 | 启动时预创建并隐藏；复用；隐藏不销毁 | M3 |
| 重命名小窗 | `rename` | Tauri | 否 | 否 | 启动时预创建并隐藏；复用 | M4 |
| 提示条 / 引导 | `toast` | Tauri | 否 | 否 | 启动时预创建并隐藏；复用；单实例 | M4 |
| 应用选择器（1.1） | `app-picker` | Tauri | 否 | 否 | 1.1 起启动时预创建并隐藏；复用；不销毁 | M5 |
| 设置窗口 | `settings` | Tauri | 否 | 否 | 首次打开时按需创建并显示；关闭仅隐藏，复用不销毁；不因失焦自动关闭 | M4 / 设置 |
| 文件 / 文件夹选择器 | 系统对话框 | Windows Shell | 由系统决定 | 由系统决定 | 每次调用创建并销毁 | M4 |
| 托盘图标 | 系统托盘 | Rust | — | — | 应用运行期间常驻 | M4 |

所有 Tauri 窗口必须同时满足：

- `decorations: false`（无系统标题栏；弹窗与重命名框自绘）、`skipTaskbar: true`、启动时 `visible: false`。
- 为窗口设置 `WS_EX_TOOLWINDOW`（仅 `skipTaskbar` 不足以保证不进 Alt+Tab，真机验证）。
- 不抢焦点地显示提示条：`ShowWindow(SW_SHOWNOACTIVATE)` 或等效方式。
- 弹窗、重命名、提示条、设置窗口、选择器均为 `asInvoker` 进程内窗口，不创建额外进程 / WebView2 实例之外的宿主。
- 全局外观设置（`settings.theme` / `popupCorners` / `gridIconSize`）由所有工具窗口（至少 `popup`、`rename`、`settings`）通过 `<html data-theme>` + CSS 变量实时应用；`settings` 窗口可打开时所有窗口保持监听 `settings:changed`。

**弹窗的置顶**：`popup` 仅在可见期间为顶层置顶（`alwaysOnTop`），隐藏时取消置顶；任何情况下不长期置顶。子窗口（`app-picker`、原生选择器）打开期间按 06 / 07 的抑制规则处理，`app-picker` 自身置顶并拥有 `popup`，确保盖在弹窗之上。

## 4. Z 序模型与桌面图标层交互契约

### 4.1 目标层级（自顶向下）

```text
最上层      弹窗（仅激活期间置顶）、应用选择器 / 重命名 / 提示条、任务栏、系统浮层
普通窗口    浏览器、资源管理器、游戏窗口等（非置顶）
EasyFolder  覆盖层（紧贴桌面宿主上方、普通窗口下方，永不置顶）
桌面宿主    桌面背景 + 桌面图标视图（Progman / WorkerW 内部结构；由 Explorer 与用户的动态壁纸软件维护）
```

### 4.2 硬性约束（红线，含定位重构后的正式放宽）

1. **仍不进入 / 修改桌面窗口树**：不向 `Progman` 发送 `0x052C`，不枚举 / 创建 / 重挂 `WorkerW`，不 `SetParent` 到 `Progman` / `WorkerW`，不触碰 `SHELLDLL_DefView` / `SysListView32` 进行产品实现（`IShellFolderView`、`SFVM_*`、`LVM_*` 写入均不用；预研已确认它们在当前 Windows 不可用）。
2. **允许的最小侵入**：仅允许①通过官方 Shell 视图接口（`IShellWindows → IShellBrowser → IShellView → IFolderView` / `IFolderView2`）**只读**读取桌面项位置、网格间距、图标尺寸、视图标志；②调用 `SelectAndPositionItems` / `SaveViewState` 同步 **EasyFolder 自己的桌面项**位置；③临时对 **EasyFolder 自己的文件夹**设置 `FILE_ATTRIBUTE_HIDDEN|SYSTEM` 并在退出 / 隐藏 / 崩溃恢复时还原；④触发桌面视图重过滤（`IShellView::Refresh()` 或 `SHChangeNotify(SHCNE_UPDATEDIR, ..., SHCNF_FLUSH)`）。
3. **不隐藏、不移动、不修改其它桌面项**：不得使用 `FWF_NOICONS`（隐藏全部图标）或任何影响其它桌面图标的手段；不得修改壁纸、不调用 `SystemParametersInfo` 改桌面。
4. **覆盖窗口永不置顶**：不设置 `WS_EX_TOPMOST`，不调用 `SetWindowPos(..., HWND_TOPMOST, ...)`。
5. **不调整其它进程窗口的 Z 序**；不向桌面宿主发送改变其状态的未公开消息。
6. **不使用全局低级鼠标 / 键盘钩子**。允许只读的 `SetWinEventHook` 或窗口消息用于感知前台 / 桌面切换。
7. **不做周期性无条件 Z 序重排**。只在触发事件后去抖（建议 60–100ms）、先检查是否真的被桌面宿主遮挡，再修正自己的覆盖层；不进入与其它软件的 Z 序拉锯。
8. **弹窗只在激活期间置顶**，失焦按 01 第 7.4 节关闭；不把弹窗加入桌面窗口树。

### 4.3 与用户的动态壁纸软件共存

前提：用户的动态壁纸软件在桌面窗口树内部插入并维护**壁纸层**（桌面图标之下），它只应重排自己的窗口；EasyFolder 只维护**桌面图标之上、普通窗口之下**的顶层覆盖层。两者层级不同，互不修改对方窗口，因此不冲突。

边界情况处理：

- 壁纸软件重排自己的窗口或触发 Win+D 时，EasyFolder 的覆盖层是独立顶层窗口，不受窗口树内部变化影响；只需检查覆盖层是否被抬升后的桌面宿主盖住，被盖住才重新放到桌面宿主上方。
- 若壁纸软件在 Win+D 等时机扫荡了其它窗口的 Z 序（例如把所有非自身窗口压到底部），应修壁纸软件，使其跳过 EasyFolder 的窗口类；EasyFolder 不做高频“抢回”。
- 若壁纸软件出现短暂黑屏、壁纸消失或动画卡顿，优先用日志定位是谁调用了 `SetWindowPos` / 重挂 `WorkerW`，按“只动自己的窗口”原则修正。
- 与壁纸软件的联调验收步骤见 [09 测试、验收与发布](./09-qa-release.md) 第 4 节。

### 4.4 允许的 Z 序修正时机

覆盖层创建后、`Win+D` / 桌面被激活为前台、Explorer 重启、显示器 / 任务栏 / DPI 变化、覆盖层从隐藏恢复显示、EasyFolder 图标位置变化或添加。修正目标是“覆盖层位于桌面宿主正上方、所有普通窗口之下”；不改变桌面宿主本身的位置，不触碰其它进程窗口。

### 4.5 桌面图标层交互契约（S-B1–S-B6 定稿）

> 实测记录见 [spikes/S-B1-B6.md](./spikes/S-B1-B6.md)。以下为产品实现的唯一允许方式，不得在实现中使用预研里被否决的方案。

**布局读取（M2 Desktop 集成，STA）**

- 获取桌面视图：`IShellWindows`（`CLSID_ShellWindows`）→ `FindWindowSW(CSIDL_DESKTOP=0, SWC_DESKTOP, SWFO_NEEDDISPATCH)` → `IServiceProvider → QueryService(SID_STopLevelBrowser) → IShellBrowser::QueryActiveShellView() → IShellView` → cast `IFolderView` / `IFolderView2`；`IShellView::GetWindow()` 取视图 HWND（用于刷新 / 关联）。
- `IFolderView2::GetViewModeAndIconSize()`：`mode`（桌面通常 `FVM_ICON`）、`imageSize`（图标尺寸，**DIP**）。
- `IFolderView::GetSpacing()`：网格步长 `(pitchX, pitchY)`（**物理像素**；不使用 `GetDefaultSpacing`，其实测值无意义）；`GetCurrentFolderFlags()`：用 bit 判断 `FWF_AUTOARRANGE(0x1)` / `FWF_SNAPTOGRID(0x4)`；`GetSortColumnCount()` / `GetSortColumns()` 判断排序。
- 枚举项：`IFolderView::Items(SVGIO_ALLVIEW)` → `IEnumIDList` 取 child pidl；用 `SHCreateItemFromIDList(pidl)` 取显示名/路径（禁止用 `GetItem(index)` 与枚举顺序对应）；`IFolderView::GetItemPosition(pidl)` 得到**图标位图左上角**物理像素（与桌面 `LVM_GETITEMPOSITION` 一致，坐标相对桌面视图窗口，单屏时等于屏幕物理像素）。
- 网格几何：`iconPx = round(imageSize × scale)`；`x0 = (pitchX - iconPx) / 2`；`y0 ≈ round(1 DIP × scale)`；`pos = (x0 + col × pitchX, y0 + row × pitchY)`。@200% / imageSize 33 实测 `(150, 166)` 步长、`pos=(42+150c, 2+166r)`。
- 标签度量（来自系统与只读测量）：字体 `SystemParametersInfoW(SPI_GETICONTITLELOGFONT)` → `Microsoft YaHei UI`、`lfHeight=-12`（DIP）、`lfWeight=400`；行高约 16.5 DIP，最多 2 行；标签顶 = 图标顶 + `iconPx` + 4 DIP；标签宽约 `pitchX - 2px`。`SystemParametersInfoForDpi` 在当前环境返回失败，用 SPI 字体 + 显示器 scale 换算像素。
- 多显示器：视图窗口覆盖虚拟桌面；需按视图窗口/虚拟屏幕坐标映射到各显示器工作区（预研单屏验证，多屏在阶段 2/3 真机补验）。DPI / 图标大小 / 分辨率变化后重新读取全部布局参数。

**真实图标隐藏与恢复（仅 EasyFolder 自己的条目）**

1. 隐藏：记录文件夹原始属性 → 设置 `orig | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM` → 触发视图重过滤（`IShellView::Refresh()` 或 `SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW|SHCNF_FLUSH, <桌面路径>)`）。只对已识别 EasyFolder 文件夹生效；当前桌面设置 `Hidden=1`、`ShowSuperHidden=0` 下已验证有效。忽略/吸收自身属性变更引起的目录监听事件。
2. 还原：清除 `HIDDEN|SYSTEM` 位（保留其它原始属性位）→ 触发重过滤。**已知副作用**：重新出现的图标会被 Explorer 放在首个空网格位，位置丢失；必须使用 `meta.json.desktopFallback`（或运行期记录的位置）执行位置恢复。
3. 位置恢复：`IFolderView2::SetRedraw(false)` → 还原属性 + 重过滤 → 轮询等待目标项重新出现在视图枚举中 → `IFolderView::SelectAndPositionItems(1, &pidl, &POINT{savedX, savedY}, SVSI_POSITIONITEM)` → `IShellView::SaveViewState()` → `SetRedraw(true)`。
4. 崩溃恢复：启动扫描必须包含带 `HIDDEN|SYSTEM` 属性的桌面顶层文件夹（仍能读取 `.easyfolder\meta.json`）；对上次遗留的隐藏状态执行“还原属性 → 等待出现 → 按 fallback 恢复位置 → 再进入当前 `tilesVisible` 状态”，正常退出同理。
5. 降级：当 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\ShowSuperHidden == 1`（显示受保护操作系统文件）时，属性隐藏失效：不隐藏真实图标、覆盖层不绘制第二个图标，仅用透明命中区域覆盖真实图标并保留点击/右键/拖动交互（拖动仍可用 `SelectAndPositionItems` 移动真实图标）；记录日志。
6. 禁止 `FWF_NOICONS`、`IShellFolderView`、`SFVM_REMOVEOBJECT`、直接修改桌面 ListView 等方案。

**拖动与位置回写**

- 覆盖层拖动松手计算目标：用上述网格几何求最近网格位；读取全部桌面项位置避开已占格（若写入被占格，Explorer 会把原占用图标挤到下一空位——必须避免）；按目标显示器工作区（扣除任务栏）夹紧。
- 写回：`IFolderView::SelectAndPositionItems(1, &pidl, &POINT{targetX, targetY}, SVSI_POSITIONITEM)` → `IShellView::SaveViewState()`（持久化到 `HKCU\Software\Microsoft\Windows\Shell\Bags\1\Desktop\IconLayouts`，已实测跨 Explorer 重启保持）；坐标 = 目标图标位图左上角物理像素；Explorer 会把非网格坐标自动吸附到最近网格位。
- 若 `FWF_AUTOARRANGE` 置位或 `GetSortColumnCount() > 0`：跳过位置写回（降级），记录日志，并以当前读取到的真实位置重新布局覆盖层。
- 拖动写回失败 / `SelectAndPositionItems` 报错：不修改本地坐标，重新读取真实位置，记录日志。
- 拖动取消（Esc / 丢失捕获）：不写回，恢复覆盖层原位。
- 覆盖层锚点 `tile_rect(folderId)` = EasyFolder 覆盖图标矩形（图标位置物理像素换算为 `monitorId` + DIP，宽高 = `imageSize` DIP 正方形）。

**外部变化同步**

- `ReadDirectoryChangesW` 监听 `FOLDERID_Desktop`（仅顶层，filter `FILE_NAME|DIR_NAME|ATTRIBUTES|SIZE`），去抖 150–300ms 后重新扫描桌面顶层 + 重读布局；过滤自身引起的属性/快捷方式事件。
- Explorer 重启后视图 HWND 变化，必须重新获取视图对象；隐藏中的 EasyFolder 条目不在视图枚举中，其位置以 `desktopFallback` 为准，待恢复可见时写回。
- 资源管理器自身调整/自动排列引起的位置变化：在目录事件、显示变化、桌面激活等事件后重新读取布局并与覆盖层对齐。

## 5. 磁盘布局、元数据与配置 Schema

### 5.1 目录

```text
%LOCALAPPDATA%\EasyFolder\
  config.json           当前应用设置（settings 唯一可写配置，version 2）
  config.bak.json       上一次成功的 config.json 备份（恢复用）
  config.legacy.json    旧版引用模型（version 1）的迁移前备份（存在则保留）
  icons\                弹窗项目图标缓存 PNG：<hash>.png
  logs\                 easyfolder.log 及轮转文件

<Desktop>\              用户桌面（SHGetKnownFolderPath(FOLDERID_Desktop)；不处理 Public Desktop）
  <EasyFolder 名称>\                        （Read-only 属性用于自定义文件夹图标）
    desktop.ini        Hidden + System；[.ShellClassInfo] IconResource=.easyfolder\easyfolder.ico,0（`settings.customFolderIcon=true` 时由应用维护；标记 `; EasyFolder custom icon`）
    .easyfolder\        Hidden + System，应用识别标记
      meta.json         最小元数据（下方 Schema）
      easyfolder.ico    自定义桌面文件夹图标（转换自根目录 FolderIco.jpg；`customFolderIcon=true` 时写入）
    Visual Studio Code.lnk   方式 A：指向原目标的快捷方式（或复制的原 .lnk）
    某文档.pdf.lnk           普通文件也以快捷方式存放，原文件不动
    某目录.lnk               真实文件夹同样以 .lnk 指向
    （允许用户外部直接放入普通文件/文件夹，也会出现在弹窗列表；desktop.ini 永不作为弹窗条目）
```

- 只把**桌面顶层**带有效 `.easyfolder\meta.json` 的文件夹识别为 EasyFolder（不递归；不处理 Public Desktop；移出桌面后按普通文件夹处理）。
- `config.json` 不再保存 `folders/items`；文件夹身份来自 `meta.json.id`，内容来自真实目录。
- `icons\` 可保留用于弹窗图标缓存；允许存在待清理的孤儿文件（启动时可选清理）。
- 自定义文件夹图标：应用只对 EasyFolder 自身文件夹写入相对路径的 `desktop.ini` + `.easyfolder\easyfolder.ico` 并设置 Read-only；已有非本应用标记的 `desktop.ini` 不覆盖；关闭设置时只移除带本应用标记的 `desktop.ini`/图标并清除 Read-only。重命名后相对路径仍然有效；目录事件监听与弹窗列表必须忽略 `desktop.ini`。

### 5.2 `config.json`（`version: 2`）

```json
{
  "version": 2,
  "settings": {
    "autostart": false,
    "tilesVisible": true,
    "firstRunDone": true,
    "onboardingDone": true,
    "theme": "system",
    "popupCorners": "rounded",
    "gridIconSize": 48,
    "customFolderIcon": true
  }
}
```

- `version`: 整数，当前为 `2`。更高版本不得覆盖写入：备份为 `config.unsupported.json`，以默认设置启动并提示错误，保留原文件。
- `settings.autostart`: 与注册表实际状态同步后的镜像。
- `settings.tilesVisible`: 控制覆盖层显隐（隐藏时必须让真实桌面图标可见）。
- `settings.firstRunDone / onboardingDone`: 首次默认文件夹与引导标记。
- `settings.theme`: 全局界面主题，`system | light | dark | depth | transparent`（默认 `system`：按 `prefers-color-scheme` 解析为 `light`/`dark`；`depth` 为半透明景深玻璃视觉，`transparent` 为更通透的桌面融合视觉）。
- `settings.popupCorners`: 弹窗窗口边角，`rounded | square`（默认 `rounded`，12 DIP / 0）。
- `settings.gridIconSize`: 弹窗网格图标边长（DIP），整数，默认 `48`，写入时夹紧到 `32..72`。
- `settings.customFolderIcon`: 是否为所有 EasyFolder 真实文件夹应用专属文件夹图标，默认 `true`。
- 旧版 `version: 2` 配置缺少上述外观字段时按默认值填充，无需升级版本号。
- 旧版 `version: 1`（含 `folders/items`）启动时进入迁移：备份 `config.legacy.json` → 为旧文件夹创建桌面真实文件夹与 `.easyfolder\meta.json` + 快捷方式 → 写回 `version: 2` 设置；失败项记录日志并保留备份；迁移完成后旧 `links/` 可清理。
- 迁移失败/部分失败提示：`toast.migration_partial`（可选）；`config.legacy.json` 永不自动删除。

### 5.3 `.easyfolder\meta.json`（`schemaVersion: 1`）

```json
{
  "schemaVersion": 1,
  "id": "7f0c2a1e-8f0b-4d7e-9a0e-6a2c5f0d9b11",
  "createdAt": "2026-12-23T08:00:00Z",
  "updatedAt": "2026-12-23T08:05:00Z",
  "popup": { "width": 400, "height": 340 },
  "itemOrder": ["Visual Studio Code.lnk", "需求说明.pdf.lnk"],
  "desktopFallback": { "monitorId": "MONITOR_ID_OPAQUE", "col": 3, "row": 2 }
}
```

```ts
interface FolderMeta {
  schemaVersion: 1;
  id: string;                   // UUID v4，稳定 folderId；改名/移动不变
  createdAt: string;            // ISO-8601 UTC
  updatedAt: string;            // ISO-8601 UTC
  popup: { width: number; height: number };  // DIP，自定义尺寸（非最大化）
  itemOrder?: string[];         // 可选：按显示顺序记录条目文件名；未列出的条目按目录枚举顺序追加
  desktopFallback?: {           // 可选：崩溃恢复 / 取消隐藏后恢复桌面图标位置的 fallback
    monitorId?: string;
    col: number;                // 桌面网格列
    row: number;                // 桌面网格行
  };
}
```

字段校验：

| 字段 | 规则 |
|---|---|
| `schemaVersion` | 必须为 `1`；否则按损坏处理（普通文件夹，不覆盖、不删除，记录日志） |
| `id` | UUID v4；文件夹唯一身份；缺失/非法按损坏处理 |
| `popup.width / height` | DIP；缺失或越界时夹到 `[320, workArea.width] × [260, workArea.height]`；默认 400 × 340 |
| `itemOrder` | 可选字符串数组；仅接受当前目录中存在的文件名（大小写不敏感匹配）；重复项忽略；不存在项忽略 |
| `desktopFallback` | 可选；`col/row` 非负整数；`monitorId` 可选；仅在图标不可见/位置丢失恢复时作为参考 |
| 时间戳 | ISO-8601 UTC 字符串；修改时更新 `updatedAt` |
| 未知字段 | 忽略但尽量保留（写回时保留未知字段） |

- 写入：`meta.json.tmp` → flush → 原子替换；并发外部修改时读取-合并-写回，失败重试一次；损坏时不自动修复/覆盖（按普通文件夹处理并记日志）。
- `.easyfolder` 目录属性为 `FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM`。

### 5.4 真实文件夹内容与快捷方式规则

- 识别与列表：目录顶层条目；排除 `.easyfolder` 及隐藏元数据；不递归子目录。
  - `.lnk` / `.url` → `kind: "link"`，显示名 = 文件名去扩展名；
  - 普通文件（含 `.exe`）→ `kind: "file"`；
  - 真实文件夹 → `kind: "folder"`；
  - 1.1 预留 `shellApp`（`shell:AppsFolder` 快捷方式）。
- 添加（方式 A）：
  - `.lnk` 源：字节复制原 `.lnk` 到文件夹内（保留参数、工作目录、图标、管理员标记）；文件名冲突按 Windows 规则去重（如 `名称 (2).lnk`）。
  - `.url` 源：字节复制到文件夹内。
  - `.exe`、普通文件、真实文件夹：用 `IShellLinkW` 在文件夹内创建 `.lnk` 指向原绝对路径（不移动、不复制原文件本体）。
  - 目标为 EasyFolder（含 `.easyfolder` 标记）：拒绝（`NESTED_FOLDER`）。
- 去重：解析文件夹内现有 `.lnk` 的目标路径 + 参数（大小写不敏感、路径规范化）与 `.url` 的 URL 比较；`file`/`folder` 按绝对路径比较；重复项不新增，计入 `skippedDuplicates`。
- 失效：快捷方式解析不到目标或目标不存在 → `status = "missing"`；不删除快捷方式；`unknown` 用于 URL / 无法静态检查目标。
- 移除项目（`remove_items`）：`.lnk`/`.url` 删除快捷方式文件；普通文件/文件夹移入回收站（避免误删，可恢复）；原目标不受影响。

### 5.5 写入与恢复

- 所有 `config.json` 写入由单一写入者串行执行：序列化 → 写 `config.tmp` → flush → 将旧 `config.json` 复制为 `config.bak.json`（若旧文件有效）→ 原子替换。
- 启动加载：`config.json` → 损坏则尝试 `config.bak.json` → 都失败则把损坏文件改名为 `config.corrupt-<timestamp>.json`，以默认设置启动并通过提示条提示（`toast.config_recovered` / `toast.backup_restored`）。不得静默覆盖损坏文件。
- `meta.json` 写入由 core 串行（同一文件夹）；弹窗尺寸等高频写入允许 150–300ms 去抖，退出/关闭弹窗前强制 flush；重命名/删除/添加/移除/排序立即提交。
- 启动恢复顺序：恢复配置 → 扫描桌面 EasyFolder（含隐藏目录）→ 迁移（若旧配置）→ 恢复上次崩溃遗留的隐藏属性/位置 → 启动覆盖层（按 `tilesVisible`）→ 托盘/首次引导。

## 6. 单位、坐标与锚点

```ts
interface MonitorWorkArea {
  monitorId: string;
  x: number;          // 虚拟桌面物理坐标（仅 M2 / 窗口定位内部使用）
  y: number;
  width: number;      // DIP
  height: number;     // DIP（已扣除任务栏与停靠栏）
  scale: number;      // 该显示器缩放比例，例如 1.25、1.5、2.0
}

interface Rect {
  monitorId: string;
  x: number;          // DIP，相对该显示器工作区左上角
  y: number;
  width: number;
  height: number;
}
```

- 所有配置、IPC、布局计算使用 **DIP**；DIP = 物理像素 / 显示器缩放。原生覆盖层按 Per-Monitor V2 处理混合 DPI。
- `Rect` 的 `x / y` 原点为对应显示器**工作区**左上角。
- **EasyFolder 覆盖图标矩形（锚点）**：由桌面视图的 `GetItemPosition`（图标位图左上角物理像素）+ `imageSize`（DIP 正方形）换算为 `monitorId` + DIP；`DesktopHooks::tile_rect(folderId) -> Option<Rect>` 返回该矩形，作为弹窗 / 重命名 / Toast 定位锚点（不再使用 96×116 磁贴占位）。不可用时回退到显示器工作区居中/固定位置。
- 弹窗打开时先按覆盖图标所在显示器工作区计算位置，之后随用户拖动移动，最大化使用弹窗当前所在显示器的工作区。
- 多显示器标识 `monitorId` 由 M2 维护：同一显示器跨重启尽量稳定（建议设备接口路径或显示设备名），不暴露格式给前端/配置使用者。

## 7. IPC 契约

Tauri `invoke` 命令在 Rust 侧注册于 `ipc` 模块；所有失败统一返回 `AppError`（Tauri command 的 `Err` 负载）：

```ts
interface AppError {
  code: string;       // 见 7.4
  message: string;    // 面向开发者的简短英文或中文说明
  detail?: string;    // 可选诊断信息，不在 UI 直接展示
}
```

前端通过 `src/shared/ipc.ts` 的类型化包装调用，禁止在页面代码里散落裸字符串命令名。

### 7.1 前端可见类型

```ts
type ItemKind = "link" | "file" | "folder" | "shellApp";
type ItemStatus = "ok" | "missing" | "unknown";
type ItemOrigin = "desktop-drop" | "popup-drop" | "file-dialog" | "folder-dialog" | "app-picker";

interface ItemView {
  id: string;                 // 条目在 EasyFolder 文件夹内的文件名（basename，唯一，大小写不敏感）
  kind: ItemKind;
  displayName: string;        // link：文件名去 .lnk/.url 扩展名；其它：真实名称
  fileName: string;           // 实际文件名（含扩展名）
  targetPath?: string;        // link：解析出的目标或 URL（尽力而为）；file/folder：入口路径
  iconUrl: string;            // 可直接用于 <img src>；后端保证有占位图可回退
  status: ItemStatus;
}

interface FolderDetail {
  id: string;                 // = meta.json id
  name: string;               // 真实文件夹名称
  items: ItemView[];          // 按 itemOrder（若有）+ 目录枚举顺序排列
  popup: { width: number; height: number };
  updatedAt: string;
}

type UiTheme = "system" | "light" | "dark" | "depth" | "transparent";
type PopupCorners = "rounded" | "square";

interface AppSettings {
  autostart: boolean;
  tilesVisible: boolean;
  firstRunDone: boolean;
  onboardingDone: boolean;
  theme: UiTheme;
  popupCorners: PopupCorners;
  gridIconSize: number;          // 32..72 DIP
  customFolderIcon: boolean;
}

interface SettingsPatch {        // update_settings 的局部更新负载，未提供的字段保持不变
  autostart?: boolean;
  theme?: UiTheme;
  popupCorners?: PopupCorners;
  gridIconSize?: number;
  customFolderIcon?: boolean;
}

interface DesktopExportResult {  // move_item_to_desktop / copy_item_shortcut_to_desktop
  desktopName: string;           // 桌面上的最终文件名（冲突时可能带 " (2)" 后缀）
  desktopPath: string;           // 桌面完整路径
}

interface AddRejection {
  path: string;
  code: AddRejectCode;
  message: string;
}

type AddRejectCode =
  | "UNSUPPORTED_ITEM"
  | "NOT_FOUND"
  | "ACCESS_DENIED"
  | "SHORTCUT_COPY_FAILED"
  | "NESTED_FOLDER"
  | "INVALID_PATH"
  | "INTERNAL";

interface AddResult {
  folderId: string;
  added: ItemView[];
  skippedDuplicates: string[];      // 原始输入路径（去重跳过）
  rejected: AddRejection[];
}

interface PickerApp {               // 1.1
  appId: string;
  name: string;
  iconUrl: string;
  alreadyAdded: boolean;            // 相对于本次请求的 folderId
}
```

`ItemView.status` 说明：

- `ok`：快捷方式解析到存在目标 / 文件或文件夹存在 / 应用尚未尝试启动。
- `missing`：快捷方式解析不到目标或解析出的目标不存在；普通文件/文件夹不存在；1.1 应用已确认不可用。
- `unknown`：URL / Shell 虚拟目标等无法静态检查的快捷方式但文件存在；`shellApp` 尚未验证。

### 7.2 命令（Frontend → Rust）

| 命令 | 调用窗口 | 请求 | 响应 | 主要错误 | 说明 |
|---|---|---|---|---|---|
| `folder_detail` | `popup` | `{ folderId: string }` | `FolderDetail` | `NOT_FOUND` | 重新读取真实目录并校验状态后返回最新详情；`folderId` = `meta.json.id` |
| `rename_folder` | `rename` | `{ folderId: string; name: string }` | `{ folderId: string; name: string }` | `NOT_FOUND`, `INVALID_NAME`, `DUPLICATE_NAME`, `IO_ERROR` | 重命名真实文件夹目录（保留元数据 id）；校验在 core；成功后广播 `folder:updated`（reason `rename`） |
| `remove_items` | `popup` | `{ folderId: string; itemIds: string[] }` | `{ removedIds: string[] }` | `NOT_FOUND`, `IO_ERROR` | 删除文件夹内 `.lnk`/`.url`；普通文件/文件夹移入回收站；原目标不动 |
| `reorder_items` | `popup` | `{ folderId: string; orderedIds: string[] }` | `{ ok: true }` | `INVALID_ORDER`, `NOT_FOUND`, `IO_ERROR` | `orderedIds` 必须与当前条目文件名集合完全一致；写入 `meta.json.itemOrder` |
| `add_paths` | `popup` | `{ folderId: string; paths: string[]; origin: "popup-drop" \| "file-dialog" \| "folder-dialog" }` | `AddResult` | `NOT_FOUND`, `IO_ERROR` | 逐项在真实文件夹内创建/复制快捷方式，允许部分成功；桌面拖放由 M2 直接调用 core，不经过此命令 |
| `pick_and_add` | `popup` | `{ folderId: string; mode: "files" \| "folders" }` | `AddResult \| { cancelled: true }` | `NOT_FOUND`, `IO_ERROR` | M4 打开原生选择器；期间抑制弹窗关闭；确认后创建快捷方式；取消返回 `{cancelled:true}` |
| `launch_item` | `popup` | `{ folderId: string; itemId: string }` | `{ launched: true }` | `NOT_FOUND`, `TARGET_MISSING`, `LAUNCH_FAILED`, `LAUNCH_CANCELLED` | 启动文件夹内快捷方式 / 文件 / 文件夹（保留参数、工作目录、UAC 语义）；成功时由后端关闭弹窗；取消与失败保持弹窗打开 |
| `move_item_to_desktop` | `popup` | `{ folderId: string; itemId: string }` | `DesktopExportResult` | `NOT_FOUND`, `DUPLICATE_NAME`, `ACCESS_DENIED`, `IO_ERROR` | 将条目从 EasyFolder 真实文件夹**移动**到桌面顶层（同盘 rename，保持文件名；桌面已有同名项目时拒绝且不覆盖；同步修剪 `itemOrder` 并广播 `folder:updated`） |
| `copy_item_shortcut_to_desktop` | `popup` | `{ folderId: string; itemId: string }` | `DesktopExportResult` | `NOT_FOUND`, `SHORTCUT_COPY_FAILED`, `ACCESS_DENIED`, `IO_ERROR` | 复制一份快捷方式到桌面且保留文件夹内原条目：`.lnk`/`.url`/`.appref-ms` 原样复制文件；其它文件/文件夹新建指向该项目的 `.lnk`；重名按 `名称 (2)` 规则生成新名，不覆盖 |
| `open_item_location` | `popup` | `{ folderId: string; itemId: string }` | `{ ok: true }` | `NOT_FOUND`, `TARGET_MISSING`, `ACCESS_DENIED` | 解析真实目标并在资源管理器中定位 |
| `close_popup` | `popup` | `{}` | `{ ok: true }` | — | 关闭按钮 / Esc 调用；隐藏弹窗并取消置顶 |
| `toggle_popup_maximize` | `popup` | `{}` | `{ maximized: boolean }` | — | 由 Rust 调整窗口矩形并广播 `popup:state` |
| `popup_external_drag` | `popup` | `{ active: boolean }` | `{ ok: true }` | — | 前端在 OS 拖拽 enter/over 传 `true`，leave / drop 处理完成后传 `false`；用于取消 / 抑制失焦延迟关闭（见 06 第 2.6 节） |
| `get_settings` | 所有窗口（`popup` / `rename` / `toast` / `settings`） | `{}` | `AppSettings` | — | 返回当前设置快照；窗口挂载时用于首次应用主题 / 圆角 / 图标大小 |
| `update_settings` | `settings` | `SettingsPatch`（`patch` 参数） | `AppSettings` | `IO_ERROR`, `INTERNAL` | 校验并原子持久化设置；`autostart` 同步写注册表；`customFolderIcon` 变化时对全部 EasyFolder 应用 / 移除 `desktop.ini` 图标；广播 `settings:changed` 与 `SettingsChanged` |
| `open_settings` | `popup` / 托盘 | `{}` | `{ ok: true }` | `INTERNAL` | 显示（首次则后台线程按需创建并居中）设置窗口；不抢任务栏 / Alt+Tab 槽位 |
| `close_settings` | `settings` | `{}` | `{ ok: true }` | — | 隐藏设置窗口（不销毁） |
| `open_app_picker` | `popup`（1.1） | `{ folderId: string }` | `{ ok: true }` | `NOT_FOUND` | 增加弹窗抑制计数、置顶显示 `app-picker` 并发送 `app-picker:open` |
| `list_picker_apps` | `app-picker`（1.1） | `{ folderId: string; query?: string }` | `{ apps: PickerApp[] }` | `NOT_FOUND`, `APPS_ENUM_FAILED` | 每次调用刷新已安装应用列表；`alreadyAdded` 针对 `folderId`；按名称排序 |
| `add_picker_apps` | `app-picker`（1.1） | `{ folderId: string; appIds: string[] }` | `AddResult` | `NOT_FOUND`, `IO_ERROR` | 在真实文件夹内创建指向应用（`shell:AppsFolder\<AppId>`）的 `.lnk`；成功 / 部分成功后选择器关闭并回到弹窗 |
| `close_app_picker` | `app-picker`（1.1） | `{}` | `{ ok: true }` | — | 取消 / Esc / 失焦 / ✕；隐藏选择器、解除弹窗抑制；焦点仍属于弹窗体系时回到弹窗，已被用户切换到其它应用时不抢焦点并让弹窗关闭（见 08 第 4.2 节） |

### 7.3 事件（Rust → Frontend）

事件通过 `emit_to(label, event, payload)` 发送到固定窗口；窗口在隐藏时仍保持监听。所有事件 payload 为 JSON 对象。

| 事件 | 目标窗口 | Payload | 触发时机 |
|---|---|---|---|
| `popup:open` | `popup` | `{ folderId: string }` | 单击覆盖图标 / 切换文件夹；Rust 已把窗口定位、设尺寸并显示；前端据此调用 `folder_detail` |
| `popup:state` | `popup` | `{ maximized: boolean }` | 最大化 / 还原 / 重新打开时 |
| `folder:updated` | `popup`、`app-picker`（1.1） | `{ folderId: string; reason: "add" \| "remove" \| "reorder" \| "rename" \| "icon" \| "validity" \| "delete" \| "external"; updatedItemIds?: string[] }` | 任何提交后的数据变化或目录监听检测到外部变化；`popup` 若当前展示该 `folderId`，重新调用 `folder_detail` 或按 `updatedItemIds` 局部刷新；`delete` 用于关闭正在显示该文件夹的弹窗；`app-picker` 据此刷新 `alreadyAdded` |
| `rename:open` | `rename` | `{ folderId: string; currentName: string }` | 覆盖图标右键「重命名」；Rust 已把窗口定位并显示 |
| `toast:open` | `toast` | `ToastPayload`（见下） | 覆盖图标拖放结果、首次引导、迁移/恢复错误、致命错误等需要桌面级提示时 |
| `toast:close` | `toast` | `{ toastId: string }` | 被新提示替换、计时到期或后端要求关闭时 |
| `app-picker:open` | `app-picker`（1.1） | `{ folderId: string }` | 弹窗「添加应用…」；Rust 已置顶显示选择器并增加弹窗抑制计数 |
| `settings:changed` | 所有窗口（全局 `emit`） | `AppSettings`（完整设置快照） | 任何设置变化（`update_settings`、托盘切换 `tilesVisible`/`autostart`、第二次启动唤醒、启动时自启动校准）之后；前端据此实时刷新主题 / 圆角 / 图标大小等外观 |

```ts
interface ToastPayload {
  toastId: string;
  layout: "single" | "onboarding";
  message?: string;                 // single 布局必填
  title?: string;                   // onboarding 布局必填
  lines?: string[];                 // onboarding 布局必填，1–2 行
  tone: "info" | "error";
  durationMs: number;               // 4000–5000 普通提示；8000 首次引导 / 恢复提示
}
```

说明：

- `folder:updated` 的 `reason` 语义：`add`（添加项目）、`remove`（移除项目）、`reorder`（排序）、`rename`（重命名文件夹，含外部改名同步）、`icon`（图标缓存就绪）、`validity`（状态校验变化）、`delete`（文件夹被删除/移出桌面）、`external`（目录监听检测到外部内容变化）。不再有 `restore`。
- 弹窗内的添加 / 移除提示由弹窗前端自己渲染，不通过 `toast:open`；`toast` 窗口只服务弹窗未打开的场景（覆盖图标拖入、首次引导、迁移/恢复错误）。
- 不新增 `folders:changed` 等前端事件；v1.0 前端没有文件夹列表视图。

### 7.4 错误码

| code | 含义 | 典型处理 |
|---|---|---|
| `NOT_FOUND` | 文件夹（`folderId` 不存在 / 已删除 / 无有效元数据）或条目不存在 | 前端关闭弹窗或刷新 |
| `INVALID_ARGUMENT` | 参数缺失 / 类型错误 | 开发者错误，记录日志 |
| `INVALID_NAME` | 名称为空、超长、含非法字符/保留名、以空格或点结尾 | 重命名小窗显示对应校验文案 |
| `DUPLICATE_NAME` | 与桌面其它项重名（大小写不敏感） | 重命名小窗显示 `rename.error.duplicate` |
| `UNSUPPORTED_ITEM` | 不属于支持的文件系统项（虚拟 Shell 项） | 提示 `toast.unsupported_item` |
| `SHORTCUT_COPY_FAILED` | 创建/复制 `.lnk` / `.url` 到 EasyFolder 文件夹失败 | 提示 `toast.shortcut_add_failed` |
| `ACCESS_DENIED` | 无权限读取 / 写入 / 定位 | 提示 `toast.access_denied` |
| `TARGET_MISSING` | 启动或定位时目标不存在 | 标记失效并提示 |
| `LAUNCH_FAILED` | Shell 启动失败（非取消） | 提示 `popup.toast.launch_failed` |
| `LAUNCH_CANCELLED` | 用户取消 UAC 或 Shell 明确取消 | 提示 `popup.toast.launch_cancelled`，不标记失效 |
| `INVALID_ORDER` | 排序文件名集合与当前目录不一致 | 前端重新拉取 `folder_detail` |
| `APPS_ENUM_FAILED` | `shell:AppsFolder` 枚举失败（1.1） | 选择器显示错误态，可重试 |
| `IO_ERROR` | 文件系统 / 元数据 / 回收站读写失败 | 提示失败，保留内存状态一致性，记录日志 |
| `INTERNAL` | 未分类错误 | 记录日志，提示通用失败 |

## 8. 无应用内撤销与提示语义

- 定位重构后**取消应用内撤销**：不再有撤销令牌、`undo_action` / `dismiss_action` 命令与 `UNDO_EXPIRED` 错误码（旧 `links/` 缓存清理逻辑一并移除）。
- 文件夹删除：真实文件夹整体移入回收站（`IFileOperation` / `SHFileOperation` + `FOF_ALLOWUNDO`）；用户需要恢复时使用系统回收站；还原后的文件夹自带元数据与快捷方式，桌面监听重新识别并显示覆盖图标。
- 添加 / 移除快捷方式：不提供应用内撤销；`AddResult` 不含 `undoToken`；弹窗内联提示与桌面 Toast 仅做信息/错误提示（单实例、自动消失、新提示替换旧提示）。
- `toast` 窗口同一时间只显示一条提示；被新提示替换时旧提示直接关闭。弹窗内联提示同理（同一时刻最多一条，完全由前端状态管理）。
- 图标缓存（`icons\`）仅为弹窗展示加速；启动时可清理孤儿文件；删除/移除条目不影响原目标文件。

## 9. 模块内部协作边界

各模块通过 core 公共服务与事件总线协作，禁止跨模块直接访问对方的窗口句柄或内部状态。

| 调用方 | 被调用方 | 方式 |
|---|---|---|
| M2 覆盖层 | core / Desktop 集成 | `snapshot_easyfolders()` 获取 `{ folder_id, name }` 等快照；`open_popup(folderId)` 请求 M3 打开 / 切换弹窗；`request_rename(folderId)` / `request_delete(folderId)` 走 M4/core 流程；拖放调用 `add_paths_from_desktop(folderId, paths)`（内部走 core 快捷方式添加）；拖动松手由 M2 桌面集成调用 `SelectAndPositionItems` + `SaveViewState` 并通知 core 更新 `desktopFallback` |
| M3 弹窗窗口管理 | core / M2 | 通过 core 获取 `FolderDetail` / `meta.popup`；通过 M2 查询覆盖图标锚点矩形（`tile_rect`）与显示器工作区；监听 `FolderDeleted` / 外部删除事件关闭弹窗 |
| M3 / M4 / M5 | core | 只调用 7.2 的公共命令实现（Rust 层直接调用同一 service 方法，不绕回 IPC） |
| core | M2 / M3 / M4 / M5 | `DomainEvent` 广播：`FoldersChanged`、`ItemsChanged`、`FolderRenamed`、`FolderDeleted`、`IconReady`、`ValidityChanged`、`LayoutChanged`（桌面布局变化）、`ToastRequested`、`PopupSwitchRequested` 等；由各模块订阅 |
| M2 / M4 | Toast | 通过 core 的 `ToastRequested` 领域事件（或统一 `ToastService`）请求 M4 展示桌面提示条；覆盖层不自己绘制 Toast |

**M2 `DesktopService` 需要提供的接口（语义级，命名可按现有代码调整）**：

- `snapshot_easyfolders() -> Vec<EasyFolderTileSnapshot>`（`folderId`、`name`、图标矩形/尺寸等；供覆盖层绘制与锚点）。
- `tile_rect(folderId) -> Option<Rect>`：EasyFolder 覆盖图标矩形（`monitorId` + DIP），供弹窗 / 重命名 / Toast 定位。
- 桌面布局读取：`GetViewModeAndIconSize` / `GetSpacing` / `GetCurrentFolderFlags` / `Items+GetItemPosition`（见 4.5）。
- 显示 / 隐藏真实桌面图标：`hide_real_icons(folderIds)` / `restore_real_icons(folderIds)`（属性 + 视图重过滤 + 位置恢复；仅 EasyFolder 自身条目；含崩溃恢复与降级策略）。
- 位置回写：`move_desktop_item(folderId, target_grid_pos)`（`SelectAndPositionItems` + `SaveViewState`；检查空闲格、夹紧工作区；自动排列/排序时降级）。
- 外部变化通知：目录监听 / 显示 / DPI / Explorer 重启后重读布局并发布 `LayoutChanged` / 更新快照。
- `monitor_work_area(monitor_id)`、`monitor_at_point(physical_x, physical_y)`、`primary_monitor_id()`。

关键职责归属：

- **桌面扫描 / 目录监听 / `.easyfolder\meta.json` / 创建 / 重命名（Windows 命名规则）/ 回收站删除 / 旧数据迁移 / 快捷方式创建解析去重启动 / 图标缓存**：core（M0 + M1，实现在实现阶段按模块拆分）。
- **桌面图标布局读取 / 真实图标隐藏恢复 / 覆盖层绘制 / 拖动与网格吸附 / 位置回写 / Z 序**：M2（Desktop / Native）。
- **弹窗是否关闭、是否被抑制、是否切换文件夹、鼠标按住延迟关闭**：M3 窗口管理器；M4 / M5 通过显式 `begin/end_modal_suppression`（内部接口）告知打开 / 关闭了子系统窗口。子系统窗口结束时统一规则：若前台焦点可以回到弹窗体系（选择器取消 / 确认、原生对话框返回且没有切走），恢复弹窗焦点并保持打开；若用户已明确切换到其它应用窗口，则以 `end_modal_suppression(focus_popup = false)` 结束抑制，弹窗按正常失焦关闭，不抢回焦点。
- **托盘 / 弹窗 / 覆盖图标右键菜单** 各自实现：覆盖图标右键原生菜单（M2），弹窗内自定义菜单（M3），托盘菜单（M4）。
- **文件夹默认命名、重命名校验、回收站删除、排序校验**：core；**桌面图标位置与隐藏恢复**：M2 桌面集成。

## 10. 安全、权限与隐私

- 可执行文件清单保持 `asInvoker`；不写 `Program Files`、不写 HKLM、不装服务 / 驱动 / 计划任务。开机自启只写 `HKCU\...\Run`。
- 不自动提权启动目标程序；需要管理员权限的快捷方式由系统 Shell 弹 UAC，用户取消映射为 `LAUNCH_CANCELLED`。
- **文件写入边界**：只允许在已识别 EasyFolder 的真实文件夹内创建/复制/删除快捷方式、写入 `.easyfolder\meta.json`；只允许临时修改 EasyFolder 文件夹自身的 `HIDDEN|SYSTEM` 属性并恢复；删除文件夹/普通条目仅移入回收站；不修改、不移动、不删除快捷方式指向的原文件/原快捷方式；路径来自用户拖放 / 文件选择器，写盘前校验并规范化为绝对路径。
- **桌面图标层边界**：只读读取桌面布局；只对 EasyFolder 自身条目隐藏/写位置；不改动其它桌面项；所有隐藏/位置改动可恢复、崩溃可恢复（见 4.5）。
- 日志写入 `%LOCALAPPDATA%\EasyFolder\logs\`，单文件 2 MB × 3 轮转；日志可含路径用于排障，仅保存在本机，不上传。
- WebView 内容安全策略仅允许本地资源、内联样式与后端提供的图标 URL；不允许远程导航与新窗口；无 HTTP 客户端。
- 已知平台限制（文档化即可，不绕过）：来自管理员权限进程的拖放被 UIPI 阻止；UWP / 商店应用不能通过文件拖放添加，1.1 用应用选择器；`ShowSuperHidden=1` 时真实图标无法通过属性隐藏（降级透明命中区）；自动排列/按名称排序时位置写回降级。

## 11. 技术预研清单

预研结果写入 `docs/spikes/`，通过后再全面实现对应模块。

| ID | 问题 | 负责 | 状态 / 通过标准 |
|---|---|---|---|
| S-B1 | 桌面图标网格与位置读取（单/多显示器、DPI、图标大小、视图标志） | Desktop | ✅ [S-B1-B6.md](./spikes/S-B1-B6.md)：Shell 视图接口成功；多显示器待真机补验 |
| S-B2 | 真实图标隐藏 / 覆盖与恢复（双图标、重影、崩溃、Explorer 重启、Win+D） | Desktop | ✅ 临时 `HIDDEN\|SYSTEM` + 视图重过滤方案；位置恢复与崩溃恢复流程已验证；`ShowSuperHidden=1` 降级已定义；`SFVM_*`/`IShellFolderView` 已否决 |
| S-B3 | 拖动与位置回写（网格吸附、位置同步持久化、自动排列降级、无残影） | Desktop | ✅ `SelectAndPositionItems` + `SaveViewState` 跨 Explorer 重启保持；空闲格避让与取消隐藏恢复验证；自动排列/排序降级待真机补验 |
| S-B4 | 桌面监听与元数据识别（FOLDERID_Desktop 重定向、目录监听、隐藏元数据同步） | Core / Desktop | ✅ `ReadDirectoryChangesW` 五类事件 + 外部改名/删除同步；OneDrive 重定向待真机补验 |
| S-B5 | 快捷方式生成 / 解析（`.lnk`/`.url` 复制与 IShellLinkW、去重、失效、UAC） | Core | ✅ 复用 S5 结论 + 文件夹 `.lnk` 创建/复制/启动验证 |
| S-B6 | 桌面图标渲染（图标提取、标签字体/阴影/换行/DPI 一致性） | Desktop | ✅ `IShellItemImageFactory` 66×66 与桌面一致；标签字体/行高/间距度量完成；颜色/阴影待真机截图微调 |
| S1 | Tauri 2 无边框透明弹窗样式、失焦延迟关闭 | M3 | 已实现（M3，历史结论保留；弹窗内容/锚点按本次重构适配） |
| S2 / S3 | 原生覆盖层 Z 序共存、空白点击穿透、OLE 拖放、多显示器覆盖层 | M2 | 已实现（[S2-S3.md](./spikes/S2-S3.md)；与动态壁纸软件真机验收仍按 09 第 4 节） |
| S4 | Tauri OS 拖放进入弹窗 + 失焦延迟关闭 + 选择器抑制 | M3 / M4 | 已实现（M3 / M4） |
| S5 | 快捷方式语义（参数、管理员标记、`.url`、相对路径、删除原快捷方式后仍可启动） | M1 | 已通过（[S5.md](./spikes/S5.md)） |
| S6 | `shell:AppsFolder` 枚举、图标提取、Win32 与打包应用激活 | M5 | 1.1 待做 |

## 12. 契约变更流程

1. 提出变更：写清要改的字段 / 命令 / 事件 / 窗口 label、原因、受影响的模块。
2. 集成方确认后先改本文件与 01（若涉及用户行为），再同步 `src/shared/types.ts`、Rust 类型与 Mock 夹具。
3. 各模块按新契约更新；破坏性变更在 v1.0 开发期间直接替换，发布后只能以新增可选字段 / 新命令方式兼容。

本次（2026-12-23）定位重构已按上述流程更新 01 / 02 / 05 / 06 / 07；共享类型 `src/shared/types.ts`、Rust 类型与夹具在实施阶段（阶段 1）同步替换。

未列入本文的跨模块需求，默认不做；需要时先补契约再实现。
