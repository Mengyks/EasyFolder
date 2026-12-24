# 阶段 3 真机验收报告（2026-12-23）

> 环境：Windows 11 24H2 x64 · 单显示器 200% 缩放（工作区 2560×1504，`imageSize=33 DIP`→66px，`GetSpacing=150×166`）· 桌面 61 个桌面项（含 Public Desktop）· 真实配置为 v1（2 个空文件夹）· 应用为 `pnpm tauri build` 产出的 release 实例（`--debug` + `EASYFOLDER_LOG=debug`）。
> 验收范围：`docs/09-qa-release.md` §6 真机验收清单（交接 §10 + 阶段 2 增补）。
> 备份：`%USERPROFILE%\\EasyFolder-qa-backup\\EasyFolder-20261223-201157`（验收前 `%LOCALAPPDATA%\\EasyFolder` 完整副本）；QA 日志：`%USERPROFILE%\\EasyFolder-qa-backup\\qa-easyfolder.log`；截图与辅助脚本：`%TEMP%\\ef-qa\\`。

## 1. 结论

真机核心链路全部通过：旧配置迁移、真实文件夹识别与隐藏、桌面图标级渲染、单击/切换/外击关闭弹窗、右键菜单（打开/重命名/回收站删除）、拖动 + 实际网格吸附 + 空闲格避让 + `SelectAndPositionItems`/`SaveViewState` 回写、托盘显示/隐藏、外部增改删同步、Explorer 重启、`ShowSuperHidden=1` 降级、自动排列降级、退出恢复、强制结束后的启动崩溃恢复、`--autostart`、空闲性能。

验收过程中发现并修复了 **4 个问题**（均已在代码中修复、补充/更新了单元测试并重新构建 NSIS 安装包）：

| # | 问题 | 根因 | 修复 |
|---|---|---|---|
| 1 | 200% 缩放下图标标签文字放大到 48px、被挤成 2 行且字形重叠 | PMv2 DPI 感知进程中 `SPI_GETICONTITLELOGFONT.lfHeight` 已按系统 DPI 缩放（本机 -24），`load_label_font` 又当作 DIP 乘显示器缩放 | `desktop/render.rs`：用 `GetDpiForSystem()` 把 `lfHeight` 归一化回 DIP；新增 `cjk_folder_name_fits_one_line_at_200_percent` 回归测试；移除误导性的 `label_font_px` 辅助函数 |
| 2 | `ShowSuperHidden=1` 降级后透明命中区不接收点击/右键/拖动，事件穿透到原生图标（Explorer 原生拖动） | 分层窗口 `UpdateLayeredWindow` 中 alpha=0 像素对鼠标完全穿透；`hit_only` 模式把整个表面清空 | `desktop/render.rs`：`hit_only` 图标在命中格内绘制 alpha=1（肉眼不可见）填充，使分层窗口可命中；更新测试 `hit_only_tiles_paint_invisible_hit_area` |
| 3 | 开启自动排列后，隐藏的真实图标不参与 Explorer 重排，覆盖图标停留在旧位置并与重排后的真实图标重叠 | 自动排列/排序模式下隐藏图标不在视图枚举中，无法读取“真实位置” | `desktop/ui.rs`：自动排列/排序激活时同样进入 `degrade_visible`（恢复真实图标、覆盖层仅透明命中区并跟随真实位置，拖动仍写回降级）；关闭自动排列后恢复隐藏模式 |
| 4 | 自动排列开启再关闭后，隐藏 EasyFolder 的跟踪位置与被 Explorer 重排后的可见图标同格（覆盖图标压在其他图标上） | Explorer 切换回普通布局时重排可见图标，而隐藏项不会出现在视图枚举里，旧位置失效 | `desktop/ui.rs`：新增 `repair_hidden_conflicts`——隐藏分支刷新时若发现隐藏项位置与可见桌面项同格，自动用 `move_item` 将隐藏项迁到最近空闲格并同步 fallback（实测：某隐藏项 `(1542,334)` → `(1392,334)`，其它图标不受影响） |

