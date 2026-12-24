# 交接报告：EasyFolder 覆盖图标拖动卡顿 / 残影问题（阶段 3 遗留）

> 日期：2026-12-23 · 来源：用户在真机手动调试时反馈（非自动化验收发现）· 范围：只做原因分析与交接，**尚未改代码**
> 当前基线：阶段 3 真机验收核心链路通过、4 处问题已修复，`cargo test` **138 passed**，`pnpm typecheck/build` 与 `pnpm tauri build`（NSIS 2.38 MiB）通过（详见 [qa-phase3-device-report.md](./qa-phase3-device-report.md)、[decisions.md](./decisions.md) §19）。
> 交接目标工作区：**Desktop / Native**（主改 `src-tauri/src/desktop/ui.rs`，辅以 `desktop/shell.rs`、`desktop/render.rs`，可能新增小 ghost 窗口或渲染缓存模块）。

## 1. 问题现象（用户反馈原文要点）

- 正常拖动桌面普通图标（资源管理器原生拖动）**很平滑**。
- 拖动 EasyFolder 覆盖图标时：**会停滞一下，然后放到一个桌面位置上，同时会出现一个残影**。
- 除该问题外，用户目前未发现其它问题。
- 用户说"调试的时候"：需先确认是 `pnpm tauri dev`（debug 构建，无优化，会放大渲染开销）还是 `pnpm tauri build` 的 release exe；建议两种都复现并分别计时。

**已确认不是问题的部分（上一轮真机验收已验证，勿回退）**：

- 拖动逻辑语义：5 DIP 阈值、松手最近空闲网格格吸附、占用格避让不挤走其它图标、按目标显示器工作区夹紧、`meta.desktopFallback` 更新、`SelectAndPositionItems + SaveViewState` 写回、退出后真实图标保持位置、Esc / 失去捕获取消、`ShowSuperHidden=1` 降级拖动（可见路径）、自动排列降级跳过写回——这些在 `docs/qa-phase3-device-report.md` 中均有日志与截图证据。
- 本轮问题集中在**拖动过程的流畅度与视觉残影**，不是最终落点/持久化逻辑（但见 §4-E 关于释放点取值滞后的隐患）。

## 2. 相关代码路径（当前实现）

