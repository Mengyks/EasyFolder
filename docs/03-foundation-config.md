# 03 基础骨架与配置（M0 Foundation）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 路线 B 自绘桌面图标）
> 对应模块：M0（Foundation）· 已随阶段 1（数据层/配置 v2）与阶段 2（桌面图标层）更新
> 依赖：无；**其他模块都依赖 M0 先交付**。

## 1. 目标

交付一个可编译、可运行、可测试的 Tauri 2 工程骨架，让 M1–M5 的工作区可以并行开发：

- 冻结技术栈、目录结构、共享类型与 IPC 注册框架。
- 应用配置（`config.json` v2，仅 settings）的原子写入、备份恢复、旧版 v1 迁移入口；每个 EasyFolder 的元数据（`.easyfolder\meta.json`）读写与隐藏属性。
- 单实例、日志、错误模型、公共窗口创建 helper、Mock 夹具。
- 提供与 [02 架构与接口契约](./02-architecture-and-contracts.md) 完全一致的命令 / 事件空壳（M1 等接入真实实现）。

**非目标**：不实现文件夹内容 / 快捷方式 / 启动 / 图标业务（M1），不实现桌面覆盖层（M2，见 [05](./05-desktop-tile-layer.md)），不实现弹窗与业务 UX（M3），不实现托盘菜单与对话框（M4），不实现应用枚举（M5，1.1）。

## 2. 技术栈与工程基线

| 项 | 约定 |
|---|---|
| 包管理 / 构建 | Tauri 2.x CLI；Rust stable MSVC；Node 20+；pnpm（commit lockfile） |
| 前端 | Vue 3 + TypeScript（strict）+ Vite + Pinia；`src/` 下按窗口分目录 |
| Rust | `src-tauri/`；使用 `windows` crate；Shell/COM 调用放在独立 STA 线程池（`util/com.rs`），不阻塞窗口线程 |
| 进程 | 单一 `EasyFolder.exe`，`asInvoker`；启动时不创建主窗口 |
| Tauri 窗口 | 统一由 Rust 代码用公共 helper 创建（见第 5 节）；`tauri.conf.json` 中不逐个声明窗口 |
| 权限能力 | `src-tauri/capabilities/` 中仅开放本地窗口所需权限；窗口 label 固定为 `popup`、`rename`、`toast`、`app-picker`；不使用远程 URL、shell open、HTTP 等插件权限 |

当前目录（2026-12-23，阶段 2 结束）：

