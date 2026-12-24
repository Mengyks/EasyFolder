# 拖动流畅度与残影修复报告（2026-12-23）

> 对应交接：[handoff-drag-smoothness.md](./handoff-drag-smoothness.md)；设计更新：[05-desktop-tile-layer.md](./05-desktop-tile-layer.md) §2 / §4 / §5.3 / §9；决策记录：[decisions.md](./decisions.md) §20。
> 环境：Windows 11 24H2 x64 · 单显示器 200% 缩放（工作区 2560×1504，图标 66px，网格 150×166）· 本次验证使用自动化测试 + 构建 + `--fixtures --debug` 隔离冒烟；**未触碰真实桌面、真实 `%LOCALAPPDATA%\EasyFolder` 与桌面图标布局**（真实模式人工验收需按 docs/09 §6.1 先备份后执行，见 §4）。

## 1. 修复与新行为

| 交接问题 | 根因 | 修复（位置） |
|---|---|---|
| A / D：拖动跟手差、停滞、闪烁 | 每个 `WM_MOUSEMOVE` 重建并 `SetWindowRgn(..., bRedraw=true)`，重绘整张 2560×1504 表面（清 15.4 MB + 逐 tile GDI+ 文本），再整屏 `UpdateLayeredWindow`（15.4 MB） | 独立拖动 ghost 分层窗口（`ui.rs` `sync_drag_ghost` / `DragGhost`）：拖动开始渲染一次图标格大小（约 150×140 px）的精灵并显示，之后每个鼠标移动只 `SetWindowPos`；基础覆盖层仅在拖动开始/结束各重绘一次，拖动期间不重绘整屏、不改窗口区域；ghost 跨显示器几何变化时才重绘小表面；`zorder::place_window_above_overlays` 保持 ghost 在覆盖层组上方、普通窗口下方 |
| A / G：渲染热路径开销（debug 放大） | 每帧对每个 tile 新建 GDI+ 位图/字体/格式/画刷并 `GdipFlush(Sync)`，全屏混合像素 | `render.rs` 按图块精灵缓存（`RenderResources::tile_sprites`）：把状态底板 + 图标 + 徽标 + GDI+ 标签渲染到 cell 大小的 premultiplied BGRA 精灵并缓存（key 含图标键、名称、scale、尺寸、步长、状态标志、主题）；`render_overlay` 改为清屏 + 逐 tile 拷贝精灵；新图标脉冲动画绕过缓存 |
| B：松手“停滞一下” | `WM_LBUTTONUP` 在 UI 线程同步 `read_layout` + `move_item`（隐藏项临时反隐藏、轮询最长约 1.5 s、固定 sleep 80 ms）+ `refresh_inner` 再 `read_layout` | `drop_drag_at` 先用缓存占用格（`desktop_item_abs` + 其它 EasyFolder 位置）立即算落点、更新 `positions`、轻量重建 tiles/registry/区域并重绘（无 Shell 调用）；随后在 STA 池异步执行“最新 `read_layout` + 占用计算 + `shell::move_item`”，完成后经 `Arc<Mutex<Vec<DropCompletion>>>` 队列 + `WM_APP_DROP_DONE` 回投；成功且落点与预览一致时不触发全量 `refresh_inner`，仅写 `desktopFallback` 并更新 registry 隐藏快照位置 |
| C：残影 / 原生图标闪现 | 隐藏项写回重新隐藏 + `SHChangeNotify` 后立即 `SetRedraw(true)`，Shell 过滤尚未完成时 Explorer 可能画出原生文件夹图标 | `shell::move_item` 在恢复隐藏属性 + 通知之后、`SetRedraw(true)` 之前用轻量 `view_contains_path` 轮询（`wait_for_view_item_gone`，最长约 380 ms）确认条目已离开视图枚举；`sleep(80ms)` 改为 `wait_for_item_position` 轮询（命中目标或连续两次稳定即返回，约 16–30 ms） |
| E：落点可能与最后看到的位置不一致 | 落点使用最后处理的 `WM_MOUSEMOVE` 的 `drag.float_abs`，消息滞后时与释放光标不一致 | `drop_drag_at` 用释放时的 `GetCursorPos` 重新计算 `release_float = cursor - grab_offset`，以此计算目标格（日志同时记录 `cursor` / `last_float` / `release_float`） |
| F：拖动期间同步布局读取/刷新 | `TIMER_ZORDER`/`TIMER_RETRY` 的 `sync_layout_if_changed`、`TIMER_REFRESH`、`TIMER_SYNC` 可在拖动中同步 `read_layout` 或刷新 | 拖动中或 `drop_in_flight > 0` 时分别置 `layout_sync_pending` / `refresh_pending` 并跳过；结束后经 `resume_deferred_work` 重新排定去抖定时器；`tick_animation` 在拖动中不提交基础覆盖层重绘 |

## 2. 验证结果

### 2.1 自动化与构建

- `cargo test`：**142 passed / 0 failed**（基线 138 + 新增 4 个单元测试：`render::tile_sprites_are_cached_per_state_and_skip_hit_only`、`render::cell_sized_ghost_render_matches_full_surface_crop`、`ui::release_float_uses_release_cursor_and_not_stale_move`、`ui::drop_target_snaps_release_point_to_nearest_free_grid_cell`；并扩展 `layout::hit_rect_covers_icon_and_two_label_lines_within_cell` 的 `cell_height_px` 断言）。
- `cargo check`：通过，无警告。
- `pnpm typecheck`、`pnpm build`：通过（121.37 kB JS / 15.00 kB CSS）。
- `pnpm tauri build`：通过，NSIS 产物 `src-tauri/target/release/bundle/nsis\EasyFolder_0.1.0_x64-setup.exe`（**2.39 MiB**）。