| 环节 | 位置 | 关键行为 |
|---|---|---|
| 鼠标按下 | `desktop/ui.rs:2335` `WM_LBUTTONDOWN` | 记录 `DragState { grab_offset, float_abs=abs_pos, orig_abs }`；`SetCapture`；**立即 `paint_overlay` 一次**（按下高亮，全表面重绘） |
| 鼠标移动 / 进入拖动 | `desktop/ui.rs:2217` `WM_MOUSEMOVE`（2217–2320） | 未拖动：位移 ≥5 DIP 进入拖动，关闭可见弹窗，起 40ms `TIMER_DRAG`，`sync_overlays_visibility`，重绘；拖动中：每次 `new_float != old` 都调用 **`sync_overlays_visibility(ui)` + `paint_overlay`**（单一显示器下每次一条重绘路径） |
| 窗口区域 | `desktop/ui.rs:1299` `region_local_for_monitor` / `1340` `sync_overlays_visibility` | 每次重建 region（所有图标 hit rect + 拖动 ghost 的 `hit_rect_px(float_abs)`），对**每个覆盖层**调用 `SetWindowRgn(hwnd, Some(hrgn), true)`（`ui.rs:1357`，`bRedraw=true`） |
| 覆盖层绘制 | `desktop/ui.rs:1417` `build_tile_draws`（拖动时跳过原 tile，在 ghost 所在显示器追加 `floating=true` 的 ghost draw）、`1464` `paint_overlay` | 每次 `paint_overlay` 都调用 `render_overlay` 重绘**整个 2560×1504 表面**，再 `UpdateLayeredWindow` 整屏提交 |
| 渲染 | `desktop/render.rs:852` `render_overlay` | `canvas.clear()`（15.4 MB，`render.rs:873`）→ 绘制全部图标/徽标 → **标签循环（`render.rs:985`）逐个 tile 调用 `draw_text_lines`**；`draw_text_lines`（`render.rs:443`）每次调用都 `GdipCreateBitmapFromScan0` 包装整个全屏缓冲（`render.rs:464`）、创建 font family/font/format/brush、`GdipDrawString`（shadow+正文各一次）、`GdipFlush(Sync)`（`render.rs:578`）。换行结果有缓存（`wrapped_labels`），但**文本光栅化没有缓存** |
| 图层提交 | `desktop/surface.rs:77` `present` | `UpdateLayeredWindow` 整表面（2560×1504×4 ≈ 15.4 MB）带 alpha 合成提交到屏幕 |
| 松手 | `desktop/ui.rs:2371` `WM_LBUTTONUP` → `1707` `drop_drag_at` | **在 UI 线程同步执行**：`run_on_sta(shell::read_layout)`（枚举全部桌面项：每项 `SHCreateItemFromIDList` + 2 次 `GetDisplayName` + `GetItemPosition`）→ 计算目标格（**用 `drag.float_abs`，不用释放时的 `cursor`**，`ui.rs:1718`）→ `run_on_sta(shell::move_item(...))`（`desktop/shell.rs:589`）→ `refresh_inner(ui)`（**再次 `read_layout`**、写 fallback、重建 tiles、重算区域、重绘全部） |
| 隐藏项写回 | `desktop/shell.rs:589` `move_item` | `SetRedraw(false)` → 若为隐藏项：清除 `HIDDEN\|SYSTEM` + `SHChangeNotify`（`shell.rs:630-634`）→ `wait_for_view_item` 轮询（`shell.rs:278`：15/25/50/100/150/250/400/500ms，**最长约 1.5s**）→ `SelectAndPositionItems` + `SaveViewState` → `sleep(80ms)`（`shell.rs:662`）→ `GetItemPosition` → 恢复隐藏属性 + `SHChangeNotify`（`shell.rs:669-672`）→ **立即 `SetRedraw(true)`（`shell.rs:674`，未等待隐藏重过滤完成）** |
| 前台/重试同步 | `desktop/ui.rs:2109` `WM_APP_ZORDER` → `2128` `TIMER_ZORDER`；`2143` `TIMER_RETRY` | 计时器回调先 `do_zorder_fix`，随后同步调用 `sync_layout_if_changed()`（`ui.rs:1591`）→ 其中 **`run_on_sta(shell::read_layout)` 阻塞 UI 线程** |
| 按下/悬停重绘 | `desktop/ui.rs:2309-2317`、`2359-2360` | 悬停切换、按下都会触发整屏 `paint_overlay` |

## 3. 证据判断与优先级（建议先测量验证，再动手）

### A. 【高置信 · 解释"停滞/跟手差"】每次 `WM_MOUSEMOVE` 都做全屏重绘 + 整屏提交 + 动态 `SetWindowRgn`

机制与证据：

- 拖动中每个鼠标移动消息都会走 `sync_overlays_visibility`（重算 region + `SetWindowRgn(..., bRedraw=true)`，`ui.rs:2292`、`1357`）→ `paint_overlay`（`ui.rs:2305`）→ `render_overlay` 清空并重绘整个 2560×1504 表面（`render.rs:873`）→ 标签逐 tile 走 GDI+（`GdipCreateBitmapFromScan0` 包装全屏缓冲 + 创建/销毁字体/格式/画刷 + `GdipFlush(Sync)`，`render.rs:443-578`）→ `UpdateLayeredWindow` 整屏 15.4 MB 提交（`surface.rs:93`）。
- 没有任何**脏矩形、帧合并（vsync/定时器）、图标/标签位图缓存**。即使只有 1–2 个 EasyFolder 图标，每帧成本也是"整屏 15MB 内存清空 + 全屏 GDI+ 文本 + 整屏合成"量级；在 200% DPI 下很容易超过鼠标消息间隔（125Hz → 8ms），UI 线程队列堆积 → 视觉上"跟不上 / 停滞"。
- `SetWindowRgn(..., bRedraw=true)` 在每次移动时先改变窗口区域（裁剪的是**旧的**分层内容），随后 `UpdateLayeredWindow` 才写入新内容；快速来回移动时会出现重剪裁/闪烁，容易被感知成"重影"。
- 如果是 `pnpm tauri dev`（debug profile）运行，Rust 侧 GDI+/循环代码无优化，上述开销会进一步放大（可能一帧几十毫秒）。
- 对照：资源管理器拖动时只重绘被拖图标的小区域并复用图标缓存，所以平滑。

