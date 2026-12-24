# S-B1–S-B6 预研：真实文件夹 + 路线 B 自绘桌面图标

> 日期：2026-12-23 · 环境：Windows 11 24H2 x64 · 单显示器 200% 缩放（工作区物理 2560×1504）· `windows` 0.62
> 原型：`src-tauri/examples/spike_sb.rs`（`cd src-tauri && cargo run --example spike_sb -- <command>`；`read` / `rects` 只读，其余命令会临时修改测试文件夹/桌面状态并自行恢复）
> 预研期间创建的桌面测试文件夹 `EasyFolder-Spike-Test` 与探针文件均已删除；桌面布局与初始快照逐项比对一致（61 项、位置无差异）；`IconSize/FFlags` 已还原（33 / `0x40200224`）。

## 0. 结论总览

| 预研项 | 结论 | 推荐实现 |
|---|---|---|
| **S-B1** 网格与位置读取 | ✅ 可行 | `IShellWindows` → `IShellBrowser` → `IShellView` → **`IFolderView` / `IFolderView2`**；位置用 `GetItemPosition`，网格用 `GetSpacing`，图标尺寸用 `GetViewModeAndIconSize`，视图标志用 `GetCurrentFolderFlags` / `GetSortColumns` |
| **S-B2** 真实图标隐藏/恢复 | ✅ 可行（有明确条件） | 运行时给 EasyFolder 文件夹临时加 **`FILE_ATTRIBUTE_HIDDEN \| SYSTEM`**，配合 `IShellView::Refresh()` 或 `SHChangeNotify(SHCNE_UPDATEDIR)` 立即生效；退出/隐藏时还原属性并回写位置。`IShellFolderView` / `SFVM_REMOVEOBJECT` 在此 Windows 版本不可用 |
| **S-B3** 拖动与位置回写 | ✅ 可行 | `IFolderView::SelectAndPositionItems(..., SVSI_POSITIONITEM)` + `IShellView::SaveViewState()`；已实测跨 Explorer 重启保持。需处理"取消隐藏后图标位置回到首个空位"与"目标格被占会挤走原图标"两个副作用 |
| **S-B4** 桌面监听与元数据 | ✅ 可行 | `SHGetKnownFolderPath(FOLDERID_Desktop)` + `ReadDirectoryChangesW`（Create/Modify/Rename/Delete 均已验证）+ 去抖后重扫顶层带 `.easyfolder\meta.json` 的目录 |
| **S-B5** 快捷方式生成/解析 | ✅ 可行 | 复用 `core/references` 的 `scan_lnk` / `parse_url_target`；`.lnk`/`.url` 源字节复制，其余用 `IShellLinkW` 生成；目标含 `.easyfolder` 拒绝；目标/参数去重 |
| **S-B6** 桌面图标渲染 | ✅ 可行 | `IShellItemImageFactory::GetImage` 按 `imageSize × scale` 请求（实测 66×66 与桌面一致）；标签字体 `Microsoft YaHei UI / -12 (DIP) / 400`，行高 16.5 DIP、最多 2 行、与图标间距 4 DIP |

**总体结论：路线 B 基础定位可行，可以进入实施阶段**（需保留 §S-B2 的 `ShowSuperHidden=1` 降级策略与 §S-B3 的自动排列/排序降级策略；多显示器与真机交互按原计划在阶段 2/3 回归）。

---

## S-B1 桌面图标网格与位置读取

### 实测（本机，200% 缩放，桌面图标设置 `IconSize=33`）

Shell 视图链路（`spike_sb read`）：