另外两项健壮性改进：`persist_fallbacks` 在隐藏/降级模式下也随视图位置同步（保证降级拖动/原生重排后 `meta.desktopFallback` 不落后）；`TIMER_RETRY` 在 Explorer 重启恢复桌面宿主后追加 `sync_layout_if_changed()`，使视图 HWND 变化能自动触发重同步（原先要等下一次前台事件）。

## 2. 逐项结果

| 项 | 结果 | 证据 / 说明 |
|---|---|---|
| 旧配置迁移（v1 → v2） | ✅ | 日志 `legacy config v1 detected (2 folder(s))`；生成 `config.legacy.json` 备份与 v2 `config.json`；桌面创建 2 个真实文件夹（保留 id/popup）；`migration finished: 2 folder(s), 0 item(s)`；1 秒内覆盖层接管并隐藏真实图标（属性 `0x16`），fallback 写入 `col3/row8` 与 `col4/row0` |
| 桌面图标级渲染（位置/尺寸/徽标/标签） | ✅（修复 #1 后） | 覆盖图标物理位置 = `GetItemPosition`（42+col×150, 2+row×166）；66px 图标 + 蓝底白 E 徽标；标签字体修复后单行清晰（`新建文件夹`），长名称两行换行正常（`新建文件夹 2` → 两行、`QAExternalRenamed` → 两行）；悬停底板可见；无真实图标残留/重影（`spike_sb read` ItemCount 61 = 63 − 2 隐藏项） |
| 单击打开弹窗 / 锚点 | ✅ | 点 `(525,1363)` 打开 `0a1d91f5`，弹窗 800×680 px 位于 `(492,634)`（下方放不下自动翻到图标上方）；点 `(675,35)` 切换 `新建文件夹 2` 到 `(642,84)`（下方 16px 间距）；再点同图标关闭；点外部延迟关闭（日志 `deferred close → grace expired → closed`）；空文件夹弹窗显示「这个文件夹还是空的」与添加按钮 |
| 右键菜单 + 重命名 | ✅ | 原生菜单：打开 / 重命名 / 删除简易文件夹；重命名小窗锚定在图标下方，改名 `QAFolder` 后目录改名、`meta.id` 不变、`hidden` 记录路径更新（日志 `hidden record path updated`）、覆盖图标位置/标签同步 |
| 右键删除（回收站） | ✅ | `新建文件夹 2` 删除后日志 `moved to recycle bin`，Shell 回收站命名空间可见 `新建文件夹 2`；覆盖层 tiles 减少、hidden=1；`QAFolder` 位置不变 |
| 拖动 + 网格吸附 + 回写 | ✅ | 拖动 `(492,1330)→(1092,666)`：日志 `drag … target (1092, 666)` → `moved desktop icon … to (1092, 666)`；`meta.desktopFallback` 更新为 col7/row4；覆盖层 DIP (546,333) 同步，旧位置无残影（截图确认）；隐藏属性保持 `0x16` |
| 占用格避让 | ✅ | 拖到 `(42,2)`（此电脑所在格）松手 → 自动选最近空闲格 `(642,168)`（col4/row1）；与验收前快照逐项对比：其它 60 个可见桌面项位置差异 0 |
| Esc 取消拖动 | ✅ | 拖动中按 Esc → 日志 `drag cancelled (escape)`；fallback/位置不变，图标回原位 |
| 托盘显示 / 隐藏 | ✅ | 托盘溢出浮层左键切换：`tilesVisible set to false` → `restoring 1 hidden real icon(s)` → 真实目录属性 `0x10`、覆盖层隐藏、原生文件夹图标可见；再次切换 → 重新隐藏（`0x16`）、覆盖层恢复、config 持久化正确 |
| 外部内容添加 + 弹窗展示 + 启动条目 | ✅ | 运行中在 `QAFolder` 外部创建 `notepad.lnk`/`readme.txt`/`SubFolder` → watcher 触发表格刷新；弹窗列出 `notepad`（去 `.lnk` 扩展名 + 真实图标）、`readme.txt`、`SubFolder`；双击 notepad 条目启动 Notepad.exe 并关闭弹窗（日志 `closed (was Open)`） |
| 外部新建 / 改名 / 删除 EasyFolder | ✅ | 外部创建 `QAExternal`（含 `.easyfolder\meta.json`）：watcher `folder list changed (2 folders)` → 自动隐藏并出现在覆盖层（fallback col3/row8）；外部改名 `QAExternalRenamed`：id/属性/fallback 保持、`hidden record path updated`、标签更新；外部删除：tiles 移除、hidden=1 |
| Explorer 重启 | ✅（含改进） | 单次 `taskkill explorer` + 重启：新 `Progman` 出现时 Z 序重试成功（`placed above desktop host 132742`）；隐藏属性保持 `0x16`；视图 HWND 变化 `0x101d4 → 0x40086` 被检测并刷新（点击桌面空白触发；已加入 TIMER_RETRY 自动同步改进）；无重复窗口/崩溃 |
| `ShowSuperHidden=1` 降级 | ✅（修复 #2 后） | 切换后日志 `ShowSuperHidden=1 detected — degrading to transparent hit areas` → `restoring 2 hidden real icon(s)` → 属性 `0x10`、`hit_only=true`；截图仅见原生文件夹图标（无第二图标/徽标）；修复后点击透明命中区打开弹窗（`(792,582)`），拖动由覆盖层接管：`drag … target (1092, 998)` → `moved desktop icon … to (1092, 998)`（无临时反隐藏路径）且 fallback 更新 col7/row6；恢复 `ShowSuperHidden=0` 后重新隐藏（`0x16`）并正常绘制 |
| 自动排列降级 | ✅（修复 #3/#4 后） | 开启自动排列 → `auto-arrange active — restoring hidden icons and following real positions (write-back disabled)`，属性 `0x10`、`degrade=true`，真实图标随 Explorer 排列、覆盖层仅透明命中区；点击仍打开弹窗；拖动日志 `position write-back degraded (auto-arrange)` 不写回；关闭自动排列 → 重新隐藏、正常覆盖绘制；若隐藏项与重排后的可见图标同格，`repair_hidden_conflicts` 自动迁移到最近空闲格 |
| 退出恢复 | ✅ | 托盘退出：`restored 2/2 real icon(s) (failed: 0)` → 覆盖层隐藏 → `quit sequence completed` → `config flushed` → 进程退出码 0；目录属性恢复 `0x10`；原生文件夹图标保持拖动后位置 |
| 强制结束 / 崩溃恢复 | ✅ | 隐藏状态下两次 `taskkill /F`：目录保持 `0x16` 且桌面无图标；重启后日志 `crash recovery: restoring N leftover hidden EasyFolder(s)` → `restored N item(s), 0 failed` → 按 `desktopFallback` 回到原坐标并重新隐藏，覆盖层正常显示 |
| `--autostart` | ✅ | `autostart=true` 启动：按 `tilesVisible=true` 隐藏真实图标并显示覆盖层；无弹窗/Toast/重命名窗口；前台窗口保持 `Progman (132742)` 未被抢焦点 |
| 性能 / 资源（空闲） | ✅ | 静置 10 秒 `easyfolder.exe` CPU 增量 0.000s（≈0%）；WorkingSet 79.0 MB / Private 26.2 MB（含进程内覆盖层表面与图标缓存；WebView2 进程为系统共享，未单独归因） |

