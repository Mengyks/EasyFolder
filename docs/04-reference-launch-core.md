# 04 引用与启动核心（M1 Reference & Launch Core）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 方式 A 快捷方式，无应用内撤销）
> 对应模块：M1（已随阶段 1 重写；与 `core/folders.rs`、`references.rs`、`launch.rs`、`icons.rs`、`migration.rs` 实现一致）
> 依赖：[03 基础骨架与配置（M0）](./03-foundation-config.md)；契约见 [02](./02-architecture-and-contracts.md) §5–§8。
> 运行环境：仅 Windows 11 24H2+。

## 1. 目标与非目标

**目标**：把「EasyFolder = 桌面顶层真实文件夹」的数据层做完整：桌面扫描与监听、文件夹 CRUD（回收站删除）、`.easyfolder\meta.json`、方式 A 快捷方式创建/复制/去重/状态/移除、真实条目启动与打开所在位置、弹窗图标提取与缓存、旧配置迁移，供 M2（覆盖层拖放 / 锚点）、M3（弹窗）、M4（托盘 / 重命名 / 选择器）与 IPC 调用。

**非目标**：不创建任何窗口 / 托盘 / 菜单（M2–M4）；不实现桌面图标隐藏/位置回写（M2 `desktop/`）；不做 `shell:AppsFolder` 枚举（M5，1.1）；**没有应用内撤销体系**（无 `undo_action` / `dismiss_action` / `UNDO_EXPIRED` / 撤销令牌）。

## 2. 数据与不变量

以 02 第 5 节为准。核心不变量：

1. **真实文件夹是唯一状态源**：EasyFolder 身份 = 桌面顶层目录内的 `.easyfolder\meta.json.id`；内容 = 该目录顶层条目（排除 `.easyfolder`）。
2. **原文件、原快捷方式、原目标永不被移动、重命名、删除或改写**。写盘范围仅限：EasyFolder 文件夹内部（新增/复制 `.lnk` / `.url` 快捷方式、`.easyfolder\meta.json`）与 `%LOCALAPPDATA%\EasyFolder\`（`config.json`、`icons\` 缓存、`logs\`）。删除真实文件夹 / 普通条目只进回收站；删除 `.lnk` / `.url` 仅删除快捷方式文件本身。
3. 只把**桌面顶层**带有效 `.easyfolder\meta.json` 的文件夹识别为 EasyFolder（不递归；不处理 Public Desktop；移出桌面后按普通文件夹处理）。
4. 条目身份：`ItemView.id = fileName`（EasyFolder 目录内顶层文件名，大小写不敏感唯一）；显示名：`.lnk` / `.url` 去掉扩展名，文件 / 文件夹保留扩展名。
5. 每次成功修改先落盘（meta 或目录操作），再广播领域事件 / `folder:updated`；失败返回 `AppError`，不改内存注册表。
6. 状态（`ok` / `missing` / `unknown`）是运行时计算结果，不写入 meta。

## 3. 文件夹操作（`core/folders.rs`）

### 3.1 桌面扫描与注册表

- `resolve_desktop_dir()`：`SHGetKnownFolderPath(FOLDERID_Desktop)`（跟随 OneDrive 重定向）；失败回落 `%USERPROFILE%\Desktop`。fixtures / 测试使用独立 `desktop_dir`。
- `scan_folders(desktop)`：遍历顶层目录（`read_dir` 能看到隐藏目录），跳过 `.easyfolder` 与非目录；`meta::read_meta` 成功 → `FolderEntry { id, name, path, meta }`；`Missing` → 忽略；`Corrupt` → 记日志按普通文件夹处理（不覆盖不删除）；重复 id 仅保留首个并记日志；按名称小写排序。
- 内存注册表 `AppState.folder_cache`（`id -> FolderEntry`）；`rescan_folders` 替换缓存；`find_entry` 缓存命中校验 `meta.json` 存在，未命中重扫后查找；`list_folders` 返回按名称排序的快照。

### 3.2 创建 `create_folder`

- 默认名由 `config::next_default_name(desktop 顶层全部名称小写集合)` 生成：`新建文件夹`、`新建文件夹 (2)`、`新建文件夹 (3)`…（不覆盖桌面已有任何文件 / 文件夹 / 普通项）。
- 在桌面目录 `create_dir` → `meta::create_meta_dir` 写 `meta.json`（新 UUID v4、`now` 时间戳、默认 popup 400×340）；失败清理目录。若 `tilesVisible == false` 同一流程置 `true` 并发布 `SettingsChanged`。
- 更新注册表、发布 `FoldersChanged`；返回 `FolderEntry`。不自动弹出重命名框。
- `ensure_first_run_folder(mode)`：`firstRunDone` 已为真则无事发生；否则重扫桌面，若注册表为空则以同样方式创建默认文件夹（并保证 `tilesVisible=true`）；随后把 `firstRunDone=true`、`onboardingDone=true` 写入配置并发布 `SettingsChanged`；`show_onboarding = created && mode == Interactive`（`FirstRunMode::{Interactive, Autostart}`）。`firstRunDone` 置真后即使文件夹被删也不再自动重建。

### 3.3 重命名 `rename_folder`

- 入参 `raw_name` 经 `validate_new_name`：trim；空 / 超过 24 字符 / 非法 Windows 字符（`< > : " / \ | ? *`、控制字符）/ 保留设备名（`CON/PRN/AUX/NUL/COM1-9/LPT1-9`）/ 结尾空格或点 → `INVALID_NAME`；与桌面其它顶层项（任意文件 / 文件夹，排除自身路径）大小写不敏感重名 → `DUPLICATE_NAME`。
- 名称未变 → 直接返回成功。
- 实质改名用 `std::fs::rename` 改真实目录（仅大小写不同时走两步临时名 `.ef-rename-<uuid>`）；目标已存在 / 权限不足映射 `DUPLICATE_NAME` / `ACCESS_DENIED` / `IO_ERROR`；保留 `.easyfolder` 与 `meta.id`；写回 `meta.updatedAt`（失败仅记日志）。
- 更新注册表，发布 `FolderRenamed`、`FoldersChanged`、`folder:updated(reason="rename")`；返回 `RenameFolderResult`。IPC `rename_folder` 成功后关闭重命名小窗并清除高亮。