- `IShellWindows::FindWindowSW(CSIDL_DESKTOP=0, SWC_DESKTOP, SWFO_NEEDDISPATCH)` 成功拿到桌面 `IDispatch`；`IServiceProvider::QueryService(SID_STopLevelBrowser)` → `IShellBrowser::QueryActiveShellView()` → `IShellView` → cast `IFolderView2` 全部成功。
- `IShellView::GetWindow()` 返回视图窗口 `SHELLDLL_DefView`；本机 `rect = (0,0)-(2560,1600)`。
- `IFolderView::GetCurrentViewMode()` = `FVM_ICON(1)`；`IFolderView2::GetViewModeAndIconSize()` = `ICON, imageSize=33`（与注册表 `HKCU\...\Shell\Bags\1\Desktop\IconSize=33` 一致；该值是 **DIP**）。
- `IFolderView::GetCurrentFolderFlags()` = `0x40200224`：`SNAPTOGRID(0x4) | DESKTOP(0x20) | NOCLIENTEDGE(0x200) | FULLROWSELECT(0x200000)` + `0x40000000`；**`FWF_AUTOARRANGE(0x1)` 未置位**。`GetAutoArrange()` 的 `S_OK/S_FALSE` 在 Rust 中均为 `Ok`，应以 flag 位判断自动排列。
- `IFolderView::GetSpacing()` = `(150, 166)`（**物理像素**，即网格单元步长，@200% = 75×83 DIP）。`GetDefaultSpacing()` 返回 `(192, 67)`，与网格不符，不采用。
- `GetSortColumnCount()` = 0（当前未按列排序）。
- `ItemCount(SVGIO_ALLVIEW)` = 61（合并了用户桌面与公共桌面 `C:\Users\Public\Desktop` 的项）。
- **枚举注意**：必须用 `IFolderView::Items(SVGIO_ALLVIEW)` → `IEnumIDList` 拿 child pidl，再用 `SHCreateItemFromIDList(pidl)` 取显示名/路径；`IFolderView2::GetItem(index)` 与 `Items()` 的枚举顺序**不一致**，不能按索引对应。
- **位置含义**：`IFolderView::GetItemPosition(pidl)` 返回物理像素，与桌面 `SysListView32` 的 `LVM_GETITEMPOSITION` 完全相等（只读交叉验证用 `VirtualAllocEx` 远程内存）。它是**图标位图左上角**，不是网格单元左上角。本机实测：
  - 图标 33 DIP（物理 66px）：位置 = `(42 + 150×列, 2 + 166×行)`，其中 `42 = (150-66)/2`。
  - 切到 48 DIP（`SetViewModeAndIconSize(ICON, 48)`，已还原 33）：`GetSpacing=(150,206)`，位置 = `(27 + 150×列, 2 + 206×行)`，`27 = (150-96)/2`。
  - 通用公式：`iconPx = round(imageSize × scale)`；`x0 = (pitchX - iconPx)/2`；`y0 ≈ round(1 DIP × scale)`（@200% = 2px）；`itemPos = (x0 + col×pitchX, y0 + row×pitchY)`。
- 列表/网格坐标是**桌面视图窗口坐标**（单屏时等于屏幕物理像素）；视图窗口覆盖虚拟桌面。多显示器场景未在本机验证（当前仅单屏），实现时应通过视图窗口原点/虚拟屏幕坐标转换到各显示器工作区。
- 标签度量（`LVM_GETITEMRECT` 只读诊断，`LVIR_BOUNDS/ICON/LABEL`）：
  - 33 DIP 图标：单行标签 bounds `150×104`，双行 `150×135`；标签顶部 = `pos.y + iconPx + 8px`（4 DIP）；标签最大宽度约 148px（单元 150px）；行高 33px = **16.5 DIP**，最多 **2 行**。
  - 48 DIP 图标：bounds `150×134`，标签顶部 = `pos.y + 96 + 8`。
- 字体：`SystemParametersInfoW(SPI_GETICONTITLELOGFONT)` 返回 `lfHeight=-12`、`lfWeight=400`、`lfFaceName="Microsoft YaHei UI"`（`SystemParametersInfoForDpi` 在本环境返回失败，可用 SPI 字体 + 显示器缩放换算像素字号）。200% 下字号 24px、实测行盒 33px。

### 结论与推荐

- 采用官方 Shell 视图接口读取，不依赖桌面 ListView 消息（远程内存只作为原型期诊断手段，不进入产品代码）。
- 读取内容：`GetViewModeAndIconSize`（图标 DIP 尺寸）、`GetSpacing`（物理步长）、`GetCurrentFolderFlags`（自动排列/对齐网格）、`GetSortColumnCount/Columns`（排序）、`Items(SVGIO_ALLVIEW)+GetItemPosition`（每个桌面项的位置）。
- 视图/桌面变化（图标大小、DPI、分辨率、Explorer 重启）后必须重新获取视图对象并重读这些值；`imageSize` 为 DIP，物理像素乘显示器 scale。

---

## S-B2 真实图标隐藏/恢复

### 实测候选方案

