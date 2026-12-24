# EasyFolder 交接报告：定位重构 · 阶段 2（桌面图标融合）

> 日期：2026-12-23 · 范围：真实文件夹 + 路线 B 自绘桌面图标定位重构 · 当前完成：**阶段 0、阶段 1、阶段 2** · 下一步：**阶段 3（QA / 收尾）**
> 权威需求/决策：[handoff-folder-repositioning.md](./handoff-folder-repositioning.md) · 预研记录：[spikes/S-B1-B6.md](./spikes/S-B1-B6.md) · 实施流水：[decisions.md](./decisions.md) §14–§17 · 上一阶段交接：[handoff-repositioning-phase1.md](./handoff-repositioning-phase1.md)
> 权威契约（v0.2）：[01-product-spec.md](./01-product-spec.md)、[02-architecture-and-contracts.md](./02-architecture-and-contracts.md)、[05-desktop-tile-layer.md](./05-desktop-tile-layer.md)、[06-popup-window.md](./06-popup-window.md)、[07-tray-dialogs-toast.md](./07-tray-dialogs-toast.md)
> **阶段 3 更新（2026-12-23）**：真机验收已完成核心链路，发现并修复 4 处问题（标签 DPI、降级命中区、自动排列降级、隐藏项冲突 re-home），详见 [qa-phase3-device-report.md](./qa-phase3-device-report.md) 与 [decisions.md](./decisions.md) §19。

## 1. 本次任务完成概览（阶段 2）

| 子项 | 状态 | 落地内容 |
|---|---|---|
| 桌面 Shell 视图集成（S-B1） | ✅ 完成 | 新增 `desktop/shell.rs`（COM/STA）：`IShellWindows → IShellBrowser → IShellView → IFolderView2`；`GetViewModeAndIconSize`、`GetSpacing`、`GetCurrentFolderFlags`、`GetSortColumnCount`、`Items(SVGIO_ALLVIEW)` + `SHCreateItemFromIDList` 枚举路径/位置；`ClientToScreen` 归一化到虚拟屏幕物理像素；全部在 STA 池执行，COM 对象在单个 job 内打开/释放 |
| 真实图标隐藏 / 恢复（S-B2） | ✅ 完成 | `shell::hide_paths`（保存 `orig & !(HIDDEN\|SYSTEM)` → 设置 `HIDDEN\|SYSTEM` → `SHChangeNotify(SHCNE_UPDATEDIR, FLUSH)`）；`shell::restore_and_reposition`（`SetRedraw(false)` → 清属性 → 重过滤 → 轮询出现 → `SelectAndPositionItems` → `SaveViewState` → `SetRedraw(true)`）；启动崩溃恢复（`HIDDEN\|SYSTEM` 遗留 + `meta.desktopFallback`）；`ShowSuperHidden=1` 降级为透明命中区 |
| 桌面图标级绘制（S-B6） | ✅ 完成 | 重写 `desktop/render.rs`：按 `imageSize × scale`（本机 66px）提取/绘制文件夹图标 + 右下角 EasyFolder 徽标（accent 圆 + 白环 + E 字）；标签用 `SPI_GETICONTITLELOGFONT`（Microsoft YaHei UI / -12 DIP / 400）+ GDI+，最多 2 行居中省略号，行高 16.5 DIP，图标-标签间距 4 DIP，宽度匹配网格；悬停/按下/重命名高亮/新建脉冲/拖入目标态/拖动浮起 |
| 拖动 + 网格吸附 + 位置回写（S-B3） | ✅ 完成 | 5 DIP 阈值进入拖动；拖动开始关闭可见弹窗；浮起图标跟随光标（跨显示器浮层，窗口区域随 ghost 同步）；Esc / 丢失捕获取消；松手按真实网格 + 全部桌面项占用选最近空闲格并夹紧目标显示器工作区；`shell::move_item`：隐藏项在 `SetRedraw(false)` 内临时反隐藏 → `SelectAndPositionItems(SVSI_POSITIONITEM)` → `SaveViewState` → 读最终 `GetItemPosition` → 重新隐藏；自动排列 / 排序降级跳过写回并跟随真实位置；写回后同步更新 `meta.desktopFallback` |
| 显隐 / 生命周期集成 | ✅ 完成 | `tilesVisible=false`：恢复全部隐藏真实图标与位置后隐藏覆盖层；`tilesVisible=true`：读位置 → 隐藏真实图标 → 显示覆盖层；退出（`tray::quit_app` → `DesktopService::shutdown` 同步恢复 + `RunEvent::Exit` 兜底）；Explorer 重启/视图 HWND 变化、DPI/图标大小/分辨率/工作区变化、`Win+D`/前台切换（Z 序事件顺带轻量重同步布局）；`ShowSuperHidden` 切换双向自适应 |
| 集成 / 锚点适配 | ✅ 完成 | `tile_rect(folderId)` = 真实图标矩形（imageSize DIP 正方形）；`popup_geometry::TileAnchor` 增加 `height_dip`，弹窗/重命名/Toast 锚点改为真实图标尺寸；`--fixtures` 使用模拟桌面网格（33 DIP 图标、75×83 DIP pitch），完全不触碰真实 Shell/桌面属性 |
| 验证基线 | ✅ | `cargo test`：**137 passed / 0 failed**；`pnpm typecheck`、`pnpm build` 通过；`--fixtures --debug` 启动冒烟 + 截屏确认覆盖层图标/徽标/标签在模拟桌面位置正确渲染 |

