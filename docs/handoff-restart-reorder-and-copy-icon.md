# 交接报告：重启后 EasyFolder 位置重排 & 复制快捷方式到桌面图标丢失（2026-12-24）

> 状态：**已于 2026-12-24 修复并经用户真机确认可用**（见 [decisions.md](./decisions.md) §23；修复验证过程未重启系统、未触碰真实桌面）。
>
> 来源：用户真机手动使用反馈（非自动化验收发现）· 范围：原因分析与交接（修复前原文保留）
> 当前基线：`cargo test` **151 passed**、`pnpm typecheck/build`、`pnpm tauri build`（NSIS 2.50 MiB）通过；已交付拖动流畅度修复（`decisions.md` §20）、全局设置与专属文件夹图标（§21）、弹窗条目拖出到桌面 / 复制快捷方式到桌面（§22）。
> 目标工作区：**Desktop / Native**（`src-tauri/src/desktop/**`、`core/references.rs` 为主，辅助 `core/validate.rs`、`lib.rs`）。
> 现场时间：2026-12-24 08:24（本地 UTC+8）。**故障实例仍在运行**（`--autostart` 启动）；`%LOCALAPPDATA%\EasyFolder\logs` 中完整保留了 08:14–08:21 的日志。以下分析全部基于只读检查与日志，不改动桌面/配置。

---

## 1. 问题总览

| # | 用户反馈 | 结论摘要 | 优先级 |
|---|---|---|---|
| A | 简易文件夹「复制快捷方式到桌面」有时生成一个图标消失、显示默认通用图标的快捷方式 | **间歇性**；当前 58 个条目与桌面 10 个已复制快捷方式目标/图标全部正常，未稳定复现。最可疑是 Explorer 图标缓存/通知时序（新 `.lnk` 被提前按默认图标缓存）或原始 `.lnk/.url` 自带相对图标路径；其次是非快捷方式条目新建 `.lnk` 时未显式设置图标/工作目录 | P1（体验/可靠性） |
| B | 每次重启后 EasyFolder 图标都会重新排序（例如重启前放在右下角，重启后自动回到左上角） | **已定位高置信根因链**：运行时真实图标被 `HIDDEN\|SYSTEM` 隐藏，退出/关机时恢复可见 + 重定位 + `SaveViewState` 的链路存在静默失败且成功日志失真；重启后 Explorer 把“重新出现”的文件夹排到左上角首个空闲格，启动时 `reconcile_real` 又直接把该错误位置回写覆盖 `meta.desktopFallback`，导致右下角坐标彻底丢失 | P0（每次重启必现，位置持久化失效） |

---

## 2. 问题 A：复制快捷方式到桌面偶发“默认图标”

### 2.1 当前实现

- 入口：弹窗右键「复制快捷方式到桌面」→ `copy_item_shortcut_to_desktop`（`core/references.rs:725`）；或拖出弹窗时按住 Ctrl（`FolderGrid.vue` `onWindowPointerUp`）。
- 后端逻辑（`core/references.rs:725-781`）：
  1. `item_path` 校验目标条目；
  2. `is_raw_shortcut_file`（`core/references.rs:653`）：`.lnk` / `.url` / `.appref-ms` 文件走 `fs::copy` 原样复制字节；
  3. 其它普通文件 / 文件夹走 `create_lnk_file`（`core/references.rs:178-195`）：只调用 `IShellLinkW::SetPath(target)` + `IPersistFile::Save(dest, true)`，**不设置 `IconLocation`、`WorkingDirectory`、`Arguments`**；
  4. 桌面（用户桌面 + `PUBLIC\Desktop`，fixtures 除外）重名时用 `unique_name` 追加 `名称 (2)` 后缀，不覆盖；
  5. 完成后调用 `notify_desktop_updated(desktop_dir)`（`desktop/shell.rs:146`）→ `SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW|SHCNF_FLUSH)`。
- 前端：`folder.ts` `copyShortcutToDesktop` 调用命令并提示 `popup.toast.shortcut_copied`；无后端日志。

### 2.2 现场证据（2026-12-24 08:24 只读审计）

1. 当前桌面有 10 个测试复制出来的快捷方式（`.lnk` / `.url`，文件名已省略）。
2. 对 6 个 EasyFolder 内共 **58 个条目**逐个检查：
   - 所有 `.lnk` 的 `TargetPath` 均存在；所有显式 `IconLocation` 路径均存在（含显式 `.ico` 图标与目标 exe 图标两类）；
   - 所有 `.url` 的 `IconFile`（缓存图标文件）均存在；
   - 用 `SHGetFileInfo(SHGFI_ICON|SHGFI_LARGEICON)` 抽取 10 个桌面复制件与 EasyFolder 内原件的 Shell 图标逐像素比对：**全部一致，且均不等于“失效快捷方式”的默认图标**。