### 2.2 `--fixtures --debug` 拖动冒烟

夹具模式完全不触碰真实 Shell 桌面/属性；模拟鼠标从第一个 fixture 图标拖到 `(1000, 600)` 后松手，应用日志（`%TEMP%\EasyFolder-fixtures\logs\easyfolder.log`）摘录：

```text
[DEBUG] easyfolder_lib::desktop::ui: desktop: drag ghost window created
[DEBUG] easyfolder_lib::desktop::ui: desktop: drag ghost 33333333-... on \\.\DISPLAY1 at (46, 30) (150×140 px, scale 2)
[DEBUG] easyfolder_lib::desktop::ui: desktop: drop 33333333-... cursor=(1000, 600) last_float=(967, 567) release_float=(967, 567) moves=19 avg_move_us=764
[DEBUG] easyfolder_lib::desktop::ui: fixture drag: moved folder 33333333-... locally to (942, 500)
```

- `release_float = (967, 567)` → 最近网格格：`col = round((967-42)/150) = 6`、`row = round((567-2)/166) = 3` → `(942, 500)`，与日志一致。
- 本次拖动 19 次鼠标移动，平均每次 **0.764 ms**（debug 未优化构建；包含首帧 ghost 精灵生成，后续移动仅为 `SetWindowPos`）；拖动过程无崩溃、无卡死，进程正常结束。
- 冒烟后已结束测试实例；会话窗口通过 Win+D 两次切换恢复。

### 2.3 修复前后结构性对比

| 环节 | 修复前 | 修复后 |
|---|---|---|
| 每次 `WM_MOUSEMOVE`（拖动中） | 重建窗口区域 + `SetWindowRgn(bRedraw=true)`；整屏清 15.4 MB + 所有 tile 重新绘制（逐 tile GDI+ 对象 + `GdipFlush(Sync)`）；整屏 `UpdateLayeredWindow` 15.4 MB | 仅 `SetWindowPos` 移动约 150×140 px 的 ghost 分层窗口；不重绘基础覆盖层、不改窗口区域（跨显示器几何变化才重绘小表面） |
| 悬停 / 按下 / 状态切换 | 整屏重绘 + 全量 GDI+ 文本 | 仅状态变化的 tile 生成一次 cell 精灵并缓存，整屏只做清屏 + 拷贝缓存精灵 |
| 松手（隐藏项） | UI 线程同步 `read_layout` → `move_item`（临时反隐藏 + 轮询最长约 1.5 s + sleep 80 ms + 重新隐藏）→ `refresh_inner` 再 `read_layout` → 重绘 | UI 线程仅缓存落点预览 + 轻量 tiles/registry/区域重建 + 一次提交；Shell 读取与写回在 STA 池异步（日志记录任务耗时），完成回投后成功路径不再全量 `read_layout`/刷新 |
| 隐藏项闪影 | 重新隐藏 + 通知后立即 `SetRedraw(true)` | 轮询确认条目离开视图枚举（有界）后再 `SetRedraw(true)`；固定 80 ms 等待改为位置轮询 |

## 3. 真机验收步骤（待执行）

本次改动未在真实桌面模式进行人工体感验证（避免未经备份触碰真实配置与桌面图标布局）。建议按 `docs/09-qa-release.md` §6.1 备份 `%LOCALAPPDATA%\EasyFolder` 后，用 `pnpm tauri build` 的 release 实例（`--debug` 便于采集日志）执行：

1. 桌面 1 个与 3+ 个 EasyFolder 两种场景，分别用 dev（`pnpm tauri dev`）与 release exe 连续拖动 20 次、快速点拖 5 次，观察跟手度与落点一致性；日志中每次 `desktop: drop … moves=N avg_move_us=X` 可取平均处理耗时，`desktop: drop write-back job finished in N ms` 取后台写回耗时。
2. 松手瞬间录屏 / 每 20 ms 连拍 10–15 张，确认无 ghost 残留、无原生文件夹图标闪现、无旧位置残留；核对 `moved desktop icon … to …`、`meta.desktopFallback` 更新与退出后真实图标位置保持（`restore_real_icons` 使用 registry 隐藏快照 `saved_pos`）。
3. Esc 取消、失去捕获（Alt+Tab）各 5 次：ghost 立即隐藏、图标回原位、无区域/位置异常。
4. 回归既有约束：`ShowSuperHidden=1` 降级拖动、自动排列/排序降级写回跳过、`repair_hidden_conflicts`、拖到占用格避让、跨显示器（若有）ghost 尺寸切换。
5. 测试后按 docs/09 §6.1 检查属性残留并还原现场。

## 4. 涉及文件

- `src-tauri/src/desktop/ui.rs`：ghost 窗口与拖动热路径、释放光标落点、即时预览 + 异步 STA 写回 + `WM_APP_DROP_DONE` 队列、拖动/写回在途期间的刷新与布局同步延后、registry 隐藏快照位置同步、新增纯函数与测试。
- `src-tauri/src/desktop/render.rs`：图块精灵缓存与 `render_overlay` 重构、新增测试。
- `src-tauri/src/desktop/layout.rs`：`cell_height_px` 统一 cell 高度、扩展测试。
- `src-tauri/src/desktop/shell.rs`：`view_contains_path` / `wait_for_view_item_gone` / `wait_for_item_position`，`move_item` 消除反隐藏闪影与固定等待。
- `src-tauri/src/desktop/zorder.rs`：`place_window_above_overlays`。
- `src-tauri/src/desktop/mod.rs`：`WM_APP_DROP_DONE`。