### 3.4 删除 `delete_folder`

- 取 `FolderEntry` → `recycle_path(state, path)`：
  - 测试 hook（`AppState.recycle_hook`）存在时直接调用（移入 `data/trash`，不触碰真实回收站）；
  - 否则 `SHFileOperationW(FO_DELETE, FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI)` 整目录移入回收站（在 STA 池执行，`in_sta_worker` 时内联避免自锁）；失败返回 `IO_ERROR`（文案「无法删除文件夹」）。
- 成功后从注册表移除，发布 `FolderDeleted`、`FoldersChanged`、`folder:updated(reason="delete")`；`delete_folder_with_toast`（M4）：成功无提示（无撤销 Toast），失败显示 `toast.folder_delete_failed`。
- 无应用内撤销；回收站恢复由系统负责。

### 3.5 条目排序 `reorder_items`

- 校验 `ordered_ids`：长度等于当前顶层条目数、大小写不敏感唯一、每项必须匹配当前存在的条目文件名，否则 `INVALID_ORDER`。
- 将规范化后的实际文件名顺序写入 `meta.itemOrder` 并更新 `updatedAt`；发布 `ItemsChanged`、`folder:updated(reason="reorder")`。
- `folder_detail` 按 `itemOrder` 优先排序，其后追加目录枚举顺序。

### 3.6 弹窗尺寸 `set_popup_size`

- 入参 `width/height`（DIP，由 M3 换算并去抖）必须有限；夹到 `[320, 260] × [max(workAreaW,320), max(workAreaH,260)]`；写 `meta.popup` 与 `updatedAt`；不广播 `folder:updated`。

### 3.7 桌面位置 fallback `update_desktop_fallback`

- 写 `meta.desktopFallback { monitorId?, col, row }` 与 `updatedAt`。M2 在隐藏前 / 拖动写回后按变化调用（网格单元为参考，仅用于崩溃恢复 / 取消隐藏后的位置恢复）。

### 3.8 `folder_detail`

- 读取目录顶层条目（排除 `.easyfolder`）→ 应用 `itemOrder` → 在 COM STA 上逐项 `inspect_item_path`（`.lnk` 解析 / `.url` 解析）+ `ensure_icon_cache_on_sta` → `build_item_view` 组装 `ItemView { id:fileName, kind, displayName, fileName, targetPath?, iconUrl, status }`；返回 `FolderDetail { id, name, items, popup, updatedAt }`。

## 4. 添加管线 `add_paths`（方式 A）