**快速判别实验**：

1. 仅在夹具模式（`--fixtures`）拖动：不触发任何 Shell 调用，如果仍有明显卡顿 → A 成立（或 G）。
2. 用 release exe 对比 debug；临时注释掉标签绘制（或只画 1 个 tile）对比；临时把 `sync_overlays_visibility(ui)` 从 `WM_MOUSEMOVE` 拖动分支移除（仅保留拖动开始/结束）对比。
3. 在 `WM_MOUSEMOVE` 进入/返回、`render_overlay`、`UpdateLayeredWindow`、`SetWindowRgn` 前后打 `Instant::now()` 耗时日志（临时 `--debug`），记录 50 次移动的最大/平均耗时。

### B. 【高置信 · 解释"停滞一下，然后放到一个桌面位置上"】松手时 UI 线程同步阻塞在 Shell 操作

机制与证据：

- `WM_LBUTTONUP`（`ui.rs:2371`）在 UI 线程直接调用 `drop_drag_at`（`ui.rs:1707`）：
  1. `run_on_sta(shell::read_layout)` 全量枚举 61 个桌面项（每项多次 COM 调用）；
  2. `run_on_sta(shell::move_item)`：隐藏项需经历 **反隐藏 → 通知 → 轮询等待条目出现（最多 ~1.5s，含多次 sleep）→ `SelectAndPositionItems` → `SaveViewState` → sleep 80ms → `GetItemPosition` → 重新隐藏 → 通知**（`shell.rs:627-674`）；
  3. 然后 `refresh_inner(ui)` 再 `read_layout` 一次、写 fallback（磁盘 I/O）、重绘。
- 上述全程阻塞窗口消息循环：松手瞬间到完成之间覆盖层不能重绘/不能处理输入，屏幕上保留松手前一帧的 ghost 画面；完成后图标才"啪"地出现在吸附格 → 完全吻合"停滞一下，然后放到一个桌面位置上"。
- `sleep(80ms)`、`wait_for_view_item` 的轮询间隔、多次 `read_layout` 都是可优化项。

**快速判别**：在 `drop_drag_at` 各阶段（read_layout / move_item 内部各步 / refresh_inner）打耗时日志；对比夹具模式松手（无 Shell 调用，应无停滞）与真实模式松手。

### C. 【较高置信 · 解释"残影/闪一下"】隐藏项写回时临时反隐藏产生真实图标闪现

机制与证据：

- 为让隐藏项能出现在 Shell 视图里被 `SelectAndPositionItems` 定位，`move_item` 必须先清掉 `HIDDEN|SYSTEM` 并 `SHChangeNotify`（`shell.rs:630-634`），等它重新出现在视图（Explorer 会先放到首个空位），定位后再重新隐藏（`shell.rs:669-672`）。
- 虽然全程包裹在 `IFolderView2::SetRedraw(false/true)`（`shell.rs:627/674`），但：
  - `SetRedraw(true)` 是在"重新隐藏 + `SHChangeNotify`"之后**立即**执行，没有等待该条目从视图中真正消失；Shell 对变化的处理可能晚于 `SetRedraw(true)`，Explorer 会按新状态重绘一次，此时真实文件夹图标可能以原生样式短暂**出现在目标格（或首个空位）** → 肉眼看到"残影 / 闪一下真实图标"。
  - `wait_for_view_item` / `sleep(80ms)` 期间若 Shell 无视 `SetRedraw` 或被其它 Shell 事件触发重绘，也会提前露馅。
