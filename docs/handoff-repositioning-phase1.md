# EasyFolder 交接报告：定位重构（预研 + 阶段 0 + 阶段 1）

> 日期：2026-12-23 · 范围：真实文件夹 + 路线 B 自绘桌面图标定位重构 · 当前完成：**阶段 0、阶段 1** · 下一步：**阶段 2（桌面图标融合）→ 阶段 3（回归与收尾）**
> 权威需求/决策：[handoff-folder-repositioning.md](./handoff-folder-repositioning.md) · 预研记录：[spikes/S-B1-B6.md](./spikes/S-B1-B6.md) · 实施流水：[decisions.md](./decisions.md) §14–§16
> 权威契约（v0.2）：[01-product-spec.md](./01-product-spec.md)、[02-architecture-and-contracts.md](./02-architecture-and-contracts.md)、[05-desktop-tile-layer.md](./05-desktop-tile-layer.md)、[06-popup-window.md](./06-popup-window.md)、[07-tray-dialogs-toast.md](./07-tray-dialogs-toast.md)

## 1. 本次任务完成概览

| 阶段 | 状态 | 内容 |
|---|---|---|
| 预研 S-B1–S-B6 | ✅ 完成 | 真实文件夹/路线 B 可行性验证；原型 `src-tauri/examples/spike_sb.rs`；结论写入 `docs/spikes/S-B1-B6.md`、`decisions.md` §14 |
| 阶段 0 | ✅ 完成 | §11 决策按默认定稿；`01/02/05/06/07` 契约文档更新为 v0.2；补充定稿实现方式（隐藏属性方案、位置回写、错误码/无撤销等）；`decisions.md` §15 |
| 阶段 1 | ✅ 完成 | Core 真实文件夹数据层、方式 A 快捷方式、旧配置迁移、桌面监听；IPC/启动/窗口适配；弹窗/重命名/Toast 前端适配；`decisions.md` §16 |
| 阶段 2（桌面图标融合） | ⏳ 待开始 | 真实桌面网格读取、真实图标隐藏/恢复、桌面图标级渲染、拖动+网格吸附+位置回写、多显示器/DPI/Explorer 重启/降级 |
| 阶段 3（QA / 收尾） | ⏳ 待开始 | 真机验收、`pnpm tauri build`、文档同步（03/04/08/09）、发布 |
| M5 应用选择器（1.1） | ⏳ 延后 | `shellApp`，待基础定位完成后按 `docs/08` 推进 |

**验证基线（阶段 1 结束）**：
- `cd src-tauri && cargo test`：**126 passed / 0 failed**。
- `pnpm typecheck`、`pnpm build`：通过（dist 约 121 kB JS + 15 kB CSS）。
- 阶段 1 的自动化测试全部使用临时 `data/` + `Desktop/` 目录与 mock 回收站 hook，**未触碰真实桌面/回收站**；真实桌面运行冒烟留待阶段 2/3 验证。
- 环境注意：预研时短时间连续重启 Explorer 两次曾触发本机 TranslucentTB 的 30 秒保护导致其退出；后续测试禁止短时间连续重启 Explorer（>30 秒间隔），EasyFolder 运行期本身不重启 Explorer。

## 2. 阶段 0 结论摘要（实现依据）

- **布局读取（S-B1）**：`IShellWindows → IShellBrowser → IShellView → IFolderView` / `IFolderView2`；`GetItemPosition` = 图标位图左上角物理像素；`GetSpacing` = 网格步长（本机 150×166 @200%）；`GetViewModeAndIconSize` 返回图标 `imageSize`（DIP，本机 33 → 66px）；`GetCurrentFolderFlags` 判断自动排列/对齐网格；`Items(SVGIO_ALLVIEW)` + `SHCreateItemFromIDList` 取名字（不能用 `GetItem(index)` 对应枚举顺序）。
- **真实图标隐藏（S-B2）**：运行时对 EasyFolder 文件夹设置 `FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM` + `SHChangeNotify(SHCNE_UPDATEDIR, 桌面)` 或 `IShellView::Refresh()`，即使开启"显示隐藏文件"也生效（`ShowSuperHidden=0` 默认）。`IShellFolderView` / `SFVM_REMOVEOBJECT` 在当前 Windows 无效；`FWF_NOICONS` 不可用。
  - 副作用：还原属性后图标回到首个空位；恢复流程为 `SetRedraw(false)` → 还原属性 + 重过滤 → `SelectAndPositionItems(savedPos)` → `SaveViewState()` → `SetRedraw(true)`（已实测）。
  - 崩溃恢复依赖 `meta.json.desktopFallback`；`ShowSuperHidden=1` 降级为透明命中区 + 原生文件夹图标。