3. 对全部 58 个条目模拟「复制到临时目录」并比对图标：
   - `.lnk` / `.url` / `.appref-ms` 原样复制：58 项中全部字节一致、图标一致；
   - 4 个普通 `.exe` 条目走新建 `.lnk`：图标与目标 exe 一致（差异仅为正常的快捷方式箭头叠加）。
4. 结论：**当前无法稳定复现**；用户看到默认图标大概率是复制完成后的瞬态缓存/通知问题，或发生在某个已不存在/未保留的特定快捷方式上。

### 2.3 可能原因（按可信度排序）

1. **【较高】Explorer 图标缓存 / 通知时序**
   - 新文件在 `fs::copy` / `IShellLinkW::Save` 写入过程中或刚完成时，Explorer 可能先按默认通用图标建立缓存；当前只有 `SHCNE_UPDATEDIR`（目录内容变化），没有针对新文件的 `SHCNE_CREATE` / `SHCNE_UPDATEITEM`（`SHCNF_PATHW|SHCNF_FLUSH`）通知；`SHCNE_UPDATEDIR` 不保证强制刷新单个新快捷方式的图标缓存。
   - 同路径/同名快捷方式如果曾经复制过又移动/删除，重新复制时 Explorer 可能命中旧缓存（尤其图标路径是同一 exe 时差异不明显，但某些条目可能显示默认图标），F5 / 重启后恢复 —— 与用户“重启后当前 10 个图标都正常”的现象吻合。
   - 对比：`move_item` 路径有日志、无图标问题；`copy_item_shortcut_to_desktop` 当前没有任何 debug 日志，发生问题后无法定位具体条目、时间和方式（raw vs new-lnk）。
2. **【中】原样复制 `.lnk` 对“相对路径型快捷方式”不健壮**
   - 当前 58 个条目的 target / icon 都是绝对路径，但 Windows 允许 `.lnk` 保存相对路径 / 相对图标位置（`SLGP_RAWPATH`、`IconLocation` 不带盘符）或环境变量路径；`fs::copy` 把 `.lnk` 换目录（EasyFolder → 桌面）后，相对基准变化会导致目标或图标丢失，显示默认图标。
   - `.url` 的 `IconFile=` 也可能是相对路径（本次检查的条目均为绝对路径）。
   - 若后续用户从别处复制 `.lnk` 进 EasyFolder，这个问题会真实出现。
3. **【中】普通文件/文件夹生成的新 `.lnk` 只设了 `SetPath`**
   - `create_lnk_file` 未设置 `SetIconLocation` / `SetWorkingDirectory`。对带自定义图标、需要特定工作目录才能解析图标、或自身无图标资源的可执行文件，桌面快捷方式可能显示默认图标。当前 4 个 plain `.exe` 实测图标正常，但属于潜在风险。
4. **【较低】外部 `.url` 图标缓存依赖**
   - 外部 `.url` 的 `IconFile` 指向第三方缓存目录中的 `.ico` 文件；若该缓存被清理、应用卸载或路径变化，原样复制出的 `.url` 会显示默认图标。当前这些文件都存在。
5. **【较低】`.appref-ms`（ClickOnce）依赖部署缓存**
   - `.appref-ms`（ClickOnce）原样复制，图标解析依赖 ClickOnce 缓存；当前复制图标一致，但属于外部依赖。
6. **【环境】Explorer / 系统图标缓存损坏**
   - 条件允许时可用只读对比确认（同一条目在桌面/文件夹中 `SHGetFileInfo` 图标是否一致）；暂不需要重建缓存，先修应用侧通知与快捷方式重建逻辑。

### 2.4 建议修复与验证步骤（给下一工作区）

1. **加可观测性**：在 `copy_item_shortcut_to_desktop` 记录 debug/info 日志：`folder_id`、`item_id`、`raw_shortcut`、`target_path`、`icon_location`、`dest_name`、复制方式、耗时、错误。
2. **强化通知**：
   - 复制/创建完成后对新桌面快捷方式调用 `SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW|SHCNF_FLUSH, dest_path, None)`（或 `SHCNE_UPDATEITEM`）；必要时随后再发一次 `SHCNE_UPDATEDIR`；
   - 可先 `SHGetFileInfo(dest, SHGFI_ICON|SHGFI_LARGEICON)` 预热图标抽取再通知（需验证是否会降低默认图标概率）；
   - 确认 `SHCNF_FLUSH`（`notify_desktop_updated` 已带）不会与 `SHCNE_UPDATEDIR` 顺序冲突。