```text
EasyFolder/
  docs/
  src/                              # 前端（Vue 3 + TS）
    main.ts                         # 按窗口 label / query 挂载对应入口
    shared/
      ipc.ts                        # invoke / listen 的类型化封装
      types.ts                      # 与 02 第 5/7 节一致的类型（config v2 / FolderMeta / ItemView 等）
      copy.ts                       # 文案 key → 中文（01 第 11 节）
      windowLabels.ts
      mountWindow.ts
      styles/tokens.css             # 颜色、间距、字体、圆角基线
    popup/                          # M3（stores/folder.ts + components/…）
    rename/                         # M4 RenameRoot.vue
    toast/                          # M4 ToastRoot.vue
    app-picker/                     # M5（1.1 占位）
    dev/ContractHarness.vue         # 契约冒烟
  src-tauri/
    Cargo.toml
    tauri.conf.json                 # bundle targets=["nsis"]、installMode=currentUser、WebView2 downloadBootstrapper
    capabilities/default.json
    src/
      main.rs
      lib.rs                        # Tauri builder、插件、单实例接入、启动编排、退出兜底
      core/
        mod.rs
        model.rs                    # AppConfig v2 / AppSettings / FolderMeta / FolderEntry / ItemView / AddResult / ToastPayload 等
        config.rs                   # v1/v2 解析与迁移、默认名、Windows 文件夹命名校验
        store.rs                    # ConfigStore（单写入者、原子写、备份恢复、legacy 检测）
        legacy.rs                   # v1 旧配置（folders/items）只读模型
        meta.rs                     # .easyfolder\meta.json 读取/校验/原子写、隐藏目录属性
        errors.rs                   # AppError + 错误码
        events.rs                   # DomainEvent 与广播
        folders.rs                  # 真实桌面文件夹扫描/CRUD/排序/弹窗尺寸/fallback/目录监听
        references.rs               # 方式 A 快捷方式创建/复制/去重/状态/移除
        icons.rs                    # 弹窗条目图标提取 + icons\<hash>.png 缓存
        launch.rs                   # 真实条目启动 / 打开所在位置
        migration.rs                # v1 旧配置 → 桌面真实文件夹 + 快捷方式
        validate.rs                 # 命名/路径规范化/安全拼接
        test_support.rs             # 临时 data/ + Desktop/、mock 回收站、lnk 测试夹具
      desktop/                      # M2 桌面覆盖层（阶段 2）
        mod.rs                      # DesktopService / Registry / hidden_icons 快照 / run_on_sta
        shell.rs                    # COM STA 桌面 Shell 视图集成（布局/隐藏/恢复/回写/图标提取）
        layout.rs                   # 纯几何：网格、命中矩形、空闲格选择、fallback 互转
        render.rs                   # 桌面图标级绘制（图标 + 徽标 + GDI+ 标签）
        ui.rs                       # 覆盖层线程、隐藏/恢复状态机、拖动、区域与 Z 序
        surface.rs / monitor.rs / zorder.rs / drop.rs
      windows/                      # 弹窗 / 重命名 / Toast / 原生选择器
        mod.rs                      # 预创建窗口 helper（popup/rename/toast）
        popup.rs / popup_geometry.rs # TileAnchor 带 height_dip（真实图标尺寸）
        rename.rs / toast.rs / transient_geometry.rs
        picker.rs                   # IFileOpenDialog 选择器 + 抑制计数
      shell_ui/                     # M4 托盘 / 重命名 / Toast / 选择器
      ipc/                          # Tauri command 注册与事件转发
      tray.rs / autostart.rs / copy.rs / state.rs / single_instance.rs / logging.rs
      util/                         # com.rs（STA 池 + in_sta_worker）、win.rs、paths.rs、time.rs
  tests/fixtures/                   # 图标占位资源 + 旧 lnk 夹具（见第 6 节）
```

窗口入口约定：前端只有一个 Vite 构建产物，各 Tauri 窗口加载同一个 `index.html`，通过 `WebviewWindow.label` 选择挂载 `popup` / `rename` / `toast` / `app-picker` 根组件。

## 3. 交付物清单

1. **可运行工程**：`pnpm install && pnpm tauri dev` 可启动无主窗口的托盘进程；`pnpm tauri build` 可出未签名 NSIS 安装包。
2. **共享类型**：`src/shared/types.ts`、`src/shared/ipc.ts`、`src/shared/copy.ts`，覆盖 02 v0.2 全部类型与命令 / 事件名；Rust 侧 `core/model.rs`、`core/errors.rs` 对应。
3. **配置存储 `ConfigStore`**（`config.json` v2，仅 settings）与 **文件夹元数据 `core/meta.rs`**（`.easyfolder\meta.json`，见第 4 节）。
4. **IPC 框架**：注册 02 第 7.2 节命令（`folder_detail` / `rename_folder` / `remove_items` / `reorder_items` / `add_paths` / `pick_and_add` / `launch_item` / `open_item_location` / `close_popup` / `toggle_popup_maximize` / `popup_external_drag` + 1.1 的 4 个 app-picker 命令，均返回 `not_implemented`）；已移除 `undo_action` / `dismiss_action`。事件发送 helper `emit_to_window(label, event, payload)`。
5. **DomainEvent 总线**：`tokio::sync::broadcast`（容量 256）；事件变体见 02 §9（`FoldersChanged`、`ItemsChanged`、`FolderRenamed`、`FolderDeleted`、`FolderRestored`、`TileMoved`、`IconReady`、`ValidityChanged`、`SettingsChanged`、`ToastRequested`、`PopupSwitchRequested`）。
6. **单实例**：命名互斥量 + 唤醒；第二次启动让已有实例把 `tilesVisible` 设为可见并退出。
7. **日志与错误**：滚动日志文件、panic hook、统一错误映射（`AppError { code, message, detail? }`）。
8. **公共窗口 helper**：无边框、透明、跳过任务栏、`WS_EX_TOOLWINDOW` 的 Tauri 窗口（预创建隐藏，见第 5 节）；几何计算纯函数 `popup_geometry.rs` / `transient_geometry.rs`。
9. **Mock 夹具**：真实文件夹夹具（见第 6 节）。
10. **契约测试样例**：前端 `dev/ContractHarness.vue` + Rust 单元测试（137 项），证明 IPC 注册与夹具数据可用。