- **位置回写（S-B3）**：`IFolderView::SelectAndPositionItems(..., SVSI_POSITIONITEM)` 自动吸附最近网格位；`IShellView::SaveViewState()` 持久化到 `HKCU\Software\Microsoft\Windows\Shell\Bags\1\Desktop\IconLayouts`，实测跨 Explorer 重启保持；写入前必须先读取全部桌面项占用，选最近**空闲**格（否则 Explorer 会挤走原图标）；自动排列/排序时降级跳过位置写回。
- **监听/元数据（S-B4）**：`SHGetKnownFolderPath(FOLDERID_Desktop)`；桌面目录 + EasyFolder 文件夹监听；`.easyfolder\meta.json`（Hidden+System）；外部改名保留 id、外部删除同步。
- **快捷方式（S-B5）**：方式 A——`.lnk`/`.url` 字节复制，其他目标 `IShellLinkW` 生成 `.lnk`；去重、失效、嵌套拒绝；参数/工作目录/UAC 语义由 Shell 保留（S5 结论仍有效）。
- **渲染（S-B6）**：`IShellItemImageFactory::GetImage(iconPx, ICONONLY|BIGGERSIZEOK)` 按实际像素取图标（本机 66×66）；标签字体 `Microsoft YaHei UI / -12 DIP / 400`（`SPI_GETICONTITLELOGFONT`，`SystemParametersInfoForDpi` 本环境失败）；行高约 16.5 DIP、最多 2 行、图标与标签间距 4 DIP、标签最大宽度约 148px/150px 单元；标签颜色/阴影待真机截图微调。
- **§11 默认决策已按默认执行**：单击打开；文件夹删除移入回收站且无应用内撤销；元数据 `.easyfolder\meta.json`；Windows 命名规则 + UI 1–24 字符上限；默认目录顺序 + 可选 `itemOrder`；旧配置备份 `config.legacy.json` 后迁移；桌面右键「新建」/个性化暂不做；`shellApp` 延后。
- **补充定稿**：取消整个应用内撤销体系（无 `undo_action` / `dismiss_action` / `UNDO_EXPIRED` / `undoToken` / Toast 撤销按钮）；`config.json` 升为 `version: 2`；`meta.json` 字段定稿（含 `desktopFallback`）；`ItemView.id = 文件名`；`remove_items` 对 `.lnk`/`.url` 删除文件、对普通文件/文件夹移入回收站。

## 3. 阶段 1 已完成功能

### 3.1 Core 数据层（`src-tauri/src/core/**`）

| 文件 | 状态 | 说明 |
|---|---|---|
| `model.rs` | 重写 | `CONFIG_VERSION=2`；`FolderMeta` / `DesktopFallback` / `FolderEntry`；`ItemView` 增加 `fileName`/`targetPath?`；`AddRejectCode::NestedFolder`；移除 `FolderGroup/ItemRef/TilePlacement/undoToken/ToastPayload action 字段` |
| `legacy.rs` | 新增 | v1 旧配置只读模型（`folders/items`） |
| `config.rs` | 重写 | v1→v2 迁移；Windows 默认名 `新建文件夹 (2)`；Windows 文件夹命名规则（非法字符、保留名、结尾空格/点）；`is_valid_windows_folder_name` |
| `meta.rs` | 新增 | `.easyfolder\meta.json` 读取/校验/原子写、未知字段保留、`.easyfolder` 隐藏+系统属性 |
| `store.rs` | 重写 | `config.json` v2 仅 settings；v1 自动备份 `config.legacy.json` 并升级；`RecoveryNotice::MigrationPartial`；移除 debounce/links 缓存逻辑 |
| `folders.rs` | 重写 | 桌面路径解析、顶层扫描与内存注册表、创建/改名/回收站删除、`folder_detail`、`reorder_items`、`set_popup_size`、`update_desktop_fallback`、桌面监听（桌面 + 每个 EasyFolder 文件夹） |
| `references.rs` | 重写 | 方式 A 快捷方式创建/复制/去重/冲突命名/嵌套拒绝/移除；保留 `scan_lnk` / `parse_url_target` / `normalize_lnk_cache`；状态评估（`ok`/`missing`/`unknown`） |
| `launch.rs` | 重写 | 通过真实文件夹内条目启动（Shell 打开 `.lnk`/`.url` 保留语义）；缺失目标 `TARGET_MISSING`；`open_item_location` 解析真实目标；保留 `ShellLauncher` 供测试 |
| `icons.rs` | 简化 | `IShellItemImageFactory` 128px 提取 + `icons\<hash>.png` 缓存（路径+kind+status+mtime）；占位图回退；`folder_detail` 在 STA 上同步补齐缓存 |
| `migration.rs` | 新增 | 旧文件夹/引用迁移为桌面真实文件夹 + `.easyfolder\meta.json` + 快捷方式；`shellApp` 失败延后；失败计数与 `toast.migration_partial`；备份永不删除 |
| `validate.rs` | 更新 | `validate_new_name` 使用 Windows 命名规则 + 24 字符上限 + 重名检测 |
| `undo.rs` | 删除 | 应用内撤销体系整体移除 |
| `test_support.rs` | 重写 | 临时 `data/` + `Desktop/`；mock 回收站 hook（不触碰真实回收站） |
| `util/com.rs` | 更新 | 新增 `in_sta_worker()`；避免 `pick_and_add` 在 STA worker 内嵌套 `add_paths` / `folder_detail` 投递同一池自锁（含回归测试） |