3. **重建而不是盲目字节复制 `.lnk`**（推荐健壮方案）：
   - 用 `IShellLinkW` 读取源 `.lnk`（`GetPath`、`GetArguments`、`GetWorkingDirectory`、`GetIconLocation`、`GetDescription`），把相对目标/图标路径按源目录规范化为绝对路径，再用 `SetPath/SetArguments/SetWorkingDirectory/SetIconLocation/Save` 写到桌面；无法解析时保留原字节复制作为回退。`.url` 若 `IconFile` 相对路径则解析为绝对后再写。
   - 对普通文件/文件夹生成 `.lnk` 时显式 `SetWorkingDirectory(target parent)`，并设置图标（exe/文件可用目标本身，文件夹可用系统文件夹图标或目标本身）。
4. **复现矩阵**（真实桌面 + 备份后执行，或隔离目录模拟 Explorer 缓存）：
   - 条目类型：`.lnk`（IconLocation=`,0` / 图标与目标同路径 / 显式 `.ico`）、`.url`（缓存图标）、`.appref-ms`、普通 `.exe`、普通文件夹；
   - 每种重复「复制 → 立即截图 Explorer → 删除/移动 → 再复制同名」5 次，记录是否出现默认图标，以及 F5 / 重启是否恢复；
   - 对照测试：加 `SHCNE_CREATE` 通知前后、重建 `.lnk` 前后。
5. 验收：连续 20 次复制任意条目到桌面，图标与源条目/Popup 中一致，无默认通用图标；重名生成 `名称 (2)`；源条目仍保留且可用。

---

## 3. 问题 B：重启后 EasyFolder 位置被重排到左上角

### 3.1 现场日志时间线（本地 UTC+8；日志为 UTC `Z`）

| 本地时间 | 日志/事件 | 说明 |
|---|---|---|
| 08:14:07 | `EasyFolder starting ... autostart=true` | 上一会话（疑似休眠唤醒后自启，08:13:36 有 Kernel-Power 506/507 退出/进入新式待机），`debug=false` |
| 08:14:54 | `hidden folder 12a2145b conflicts ... re-homing to (192, 500)`；`hidden folder 26b92e0f ... re-homing to (192, 334)` | 启动后 `repair_hidden_conflicts` 把两个 EasyFolder 从 (42,500)/(42,334) 挪到 (192,500)/(192,334)，说明此时已有可见桌面项与隐藏文件夹跟踪位置冲突 |
| 08:15:03–08:15:33 | 6 次 `moved desktop icon ... to (2442, y)` | 用户把 6 个 EasyFolder 全部拖到**右侧一列**：<br>EasyFolder A `(2442, 500)` col16 row3；<br>EasyFolder B `(2442, 666)` col16 row4；<br>EasyFolder C `(2442, 832)` col16 row5；<br>EasyFolder D `(2442, 998)` col16 row6；<br>EasyFolder E `(2442, 1164)` col16 row7；<br>EasyFolder F `(2442, 1330)` col16 row8 |
| 08:18:32–08:19:21 | 多次 `z-order: failed for overlay ... SetWindowPos failed (拒绝访问 0x80070005)` | 约 50 秒内频繁出现（可能是前台为提权窗口 / UIPI 限制引用窗口）；与位置丢失无直接关系，但需留意 |
| 08:19:53 | `desktop: restored 6/6 real icon(s) (failed: 0)` → `config flushed on exit` → `EasyFolder exiting` | 退出前恢复真实图标与位置（`restore_real_icons`，`lib.rs:554` `RunEvent::Exit` / 托盘退出） |
| 08:19:55 | `Winlogon 7002` 用户注销通知 | 系统关机/重启流程开始 |
| 08:20:03 / 08:20:12 | `Kernel-General 13` 关机 / `Kernel-General 12` 开机 | 系统重启 |
| 08:21:27 | `EasyFolder starting ... autostart=true` | 重启后自启；**没有 `crash recovery` 日志**（因为退出时已清掉 `HIDDEN\|SYSTEM`，文件夹是可见的） |
| 08:24 当前 | 6 个 EasyFolder 实际位置在左上区域；`meta.desktopFallback` 已被改写 | 见下表 |