- 同时，落点瞬间覆盖层也要等 `drop_drag_at` 返回并 `refresh_inner` 之后才绘制最终位置的覆盖图标，期间与真实图标可能存在一帧重叠。

**快速判别**：临时让 `move_item` 在 `SetRedraw(true)` 前轮询确认条目已从视图消失（或改为 `SetRedraw(false)` 期间不 sleep、延后 `SetRedraw(true)`），对比残影是否消失；或录屏/高速截图（例如松手后 0–300ms 每 30ms 截图）查看是否出现原生黄色文件夹图标一闪。也可试验：**不经反隐藏**直接对隐藏项 PIDL 调 `SelectAndPositionItems` 是否可行（若可行可彻底消除闪现，需在真机验证对隐藏项是否生效/是否会被 Explorer 忽略）。

### D. 【中等置信 · 加重"残影/闪烁"】每帧 `SetWindowRgn` + 整屏分层提交的时序问题

机制与证据：

- `sync_overlays_visibility` 每个鼠标移动都重建 region 并 `SetWindowRgn(hwnd, hrgn, TRUE)`（`ui.rs:1357`）；区域把 ghost 命中格从旧位置移到新位置。在 `UpdateLayeredWindow` 到达之前，窗口已按新区域裁剪旧内容 → 新位置区域是空的（透出桌面）、旧内容被裁掉；随后才呈现新帧。如果消息密集，这种"先裁剪后提交"的次序可能出现视觉上的闪烁/滞后，看起来像残影。
- 拖动期间鼠标已被 `SetCapture`，**理论上不需要每帧改窗口区域来维持命中**；区域只在非捕获阶段决定点击命中。可以在拖动期间保持 region 不变（或仅拖动开始/结束时更新），把 ghost 放到独立的小窗口（见 §5）。

### E. 【中等置信 · 落点/吸附可能与最后看到的位置不一致】松手时使用过期的 `drag.float_abs`

机制与证据：

- `drop_drag_at` 用 `let target_abs = drag.float_abs;`（`ui.rs:1718`）计算最近网格格；`cursor` 只用于选显示器（`ui.rs:1713`）。`float_abs` 只在 `WM_MOUSEMOVE` 处理成功时更新（`ui.rs:2282-2288`）。
- 由于 A（渲染慢）导致消息队列滞后，最后一个 `WM_MOUSEMOVE` 可能尚未处理/被合并；用户松开时 `cursor` 已经更靠前，但 `drag.float_abs` 还是滞后位置 → 吸附/落点是"旧位置"，与用户手的位置不一致，同时屏幕上最后一帧 ghost 也停在旧位置（"停滞一下，然后放到一个桌面位置上"）。
- 修复很直接：`WM_LBUTTONUP` 里用 `cursor - grab_offset` 重新计算释放时的 floating 位置，并以此计算目标格（同时把最后一次位置画出来/落定）。
- 验证：日志 `drag folder … → target … (release float …)` 里 `release float` 与松手前鼠标位置/实际 cursor 对比；或临时在每帧记录 `GetCursorPos` 与 `float_abs` 差值。

### F. 【次要 · 可能是"停滞一下"的来源之一】拖动期间前台事件/重试触发同步布局读取