## 4. 配置存储 `ConfigStore` 与元数据

### 4.1 职责

- `ConfigStore` 是 `config.json` 唯一写入者；只保存 **应用设置**（`AppConfig { version: 2, settings }`）。文件夹身份 / 内容不再存在于 `config.json`。
- 设置修改经 `ConfigStore::update_immediate` 串行提交（clone → mutate → 原子写 → 替换内存快照）；失败时不改变内存状态。
- 每个 EasyFolder 的元数据由 `core/meta.rs` 读写到 `<Desktop>\<文件夹>\.easyfolder\meta.json`（目录 `HIDDEN|SYSTEM`）；写入方为 core（`folders.rs` / `references.rs` / `migration.rs`），窗口/前端不直接写文件。

### 4.2 要求

- 所有修改串行执行（单写入者），失败时不留下半提交的内存状态；返回 `AppError`（`IO_ERROR` / `NOT_FOUND` / `INVALID_ARGUMENT` 等）。
- 原子写入：`config.tmp` → flush → sync → 备份旧的有效配置为 `config.bak.json` → 替换 `config.json`。不得原地 `truncate` 写目标文件。
- 恢复（`ConfigStore::load`）：
  - `config.json` 解析失败 → 用 `config.bak.json`（`RecoveryNotice::BackupRestored`）；
  - 两者都失败 → 旧文件移为 `config.corrupt-<timestamp>.json`，以默认配置启动（`RecoveryNotice::FallbackDefault`）；
  - `version` 高于当前支持 → 原样保留为 `config.unsupported.json`，以默认配置启动（`RecoveryNotice::UnsupportedVersion`）；
  - 旧版 `version: 1` → 先逐字节备份为 `config.legacy.json`（已存在则不覆盖），将 `config.json` 升级写入 v2（仅 settings），并把旧 `folders/items` 作为 `LegacyConfigV1` 返回给 `migration::migrate_legacy` 迁移为桌面真实文件夹 + 快捷方式；迁移失败项计数并保留备份，Toast 键 `toast.migration_partial`（`RecoveryNotice::MigrationPartial`）。
- 默认配置：

```json
{
  "version": 2,
  "settings": { "autostart": false, "tilesVisible": true, "firstRunDone": false, "onboardingDone": false }
}
```

- 路径解析：数据目录 = `%LOCALAPPDATA%\EasyFolder`（fixtures 用 `%TEMP%\EasyFolder-fixtures`）；禁止把当前工作目录当数据目录，禁止相对路径。桌面目录 = `SHGetKnownFolderPath(FOLDERID_Desktop)`（跟随 OneDrive 重定向；fixtures 用 `<fixtures>/Desktop`）。
- 序列化 UTF-8 无 BOM、2 空格缩进；时间戳 `YYYY-MM-DDTHH:MM:SSZ`。
- 已移除去抖提交（`update_debounced` / `flush()` 为兼容空操作）：弹窗尺寸直接写 `meta.json.popup`（由 M3 去抖调用 `folders::set_popup_size`）；桌面位置不再存 `config.json`（真实位置由资源管理器管理，fallback 写 `meta.json.desktopFallback`）。

### 4.3 接口（概念）