**尚未做真机验证的部分（留待阶段 3）**：真实桌面上的隐藏/恢复/拖动回写/退出恢复/崩溃恢复/Explorer 重启/`ShowSuperHidden`/自动排列/多显示器/动态壁纸/`pnpm tauri build` 均需按 §3 真机回归（本机真实桌面未在当前会话运行过真实 EasyFolder，避免改动用户桌面与 v1 旧配置迁移）。

## 2. 本阶段实现要点（维护者必读）

### 2.1 模块与职责

| 文件 | 状态 | 说明 |
|---|---|---|
| `desktop/shell.rs` | 新增 | COM/STA Shell 桌面集成：`read_layout`、`hide_paths`、`restore_and_reposition`、`move_item`、`extract_icons`、`notify_desktop_updated`、`show_super_hidden_enabled`、`same_path`、`grid_geom_for_monitor` |
| `desktop/layout.rs` | 重写 | 纯几何（无 Win32）：`icon_px_for`、`GridGeom`（x0/y0/cell_to_abs/abs_to_cell）、`hit_rect_px`、`nearest_free_cell`（工作区夹紧 + 占用避让）、`fallback_from_abs/abs_from_fallback`、`abs_to_work_dip`、fixture 模拟常量 |
| `desktop/render.rs` | 重写 | 桌面图标级渲染：`TileDraw`（`size_dip`、`pitch_x/y_dip`、`icon_key`、`hit_only`、`floating` 等）、`IconStore::insert_rgba/has`、`draw_badge`、标签系统字体加载、`render_overlay` |
| `desktop/ui.rs` | 重写 | 覆盖层线程：`reconcile_real`（读布局/崩溃恢复/隐藏或恢复/persist fallback/重试调度）、`refresh_fixtures`、`build_tiles_from`、`ensure_icons`、拖动状态机与 `drop_drag_at`、区域/显示同步、`sync_layout_if_changed`、Z 序/动画/输入处理 |
| `desktop/mod.rs` | 更新 | `hidden_icons` 快照入 `Registry`；`DesktopService::restore_real_icons()` 同步恢复；`shutdown()` 先恢复后隐藏覆盖层；新增 `run_on_sta`（已在 STA worker 或池不可用时内联执行，避免自锁） |
| `desktop/layout.rs` 旧固定网格 / `render.rs` 磁贴预览 | 移除 | 旧 96×116 磁贴/九宫格/固定网格逻辑删除；`core/model.rs` 移除 `TILE_WIDTH/TILE_HEIGHT/TILE_SNAP/WORK_AREA_MARGIN` |
| `windows/popup_geometry.rs` / `windows/popup.rs` | 更新 | `TileAnchor.height_dip`；`compute_popup_position` 用锚点真实高度；移除 `TILE_HEIGHT` 依赖 |
| `lib.rs` | 更新 | `RunEvent::Exit` 兜底调用 `desktop.restore_real_icons()` |