## 3. 自动化与构建回归（QA 修复后）

- `cargo test`：**138 passed / 0 failed**（新增 `cjk_folder_name_fits_one_line_at_200_percent`；更新 `hit_only_tiles_paint_invisible_hit_area`）。
- `pnpm typecheck`、`pnpm build`：通过。
- `pnpm tauri build`：通过，NSIS 产物 `src-tauri\\target\\release\\bundle\\nsis\\EasyFolder_0.1.0_x64-setup.exe`（2.38 MiB）。
- 发布构建注意事项：直接 `cargo build --release` 不会嵌入前端资源（弹窗会加载 `http://127.0.0.1:1420` 并显示拒绝连接）；必须使用 `pnpm tauri build` 的产物。已写入本报告与 `docs/09` §8/§12。

## 4. 未能在本轮真机验证的项（留待后续 / 说明）

1. **外部 OLE 拖放（桌面图标 → 覆盖图标）**：合成鼠标事件无法可靠触发 Explorer 的 OLE 拖拽循环（会退化为点击/启动目标）；`drop.rs` 未改动，命中区域逻辑与覆盖层点击共用，建议人工拖拽复核一次。
2. **多显示器 / 混合 DPI / 分辨率变化 / 任务栏位置变化**：本机单显示器，无法真机覆盖（`GetSpacing` 单一步长等限制见 `handoff-repositioning-phase2.md` §5）。
3. **动态壁纸软件 / TranslucentTB 共存（C1–C14）**：验收时无此类进程运行；需在启用用户实际壁纸软件的机器上执行 `docs/09` 第 4 节。
4. **桌面图标大/中/小切换、按名称排序**：本轮切换了自动排列与 `ShowSuperHidden`；图标尺寸切换依赖同一 `read_layout` 刷新路径，按名称排序与自动排列共用降级分支，但未逐一真机操作（建议补测）。
5. **原生文件/文件夹选择器添加（`pick_and_add`）**：本轮通过外部创建文件验证了弹窗内容与启动；选择器流程由既有 M4 测试覆盖，未在本轮点开原生对话框。
6. **干净 Win11 24H2 虚拟机安装/升级/卸载冒烟**：尚未执行（`docs/09` §8 发布清单）。