- `TIMER_ZORDER`（`ui.rs:2128-2133`）与 `TIMER_RETRY`（`ui.rs:2143-2150`）会在 Z 序修正后调用 `sync_layout_if_changed()`（`ui.rs:1591`），其中 `run_on_sta(shell::read_layout)` 同步枚举桌面所有项（阻塞 UI 线程）。
- 典型触发：若拖动前弹窗打开，拖动开始会 `close_popup()`（`ui.rs:2252-2258`），前台回到桌面 → WinEvent → 80ms 后 `TIMER_ZORDER` → 恰好在拖动刚开始时做一次全量 `read_layout`，可能就是那"停滞一下"。
- 另外任何前台切换事件（通知/切换窗口）在拖动中也会触发该同步。
- 建议：`ui.drag.is_some()` 时跳过 `sync_layout_if_changed`（或延后到拖动结束后补一次）。

### G. 【次要 · 环境因素】debug 构建 vs release

- `pnpm tauri dev` 使用未优化 debug profile，GDI+ 每帧创建对象、整屏循环、UpdateLayeredWindow 都会明显慢于 release；需要确认用户调试用的是哪种方式，并分别在 release exe 与 dev 下评估。即便只在 debug 下明显，也说明热路径开销过大，应优化（§5）而不是只归咎于 debug。

## 4. 建议的验证与测量步骤（先测后改）

1. **复现环境准备**：真实模式前先备份 `%LOCALAPPDATA%\EasyFolder`（当前为还原后的 v1 旧配置，启动会触发迁移并生成 2 个空 EasyFolder）或直接用 `--fixtures` 先隔离渲染路径。
2. **拆分"拖动中"与"松手"**：
   - 夹具模式拖动：只涉及 A/D/E/G（无 Shell 调用）；若卡顿仍在 → 主因在渲染/区域/消息处理。
   - 真实模式但使用 `tilesVisible=false` 会没图标；改用 `ShowSuperHidden=1` 降级模式拖动（`move_item` 走可见路径，无临时反隐藏，无 wait 轮询）对比：若降级模式松手明显变快且无残影 → B + C 是主因。
3. **打点日志**（临时，`--debug`）：
   - `WM_MOUSEMOVE` 拖动分支总耗时；`render_overlay`、`UpdateLayeredWindow`、`sync_overlays_visibility/SetWindowRgn` 分段耗时；
   - `drop_drag_at`：`read_layout`、`nearest_free_cell`、`move_item`（内部：unhide+wait、Select、SaveViewState、sleep80、重新隐藏）、`refresh_inner`；
   - 松手日志补充 `cursor`、`drag.float_abs`、`release_float`、`target_pos`。
   - 记录 `GetCursorPos` 与最后一帧 `float_abs` 的差值。
4. **高速/录屏观察残影**：松手瞬间连续截图（每 ~20ms 截 10–15 张，可复用 `%TEMP%\ef-qa\shot.ps1` 思路）确认残影是①覆盖层 ghost 残留、②原生真实文件夹图标闪现、还是③区域裁剪导致的旧帧；这是区分 C 与 D/A 的直接证据。

## 5. 修复方向建议（按优先级；供下一工作区评估）

**P0 — 拖动 ghost 与基础层解耦（解决 A/D 主因）**

- 方案 1（推荐）：**独立的小型 ghost 窗口**。拖动开始时：
  - 基础覆盖层只重绘一次（跳过被拖 tile，显示其原位置清空）；
  - 创建一个小的分层窗口（约"图标 + 两行标签"大小，e.g. `cell 150×140 px @scale`），一次性渲染 ghost 精灵（图标 + 徽标 + 标签可用 GDI+ 预渲染成位图，只在拖动开始时渲染一次），之后每帧只需 `SetWindowPos`（或 `UpdateLayeredWindow` 小表面）跟随鼠标；透明区域可用 alpha 或 `SetWindowRgn` 设置一次小区域。
  - ghost 窗口放在桌面宿主上方同一 Z 序带（复用 `zorder::place_overlay_above_host`/按需修正），不置顶、不抢焦点；拖动结束/取消时销毁或隐藏 hint。
  - 这样每帧成本从"全屏 15MB + 全屏 GDI+ + SetWindowRgn"降到"移动一个小窗口 / 小表面更新"，与原生拖动体验接近。