入口统一：IPC `add_paths` / `pick_and_add`（原生选择器）、覆盖层拖放、弹窗拖入。签名：

```rust
add_paths(state, folder_id, paths: Vec<String>, origin: ItemOrigin) -> Result<AddResult, AppError>
```

（`origin` 按契约接收，当前不写入磁盘条目。）

### 4.1 流程（`references::process_inputs_on_sta`，在 STA 池执行）

1. `find_entry(folder_id)`（不存在 → `NOT_FOUND`）；`folder_lock(folder_id)` 串行化同一文件夹的添加 / 移除。
2. 记录目录现有条目名（小写）与现有去重键集合（用同样规则对现有条目计算）。
3. 逐个输入（单项失败不影响其它项，保持输入顺序）：
   - trim 后为空或含 `\0` → `rejected(InvalidPath)`；
   - `fs::metadata` 失败：`PermissionDenied` → `AccessDenied`，其它 → `NotFound`；
   - 目录且 `meta::is_easyfolder_dir`（含 `.easyfolder\meta.json`）→ `rejected(NestedFolder)`（禁止嵌套 EasyFolder）；
   - 文件名为空 → `InvalidPath`；
   - 按去重键命中现有 / 本批已添加项 → `skippedDuplicates`（原始输入字符串）；
   - 目标文件名：
     - 输入是 `.lnk` / `.url`：**字节复制**原文件到 EasyFolder 目录（保留参数、工作目录、图标、UAC 标记等全部语义），同名冲突按 Windows 风格 `名称 (2).扩展名`；
     - 其它（普通文件、`.exe`、文件夹）：用 `IShellLinkW::SetPath(绝对路径)` + `IPersistFile::Save` 创建 `<源文件名>.lnk` 指向原始绝对路径（`normalize_windows_path` 解析 `.` / `..`）；不移动不改写原目标；冲突命名同样 `名称 (2).lnk`；
   - 复制/创建失败按错误映射 `AccessDenied` / `ShortcutCopyFailed` 写入 `rejected`；成功写入 `added`（最终文件名）并加入现有集合。
4. 有新增项时：更新 `meta.updatedAt`、刷新 `folder_detail` 取新增项的 `ItemView`、发布 `ItemsChanged` 与 `folder:updated(reason="add", updatedItemIds=新增文件名)`。
5. 返回 `AddResult { folderId, added, skippedDuplicates, rejected }`。**不创建撤销令牌**。

### 4.2 去重键（`file_dedupe_key`）

| 条目类型 | 去重键（大小写不敏感，同一文件夹内） |
|---|---|
| `.url` | `url:<URL 小写>`（解析失败退化为 `file:<文件名小写>`） |
| `.lnk` | 解析出文件系统目标：`path:<规范化路径小写>\|args:<参数小写>`；解析出非文件系统目标：`rawlink:<目标小写>\|args:<参数小写>`；无法解析 / 无目标：`file:<文件名小写>` |
| 普通文件 / 文件夹 | `path:<规范化路径小写>\|args:`（对输入计算） |

- 输入与现有条目按同一套键比较：重复的 `.lnk` 指向同一目标+参数、不同名字的快捷方式、同一 `.url`、同一文件 / 文件夹都会被跳过。
- 不同 EasyFolder 之间不去重。

### 4.3 返回与错误

- `AddResult` 字段见 02 §7.1；`AddRejection { path, code, message }`，`code ∈ {InvalidPath, NotFound, AccessDenied, ShortcutCopyFailed, NestedFolder, UnsupportedItem, Internal}`（`UnsupportedItem` 主要由拖放上游对虚拟 Shell 项使用）。
- 致命错误（文件夹不存在、COM 池不可用）才返回 `Err(AppError)`，此时不改动任何条目。

## 5. 快捷方式解析（`references.rs`）

- `scan_lnk(path)`（STA）：`CoCreateInstance(ShellLink)` → `IPersistFile::Load(STGM_READ)` → `GetPath(SLGP_RAWPATH)`、`GetPath(0)` 解析目标、`GetArguments`、`GetWorkingDirectory`。`target_path` 优先取绝对 raw，其次绝对 resolved，再退非空 raw / resolved；`resolved = target_path.is_some()`；`arguments` 空串 → `None`。只读，不修改快捷方式。
- `parse_url_target(path)`：按 UTF-16LE BOM / UTF-8 BOM / UTF-8 解码，读取 `[InternetShortcut]` 中 `URL=` 行（大小写不敏感前缀）。
- `create_lnk_file(dest, target)`（STA）：`IShellLinkW::SetPath(绝对路径)` + `IPersistFile::Save(dest, true)`；失败映射 `SHORTCUT_COPY_FAILED`。
- `normalize_lnk_cache` 与 `normalize_windows_path` 保留用于迁移 / 兼容；方式 A 对用户输入 `.lnk` / `.url` 字节复制，**不改写**副本。
- 参数 / 工作目录 / UAC 语义由 Shell 在启动副本时还原（S5 结论）。