### 3.2 当前 `desktopFallback`（已被错误位置覆盖）

| EasyFolder | 重启前用户目标位置（08:15 日志） | 当前 `meta.desktopFallback` |
|---|---|---|
| EasyFolder A | (2442, 500) → col16,row3 | col1,row5 → (192, 832) |
| EasyFolder B | (2442, 666) → col16,row4 | col1,row6 → (192, 998) |
| EasyFolder C | (2442, 832) → col16,row5 | col1,row8 → (192, 1330) |
| EasyFolder D | (2442, 998) → col16,row6 | col2,row0 → (342, 2) |
| EasyFolder E | (2442, 1164) → col16,row7 | col2,row1 → (342, 168) |
| EasyFolder F | (2442, 1330) → col16,row8 | col1,row7 → (192, 1164) |

### 3.3 代码路径与缺陷分析

1. **运行期隐藏真实图标**
   - `reconcile_real` 通过 `shell::hide_paths` 给 EasyFolder 真实文件夹设置 `HIDDEN|SYSTEM`（`desktop/shell.rs:435` 起）；Explorer 桌面视图里这些项被过滤掉。
   - 位置只保存在两处：运行期 `ui.positions` 和每个文件夹的 `meta.json.desktopFallback`（由 `persist_fallback_for/persist_fallbacks`，`desktop/ui.rs:516/554` 写入）。
2. **退出/关机恢复路径存在“静默失败 + 日志失真”**
   - `restore_and_reposition`（`desktop/shell.rs:506-645`）：
     - 先清隐藏属性（每个成功就 `outcome.restored.push`），随即 `notify_desktop_updated`；
     - 如果 `desktop_view()` 失败（`view = None`）：**直接跳过定位与 `SaveViewState`**，仅用 `saved_pos` 填充 `outcome.positions` 返回；无任何告警。
     - 如果 view 存在但等待重新出现在视图枚举中失败（`seen[i] == None`，最多约 2 秒等待 `[15,25,50,100,150,250,400,500,500]ms`）：`positioned` 为 false，**不调用 `SaveViewState`、不打印告警**；
     - 如果 `SelectAndPositionItems` 失败会 warn，但 `outcome.restored` 已经包含该路径，最终日志仍是 `restored 6/6 (failed: 0)`。
   - `DesktopService::restore_real_icons`（`desktop/mod.rs:197-225`）只打印 `outcome.restored.len()`（= 属性恢复成功数）与 `outcome.failed.len()`，**不打印实际位置是否写入成功、是否调用 `SaveViewState`、最终位置是否等于 `saved_pos`**。所以 08:19:53 的 `restored 6/6 (failed: 0)` 不能证明位置已成功回写并持久化。
   - `RunEvent::Exit`（`lib.rs:554-566`）在系统注销/关机时也会触发；此时 Explorer 正在或即将关闭，`SetRedraw(false)` / 等待出现 / `SelectAndPositionItems` / `SaveViewState` 极可能失败或未被 Explorer 落盘，但日志仍显示成功。08:19:53 退出 → 08:19:55 注销通知 → 08:20:03 关机，时间窗口仅 ~10 秒。
   - 另外 `restore_and_reposition` 里 `SetRedraw(false)`/`SetRedraw(true)` 期间 `SaveViewState()` 后只 `sleep(60ms)` 就退出，关机时 Explorer 可能没时间把布局写入 `IconLayouts`。
3. **重启后启动路径直接信任“错误现场”并覆盖 fallback**
   - 重启后文件夹属性已被恢复为可见（未隐藏），所以 `reconcile_real`（`desktop/ui.rs:636`）的起始崩溃恢复逻辑（`if !ui.startup_recovery_done { ... is_hidden_system_dir ... }`，`ui.rs:669`）**不会执行**——它只处理仍带 `HIDDEN|SYSTEM` 的目录。
   - 正常分支先 `read_layout()`，然后 `update_positions_from_layout`（`ui.rs:476`）用视图里的实际位置覆盖 `ui.positions`；接着 `persist_fallbacks`（`ui.rs:806` 附近）把该位置写回 `meta.desktopFallback`。
   - 结果：Explorer 在重启后给 6 个“重新出现”的文件夹分配的左上默认坐标（col1/col2 一带）被当作新的真值覆盖掉原本正确的右下角 fallback；之后每次启动都延续错误位置。