| 方案 | 结果 |
|---|---|
| `IShellFolderView`（QueryInterface 自 `IShellView`） | ❌ `E_NOINTERFACE`（`IShellFolderViewDual` 同样失败）；现代 Shell 视图不再暴露旧接口 |
| `SHShellFolderView_Message(view_hwnd, SFVM_REMOVEOBJECT, remote_pidl)` | ❌ 返回 0 但无效（`ItemCount`/视图项不变）；需要跨进程远程 pidl 且在当前 Win11 桌面视图上无效果。早先一次“看似生效”实际是隐藏属性 + Refresh 过滤所致 |
| 文件夹临时加 `FILE_ATTRIBUTE_HIDDEN \| FILE_ATTRIBUTE_SYSTEM` + 触发视图重过滤 | ✅ 生效（详见下） |
| `IFolderView2::SetCurrentFolderFlags(FWF_NOICONS)` | 仅全桌面隐藏全部图标，不采用 |

### 隐藏属性方案实测细节

- 本机 Explorer 设置：`Advanced\Hidden = 1`（**已开启"显示隐藏的文件"**）、`ShowSuperHidden = 0`（默认：隐藏受保护的操作系统文件）。
- 给测试文件夹加上 `HIDDEN|SYSTEM`（`0x10 → 0x16`）后：
  - 仅发 `SHChangeNotify(SHCNE_UPDATEITEM)` **不会**立刻消失；
  - 发 `SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW|SHCNF_FLUSH, 桌面路径)` **或** `IShellView::Refresh()` 后，图标立刻从桌面视图移除（`ItemCount 62→61`，`in_view=false`），即使"显示隐藏文件"已开启（因为 `ShowSuperHidden=0` 把隐藏+系统项视为受保护系统文件）。
- 还原：清除 `HIDDEN|SYSTEM` 位（保留其它属性位）后同上触发重过滤，图标重新出现。
- **副作用（重要）**：重新出现时 Explorer 把它当作新项放到**首个空网格位**（实测 `(642,500) → (492,1164)`），原位置丢失；其它图标位置不受影响（快照逐项 diff 仅该测试项变化）。
- **恢复位置已验证**：`IFolderView2::SetRedraw(false)` → 清属性 + `SHChangeNotify(SHCNE_UPDATEDIR)` → 轮询直到项重新出现在视图（`Items` 枚举到 pidl）→ `SelectAndPositionItems(savedPos, SVSI_POSITIONITEM)` → `IShellView::SaveViewState()` → `SetRedraw(true)`，最终位置准确恢复（实测恢复到 `(642,500)`）。
- **崩溃/Explorer 重启**：隐藏属性留在磁盘上；重启 Explorer 后该图标仍不显示（不会自动恢复），需下次启动 EasyFolder 时执行恢复流程。测试文件夹保持隐藏并重启 Explorer 后确认 `item not found in desktop view`；清属性 + `SHCNE_UPDATEDIR` 后重新出现于首个空位，再用上述恢复流程回到原位置。
- 属性变更会触发 `ReadDirectoryChangesW` 的 `FILE_NOTIFY_CHANGE_ATTRIBUTES` 事件；监听端必须忽略/吸收自身引起的属性变更，避免循环。

### 条件与降级

- 当用户取消勾选"隐藏受保护的操作系统文件"（`ShowSuperHidden=1`）时，`HIDDEN|SYSTEM` 项会显示（可能变暗），属性方案失效。**降级策略**：检测到 `ShowSuperHidden=1` 时不隐藏真实图标、覆盖层不绘制第二个图标，改为在真实文件夹图标位置保留 **透明命中区域**（仍可拦截点击/右键/拖动，拖动后通过 `SelectAndPositionItems` 移动真实图标），并记录日志/提示。该分支未在本机切换系统设置验证，按已知 Shell 语义预留。
- 若应用崩溃，文件夹会保持隐藏直到下次启动恢复；因此必须：
  1. 在 `.easyfolder\meta.json` 记录最后已知桌面位置（fallback）；
  2. 启动扫描时识别带隐藏属性的 EasyFolder 文件夹，按恢复流程还原位置再进入运行态；
  3. 记住/还原属性时保留原始其它属性位（不要写死 `0x10`）。

### 结论

临时 `HIDDEN|SYSTEM` + 视图重过滤是当前版本最小侵入、可恢复、崩溃可恢复的可行方案；`SFVM_*`/`IShellFolderView` 已确认不可用，不投入实现。覆盖层绘制无需覆盖真实图标（图标已被隐藏）。

---

## S-B3 拖动与位置回写

### 实测