## 6. 启动与打开所在位置（`core/launch.rs`）

### 6.1 `launch_item(folder_id, item_id)`

1. `folders::item_path` 校验并解析出 `(FolderEntry, path, kind)`（无效 / 不存在的 id → `NOT_FOUND`）。
2. 在 STA 池构造 `ShellRequest { file, verb:"open", parameters:None, directory? }`：
   - `link`：快捷方式文件必须存在；`.url` 直接以文件本身作为启动对象；`.lnk` 先 `scan_lnk`，无法解析或无目标 → `TARGET_MISSING`；若 `targetPath` 是文件系统绝对路径且不存在 → `TARGET_MISSING`；成功则以**文件夹内的 `.lnk`/`.url` 文件路径**调用 `ShellExecuteExW`
   - `file`：文件存在则直接启动（`directory = 父目录`），否则 `TARGET_MISSING`；
   - `folder`：目录存在则直接打开，否则 `TARGET_MISSING`；
   - `shellApp`：v1.0 恒为 `TARGET_MISSING`（1.1 见 08）。
3. `ShellExecuteLauncher`（`ShellExecuteExW`，`SEE_MASK_NOCLOSEPROCESS`，`lpVerb="open"`，`nShow=SW_SHOWNORMAL`，成功后关闭进程句柄）：`ERROR_CANCELLED` → `LAUNCH_CANCELLED`（UAC 取消不视为失效）；`ERROR_FILE_NOT_FOUND` / `ERROR_PATH_NOT_FOUND` → `TARGET_MISSING`；其它 → `LAUNCH_FAILED`。
4. 任一 `TARGET_MISSING` 都会发布 `ValidityChanged` 领域事件 + `folder:updated(reason="validity", updatedItemIds=[itemId])`（弹窗刷新灰化）。
5. 成功 → 通过 `state.close_popup_if_registered()` 关闭弹窗并返回 `LaunchResponse { launched: true }`；失败弹窗保持打开由前端提示。前端 600ms 防抖防重复启动。

### 6.2 `open_item_location(folder_id, item_id)`

- 目标文件 / 文件夹存在 → `explorer.exe /select,"<path>"`（文件夹同样 `/select` 在父目录选中）。
- `link`：`.lnk` 解析出文件系统目标且存在 → 选中该目标；非文件系统目标（Shell 项 / URL 等）→ 选中快捷方式文件本身（`.url` 恒选中自身）；目标缺失 → `TARGET_MISSING`；快捷方式文件不存在 → `TARGET_MISSING`。
- `file` / `folder`：不存在 → `TARGET_MISSING`。
- `shellApp`：`UNSUPPORTED_ITEM`（1.1 可另行实现）。
- 通过 Shell 启动资源管理器，不等待退出；成功返回 `{ ok: true }`。

## 7. 图标服务（`core/icons.rs`）

- 目标：为每个条目提取并缓存 128×128 PNG（`ICON_SIZE=128`），失败回退内置占位图，不阻塞 `folder_detail` 之外的操作。
- 缓存键：`icons\<sha1(path.lower |> kind |> status |> mtime_secs)[..32]>.png`（`icon_cache_rel`）；`iconUrl` 为 `data:image/png;base64,...`。
- 提取（`extract_icon_png`，STA）：`SHCreateItemFromParsingName(path)` → `IShellItemImageFactory::GetImage(SIZE{128,128}, SIIGBF_ICONONLY|SIIGBF_BIGGERSIZEOK)` → `GetObjectW` / `GetDIBits`（BGRA→RGBA）→ 必要时 Lanczos3 缩放到 128×128 → PNG 编码。失败仅记 debug 日志。
- `ensure_icon_cache_on_sta`：`Missing` 状态、`ShellApp`、目标不存在时直接跳过；缓存文件已存在则跳过；否则提取并写 `data_dir/icons/`。
- `build_item_view` 同步调用 `icon_url_for`：缓存存在返回 data URL，否则 `placeholder_url(kind, status)`（内置 `app.png` / `file.png` / `folder.png` / `missing.png` 分别对应 link|shellApp / file / folder / missing）。`folder_detail` 在 STA 上逐项先 `inspect` 再 `ensure_icon_cache_on_sta`，因此返回时图标已就绪（`in_sta_worker` 内直接执行，避免 STA 嵌套死锁）。
- 启动时清理 `icons/` 中未被当前条目缓存键引用的孤儿文件（`lib.rs` / icons）。