4. **为什么“重新出现”的文件夹会被排到左上角**
   - 图标以 `HIDDEN|SYSTEM` 隐藏期间，Explorer 视图不再持有它们的布局槽位；清除隐藏属性后它们类似“新出现项目”，Explorer 按列优先把空位（左上角起首个空闲格）分配给它们（我们此前手动清除 6 个文件夹隐藏属性时也复现了同样的自动重排：6 个文件夹全部被塞进前几个空闲格）。
   - 若是关机期间恢复定位/保存没有真正成功，重启后 Explorer 自然把它们排到左上；另外桌面已有普通图标/复制出的快捷方式占据左上格位，EasyFolder 就落在剩余的首批空格（col1/col2 等）。
   - 现有 `desktopFallback` 仅用于“属性仍隐藏”的崩溃恢复（已验证有效：08:14 的上一轮与 12-23 14:30 的 `crash recovery` 均能按 fallback 还原）；**对“退出时已清隐藏属性但位置未持久化”的情况没有兜底**。
5. **次要观察**
   - 08:14:54 `repair_hidden_conflicts` 重定位了两个文件夹；说明桌面新增图标（用户复制的 10 个快捷方式、外部变化）会与隐藏项占位产生冲突检测，但这不是重启丢失位置的根因。
   - 08:18:32–08:19:21 的 z-order `SetWindowPos` 拒绝访问（`0x80070005`）来自前景切换时对桌面宿主上方窗口权限的限制（提权窗口/UIPI），可能加剧覆盖层显示问题，建议另行排查，但与图标布局持久化无直接因果。

### 3.4 建议修复方向（供下一工作区评估）

**P0-1：让退出/关机恢复可验证、失败可回退**

- 扩展 `RestoreOutcome`：每个目标记录 `seen_in_view`、`positioned`、`save_view_state_ok`、`final_pos`、`matches_saved_pos`；`restore_real_icons` 日志从“属性恢复数”改为“属性恢复 / 已定位 / 位置匹配 / SaveViewState 结果 / 失败原因”，失败必须 warn/error。
- 失败策略：若定位失败、视图不可用或 `SaveViewState` 失败，**不要清除隐藏属性**（或恢复隐藏属性），让下次启动走已验证可用的“崩溃恢复 + desktopFallback”路径，而不是让 Explorer 用默认位置接管。注意区分托盘正常退出（应尽量可见）与系统关机/注销：可在 controller 处理 `WM_QUERYENDSESSION`/`WM_ENDSESSION` 时提前（而不是等 `RunEvent::Exit` 晚到）执行恢复；失败则保持 `HIDDEN|SYSTEM` 等下次启动恢复。
- `SaveViewState` 后增加更可靠的等待/Flush（例如确认 `GetItemPosition` 返回 saved_pos、处理窗口消息、必要时稍等 Shell 落盘），并确认系统重启场景下 `IconLayouts` 真正写入。

**P0-2：启动时保护 `desktopFallback` 并主动纠偏**

- 启动 `reconcile_real` 读到可见的 EasyFolder 时，如果 `meta.desktopFallback` 存在且与实际读到的位置不一致，**不要立即用 live 位置覆盖 fallback**；应区分：
  - 用户上次退出时正常恢复并保存的位置应等于 fallback；若不一致，说明上次恢复未持久化（或用户在资源管理器手动移动过）。
  - 若要完全避免重启重排，可在启动阶段（隐藏图标前）对“位置与 fallback 不一致”的可见 EasyFolder 调用 `SelectAndPositionItems` 按 fallback 重新定位并 `SaveViewState`，然后再隐藏；这能修复重启后 Explorer 默认布局覆盖的问题。
  - 需要兼容“用户在 EasyFolder 未运行时手动移动桌面图标”的合法场景：可记录上次成功恢复的布局快照/时间戳或设置“已由用户移动”的显式标记；或至少在 fallback 回退后保留旧值备份。请下一工作区结合真实场景设计取证与开关。
- 至少保证 `persist_fallbacks` 不会在“刚重启/刚恢复失败”后覆盖历史 fallback（例如启动后首次 reconcile 只读不写，确认图标位置后再写；或保留 `desktopFallback.previous`）。
- 现有 `repair_hidden_conflicts` / 正常拖动 `apply_drop_completion` 更新 fallback 的逻辑保留。

**P1：验证清单（必须真机/备份后）**