### 3.2 IPC / 启动 / 窗口

- `ipc/commands.rs`：移除 `undo_action` / `dismiss_action`；`remove_items` 返回 `{ removedIds }`；`rename_folder` 成功后关闭重命名窗口；其余命令签名对齐 02 v0.2。
- `state.rs`：移除 `UndoService` 与 `DesktopHooks`；新增 `desktop_dir`、`folder_cache`、`recycle_hook`（可替换，测试用）、watcher/migration 标志；保留窗口/托盘/页面就绪/单飞等状态。
- `lib.rs`：解析真实桌面目录（fixtures 使用独立 `<fixtures>/Desktop`）；启动扫描桌面（含隐藏遗留；阶段 2 接入崩溃恢复）；旧配置迁移；启动桌面监听；首次启动默认文件夹；`--fixtures` 生成 v2 配置 + 4 个真实 fixture EasyFolder 文件夹（含快捷方式/普通文件/子文件夹）；命令注册移除 undo。
- `copy.rs`：同步新文案（`已添加 N 项`、`toast.nested_folder`、`toast.folder_delete_failed`、`toast.migration_partial` 等）。
- `windows/popup.rs`：从 `folders::find_entry` 取 `meta.popup`；文件夹删除事件关闭弹窗；resize 持久化写入元数据。
- `windows/rename.rs`：从 `folders::folder_entry` 取名称；锚点来自 Desktop 层 `tile_rect`（阶段 2 前可能无锚点→居中）。
- `windows/toast.rs`：保留单例/计时/不抢焦点/替换；移除撤销令牌与 `on_undo_result`；`delete_folder_with_toast` 改为回收站删除（成功无提示，失败 `toast.folder_delete_failed`）；恢复提示支持 `MigrationPartial`。
- `windows/picker.rs`：校验改用 `folder_entry/find_entry`；确认后调用 `references::add_paths` 创建快捷方式。
- `desktop/mod.rs` + `desktop/ui.rs`：**阶段 1 临时间接层**——覆盖层从 `folders::list_folders` 取真实文件夹身份/名称，按主屏旧固定网格（96×116）临时排布并保留旧磁贴渲染/点击/右键/拖放/Toast；移除九宫格预览与 `tile.x/y` 配置依赖。**真实图标隐藏/网格读取/桌面图标级绘制/拖动位置回写尚未实现（阶段 2）**；`DesktopService::restore_real_icons()` 目前为空占位。

### 3.3 前端（`src/**`）