## 8. 失效状态（`ItemStatus`）

| 条目 | `missing` | `ok` | `unknown` |
|---|---|---|---|
| `.lnk`（link） | 文件不存在 / 无法解析 / 无 `targetPath` / `targetPath` 是文件系统路径且不存在 | 文件存在且 `targetPath` 为存在的文件系统路径 | `targetPath` 非文件系统（Shell 项 / URL / 非盘符路径） |
| `.url`（link） | 文件不存在 | — | 文件存在（URL 目标不静态校验） |
| 普通文件 / 文件夹 | 路径不存在 | 存在 | — |
| `shellApp` | — | — | 恒为 `unknown`（v1.0） |

- 计算时机：`folder_detail`、启动前校验、启动返回 `TARGET_MISSING` 后（发布 `validity` 事件）；不持久化。
- 状态只影响 UI 展示（灰化 / 角标 / 提示），不影响条目存在。

## 9. 旧配置迁移与目录监听

### 9.1 迁移（`core/migration.rs`）

- 前提：`ConfigStore::load` 已把旧 `config.json` 备份为 `config.legacy.json`（已存在不覆盖）并把 `config.json` 升级为 v2；`LoadOutcome.legacy` 含 `folders/items`（`core/legacy.rs` 只读模型：folder `{id,name,tile,popup,items,createdAt,updatedAt}`；item `{id,kind?,displayName,targetPath?,cacheFile?,originPath?,appId?,iconCache?,addedAt,origin}`）。
- 每个旧文件夹 → `create_real_folder`：名称清洗（非法字符 / 结尾空格点 / 保留名 → 默认名或 `名称 (2)` 去重，与桌面已有项冲突也加后缀）；`id` 为合法 UUID 则沿用，否则新 v4；保留 `popup`（有效时）与 `createdAt`；id 已存在于注册表则跳过并计失败。
- 每个旧条目：
  - `link`：优先从 `dataDir/links/` 旧缓存（`cacheFile` 安全拼接）复制，否则从 `originPath`；文件名取 `displayName` 清洗后的 stem + 原扩展名（`.lnk` / `.url`），冲突 `名称 (2)`；
  - `file` / `folder`：用 `IShellLinkW` 在文件夹内创建 `<displayName>.lnk` 指向 `targetPath`（通过 `state.com` STA 池；失败删除残留）；
  - `shellApp`：延后（v1.1），计失败，保留备份。
- 结果 `MigrationReport { migrated_folders, migrated_items, failed_folders, failed_items }`；有迁移文件夹时发布 `FoldersChanged`；有失败时 `mark_migration_partial()` 并显示 `toast.migration_partial`；`config.legacy.json` 永不自动删除；旧 `links/` 不自动清理。

### 9.2 桌面与文件夹监听（`folders::start_desktop_watcher`）

- 单线程：`FindFirstChangeNotificationW` 监听桌面目录与每个 EasyFolder 目录（`FILE_NAME | DIR_NAME | ATTRIBUTES | SIZE | LAST_WRITE`，不递归），`WaitForMultipleObjects(handles, false, 5000ms)`；每轮循环按当前注册表重建句柄（上限 60 个句柄）。
- 事件触发后 sleep 180ms 去抖 → `watcher_scan_once`：
  - 重扫桌面顶层注册表（含隐藏目录）；旧有新无 → `FolderDeleted` + `folder:updated(delete)`；
  - 新 id / 名称或路径变化 → `FoldersChanged` / `FolderRenamed` + `folder:updated(rename)`；
  - 对每个文件夹计算内容签名（顶层条目名小写 + 长度 + mtime 秒，排除 `.easyfolder`），变化 → `ItemsChanged` + `folder:updated(external)`。
- 自身属性变更（隐藏/恢复真实图标）不改变顶层条目签名 → 不产生事件；`meta.json` 写入也不触发内容变化。
- 关闭路径：`state.is_shutting_down()` 时退出循环。