### 2.2 关键流程

1. **刷新（`refresh_inner`）**：读 settings/monitors/folders → `reconcile_real`（STA `read_layout` → 更新已知位置 → 首次刷新做崩溃恢复 → 按 `tilesVisible`/`ShowSuperHidden` 隐藏/恢复 → `persist_fallbacks`）→ `build_tiles_from` → 更新 `Registry`（`display_tiles` 为真实图标矩形 DIP、`hidden_icons`）→ 新图标脉冲 → `ensure_icons`（STA 提取缺的图标，失败/夹具缓存占位图）→ 覆盖层创建/缩放/销毁 → `sync_overlays_visibility`（按图标命中矩形设置窗口区域、显示/隐藏）→ 绘制 → Z 序修正。
2. **隐藏**：`hide_paths` 仅对当前在视图中出现的 EasyFolder 文件夹调用；已在 `hidden` 映射中且视图里不再出现的目录保持不动（避免重复属性/通知）。隐藏记录以 `folderId` 为键保存 `path` 与 `restore_attrs = orig & !(HIDDEN|SYSTEM)`；外部/应用内改名时仅更新记录的 `path`（id 不变）。
3. **位置来源**：`positions: HashMap<folderId, (abs_x, abs_y)>` 为唯一位置缓存。可见图标位置每次从 Shell 视图读取；隐藏图标保留最后已知位置。`meta.desktopFallback{monitorId,col,row}` 仅在 `abs → cell` 变化时写入（与内存/已有 meta 比较，无重复磁盘写）。启动崩溃恢复用 `fallback` 反算像素位置。
4. **坐标约定**：`shell::read_layout` 返回的位置为**虚拟屏幕物理像素**（`ClientToScreen(view_hwnd)` 原点 + `GetItemPosition`）；`shell::restore_and_reposition` / `shell::move_item` 入参与返回同样为屏幕物理像素，内部转换为视图客户区坐标再调用 `SelectAndPositionItems` / 读取 `GetItemPosition` 后加回原点。
5. **拖动写回（`drop_drag_at`）**：松手时重新 `read_layout` 取最新占用/降级标志 → 目标显示器 `GridGeom` → `nearest_free_cell`（占用 = 非 EasyFolder 视图项 + 其它 EasyFolder 图标当前位置）→ 同格直接返回不写回 → `move_item` → 成功用 Explorer 返回的最终位置更新 `positions` 与 `desktopFallback`；降级/失败保持真实位置并 `refresh_inner`。
6. **退出恢复**：`DesktopService::shutdown()`（`tray::quit_app` 在隐藏窗口/flush 之前调用）→ `restore_real_icons()` 用 `Registry.hidden_icons` 在 STA 同步 `restore_and_reposition` → 清空快照 → 投递 `WM_APP_SHUTDOWN` 隐藏覆盖层；`RunEvent::Exit` 再次调用兜底（幂等）。
7. **轻量重同步（`sync_layout_if_changed`）**：前台/Win+D 事件（`WM_APP_ZORDER` 经 80ms 去抖）后重读布局与 `ShowSuperHidden`，若视图 HWND、图标尺寸、网格步长、flags/排序列、EasyFolder 位置或 `ShowSuperHidden` 变化则触发完整刷新；覆盖 Explorer 重启、外部拖动、设置切换。无周期轮询定时器（仅新文件夹/读布局失败时的 220ms 有限重试，最多 20 次）。
8. **降级**：
   - `ShowSuperHidden=1`：不隐藏真实图标，恢复已隐藏项；覆盖层 `hit_only` 不绘制，仅由窗口区域保留命中矩形；拖拽仍通过 `move_item` 的可见路径写回。
   - `FWF_AUTOARRANGE` / `GetSortColumnCount()>0`：拖动松手跳过写回、回弹/跟随真实位置并记录日志（`writeback_degraded` 也在 `move_item` 内再次校验）。
   - 夹具模式：`state.fixtures` 时完全跳过 Shell 读写/属性操作，使用 `SIM_ICON_SIZE_DIP=33`、`SIM_PITCH=75×83 DIP` 的模拟网格与本地拖动，不触碰真实桌面。