- `IFolderView::SelectAndPositionItems(1, &pidl, &POINT{x,y}, SVSI_POSITIONITEM)` 成功；
  - `GetItemPosition` 立即返回新位置；
  - 坐标与 `GetItemPosition` 相同（图标位图左上角物理像素）；
  - **非网格坐标会被 Explorer 自动吸附到最近的网格位**：目标 `(700,200)→(642,168)`、`(760,260)→(792,334)`、`(600,330)→(642,334)`。
- **持久化**：`IShellView::SaveViewState()` 后位置写入 `HKCU\Software\Microsoft\Windows\Shell\Bags\1\Desktop\IconLayouts`（本 build 无 `ItemPos*` 值；移动前后该二进制值 hash 变化）；**实际强制结束并重启 `explorer.exe` 后位置仍保持**（测试项 `(642,500)` 重启后位置不变）。
- **碰撞副作用**：把项移动到已被占用的网格位时，Explorer 会把原占用项挤到下一个空位（实测把测试项移到某个已占网格位的桌面项上后，该桌面项被移到下一个空位 `(492,1330)`）。**实现时不能直接写最近格，必须先读取全部桌面项位置，选最近空闲格**；并把被挤走的项恢复/通知布局同步（本预研已恢复）。
- 取消隐藏后的位置恢复：见 S-B2（`SetRedraw(false)` + 重新显示 + `SelectAndPositionItems` + `SaveViewState` + `SetRedraw(true)`），已实测。
- 取消/失败/自动排列：`FWF_AUTOARRANGE` 与排序（`GetSortColumnCount>0`）未实测（切换会改变用户桌面排列，预研未修改）。设计降级：检测到自动排列/排序时禁止自定义拖动持久化（或仅允许拖动到 Explorer 排定的位置），记录日志并从视图重新读取位置；不写回无效坐标。

### 结论与推荐拖动流程

1. 覆盖层复用 M2 命中/拖动状态机：左键按下、位移 ≥5 DIP 进入拖动；拖动中覆盖层按当前图标像素尺寸绘制浮起图标（旧位置在同一帧清除，禁止用旧快照重绘——§13 残影教训）。
2. 松手：用 `GetSpacing` + 图标尺寸推导网格原点（或取任一现有项的 `GetItemPosition` 作为锚点），计算最近网格位置 → 若该位置被其它桌面项占用，选最近空闲格 → 按目标显示器工作区（扣除任务栏）夹紧 → `SelectAndPositionItems(pidl, pos, SVSI_POSITIONITEM)` → `IShellView::SaveViewState()` → 以 `GetItemPosition` 结果作为最终位置刷新覆盖层/元数据 fallback。
3. Esc/失去捕获：恢复原覆盖层位置，不调用 `SelectAndPositionItems`。
4. 退出/隐藏（`tilesVisible=false`）：清隐藏属性 → 重过滤 → 对每个 EasyFolder 项 `SelectAndPositionItems(savedPos)` + `SaveViewState()` 恢复位置（`SetRedraw(false/true)` 包裹避免闪动）。
5. 覆盖层锚点 `tile_rect(folderId)` 返回 EasyFolder 覆盖图标矩形（位置 = `GetItemPosition`，尺寸 = `iconPx` 正方形）；弹窗/重命名/Toast 定位改用它。
6. 拖动开始若弹窗可见则关闭弹窗（恢复 M3 联动）。

**结论：可行**；已用真实 Explorer 验证读取、写回、吸附、持久化（含重启）与恢复位置；自动排列/排序降级需在真机阶段补验收。

---

## S-B4 桌面监听与元数据识别

### 实测

- `SHGetKnownFolderPath(FOLDERID_Desktop)` → `%USERPROFILE%\Desktop`（未在此机测试 OneDrive 重定向，同一 API 会跟随重定向）。
- `ReadDirectoryChangesW`（`CreateFileW(desktop, FILE_LIST_DIRECTORY, FILE_SHARE_READ|WRITE|DELETE, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS)`，filter `FILE_NOTIFY_CHANGE_FILE_NAME|DIR_NAME|ATTRIBUTES|SIZE`）实测收到全部事件类型：添加 `1`、修改 `3`、重命名旧名 `4`/新名 `5`、删除 `2`，文件名为正确 UTF-16。解析 `FILE_NOTIFY_INFORMATION` 时文件名从条目偏移 +12 读取（不要直接用 crate 结构的 `[u16;1]` 指针，会读到 16 字节对齐后的垃圾）。
- 外部文件系统操作（不经过 EasyFolder）：
  - 新建带 `.easyfolder` 的测试文件夹：桌面视图约 1 秒内自动出现（延迟不稳定）；
  - 在资源管理器外重命名测试文件夹为 `EasyFolder-Spike-Renamed`：约 1–2 秒内视图更新，位置不变（`(642,500)`），`.easyfolder` 内容与 `meta.json` 的 `id` 保持不变；
  - 外部删除文件夹：视图自动移除。