1. **重启前右下角布局**：把 6 个 EasyFolder 拖到右下角 → 记录日志目标坐标与 `meta.desktopFallback` → 托盘退出 → 检查真实图标仍在右下角、确认日志显示 `positioned=6/6`、`save_view_state_ok=true`、`matches_saved_pos=6/6` → 重启 Windows → 启动 EasyFolder → 检查日志/截图是否仍在右下角且 fallback 未被改写。
2. **带应用直接重启**：重复上述移动 → 直接 Windows 重启（不先手动退出）→ 观察退出日志是否走 `RunEvent::Exit`、定位/保存是否成功或按失败策略保留隐藏属性 → 重启后是否由 `crash recovery` 恢复右下角。
3. **崩溃恢复回归**：移动后 `taskkill /F` → 重启应用/重启系统 → 确认 `desktopFallback` 路径仍有效（现状已验证）。
4. **用户合法移动**：退出应用后在资源管理器手动移动 EasyFolder 图标，再启动应用，确认不会被旧 fallback 错误拉回（若实现主动纠偏，必须有此用例）。
5. **图标缓存复现**：按 §2.4 矩阵执行，加日志与截图，对比加 `SHCNE_CREATE/UPDATEITEM` 前后的图标显示。

### 3.5 现场恢复信息

- 重启前用户目标坐标（若需手动恢复，可在下一版本修复后用拖动恢复，或临时写回 `desktopFallback` 后让启动流程还原）：
  - EasyFolder A `(2442, 500)` → col16,row3
  - EasyFolder B `(2442, 666)` → col16,row4
  - EasyFolder C `(2442, 832)` → col16,row5
  - EasyFolder D `(2442, 998)` → col16,row6
  - EasyFolder E `(2442, 1164)` → col16,row7
  - EasyFolder F `(2442, 1330)` → col16,row8
- 当前真实桌面状态：6 个 EasyFolder（属性 `0x17`，运行期由 EasyFolder 隐藏并覆盖显示）+ 若干普通桌面项 + 10 个测试复制出的快捷方式。**勿在未确认情况下删除用户桌面上的快捷方式或 EasyFolder 内容**。
- 现场日志：`%LOCALAPPDATA%\EasyFolder\logs\easyfolder.log`（已含 12-23 至 12-24 完整记录）；本次只读检查产生的临时 JSON/PNG 在 `%TEMP%\ef-*`，可直接清理。

---

## 4. 关键文件与行号速查（当前工作树）

- 复制快捷方式 / 移动桌面：
  - `src-tauri/src/core/references.rs:636` `desktop_existing_names`
  - `src-tauri/src/core/references.rs:668` `move_item_to_desktop`
  - `src-tauri/src/core/references.rs:725` `copy_item_shortcut_to_desktop`
  - `src-tauri/src/core/references.rs:178` `create_lnk_file`
  - `src-tauri/src/core/references.rs:653` `is_raw_shortcut_file`
  - `src-tauri/src/desktop/shell.rs:146` `notify_desktop_updated`
- 真实图标隐藏 / 恢复 / 位置：
  - `src-tauri/src/desktop/shell.rs:506` `restore_and_reposition`（失败静默点在 `view = desktop_view().ok()` / `seen[i]` / `positioned`，`612-636`）
  - `src-tauri/src/desktop/shell.rs:380` `read_layout`
  - `src-tauri/src/desktop/shell.rs:669` `move_item`
  - `src-tauri/src/desktop/ui.rs:476` `update_positions_from_layout`
  - `src-tauri/src/desktop/ui.rs:516/554` `persist_fallback_for` / `persist_fallbacks`
  - `src-tauri/src/desktop/ui.rs:636` `reconcile_real`（`669` 启动崩溃恢复仅处理 `HIDDEN|SYSTEM`；`806` 后写 fallback）
  - `src-tauri/src/desktop/ui.rs:909` `repair_hidden_conflicts`
  - `src-tauri/src/desktop/ui.rs:2201` `apply_drop_completion`（拖动落点写 fallback）
  - `src-tauri/src/desktop/mod.rs:197` `restore_real_icons`
  - `src-tauri/src/lib.rs:554` `RunEvent::Exit` 兜底恢复
- 弹窗 / 前端：
  - `src/popup/components/FolderGrid.vue` 拖出弹窗判定与 Ctrl 复制
  - `src/popup/components/ContextMenu.vue` 复制/移到桌面菜单
  - `src/popup/stores/folder.ts` `moveItemToDesktop` / `copyShortcutToDesktop`
- 契约/记录：`docs/02-architecture-and-contracts.md` §5 / §7、`docs/01-product-spec.md` §7.3、`docs/06-popup-window.md` §3.5/§3.8、`docs/decisions.md` §19 / §22。