### 2.3 渲染细节（`desktop/render.rs`）

- 图标：`IconStore` 键为 `ef:<path lower>`，缓存维度含物理像素 `icon_px`；`ensure_icons` 经 STA `extract_icons`（`IShellItemImageFactory::GetImage(px, ICONONLY|BIGGERSIZEOK)` → `GetDIBits` → RGBA；非 px 尺寸用 Lanczos3 缩放）写入；失败/夹具写入 `PH_FOLDER` 占位图到同一键，避免重复提取。
- 徽标：`cx = x + icon_px*0.82`、`cy = y + icon_px*0.74`、`r ≈ icon_px*0.175`，白环 + accent 实心圆 + 白色 "E" 条块；悬停/拖入目标时提亮。
- 标签：字体在 `RenderResources::new` 读取 `SPI_GETICONTITLELOGFONT`（失败回退 `Microsoft YaHei UI / 12 DIP / 400`）；`font_px = size_dip × scale`、行高 `16.5 DIP × scale`、最多 2 行、`max_w = pitch_x - 1 DIP`、单行居中/需求两行时第二行省略号；文字白色 + 暗色阴影（200% 下实测清晰可读）。
- 状态：悬停/按下圆角底板；重命名高亮与拖入目标 accent 填充 + 边框 + 右上角 “+”；新图标 accent 脉冲；拖动 ghost `floating` 0.88 透明度并在目标显示器单独绘制。

## 3. 阶段 3 待办（QA / 收尾）

1. **真机验收**（按 `handoff-folder-repositioning.md` §10 与更新后的 `docs/09`）：
   - 新建/已有真实 EasyFolder：启动覆盖图标与真实图标同位置同尺寸（当前本机 imageSize 33 DIP → 66px @200%）；无双图标/重影；
   - 单击打开/切换/关闭弹窗、点击不抢焦点；右键菜单（打开/重命名/删除）；
   - 拖动：跟手、跨格吸附、目标被占选最近空闲格不挤走其它图标、不越界/不遮任务栏、无残影；退出后真实文件夹仍在拖动后的位置（跨 Explorer 重启保持）；Esc/失去捕获取消；
   - 显隐：托盘显示/隐藏双向切换不出现“无图标/双图标”；退出恢复真实图标与位置；崩溃（强杀进程）后重启恢复可见性并按 `desktopFallback` 恢复位置；
   - 外部变化：资源管理器内拖动/新建/改名/删除 EasyFolder、`Win+D`、资源管理器重启后覆盖层同步；
   - 降级：`ShowSuperHidden=1`（透明命中区 + 原生图标，可点击/右键/拖动写回）、自动排列/按名称排序（拖动不写回并记日志）；
   - 多显示器 / 混合 DPI / 分辨率与任务栏变化（`GetSpacing` 为单一全局步长，副屏网格以显示器原点推算；需真机确认 Explorer 实际吸附结果，`move_item` 以 Explorer 返回最终位置为准）；
   - 与用户动态壁纸软件/TranslucentTB 共存（注意：**不要短时间连续重启 Explorer > 30 秒间隔**）。
2. **真机视觉微调**：真实桌面截图中标签字重/阴影/颜色、徽标大小与位置、悬停/选中视觉与资源管理器对照微调（当前 `theme_colors` 使用白色文字 + 暗色阴影；light/dark 仅微调高亮/强调色）。
3. **构建与发布**：`cargo test`、`pnpm typecheck`、`pnpm build`、`pnpm tauri build`；NSIS 安装包冒烟；`--autostart` 不显示弹窗/Toast/不抢焦点。
4. **文档同步**：`docs/03-foundation-config.md`、`docs/04-reference-launch-core.md`、`docs/08-app-picker-v1.1.md`、`docs/09-qa-release.md`（按交接 §10 更新验收清单）；`docs/01/02/05/06/07` 如实现有偏离则在收尾时确认（当前实现遵循 02 §4.5 / 05 v0.2）。
5. **后续（不阻塞）**：M5 应用选择器（1.1，`shellApp`）、桌面右键“新建” Shell 扩展、个性化、旧 `links/` 清理、图标提取异步队列、快捷方式 `.lnk` 相对路径归一化等。