- `shared/types.ts`：对齐 02 v0.2（`FolderMeta`、`AppConfig v2`、`ItemView.fileName/targetPath`、`NESTED_FOLDER`、无 undoToken/action 字段、`FolderUpdatedReason` 用 `external` 替代 `restore`）。
- `shared/ipc.ts`：移除 undo 命令与类型。
- `shared/copy.ts`：新增 `rename.error.invalid_name`、`toast.nested_folder`、`toast.folder_delete_failed`、`toast.migration_partial`；更新 `popup.empty.hint`、`toast.added_to_tile`、`onboarding.line1`；移除撤销类 key。
- `popup/stores/folder.ts`：移除撤销/关闭旧 token；`removeItems` 仅提示；`handleAddResult` 映射 `NESTED_FOLDER`；`showToast` 仅 tone/duration。
- `popup/components/InlineToast.vue`、`toast/ToastRoot.vue`：移除撤销按钮与旧撤销调用。
- `rename/RenameRoot.vue`：新增非法字符（`< > : " / \ | ? *`）、保留设备名（`CON/PRN/AUX/NUL/COM1-9/LPT1-9`）、结尾点校验；`rename.error.invalid_name`；后端 `INVALID_NAME`/`DUPLICATE_NAME` 分别映射。

## 4. 项目整体架构（当前状态）