## 10. 并发与性能

- `AppState.folder_lock(folder_id)` 串行化同一文件夹的添加 / 移除 / 排序 / 重命名等修改流程；不同文件夹可并发。
- Shell / COM 调用集中在 `StaPool`（2 个 STA worker）；`in_sta_worker()` 内直接执行，避免嵌套投递自锁；窗口消息线程不做阻塞 Shell 调用。
- 性能期望：`add_paths` 10 个文件的提交（不含图标提取）≤ 100ms 量级；`folder_detail` 50 项 < 50ms（含 STA 解析 + 图标缓存检查；图标提取在首次缺失时发生）。
- 纯函数（命名校验、路径规范化、去重键、签名）保持无状态、可单测。

## 11. 验收与测试清单（M1，v0.2；均已由 `cargo test` 覆盖）

单元 / 集成测试（临时 `data/` + `Desktop/` 目录、mock 回收站，不触碰真实桌面 / 回收站）：

- [x] 默认命名：`新建文件夹` → `新建文件夹 (2)` / `(3)`；桌面已有同名普通项时继续递增。
- [x] 扫描：只识别顶层带有效 `meta.json` 的目录；损坏 / 缺失元数据按普通文件夹（不删除）；隐藏（`HIDDEN|SYSTEM`）目录仍能被扫描识别。
- [x] 重命名：空 / 非法字符 / 保留名 / 结尾点 / 25 字符 → `INVALID_NAME`；24 字符 OK；与桌面其它顶层项重名 → `DUPLICATE_NAME`；仅大小写改名两段实现；`meta.id` 保留；缺失 id → `NOT_FOUND`。
- [x] 删除：走回收站（mock hook 校验；真实用 `SHFileOperationW` `FOF_ALLOWUNDO`）；从注册表移除；重复删除 `NOT_FOUND`；删除整个真实文件夹，无撤销。
- [x] 首次启动：无文件夹且 `!firstRunDone` 时创建默认文件夹并置 `firstRunDone/onboardingDone`；已存在文件夹不重建；`Autostart` 不展示引导。
- [x] `folder_detail`：列出真实目录条目（排除 `.easyfolder`）、`itemOrder` 生效（非法 `INVALID_ORDER`）、点击/文件夹分类正确。
- [x] `set_popup_size`：夹到 `[320,260]` × 工作区并持久化 `meta.popup`；文件夹不存在 `NOT_FOUND`。
- [x] 添加：普通文件 → `<name>.lnk` 指向目标且原文件不变；目录 → `<name>.lnk`；`.lnk` / `.url` 字节复制且参数 / 工作目录保留；重复（同目标 / 同 URL / 同文件）→ `skippedDuplicates`；EasyFolder 目录 → `NESTED_FOLDER`；冲突命名 `名称 (2)`。
- [x] 移除：`.lnk` / `.url` 删除快捷方式文件；普通文件 / 文件夹移入回收站（mock）；`removedIds` 只含实际移除项；`itemOrder` 同步清理；不删除 `.easyfolder`。
- [x] 状态：`link`（ok / missing / unknown）、`url`（文件存在 unknown / 不存在 missing）、`file` / `folder`（ok / missing）、`shellApp`（unknown）。
- [x] 启动请求：文件 / 文件夹 / `.lnk`（以快捷方式文件路径 Shell 打开）/ `.url`；缺失目标 → `TARGET_MISSING` 并触发 `validity` 事件；UAC 取消 → `LAUNCH_CANCELLED`。
- [x] 打开所在位置：目标存在选中目标；URL / 非文件系统目标选中快捷方式；目标缺失 `TARGET_MISSING`。
- [x] 图标：缓存路径由路径 + kind + status + mtime 决定且稳定；占位图 data URL；缺失项 / shellApp 使用占位图。
- [x] 迁移：旧 `links/` .lnk 复制（保留参数）、file/folder 生成 `.lnk`、shellApp 计失败并 `migration_partial`；名称冲突 `名称 (2)`、与桌面已有项冲突加后缀；`config.legacy.json` 备份保留。
- [x] 监听：`watcher_scan_once` 检测外部新增 / 改名 / 删除 / 内容变化并发布对应事件；`config.legacy` / 损坏配置恢复见 03 文档。
- [x] 并发：`folder_lock` 与 STA 池嵌套防死锁回归（`pick_and_add` 在 STA 中调用 `add_paths` / `folder_detail`）。
