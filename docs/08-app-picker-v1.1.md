# 08 应用选择器（M5，v1.1）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 方式 A 快捷方式；**本模块延后到 1.1**）
> 对应模块：M5 · 发布版本：**EasyFolder 1.1**（v1.0 不包含本模块的 UI 与枚举；`open_app_picker` / `list_picker_apps` / `add_picker_apps` / `close_app_picker` 命令已注册但返回 `not_implemented`）
> 依赖：M0 契约、M1 引用与启动核心（[04](./04-reference-launch-core.md)）、M3 弹窗、M4 窗口 helper；契约见 [02](./02-architecture-and-contracts.md) v0.2。
> 预研 S6 通过后再进入实现。

## 1. 目标与非目标

**目标**：让用户不依赖桌面快捷方式，直接从「开始菜单应用 + 商店 / UWP / MSIX 应用」的统一列表里多选添加应用到指定 EasyFolder。

**非目标**：

- 不是软件商店：不搜索 / 安装 / 更新 / 卸载应用，只列**已安装**应用。
- 不做开始菜单分组层级、固定项、最近使用、分类、拼音搜索（后续版本再议）。
- 不通过扫描 `.lnk` 文件目录 + 单独 UWP 查询来拼接两套列表；统一使用 `shell:AppsFolder`，保证与开始菜单「所有应用」同源。
- 不改变 v1.0 的 `link` / `file` / `folder` 添加与启动行为；1.1 也不升级配置 `version`（仍为 v2 settings-only），EasyFolder 内容仍是文件夹内顶层条目。

## 2. 数据模型与启动（v0.2：`shellApp` → `.lnk` 快捷方式）

定位重构后 **没有独立的 `ItemRef` 存储模型**：EasyFolder 内容就是真实目录条目。1.1 的「添加应用」在真实 EasyFolder 文件夹内创建**指向 `shell:AppsFolder\<AppId>` 的 `.lnk` 快捷方式**（方式 A 的自然延伸）：

- 文件名：`<应用显示名>.lnk`（清洗 Windows 非法字符 / 保留名 / 结尾空格点；冲突按 Windows 风格 `名称 (2).lnk`）。
- 目标：`shell:AppsFolder\<AppId>`（`IShellLinkW::SetPath` 写入绝对路径；`AppId` 为不透明字符串：打包应用用 `PackageFamilyName!AppId`（AUMID），Win32 开始菜单应用优先 `PKEY_AppUserModel_ID`，否则使用该 Shell 项的解析名）。
- 磁盘上它就是一个 `link`（`.lnk`）条目：`folder_detail` 返回 `ItemKind::Link`、`displayName` 去扩展名、`fileName = <名称>.lnk`、`targetPath = "shell:AppsFolder\\<AppId>"`、`status = Unknown`（非文件系统目标）。
- 模型中的 `ItemKind::ShellApp` 枚举仅为 API 兼容保留；v1.0/v1.1 的磁盘条目不会分类为 `shellApp`。
- 移除应用条目 = 删除该 `.lnk` 快捷方式文件（与 `remove_items` 的 `link` 规则一致），原应用不受影响。
- 去重：按 `targetPath`（`shell:AppsFolder\<AppId>` 规范化小写）+ 参数（空）比较，复用 `core/references.rs` 的 `file_dedupe_key` 规则——同一文件夹内重复添加同一应用 → `skippedDuplicates`；`alreadyAdded` 通过扫描文件夹现有 `.lnk` 的目标计算。
- 图标：对 `shell:AppsFolder\<AppId>` 的 Shell 项用 `IShellItemImageFactory` 提取 128×128 并复用 `core/icons.rs` 的 `icons\<hash>.png` 缓存与占位图回退；提取失败不影响添加。

### 2.2 启动

- 启动 = 用 `ShellExecuteExW` 打开 EasyFolder 文件夹内的该 `.lnk` 文件（与现有 `launch_item` 的 `link` 路径一致）：Shell 负责解析 `shell:AppsFolder\<AppId>` 并激活打包应用 / Win32 应用，参数与工作目录语义由系统保留。
- 错误映射与 04 §6.1 相同：`ERROR_CANCELLED` → `LAUNCH_CANCELLED`；找不到目标 / 应用已卸载 → `TARGET_MISSING`（同时发布 `validity` 事件）；其它 → `LAUNCH_FAILED`。
- 若 S6 验证发现 `shell:AppsFolder\<AppId>` 目标的 `.lnk` 对部分打包应用启动不可靠，可按 02 许可在 M1 启动路径中对非文件系统目标补充 `IApplicationActivationManager::ActivateApplication(appId, ...)` 兜底（不改变存储模型）；不要在应用内自行拼接商店应用可执行文件路径。
- 不请求管理员权限；不绕过应用安装校验。