```text
┌──────────────────────────────── 单一进程 EasyFolder.exe (Tauri 2 / Rust / asInvoker) ────────────────────────────┐
│                                                                                                                 │
│  原生桌面覆盖层（Rust/Win32，每显示器一个）        Tauri / WebView2 窗口                                         │
│  ├─ 分层窗口 (UpdateLayeredWindow)                  ├─ popup        弹窗（复用、可缩放、失焦关闭）              │
│  ├─ 命中测试 / 右键菜单 / OLE 拖放接收              ├─ rename       重命名小窗                                    │
│  ├─ 当前为阶段 1 临时磁贴适配（真实图标/网格待阶段 2）├─ toast        桌面提示条（无撤销按钮）                   │
│  └─ Z 序管理（事件驱动、按需修正，永不置顶）          └─ app-picker   1.1 应用选择器（未实现）                    │
│            │ 读快照 / 回调                                  │ IPC invoke / event                                │
│            ▼                                               ▼                                                    │
│  ┌──────────────────────────── core（Rust，唯一状态源）───────────────────────────────────────────────────┐    │
│  │ AppState：settings、EasyFolder 注册表缓存(folder_cache)、folder_locks、recycle_hook、窗口/托盘句柄      │    │
│  │ ConfigStore：config.json v2（settings）原子写/备份/恢复、config.legacy.json 检测                         │    │
│  │ folders：桌面扫描/监听、create/rename/recycle delete、folder_detail、reorder、popup size、fallback       │    │
│  │ references：方式 A 快捷方式（lnk/url 复制、IShellLinkW 创建、去重、状态评估、移除）                      │    │
│  │ launch：ShellExecuteExW 启动真实快捷方式/文件/文件夹；open_item_location                                  │    │
│  │ icons：IShellItemImageFactory 图标提取 + icons\<hash>.png 缓存                                           │    │
│  │ migration：旧 v1 folders/items → 桌面真实文件夹 + 快捷方式                                               │    │
│  │ EventBus（DomainEvent）+ Windows 窗口/托盘/选择器管理                                                     │    │
│  └─────────────────────────────────────────────────────────────────────────────────────────────────────────┘    │
│            │                                                                                                     │
│            ▼                                                                                                     │
│  用户桌面（真实文件夹）                                   %LOCALAPPDATA%\EasyFolder\                              │
│   <Desktop>\<EasyFolder>\                                 config.json (v2) · config.bak.json                    │
│     .easyfolder\meta.json (Hidden+System)                  config.legacy.json（迁移备份）                       │
│     *.lnk / *.url / 普通文件 / 文件夹                       icons\ · logs\                                       │
└─────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

**分层与职责**：
- **Core / Data（Rust）**：唯一状态源与所有文件系统/元数据写入；负责桌面扫描、目录监听、文件夹 CRUD（回收站删除）、快捷方式、启动、图标缓存、旧数据迁移、配置存储。
- **Desktop / Native（Rust/Win32）**：覆盖层窗口、Z 序、拖放、命中、绘制；阶段 2 将接入 Shell 桌面视图（`IFolderView2`）布局读取、真实图标隐藏/恢复、拖动/网格吸附/位置回写。
- **Windows / Tauri（Rust + Vue）**：`popup` / `rename` / `toast` 预创建隐藏单例；`app-picker` 1.1 预留。
- **前端（Vue 3 + TS + Pinia）**：弹窗、重命名框、Toast；不直接读写文件系统，全部通过 `src/shared/ipc.ts` 的类型化 IPC 访问。
- **COM / Shell 约定**：Shell 调用集中在 `util/com.rs` 的 STA 池（2 workers）；`in_sta_worker()` 防止嵌套投递死锁；窗口/消息线程不做阻塞 Shell 调用。
- **事件**：`DomainEvent`（进程内广播）→ Desktop 刷新 / Toast；Tauri 事件 `popup:open` / `popup:state` / `folder:updated` / `rename:open` / `toast:open` / `toast:close` 驱动前端刷新。

### 4.1 数据契约速查

- **`config.json`（version 2）**：仅 `settings`：`autostart`、`tilesVisible`、`firstRunDone`、`onboardingDone`。
- **`.easyfolder\meta.json`（schemaVersion 1）**：`id`（UUID v4，稳定 `folderId`）、`createdAt`、`updatedAt`、`popup{width,height}`（DIP）、可选 `itemOrder: string[]`（条目文件名顺序）、可选 `desktopFallback{monitorId?, col, row}`（崩溃/取消隐藏后恢复桌面图标位置）；未知字段写回时保留；`.easyfolder` 目录为 `Hidden+System`。
- **真实文件夹内容**：顶层 `.lnk`/`.url`（`kind=link`，显示名去扩展名）、普通文件（`file`，含 `.exe`）、文件夹（`folder`）；排除 `.easyfolder`；`ItemView.id = 文件名`（唯一、大小写不敏感）。
- **添加规则（方式 A）**：`.lnk`/`.url` 字节复制；其他目标 `IShellLinkW` 创建 `.lnk` 指向原绝对路径；不移动/不复制原文件；冲突命名 `名称 (2)`；去重按目标+参数/URL/路径；嵌套 EasyFolder 拒绝 `NESTED_FOLDER`。
- **移除规则**：`.lnk`/`.url` 删除快捷方式文件；普通文件/文件夹移入回收站；原目标不受影响。
- **IPC 命令**：`folder_detail`、`rename_folder`、`remove_items`、`reorder_items`、`add_paths`、`pick_and_add`、`launch_item`、`open_item_location`、`close_popup`、`toggle_popup_maximize`、`popup_external_drag` + 1.1 的 4 个 app-picker 命令；已删除 `undo_action` / `dismiss_action`。
- **事件**：`popup:open`、`popup:state`、`folder:updated`（reason：`add`/`remove`/`reorder`/`rename`/`icon`/`validity`/`delete`/`external`）、`rename:open`、`toast:open`、`toast:close`。
- **错误码**：`NOT_FOUND`、`INVALID_ARGUMENT`、`INVALID_NAME`、`DUPLICATE_NAME`、`UNSUPPORTED_ITEM`、`SHORTCUT_COPY_FAILED`、`ACCESS_DENIED`、`TARGET_MISSING`、`LAUNCH_FAILED`、`LAUNCH_CANCELLED`、`INVALID_ORDER`、`APPS_ENUM_FAILED`、`IO_ERROR`、`INTERNAL`；无 `UNDO_EXPIRED`。

## 5. 关键实现注意事项（后续维护者）

1. **桌面扫描只认桌面顶层且元数据有效**：`.easyfolder\meta.json` 缺失/损坏按普通文件夹处理（记日志，不覆盖不删除）；不扫描 Public Desktop；移出桌面的 EasyFolder 变普通文件夹。
2. **文件写入边界**：仅写 EasyFolder 文件夹内部与 `%LOCALAPPDATA%\EasyFolder\`；文件夹/普通条目删除只进回收站；永不修改/移动/删除原目标。
3. **旧配置迁移**：`ConfigStore::load` 检测 v1 即备份为 `config.legacy.json` 并把 `config.json` 升 v2；迁移失败保留备份；迁移后旧 `links/` 未自动删除（可后续清理）。
4. **桌面/fixture 隔离**：测试与 `--fixtures` 使用独立桌面目录（`temp/Desktop`、`<fixtures>/Desktop`）；fixture 模式不会触碰真实桌面；生产使用 `SHGetKnownFolderPath(FOLDERID_Desktop)`。
5. **生命周期**：`tilesVisible` 目前控制旧覆盖层显示；阶段 2 必须把"隐藏"联动为清除 EasyFolder 文件夹的临时 `HIDDEN|SYSTEM` 属性并恢复真实图标位置（`02` §4.5 / `05` §8）。
6. **阶段 2 接入点**：`DesktopService` 需要新增真实布局读取（Shell 视图）、真实图标隐藏/恢复（原始属性保存/还原）、`tile_rect` 改为覆盖图标真实矩形、拖动位置回写（先选最近空闲格）、自动排列/排序与 `ShowSuperHidden=1` 降级、Explorer 重启重新获取视图/隐藏状态恢复；退出（`tray::quit_app`）需在隐藏覆盖层前调用恢复流程，启动扫描需处理崩溃遗留隐藏属性。
7. **`desktop/ui.rs` 当前临时间接层**：磁贴渲染仍用旧 96×116 预览组件（预览为空占位），位置为固定网格临时分配；阶段 2 替换为桌面图标级绘制与真实位置，不要基于此继续扩展磁贴样式。
8. **文档同步**：`01/02/05/06/07` 已是 v0.2 权威版本；`03-foundation-config.md`、`04-reference-launch-core.md`、`08-app-picker-v1.1.md`、`09-qa-release.md` 仍含旧模型描述，阶段 2/3 收尾时同步（尤其 09 验收清单需按交接 §10 更新）。
9. **测试注意**：`temp_state` 使用临时目录和 mock 回收站（移入 `data/trash`）；不要用真实桌面/回收站做单元测试；避免短时间连续重启 Explorer（TranslucentTB 保护）；阶段 1 未做真实 Tauri GUI 冒烟。

## 6. 未来规划（下一步交接）

### 阶段 2：桌面图标融合（Desktop / Native）— 阻塞验收前必须完成

按 [05-desktop-tile-layer.md](./05-desktop-tile-layer.md) 与 [02 §4.5](./02-architecture-and-contracts.md)：

1. **桌面 Shell 视图集成**（`desktop/` 新模块，STA 池）：
   - `IShellWindows → IShellBrowser → IShellView → IFolderView/IFolderView2`；
   - 读取 `GetViewModeAndIconSize` / `GetSpacing` / `GetCurrentFolderFlags` / `GetSortColumnCount/Columns` / 全部项 `GetItemPosition`（`Items(SVGIO_ALLVIEW)` + `SHCreateItemFromIDList`）；
   - 将真实桌面坐标映射到覆盖层（`monitorId` + DIP），提供 `tile_rect(folderId)` = EasyFolder 覆盖图标矩形。
2. **真实图标隐藏/恢复**：
   - 运行期对 EasyFolder 目录设置 `HIDDEN|SYSTEM` + `IShellView::Refresh()` / `SHChangeNotify(SHCNE_UPDATEDIR, FLUSH)`；
   - 隐藏/显示/退出时原样恢复属性位并回写保存位置（`SetRedraw(false)` + `SelectAndPositionItems` + `SaveViewState()` + `SetRedraw(true)`）；
   - 启动扫描含隐藏目录并执行崩溃恢复（`meta.desktopFallback`）；监听时忽略自身属性事件。
3. **桌面图标级绘制**：
   - 用 `IShellItemImageFactory` 按 `imageSize × scale` 提取 66px（本机 33 DIP@200%）文件夹图标 + EasyFolder 徽标；
   - 标签使用 `SPI_GETICONTITLELOGFONT`（Microsoft YaHei UI / -12 DIP / 400）+ GDI+ 渲染：行高约 16.5 DIP、最多 2 行、与图标间距 4 DIP、宽度匹配网格单元；真实颜色/阴影真机截图微调；
   - 替换 `desktop/render.rs` 的磁贴预览绘制，去掉九宫格/圆角大底座；窗口/命中/背景透明保持 S2/S3 约定。
4. **拖动 + 网格吸附 + 位置回写**：
   - 复用 M2 拖动状态机（≥5 DIP 进入拖动、Esc/失去捕获取消、拖动开始关闭弹窗）；
   - 松手计算最近空闲网格位（读全部桌面项占用）、按目标显示器工作区夹紧，支持跨显示器；
   - `SelectAndPositionItems(..., SVSI_POSITIONITEM)` + `SaveViewState()`；失败/自动排列/排序时降级并重读真实位置；渲染先更新状态再重绘避免旧位置残影。
5. **显隐/生命周期集成**：
   - `tilesVisible=false`：隐藏覆盖层 + 清除所有 EasyFolder 隐藏属性 + 重过滤 + 恢复真实位置；
   - `tilesVisible=true`：读位置 → 隐藏真实图标 → 显示覆盖层；
   - 退出恢复（`tray::quit_app` 中在隐藏覆盖层前执行）与 `--autostart` 启动恢复；
   - `ShowSuperHidden=1` 降级透明命中区；资源管理器重启/视图句柄变化重新获取；DPI/图标大小/分辨率/任务栏变化重建；`Win+D` / 动态壁纸 Z 序按 S2/S3 保持。
6. **集成回归**：托盘新建/显示隐藏、退出恢复、崩溃恢复、重命名/弹窗锚点、外部拖放添加快捷方式全部走真实桌面路径。

### 阶段 3：QA / 收尾

- 按 `handoff-folder-repositioning.md` §10 验收清单与（更新后的）`docs/09` 做真机测试：未启动普通文件夹可用、启动覆盖图标同位置同尺寸、拖动吸附/持久化、退出恢复、崩溃恢复、外部改名/删除同步、弹窗可缩放/点击外关闭/嵌套拒绝、快捷方式添加/移除/启动、多显示器/DPI、动态壁纸/TranslucentTB 共存。
- `cargo test`、`pnpm typecheck`、`pnpm build`、`pnpm tauri build`；NSIS 构建与冒烟。
- 同步 `docs/03`、`04`、`08`、`09` 等文档；更新 `decisions.md` 与 README。

### 后续（不阻塞基础定位）

- 桌面空白右键「新建简易文件夹」Shell 扩展、个性化设置（图标/颜色/主题）；
- v1.1 应用选择器：`shellApp` → `shell:AppsFolder\<AppId>` 快捷方式（`docs/08`），应用选择器窗口与多选；
- 可选优化：图标提取改异步队列、快捷方式 `.lnk` 相对路径归一化、旧 `links/` 清理、排序拖拽/更多命名规则体验打磨。

## 7. 快速上手

```powershell
# Rust 单测（126 passed 基线）
cd src-tauri
cargo test