```rust
impl ConfigStore {
    pub fn load(data_dir: &Path) -> Result<LoadOutcome, AppError>; // store + recovery_notice + legacy(v1)
    pub fn snapshot(&self) -> AppConfig;
    pub fn update_immediate<R>(&self, f: impl FnOnce(&mut AppConfig) -> Result<R, AppError>) -> Result<R, AppError>;
    pub fn flush(&self) -> Result<(), AppError>; // 空操作（设置写入均为即时）
}

// core/meta.rs
pub fn read_meta(folder: &Path) -> Result<FolderMeta, MetaError>; // Missing / Corrupt(reason)
pub fn write_meta(folder: &Path, meta: &FolderMeta) -> Result<(), AppError>; // 原子写，保留未知字段
pub fn create_meta_dir(folder: &Path, meta: &FolderMeta) -> Result<(), AppError>;
pub fn ensure_meta_dir_attrs(dir: &Path) -> Result<(), AppError>; // DIRECTORY|HIDDEN|SYSTEM
```

`.easyfolder\meta.json`（`schemaVersion: 1`）：`id`（UUID v4，稳定 `folderId`）、`createdAt`、`updatedAt`、`popup{width,height}`（DIP，默认 400×340）、可选 `itemOrder: string[]`、可选 `desktopFallback{monitorId?, col, row}`；`itemOrder` 清洗非法/重复项；未知字段写回时保留；元数据缺失/损坏的文件夹按普通文件夹处理（记日志，不覆盖不删除）。

## 5. 公共窗口 helper

M0 提供（M3 / M4 / M5 使用，不各自重复配置）：

- `windows::precreate_core_windows`：启动时创建并隐藏 `popup` / `rename` / `toast`（1.0 不创建 `app-picker`）；前端加载完成后通过 `ready` 标记通知。
- 窗口为 Tauri 无边框、透明背景、标题栏隐藏、`skipTaskbar(true)`、初始 `visible(false)`、不可最小化；创建后调用 Win32 添加 `WS_EX_TOOLWINDOW` 并移除系统菜单最小化 / 最大化能力（弹窗最大化由 Rust 自行实现）。
- `alwaysOnTop` 不写死，由各窗口管理器按生命周期开关。
- 窗口 label 常量集中在 Rust `windows::labels` 与前端 `shared/windowLabels.ts`，禁止散落字符串。
- 几何纯函数：`windows/popup_geometry.rs`（`WorkArea`、`TileAnchor{x_dip,y_dip,height_dip}`、尺寸夹紧、锚点下方/上方翻转与水平夹紧、最大化/还原矩形）与 `windows/transient_geometry.rs`（重命名/Toast 定位）；`desktop::DesktopService` 提供 `monitor_work_area` / `monitor_at_point` / `primary_monitor_id` / `tile_rect`（真实桌面图标矩形，DIP，长宽 = imageSize）。

## 6. Mock 夹具（并行开发的关键）