### 2.3 状态与失效

- 非文件系统目标的 `.lnk` 静态状态为 `unknown`（见 04 §8）；启动返回 `TARGET_MISSING` 时发布 `folder:updated(reason="validity", updatedItemIds=[itemId])`，弹窗灰化并提示 `item.app_missing`（前端文案）。
- 重新安装应用后，再次双击启动成功即可恢复正常（静态状态仍为 `unknown`）；失效条目仍留在文件夹中，由用户右键移除。
- `list_picker_apps` 发现某 `alreadyAdded` 应用的 `AppId` 已不在安装列表时不再返回该行；已存在的失效快捷方式不自动删除。

### 2.4 去重与冲突

- 同一文件夹按 `shell:AppsFolder\<AppId>`（小写）去重；`alreadyAdded` 据此计算。
- 与已有 `link` 的跨类型去重：若已有 `.lnk` 的 `targetPath` 相同即视为重复；无法解析时不强求，允许并存。`AddResult.skippedDuplicates` 如实返回重复输入。

## 3. 应用枚举（`shell:AppsFolder`）

### 3.1 流程

在 STA COM 线程（`AppState::com` 池）中：

1. 获取 `shell:AppsFolder`（`FOLDERID_AppsFolder`）的 Shell 项并枚举子项。列表应与 Windows 11 开始菜单「所有应用」基本一致，同时包含 Win32 与商店 / UWP / MSIX 应用。
2. 对每个子项：
   - 跳过或递归展开文件夹分组，最终只输出可启动应用（平铺）。
   - 读取显示名（`SIGDN_NORMALDISPLAY`）、启动标识 / AUMID（`PKEY_AppUserModel_ID` / 解析名，按 2.1 规则生成 `appId`）、图标（`IShellItemImageFactory`，约 128×128 PNG，复用 `icons\` 缓存）。
   - 过滤明显不可启动的占位 / 空名项；同名应用各自保留为独立行（不去重合并）。
3. 按显示名排序（系统区域排序，如 `CompareStringEx` 或等价；后端排序保证稳定）。
4. 输出 `PickerApp[]`：`{ appId, name, iconUrl, alreadyAdded }`（类型见 02 §7.1），`alreadyAdded` 针对请求中的 `folderId` 扫描现有 `.lnk` 目标计算。
5. 图标复用 `core/icons.rs` 的缓存目录与占位机制；失败返回占位图 URL，不因单个图标失败中断枚举。

### 3.2 刷新与缓存

- 每次 `list_picker_apps` 都重新枚举安装列表（新装 / 卸载即时反映），不长期缓存应用清单；图标可缓存复用。
- 枚举失败（Shell / COM 异常）返回 `APPS_ENUM_FAILED`；选择器显示错误态与「重试」按钮。
- 性能目标：首批列表 ≤ 800ms，完整图标可随后补齐。

### 3.3 边界情况

| 情况 | 行为 |
|---|---|
| 商店应用、系统应用（设置、计算器、照片等） | 正常列出、可添加、可启动 |
| Win32 开始菜单应用（含带启动参数的快捷方式） | 正常列出；启动经 `shell:AppsFolder\<AppId>` 快捷方式由系统保留应用条目参数 |
| `AppsFolder` 内文件夹分组 | 展平或展开其中的应用；不把文件夹本身作为可添加项 |
| 应用在打开选择器后被卸载 | 确认添加时若已不存在：该项进入 `rejected`（`NOT_FOUND` / `SHORTCUT_COPY_FAILED` 等），其余项正常添加 |
| 应用名含特殊字符 / 很长 | 文件名清洗为合法 Windows 名称；显示单行省略，悬停显示全名 |
| 无网络 | 不影响：只枚举本机已安装应用 |
| 权限 | 普通用户 `asInvoker` 即可枚举与启动；不需要管理员 |

## 4. 窗口与 IPC

### 4.1 窗口 `app-picker`

| 项 | 约定 |
|---|---|
| Tauri label | `app-picker` |
| 尺寸 | 440 × 560 DIP，固定大小、不可缩放；最小可用屏幕工作区不足时夹到工作区尺寸 |
| 样式 | 无边框、圆角 12 DIP、跟随系统深浅色；`skipTaskbar`、`WS_EX_TOOLWINDOW`（不进任务栏 / Alt+Tab）；显示期间 `alwaysOnTop`，关闭即取消 |
| 归属 | 拥有者（owner）为 `popup` 窗口；在弹窗上方居中显示，夹在工作区内 |
| 生命周期 | 1.1 版本启动时预创建并隐藏（与 `popup` / `rename` / `toast` 一致；v1.0 不创建），加载完成后才允许显示；复用不销毁 |
| 焦点 | 打开时窗口激活并聚焦搜索框；弹窗留在下方保持可见、不关闭 |

### 4.2 调用链

1. 弹窗「+」→「添加应用…」或空状态按钮 → 调用 `open_app_picker({folderId})`（M3 IPC → core → M5）：
   - 校验文件夹存在；增加弹窗抑制计数（`begin_modal_suppression`）；把 picker 置于弹窗上方居中；显示并聚焦；发送 `app-picker:open { folderId }`。
2. 选择器收到 `app-picker:open`：记录 `folderId`，显示 loading，调用 `list_picker_apps({folderId})`；渲染列表 + 搜索框。
3. 用户多选、确认 → `add_picker_apps({folderId, appIds})`（顺序 = 传入 `appIds` 顺序）：
   - M5 在 STA 池中重新解析这些 `appId` 的元数据，对每个 appId 在真实文件夹内创建 `<显示名>.lnk`（目标 `shell:AppsFolder\<AppId>`；冲突 `名称 (2).lnk`；已存在同目标 `.lnk` 计入 `skippedDuplicates`；不存在的进入 `rejected`）；更新 `meta.updatedAt`，提交后广播 `folder:updated(reason="add", updatedItemIds)` 与 `ItemsChanged`（与 04 §4 添加管线一致；**无撤销**）。
   - 返回 `AddResult`（`added` 为新增项的 `ItemView`）。
   - `added.length > 0`：隐藏 picker、以 `focus_popup = true` 结束抑制并把焦点还给弹窗；弹窗重新拉取 `folder_detail`，显示内联提示「已添加 N 个应用」（无撤销按钮；`copy` 使用与 `toast.added_to_tile` 同风格文案）。被拒绝的个别项随 `rejected` 返回，可在弹窗内提示或忽略。
   - `added.length == 0` 且只因去重被跳过（`rejected` 为空）：隐藏 picker 回到弹窗，弹窗显示已在文件夹中的提示。
   - `added.length == 0` 且有 `rejected`（全部失败）：选择器保持打开，在底部显示失败信息，保留选择允许重试或取消。
4. 取消 / `Esc` / 关闭按钮 / 点击选择器外部 / 失去激活 → 前端调用 `close_app_picker()`（或后端窗口管理器直接调用同一关闭流程）：
   - 隐藏 picker、取消置顶；`end_modal_suppression()`；
   - 若当前前台是弹窗或点击发生在弹窗内 → 重新激活弹窗；若用户明确点击了其它应用窗口 → 弹窗按正常失焦规则关闭，不抢回焦点；
   - 不改变文件夹内容。
5. 弹窗被关闭 / 文件夹被删除时若 picker 仍打开：后端先关闭 picker 并结束抑制，再关闭弹窗。

### 4.3 IPC 汇总（与 02 第 7 节一致）

| 命令 / 事件 | 方向 | 说明 |
|---|---|---|
| `open_app_picker({folderId})` | popup → Rust | 打开选择器（增加抑制、显示窗口、发 `app-picker:open`） |
| `app-picker:open { folderId }` | Rust → `app-picker` | 初始化 / 重置选择器 |
| `list_picker_apps({folderId, query?})` | app-picker → Rust | 刷新并返回已安装应用；`alreadyAdded` 针对 folderId；`query` 可选（前端通常本地过滤） |
| `add_picker_apps({folderId, appIds})` | app-picker → Rust | 添加所选应用（创建 `.lnk` 到 `shell:AppsFolder\<AppId>`），返回 `AddResult`；成功后由后端关闭选择器并回到弹窗 |
| `close_app_picker()` | app-picker → Rust | 取消 / 关闭；隐藏选择器、结束抑制、处理弹窗焦点 |
| `folder:updated` | Rust → `app-picker` | 打开期间文件夹变化时刷新 `alreadyAdded`（可与本地状态合并） |

## 5. 选择器 UI

### 5.1 布局

```text
┌─ 添加应用 ────────────────────────── ✕ ┐  40 DIP 标题栏
│  [ 🔍 搜索应用                          ]  │  搜索框 36 DIP，两侧 12 DIP 边距
├──────────────────────────────────────────┤
│  [icon]  计算器                    ✓      │  行高 48 DIP，整行可点
│  [icon]  记事本                           │
│  [icon]  画图                     已添加  │  置灰、不可选
│  [icon]  Visual Studio Code               │
│  ...（滚动）                               │
├──────────────────────────────────────────┤
│  已选 2 项        [ 取消 ]  [ 添加 (2) ]   │  底部 56 DIP
└──────────────────────────────────────────┘
```

- 配色与圆角沿用 06 的 token；标题栏仅显示 `picker.title` 和关闭 `✕`（关闭 = 取消）；不显示最小化 / 最大化。
- 搜索框：自动聚焦，占位 `picker.search_placeholder`；输入即过滤（去首尾空白后大小写不敏感子串匹配；不做拼音）。有内容时右侧显示清除按钮；`Esc` 始终取消关闭选择器。
- 列表：行 48 DIP，图标 24–32 DIP，名称单行省略 + `title`；左侧 / 右侧显示复选标记。整行点击切换选中（`alreadyAdded` 行除外，不响应）。
  - `alreadyAdded` 行整体降低对比度，右侧显示 `picker.added`；不可聚焦选中。
  - 搜索无结果显示 `picker.empty`；枚举中显示骨架 / 加载态；枚举失败显示错误信息 +「重试」按钮（调用 `list_picker_apps` 重试）。
- 底部：左侧「已选 N 项」（0 时留空或提示），右侧 `取消` 与主按钮 `添加 (N)`（`picker.confirm`）；N = 0 时主按钮禁用。
- 键盘：搜索框 `↓` 进入列表；列表 `↑/↓` 移动活动行、`Space` 切换选择、`Home/End`；任意位置 `Esc` 取消；有已选项目且焦点不在切换按钮上时 `Enter` 等同确认（输入法组合期间不触发）；`Tab` 在搜索 / 列表 / 按钮间移动。
- 无障碍：搜索框 `role="searchbox"`；列表 `role="listbox"`（多选），行 `role="option"` + `aria-selected`；按钮真实可聚焦。
- 确认提交中：禁用按钮、显示加载态；失败在底部显示内置错误条，不清空选择，允许重试或取消。**没有撤销操作**。

### 5.2 前端状态

```text
src/app-picker/
  AppPickerRoot.vue          # 当前为 1.1 占位入口
  stores/picker.ts           # folderId / apps / query / selectedIds(Set) / loading / error / submitting
  components/PickerHeader.vue / PickerSearch.vue / PickerList.vue / PickerFooter.vue