# 前端类型检查 / 构建（在仓库根目录执行）
pnpm typecheck
pnpm build

# 预研原型（只读布局读取；其余命令会操作测试文件夹/桌面，慎用）
cd src-tauri
cargo run --example spike_sb -- read

# 夹具模式运行（使用隔离 fixture 数据目录与 fixture 桌面，不触碰真实桌面）
cd src-tauri
$env:EASYFOLDER_FIXTURES = "1"
pnpm tauri dev -- --fixtures --debug
# 或独立构建后：
# $env:EASYFOLDER_FIXTURES = "1"; src-tauri/target/release/easyfolder.exe --fixtures --debug
```

## 8. 关键文件索引

- **需求/决策**：`docs/handoff-folder-repositioning.md`、`docs/spikes/S-B1-B6.md`、`docs/decisions.md` §14–§16
- **契约**：`docs/01-product-spec.md`、`docs/02-architecture-and-contracts.md`、`docs/05-desktop-tile-layer.md`、`docs/06-popup-window.md`、`docs/07-tray-dialogs-toast.md`
- **Core**：`src-tauri/src/core/{model,config,legacy,meta,store,folders,references,launch,icons,migration,validate,events,errors,test_support}.rs`
- **应用状态/启动/窗口**：`src-tauri/src/{state,lib,ipc/commands,ipc/mod,util/com,tray,copy,autostart}.rs`
- **桌面层**：`src-tauri/src/desktop/{mod,ui,render,layout,drop,monitor,surface,zorder}.rs`（阶段 1 临时磁贴适配；阶段 2 接入真实 Shell 视图/隐藏恢复/位置回写）
- **窗口管理**：`src-tauri/src/windows/{popup,popup_geometry,rename,toast,transient_geometry,picker,mod}.rs`
- **前端**：`src/shared/{types,ipc,copy,windowLabels}.ts`、`src/popup/**`、`src/rename/RenameRoot.vue`、`src/toast/ToastRoot.vue`、`src/app-picker/AppPickerRoot.vue`（1.1 占位）
- **预研原型**：`src-tauri/examples/spike_sb.rs`、`src-tauri/examples/spike_s5.rs`；`src-tauri/Cargo.toml` 已开启预研/实现所需 Windows features（`Win32_System_Variant`、`Win32_System_IO`、`Win32_System_Diagnostics_Debug`、`Win32_UI_Controls`）