## 4.1 后续人工调试反馈（阶段 3 遗留）

用户在真机手动调试时反馈：桌面普通图标拖动平滑，拖动 EasyFolder 覆盖图标时出现**停滞一下、然后吸附到桌面位置、并伴随残影**（其余功能未发现问题）。该问题不在本轮自动化/真机验收覆盖范围内（验收只验证了落点、写回与持久化正确性，未评估拖动过程的帧流畅度与瞬态残影）。原因分析、代码位置、验证步骤与修复方向已整理在交接报告 [handoff-drag-smoothness.md](./handoff-drag-smoothness.md)，交由下一工作区处理。

**修复进展（2026-12-23 后续）**：已完成独立拖动 ghost 窗口、图块精灵缓存、释放光标落点、异步 STA 写回 + 即时落点预览、隐藏项反隐藏闪影消除与拖动期间同步延后；验证与真机待确认步骤见 [qa-drag-smoothness-report.md](./qa-drag-smoothness-report.md) 与 [decisions.md](./decisions.md) §20。

## 5. 清理与还原

- 桌面测试文件夹 `QAFolder`、`新建文件夹` 已移入回收站（`QAExternal` 已在测试中删除）；桌面恢复为 35 个顶层项、无 EasyFolder、无 `Hidden|System` 残留。
- `%LOCALAPPDATA%\\EasyFolder` 已从验收前备份还原（`config.json` 回到 v1、2 个空文件夹的旧配置；`config.legacy.json` 等 QA 产物已移除）；QA 日志另存于备份目录。
- 桌面图标布局：使用验收前快照（61 项）通过临时 `SelectAndPositionItems` 脚本还原，复核与快照逐项一致（diff 0）；临时脚本已删除。
- 注册表：`ShowSuperHidden` 还原为 0、`Hidden` 保持 1；自动排列关闭（flags `0x40200224`）；无 EasyFolder 等残留进程。
- 说明：验收中误触发的其它应用对话框与进程已关闭/结束；回收站中保留 2 个测试文件夹（其中 `新建文件夹 2` 为删除菜单测试产物）。