- 方案 2：保留单一覆盖层，但必须引入：**每个 tile 的图标+徽标+标签离屏精灵缓存**（按 name/scale/font/icon_px 缓存为 RGBA 位图，拖动/悬停帧只做 `blit` 与少量合成）、避免每帧创建 GDI+ 对象、按 16ms 定时器合并鼠标移动重绘（只处理最新位置）、拖动中不改 `SetWindowRgn`（或把 region 在拖动开始时设为包含整个拖拽路径/工作区，结束后恢复）。注意 `UpdateLayeredWindow` 的整屏提交仍是瓶颈，必要时研究 `UpdateLayeredWindowIndirect` 脏矩形或改用 DirectComposition/Direct2D。
- 额外：拖动开始/结束各只做一次区域更新；`paint_overlay` 在非必要（无视觉变化）时不整屏重绘；`WM_LBUTTONDOWN` 的按下高亮可等到真正点击或使用局部/精灵绘制，避免按下即整屏重绘。
- 若希望保留"拖动范围跨显示器"，ghost 窗口需按光标所在显示器创建/移动（简单做法：每显示器一个隐藏的 ghost 窗口，或按光标切换）。

**P0 — 松手不再使用过期位置 + 落点后立即视觉收敛（解决 E/B 体验）**

- `WM_LBUTTONUP` 里用 `cursor` 重新计算 `release_float = (cursor.0 - grab_offset.0, cursor.1 - grab_offset.1)`，据此计算目标格与 `nearest_free_cell`；日志同时打印 `cursor`、`drag.float_abs`、`release_float`。
- 松手后若要执行慢的 Shell 写回，考虑把 `read_layout`+`move_item`+结果回填改成**异步/分阶段**（STA 池执行后 post 到 controller），期间 UI 线程继续响应/重绘；或至少在阻塞前先用目标格画一帧并把 ghost 状态切换为"目标落位预览"。

**P1 — 消除反隐藏闪影（解决 C）**

- `move_item` 重新隐藏 + `SHChangeNotify` 之后、`SetRedraw(true)` 之前，轮询确认该条目已从视图枚举消失（有限次数/超时），避免恢复重绘后 Shell 仍画出未过滤的真实图标；或调整 `SetRedraw` 开启时机到通知处理完成之后。
- 减少 `wait_for_view_item` / `sleep(80)` 的固定等待：在保持可靠的前提下缩短轮询间隔/总时长；`GetItemPosition` 可用短轮询替代固定 80ms。
- 实验性备选：验证能否在不反隐藏的情况下对隐藏项定位（若可行则彻底无闪影）；若不可行保留现行流程但消除可见闪烁。

**P1 — 避免拖动期间阻塞式布局同步（解决 F）**

- `TIMER_ZORDER` / `TIMER_RETRY` 路径在 `ui.drag.is_some()` 时跳过 `sync_layout_if_changed()`（或置 pending 标志，拖动结束后补做一次）；也可评估将 `read_layout` 从 UI 线程移到后台并仅回传结果（注意与现有 `run_on_sta` 阻塞模式和 `in_sta_worker` 约束的兼容性）。

**P2 — 减少 drop 阻塞时间**

- `drop_drag_at` 中避免重复 `read_layout`（drop 前读一次 + `refresh_inner` 再读一次；可把已读 layout/占用传给 refresh 或让 refresh 在 drop 后复用）。
- `move_item` 内不必再读 flags/sort（drop 已判断）或可合并 STA job，减少 COM 往返。

## 6. 验收标准（修复后需回归）