- 隐藏元数据：`.easyfolder` 目录 `HIDDEN|SYSTEM`（属性 `0x16`），普通 `std::fs` 可正常读取其中的 `meta.json`；`ReadDir` 能看到隐藏目录。桌面扫描只遍历 `FOLDERID_Desktop` 顶层（不递归），公共桌面 `C:\Users\Public\Desktop` 不扫描（但 Shell 视图是合并视图，位置读取包含公共桌面项，需按路径过滤/区分）。
- 视图对象 `IShellView`/`IFolderView` 在 Explorer 重启后会更换 HWND（本机重启前 20140 → 重启后 0x502e），不能缓存长期使用；需要在匹配事件后重新获取。

### 推荐

- 独立线程用 `ReadDirectoryChangesW` 监听 `FOLDERID_Desktop`（仅顶层，`bWatchSubtree=false`），事件去抖 ~150–300ms 后在 STA 池重扫：顶层目录 → 检查 `.easyfolder\meta.json` 可解析 → 识别为 EasyFolder；同步外部新建/改名/删除；忽略自身属性/快捷方式写入引起的事件（按操作序号或比对状态过滤）。
- 视图位置/图标尺寸变化：在文件事件去抖后、显示器/DPI 变化（`WM_DISPLAYCHANGE`/`WM_DPICHANGED`）、桌面被激活/Explorer 重启（视图 HWND 变化检测）时重读 `GetViewModeAndIconSize/GetSpacing/GetCurrentFolderFlags/Items+GetItemPosition`；必要时用 `IShellView::Refresh()` 重建。
- 元数据损坏/缺失：按普通文件夹处理、记日志、不删除；已识别文件夹改名保留 `id`；移出桌面后不再作为 EasyFolder（元数据留在原文件夹内不影响普通使用）。

**结论：可行。**

---

## S-B5 快捷方式生成/解析

### 实测（`spike_sb shortcut`）

- 用 `IShellLinkW::SetPath` + `IPersistFile::Save` 在临时 EasyFolder 文件夹内创建指向**文件夹**的 `.lnk`：`scan_lnk` 解析出 `target_path`、`resolved=true`，目标 `is_dir()=true`。
- 字节复制一个带参数与工作目录的 `.lnk`（`wscript.exe "marker.vbs"`，工作目录=临时目录）到文件夹内：`scan_lnk` 的 `target_path` 一致、`arguments` 一致、`working_directory` 一致；`ShellExecuteExW` 打开复制后的 `.lnk`，100ms 内 `wscript.exe` 在预置工作目录生成 `marker.txt` → 参数/工作目录/启动语义由 Shell 保留。
- 字节复制 `.url`：`parse_url_target` 返回 `https://example.com/path?q=1`。
- 文件名冲突按 Windows 方式递增：已存在 `Outer App.lnk` 时创建 `Outer App (2).lnk` 成功（实现需大小写不敏感去重）。
- 嵌套检测：目标目录含 `.easyfolder\meta.json` 时识别为 EasyFolder，应拒绝加入。
- 复用现状：`core/references.rs` 的 `scan_lnk`（含 `SLGP_RAWPATH`/解析目标/`working_directory`）、`parse_url_target`、`path_key` 规范化可直接复用；`.lnk`/`.url` 字节复制保留图标、管理员标记等语义（S5 结论）。

### 推荐

- 添加源为 `.lnk` / `.url`：优先字节复制原文件到目标 EasyFolder 文件夹（不移动原文件）；其余（`.exe`、普通文件、真实文件夹）用 `IShellLinkW` 创建 `.lnk` 指向绝对路径。
- 去重：解析文件夹内已有项的目标（`.lnk` 目标路径+参数、`.url` URL），大小写不敏感 + 路径规范化比较；重复返回 `skippedDuplicates`。
- 冲突命名：`名称 (2).扩展名` 递增；保留原扩展名。
- 失效项：解析不到/目标不存在 → `missing` 状态，不删快捷方式。
- 嵌套：任何入口（选择器/拖入/未来创建）遇到含 `.easyfolder` 的目录都跳过并记为拒绝。
- `shellApp`（v1.1）仍可延后。

**结论：可行，复用现有解析/去重核心即可。**

---