## 4. 验证记录（本阶段会话）

- `cd src-tauri && cargo test`：**137 passed / 0 failed**（新增 `desktop::layout` 9 项、`desktop::shell` 4 项（含只读真实 `read_layout` 探测，无 Explorer 会话时容忍 Err）、`desktop::render` 5 项、`desktop::ui` 5 项；移除旧固定网格/磁贴渲染测试）。
- `pnpm typecheck`、`pnpm build`：通过（dist 121.37 kB JS + 15.00 kB CSS）。
- `--fixtures --debug` 冒烟（`EASYFOLDER_FIXTURES=1`，数据目录 `%TEMP%\EasyFolder-fixtures`，不触碰真实桌面/Shell/属性）：日志确认 4 个 fixture 文件夹进入模拟网格（DIP 位置 x=21、y=1/84/167/250 → 物理 42px/2、168、334、500），覆盖层创建、显示并置于 `Progman` 上方；截屏确认 66px 文件夹图标 + 蓝色 E 徽标 + 白色标签渲染在桌面网格上。测试完成后已还原被 Win+D 最小化的窗口并结束 fixture 进程。
- 真实桌面交互（隐藏/恢复/拖动回写/退出/崩溃恢复）**未在本机执行**：真实桌面无 EasyFolder 且本机 `%LOCALAPPDATA%\EasyFolder\config.json` 仍为 v1 旧配置，启动真实实例会触发旧配置迁移与桌面改动，留待阶段 3 与用户确认后真机验证。

## 5. 已知限制 / 注意点

1. **`GetSpacing` 为单一全局步长**：混合 DPI 多显示器下，副屏网格由「显示器原点 + x0/y0 + 步长」推算；`move_item` / `restore_and_reposition` 均以 Explorer 返回的最终 `GetItemPosition` 为准回填覆盖层与 fallback。真机多屏需补验。
2. **跨不同 scale 显示器拖动 ghost**：ghost 以目标显示器 scale 重新换算图标尺寸；若该像素尺寸尚未缓存，会暂时显示文件夹占位图（松手落位后正常提取）。
3. **自动排列/排序 + 隐藏模式**：隐藏图标不在视图枚举中，无法读取「真实位置」；此时拖动不写回、保持原覆盖位置并记录降级日志。
4. **隐藏图标拖动/恢复需要临时反隐藏**：`move_item` 在 `SetRedraw(false)` 内完成「反隐藏 → 定位 → 重隐藏」，依赖 Explorer 视图刷新（`SHChangeNotify` + 轮询，最多约 1.5s）；若 Explorer 无响应会走 `Failed` 并保持原位。
5. **`restore_and_reposition` 轮询上限约 2 秒**（`[15,25,50,100,150,250,400,500,500]ms`），仅等待成功清除属性的目标；失败项记录日志。
6. **读取布局的开销**：每次完整刷新与前台事件（80ms 去抖）都会在 STA 池枚举桌面项（本机 61 项）；如需优化可缓存路径枚举或按事件细分，但当前无轮询，空闲 CPU 应接近 0。
7. **`ShowSuperHidden=1` 降级检测**：刷新与前台重同步各读取一次注册表；切换后可能需要一次前台事件/刷新触发状态切换（`sync_layout_if_changed` 已纳入比较）。
8. **`--fixtures`**：仅模拟位置/本地拖动，不验证真实 Shell 读写；真实图标交互只能在真实桌面回归。
9. **旧配置迁移**：真实桌面运行会执行 v1 → v2 迁移并生成真实文件夹（阶段 1 既有行为），真机测试前建议先备份/确认 `%LOCALAPPDATA%\EasyFolder\config.json`。
10. **运行期把已隐藏的 EasyFolder 移出桌面（或外部改名后移走）**：文件夹上仍残留 `HIDDEN|SYSTEM`（应用无法再追踪其新路径），下次启动不会将其识别为桌面 EasyFolder，也不会自动清除属性；属于极端外部操作。常规路径（托盘隐藏 / 退出 / 崩溃重启 / 改名 / 删除）都会恢复或清理。如需彻底覆盖，可在后续文件系统级移动监听中处理。