- 启动参数 `--fixtures` 或环境变量 `EASYFOLDER_FIXTURES=1` 启用夹具模式：数据目录切到 `%TEMP%\EasyFolder-fixtures\`，桌面目录为 `<fixtures>\Desktop`；绝不触碰真实桌面、真实 Shell 视图或桌面图标属性。
- 夹具写入（`lib.rs::write_fixture_files`，每次 `--fixtures` 启动重建）：
  - `config.json` v2（`tilesVisible=true`、`firstRunDone=true`、`onboardingDone=true`）；
  - 4 个真实 EasyFolder 文件夹（含隐藏 `.easyfolder\meta.json`）：
    - `新建文件夹`（空，id `11111111-1111-4111-8111-111111111111`）
    - `开发工具`（`记事本.lnk`，id `2222…`）
    - `学习资料`（`命令提示符.lnk` + `说明.txt` + `子文件夹/`，id `3333…`）
    - `应用（1.1）`（空，id `4444…`）
  - `icons/` 复制占位图标（`app.png` / `file.png` / `folder.png` / `missing.png`）；`tests/fixtures/links/*.lnk` 作为快捷方式夹具。
- 夹具模式下桌面覆盖层使用**模拟桌面网格**（`SIM_ICON_SIZE_DIP=33`、`SIM_PITCH_X/Y_DIP=75/83`，主屏列优先首空位；拖动为本地吸附，不调用 Shell 隐藏/位置回写），用于前端与覆盖层渲染冒烟；真实 Shell 集成只能在真实桌面验收。
- `--fixtures` 时 `firstRunDone` 视为 `true`，不自动新建默认文件夹或弹首次引导。
- 测试夹具：`core/test_support.rs` 为每个单测创建独立临时 `data/` 与 `Desktop/`，并安装 mock 回收站 hook（移入 `data/trash`），不触碰真实回收站。

## 7. 启动与退出编排（`lib.rs` / `tray.rs`）

启动顺序（当前实现）：

1. 解析 flags（`--fixtures --debug --autostart`、`EASYFOLDER_FIXTURES`、`EASYFOLDER_LOG=debug`）；设置 Per-Monitor V2 DPI awareness。
2. **单实例检查**：已有实例则通知它把 `tilesVisible` 置真并发布 `SettingsChanged`，本进程退出。
3. 解析数据目录 / 桌面目录（fixtures 用隔离目录）；初始化日志（滚动文件）、panic hook、启动 banner；fixtures 写入夹具文件。
4. `ConfigStore::load`：恢复提示 + v1 legacy 检测；失败则致命提示并退出。
5. 创建 `EventBus`、`StaPool`（2 个 COM STA worker）、`AppState`（持有 `desktop_dir`、`folder_cache`、`recycle_hook` 等）。
6. 初始桌面扫描（`folders::rescan_folders`，包含上次崩溃遗留的隐藏 EasyFolder 文件夹）；若有 legacy 配置则执行 `migration::migrate_legacy` 并重扫。
7. 构建 Tauri app（命令注册；窗口关闭请求转隐藏/关闭；`--fixtures` 不写真实桌面）。`setup` 中：
   - 注册 `AppHandle`；启动单实例唤醒监听（把 `tilesVisible` 置真并发布事件）；
   - 校准 `settings.autostart`（注册表）；预创建隐藏窗口 `popup` / `rename` / `toast`；
   - 启动桌面覆盖层（`DesktopService::start`）：桌面 UI 线程首次刷新会读取真实 Shell 视图、做崩溃恢复（隐藏遗留 → 按 `desktopFallback` 恢复位置）、按 `tilesVisible`/`ShowSuperHidden` 隐藏或恢复真实图标；
   - 启动弹窗管理器 / Toast 服务 / 重命名管理器并注册右键钩子（重命名 / 回收站删除）；
   - 初始化托盘（6 项菜单 + 左键切换覆盖层）；
   - 首次启动引导（非 fixtures）：无 EasyFolder 且 `!firstRunDone` → 创建默认真实文件夹「新建文件夹」并标记标志；交互模式展示引导，`--autostart` 不展示；
   - 启动桌面 + 每个 EasyFolder 文件夹的监听（`folders::start_desktop_watcher`）；显示配置/迁移恢复提示。
8. 进入事件循环（`RunEvent::ExitRequested` 阻止无 code 的默认退出）。

退出顺序（`tray::quit_app`）：begin_shutdown 单飞 → 关闭重命名 / Toast / 取消原生选择器 / 隐藏 app-picker → 关闭弹窗 → `desktop.shutdown()`（**同步恢复全部隐藏的真实桌面图标与位置**，再投递 `WM_APP_SHUTDOWN` 隐藏覆盖层）→ `store.flush()` → 移除托盘 → `app.exit(0)`。`RunEvent::Exit` 再兜底调用 `desktop.restore_real_icons()` 并 flush，确保不留下隐藏的桌面图标。

`--autostart` 行为：隐藏启动，不显示弹窗 / 重命名框 / 提示条（致命恢复错误除外），不额外抢焦点；启动扫描与崩溃恢复照常执行。

## 8. 单实例与「再次启动」

- 命名互斥量 `Local\EasyFolder.SingleInstance`。
- 第二个实例检测到已存在：通知已有实例（命名管道/窗口消息，见 `single_instance.rs`）后退出。
- 已有实例收到唤醒：把 `tilesVisible` 置真并持久化，发布 `SettingsChanged`，通知桌面层刷新显示；不打开弹窗、不激活任何窗口。
- 与 `--autostart` 兼容：自启动隐藏后用户手动双击程序，只是把隐藏的覆盖层显示出来。

## 9. 日志与错误

- 日志目录 `%LOCALAPPDATA%\EasyFolder\logs\easyfolder.log`，单文件 2 MB，保留 3 个轮转文件。
- 默认级别 `info`；`EASYFOLDER_LOG=debug` 或 `--debug` 开启 `debug`。
- 记录：启动版本与系统、flags、单实例结果、配置恢复/迁移结果、窗口显隐原因、IPC 错误、Z 序修正决策、桌面层关键流程（布局读取失败、隐藏/恢复数量、`ShowSuperHidden=1` 降级、位置回写降级原因 auto-arrange/sort、拖动取消/MoveOutcome、崩溃恢复条目数、视图 HWND 变化）。不记录文件内容与用户输入内容；避免逐帧日志。
- `AppError` 序列化：`{ code, message, detail? }`；Tauri 命令错误统一转成该结构。禁止对用户输入路径 / COM 调用使用 `unwrap()` / `expect()`；panic hook 记录后安全处理。
- 错误码集合（02 §7.4）：`NOT_FOUND`、`INVALID_ARGUMENT`、`INVALID_NAME`、`DUPLICATE_NAME`、`UNSUPPORTED_ITEM`、`SHORTCUT_COPY_FAILED`、`ACCESS_DENIED`、`TARGET_MISSING`、`LAUNCH_FAILED`、`LAUNCH_CANCELLED`、`INVALID_ORDER`、`APPS_ENUM_FAILED`、`IO_ERROR`、`INTERNAL`（无 `UNDO_EXPIRED` 语义）。

## 10. 验收标准（M0 / 基础骨架，v0.2）

- [x] 空配置首次启动：进程常驻、无报错；`config.json` 按默认 v2（仅 settings）生成。
- [x] 第二次启动：不产生第二实例，已有实例收到唤醒并把 `tilesVisible` 置真、发布 `SettingsChanged`。
- [x] 配置：写入 → 重启读取一致；手工破坏 `config.json` 能回退 `config.bak.json`；两者都坏时生成 `config.corrupt-*.json` 且不崩溃；高版本保留为 `config.unsupported.json`；v1 备份为 `config.legacy.json` 并升级 v2。
- [x] 所有 IPC 命令名与事件名和 02 v0.2 第 7 节逐项一致（已移除 undo 命令）；`src/shared/types.ts` 与 Rust 类型字段一致。
- [x] 夹具模式可独立启动，数据不写到真实 `%LOCALAPPDATA%\EasyFolder` / 真实桌面；夹具为 4 个真实 EasyFolder 文件夹 + 隔离 Desktop。
- [x] 公共窗口 helper 创建的隐藏窗口具备无边框 / `skipTaskbar` / `WS_EX_TOOLWINDOW` 特征，前端可通过 `invoke("folder_detail")` 拿到真实目录数据。
- [x] 日志轮转与 `--debug` 生效；`AppError` JSON 结构符合 02 第 7 节。
- [x] 构建通过：`cargo test`（137 passed 基线）、`pnpm typecheck`、`pnpm build`、`pnpm tauri build`（未签名 NSIS 包）。
- [x] `docs/decisions.md` 记录实际目录、命令 / 事件注册位置、窗口 helper 用法、夹具启动方法与阶段 0/1/2 实施流水（§14–§17）。

## 11. 交接说明

- 后续对 `core/model.rs`、`src/shared/types.ts`、`ipc/commands.rs` 的修改必须按 02 第 12 节流程走。
- 1.1 的 `app-picker` 窗口 label、命令与 `shellApp` 方案见 [08](./08-app-picker-v1.1.md)（v0.2：`shellApp` 以 `shell:AppsFolder\<AppId>` 的 `.lnk` 实现）；1.0 不创建该窗口。
- 桌面层实现细节与已知限制见 [handoff-repositioning-phase2.md](./handoff-repositioning-phase2.md) 与 [decisions.md](./decisions.md) §17。