## S-B6 桌面图标渲染

### 实测（`spike_sb render`）

- `SHGetImageList` 图标尺寸（DPI 200% 下）：`SHIL_SMALL 32×32`、`SHIL_LARGE 64×64`、`SHIL_EXTRALARGE 96×96`、`SHIL_JUMBO 256×256`（即 16/32/48/128 DIP）。
- 桌面实际 `imageSize=33 DIP`（物理 66px）：`IShellItemImageFactory::GetImage(SIZE{66,66}, SIIGBF_ICONONLY|SIIGBF_BIGGERSIZEOK)` 返回精确 `66×66` 32bpp 带 alpha 位图；请求 32/33/48/64/96/128/256 均返回请求尺寸。文件夹图标内容包围盒（alpha>0）`(4,8)-(61,54)`（约 58×47px），可用 66×66 位图直接按 `GetItemPosition` 绘制在覆盖层。
- 标签字体：`SystemParametersInfoW(SPI_GETICONTITLELOGFONT)` → `Microsoft YaHei UI`，`lfHeight=-12`（DIP），`lfWeight=400`；`SystemParametersInfoForDpi` 本环境调用失败，按显示器 scale 换算字体像素（200% → 24px em）。实测标签行高 33px（16.5 DIP），最多两行；标签顶部 = 图标顶 + `iconPx` + 8px（4 DIP）；最大行宽约 148px（单元 150px）。
- 图标位置与 `GetItemPosition` 对齐（`pos` 即图标位图左上角）；覆盖层按物理像素绘制 66×66 图标即与真实桌面图标逐像素同位置同尺寸。
- 现有 `desktop/render.rs` 的 GDI+ 文本测量/绘制、`core/icons.rs` 的 `GetDIBits→RGBA/PNG` 提取路径均可复用（`extract_icon_png` 目前固定 128px，需要参数化目标像素尺寸并按 `(路径, 像素尺寸, DPI)` 缓存）。
- 颜色/阴影：本机未能在前景窗口遮挡下抓取桌面真机截图，标签颜色/阴影需在实现阶段以真机截图为基准微调（Windows 11 默认桌面标签样式：浅色文字+深色阴影；要求"一致/近似"）。
- 徽标：在提取的 66×66 图标右下角叠加小尺寸 EasyFolder 标识（矢量绘制，DPI 缩放），不改变原图标网格占位。

### 推荐

- 运行期对每个 EasyFolder 文件夹用 `IShellItemImageFactory` 以 `iconPx = round(imageSize × scale)` 取图标（必要时加缓存），叠加徽标后按 `GetItemPosition` 物理像素绘制到覆盖层；标签用系统图标标题字体的 DIP 尺寸换算 + GDI+ 居中、最多两行、省略号。
- DPI/图标大小变化时清缓存重新提取与布局；多显示器按各自 scale 计算。

**结论：可行。**

---

## 待真机补验 / 已知限制

1. 多显示器、混合 DPI、OneDrive 重定向桌面：当前环境单屏 200%，仅按接口语义设计，需阶段 2/3 真机回归。
2. `ShowSuperHidden=1`（显示受保护操作系统文件）下属性隐藏失效：走透明命中区降级，未实际切换验证。
3. 自动排列 / 按名称排序开启时的位置回写降级：未实际切换验证（避免破坏用户桌面排列），实现时检测 flag 并降级。
4. S-B2 方案依赖运行期修改用户文件夹属性（HIDDEN|SYSTEM）；必须保证正常退出、隐藏覆盖层、`--autostart`、崩溃后下次启动都能恢复属性与位置。
5. 标签文字颜色/阴影、悬停/拖起视觉需在实现阶段做真机截图对比。
6. 与用户动态壁纸软件的共存仍按 S2/S3 既有结论在真机验收（本次未改变覆盖层 Z 序方案）。
7. **TranslucentTB 注意**：预研验证"跨 Explorer 重启保持位置"时，在约 20 秒内连续强制重启了两次 `explorer.exe`，触发本机 TranslucentTB（2026.4）的"30 秒内 Explorer 重启两次"保护，弹出致命错误/冲突提示并自行退出（表现类似显示冲突、任务栏透明消失）。已手动重启 TranslucentTB 恢复（进程运行中，`ExplorerTAP.dll` 已重新注入 Explorer）。EasyFolder 运行期本身不重启 Explorer，不影响方案共存；但后续实施/QA 回归中**不要短时间内连续重启 Explorer**（如需单次重启，间隔 >30 秒）。