```

- 选中集合只在当前文件夹已有项之外；打开 / 重新收到 `app-picker:open` 时清空上一次的搜索与选择。
- 本地过滤：`apps` 全量来自后端；`query` 变化即时计算 `filtered`；不重复请求后端（`query` 参数仅为其他调用方预留）。
- 若 `folder:updated` 到达，重新调用 `list_picker_apps` 或根据返回的 `alreadyAdded` 更新；已选中的应用若变为已添加则从选中集合移除。

## 6. 预研（S6）

- 在 Win11 24H2+ 验证 `shell:AppsFolder` 枚举结果、启动标识稳定性与排序：与开始菜单「所有应用」逐项对比；至少验证 1 个 Win32 开始菜单应用（如 VS Code / 7-Zip 等带参数的快捷方式）、1 个系统打包应用（设置 / 计算器）、1 个商店安装的 UWP/MSIX 应用。
- 验证以 `shell:AppsFolder\<AppId>` 为目标的 `.lnk`：`IShellLinkW::SetPath` + `IPersistFile::Save` 能否创建、`scan_lnk` 是否读出 `targetPath`、在资源管理器中双击能否激活 Win32 与打包应用；不可靠时按 2.2 增加 `IApplicationActivationManager` 兜底并记录结论。
- 验证无管理员权限下枚举、提取图标、创建 `.lnk`、启动；验证卸载后 `appId` 不再出现、启动失败映射 `TARGET_MISSING` 并触发 `validity` 事件。
- 验证图标提取 128px 质量与耗时；全量枚举 + 图标懒加载的首次打开耗时；验证与 `alreadyAdded` 去重（`file_dedupe_key`）。
- 验证 `app-picker` 作为拥有者窗口置顶于 `popup` 之上、不进 Alt+Tab、与原生文件选择器抑制计数不冲突。

## 7. 验收清单（M5，1.1）

- [ ] 弹窗「+」与空状态出现「添加应用…」；v1.0 构建不出现该入口且 4 个命令返回 `not_implemented`。
- [ ] 打开选择器约 440 × 560 DIP，在弹窗上方居中，弹窗保持打开；搜索框自动聚焦；Esc / 取消 / ✕ / 点击弹窗或选择器之外（仍在弹窗体系）关闭并回到弹窗；点击其它应用窗口时选择器关闭、不抢焦点，弹窗按普通失焦关闭。
- [ ] 列表包含 Win32 开始菜单应用 + 系统 / 商店打包应用，与开始菜单「所有应用」抽查一致；按名称排序；文件夹分组未作为普通项出现；搜索中英文子串过滤正确，无结果提示正确。
- [ ] 当前文件夹已有的应用显示「已添加」且不可选；切换不同文件夹打开时 `alreadyAdded` 正确。
- [ ] 多选：整行点击切换、计数更新、`添加 (N)` 启用；键盘 `↓ / ↑ / Space / Enter / Esc` 行为正确；输入法组合中的 Enter 不误提交。
- [ ] 确认添加：真实文件夹内生成 `.lnk`（目标 `shell:AppsFolder\<AppId>`，冲突 `名称 (2).lnk`），`.easyfolder` 与其它条目不变；弹窗出现新应用（图标 + 名称 + `unknown` 状态正常显示），顺序稳定，弹窗保持打开并显示「已添加 N 个应用」（无撤销）。
- [ ] 重复添加同一应用（不同文件夹 / 再次添加 / 并发调用 `add_picker_apps`）不会在同一文件夹产生重复项（`skippedDuplicates`）。
- [ ] 添加后重启应用：应用条目仍在文件夹中（即普通 `.lnk`）；双击可启动（Win32 与打包应用各验证）；启动成功后弹窗关闭；启动失败时弹窗保持并提示。
- [ ] 卸载测试应用后：双击提示「应用可能已卸载」并灰化（`validity` 事件），弹窗不关闭；重新打开选择器不再出现该应用；失效条目可右键移除（删除 `.lnk`）。
- [ ] 枚举失败（模拟 COM 异常）显示错误态与重试；单个图标失败使用占位图，不影响列表与添加。
- [ ] 选择器打开期间弹窗不因失焦关闭；正常取消 / 确认后抑制计数为 0、弹窗焦点恢复；切换到其它应用后不抢焦点；连续开关 50 次无窗口 / 内存泄漏。
- [ ] 全程无管理员权限、无网络请求；1.1 更新不需要迁移 v1.0 配置（仍为 config v2 settings-only）。

## 8. 发布与兼容说明

- 1.1 是增量版本：v1.0 的 `config.json` v2、真实文件夹模型、命令 / 事件全部保持兼容；只新增 `app-picker` 窗口、`shell:AppsFolder\<AppId>` `.lnk` 的创建与选择器入口、`appId` 对应的枚举与图标提取。
- v1.0 已保证 `ItemKind::ShellApp` 枚举、错误码与 4 个 app-picker 命令位置保留；1.1 无需改存储格式与配置版本。夹具中保留名为 `应用（1.1）` 的空 EasyFolder 作为入口占位。
- 1.0 的前端空状态 / 「+」菜单不显示「添加应用…」；1.1 打开即可。