- 拖动覆盖图标全程**跟手、无明显停顿/跳帧**；在 200% DPI 显示器上、1 个与 3+ 个 EasyFolder 场景、`pnpm tauri dev` 与 `pnpm tauri build` 的 release exe 下都明显改善（给出帧耗时/操作时长对比数据）。
- 松手后图标吸附到最近空闲格（不挤走其它图标、不越界/不遮任务栏），**无残影、无原生图标闪现、无旧位置残留**；高速连续拖动 20 次、快速点拖、Esc 取消、失去捕获各 5 次均无残影/无卡死。
- 落点与用户松手位置一致（E 修复）；`meta.desktopFallback`、`SelectAndPositionItems` + `SaveViewState`、退出后真实图标位置保持、崩溃恢复、`ShowSuperHidden=1` 降级拖动、自动排列降级写回跳过等既有行为不回退。
- 不破坏已修复的 4 项：标签 DPI 归一化（200% 单行正常）、`hit_only` alpha=1 命中、自动排列/排序 `degrade_visible`、`repair_hidden_conflicts`；`cargo test`（当前 138 passed）全部通过并补充针对新逻辑的测试（如可行，加渲染精灵缓存/拖拽位置计算的单测）。
- 真机回归最小集：拖动+回写+退出恢复、Esc 取消、ShowSuperHidden=1 下拖动、自动排列开关切换、Explorer 单次重启（>30 秒间隔）、崩溃恢复；测试后按 `docs/09` §6.1 检查属性残留并还原现场。
- 文档：更新 `docs/05-desktop-tile-layer.md` 相关实现说明（若交互/渲染方案有变）、`docs/decisions.md` 追加本次修复记录、`docs/qa-phase3-device-report.md` 或新报告记录修复前后数据。

## 7. 注意事项 / 约束

- 真机测试前排：备份 `%LOCALAPPDATA%\EasyFolder`；当前真实配置是验收后还原的 v1 旧配置、桌面无 EasyFolder，直接真实模式启动会迁移生成「新建文件夹」「新建文件夹 2」。测试后请还原（见 `docs/09-qa-release.md` §6.1 与 `qa-phase3-device-report.md` §5）。
- 发布构建必须用 `pnpm tauri build`（直接 `cargo build --release` 不嵌入前端，弹窗会显示 127.0.0.1 拒绝连接），对比 release/dev 性能时注意区分。
- 禁止短时间连续重启 Explorer（TranslucentTB 30 秒保护）；EasyFolder 自身不重启 Explorer。
- 不得回退的既有约束：覆盖层永不 `TOPMOST`、不进入桌面窗口树、不改其它桌面图标、只在拖动结束/显示变化时按需修正 Z 序；隐藏属性只作用于 EasyFolder 自身且退出/崩溃可恢复。
- 现有 QA 证据（截图、辅助脚本、验收日志）位于 `%TEMP%\ef-qa\` 与 `%USERPROFILE%\EasyFolder-qa-backup\qa-easyfolder.log`；阶段 3 真机结果见 `docs/qa-phase3-device-report.md`，实施流水见 `docs/decisions.md` §19。

## 8. 关键文件速查

- 拖动 UI 线程 / 消息循环 / 拖动状态机：`src-tauri/src/desktop/ui.rs`（`WM_LBUTTONDOWN` 2335、`WM_MOUSEMOVE` 2217、`WM_LBUTTONUP` 2371、`WM_CAPTURECHANGED` 2407、`drop_drag_at` 1707、`sync_overlays_visibility` 1340、`region_local_for_monitor` 1299、`paint_overlay` 1464、`build_tile_draws` 1417、`sync_layout_if_changed` 1591、定时器 2109–2150）
- 渲染：`src-tauri/src/desktop/render.rs`（`render_overlay` 852、标签循环 985、`draw_text_lines` 443、`draw_badge` 809、`IconStore` 缓存）
- 图层表面：`src-tauri/src/desktop/surface.rs`（`present` 77）
- Shell 写回/隐藏恢复：`src-tauri/src/desktop/shell.rs`（`move_item` 589、`wait_for_view_item` 278、`notify_desktop_updated` 146、`read_layout` 300）
- 既有真机验收/修复记录：`docs/qa-phase3-device-report.md`、`docs/decisions.md` §19、`docs/handoff-repositioning-phase2.md`
