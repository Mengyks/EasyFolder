# M0 实施记录与决策（docs/decisions.md）

> 日期：2026-12-23 · 对应模块：M0 Foundation · 规范来源：[03-foundation-config.md](./03-foundation-config.md) / [02-architecture-and-contracts.md](./02-architecture-and-contracts.md)
> 本文记录 M0 实际落地的目录、命令 / 事件位置、窗口 helper 用法、夹具启动方法与和文档的差异，供 M1–M5 工作区对接。

## 1. 实际目录结构

```text
EasyFolder/
  package.json / pnpm-lock.yaml / pnpm-workspace.yaml / tsconfig.json / vite.config.ts / index.html
  scripts/gen-assets.mjs                     # 生成应用图标与占位 PNG（无外部依赖）
  src/                                       # 前端（Vue 3 + TS + Vite + Pinia）
    main.ts                                  # 调用 mountWindow() 按窗口 label 挂载根组件
    env.d.ts
    shared/
      types.ts                               # 02 §5/§7 全部前端类型
      ipc.ts                                 # IPC 类型化封装 + 事件监听 + COMMANDS/EVENTS 常量
      copy.ts                                # 01 §11 全部文案 key（copy(key, params)）
      windowLabels.ts                        # 窗口 label 常量（与 Rust windows::labels 一致）
      mountWindow.ts                         # M0 约定：同一 Vite 产物按 label/query 挂载
      styles/tokens.css                      # 06 §3.1 颜色 token + 尺寸/圆角/字体基线
    popup/PopupRoot.vue                      # M3 占位（含 folder_detail 契约自检按钮）
    rename/RenameRoot.vue                    # M4 占位
    toast/ToastRoot.vue                      # M4 占位
    app-picker/AppPickerRoot.vue             # M5（1.1）占位
    dev/ContractHarness.vue                  # 纯浏览器打开时的契约测试台
  src-tauri/
    Cargo.toml / build.rs / tauri.conf.json
    capabilities/default.json                # 仅本地窗口权限（core:default + window 拖动/缩放/显隐/置顶）
    icons/                                   # 32x32 / 128x128 / 128x128@2x / icon.ico / icon.png
    src/
      main.rs
      lib.rs                                 # 启动编排、generate_handler! 命令清单、托盘空壳、退出 flush
      logging.rs                             # 滚动日志（2MB × 3 轮转）+ panic hook
      single_instance.rs                     # 命名互斥量 + 隐藏宿主窗口 + 唤醒消息
      state.rs                               # AppState（store / events / com / 标志）
      core/
        mod.rs
        model.rs                             # 配置与 IPC 模型（serde camelCase）
        config.rs                            # parse / migrate / sanitize / 默认名 / 序列化
        store.rs                             # ConfigStore：原子写 / 备份恢复 / 去抖 / 串行
        errors.rs                            # AppError + 全部错误码
        events.rs                            # DomainEvent + tokio broadcast EventBus
      windows/mod.rs                         # 窗口 label 常量 + create_tool_window helper
      ipc/mod.rs
      ipc/commands.rs                        # 02 §7.2 全部 17 个命令（folder_detail 最小实现，其余占位）
      util/
        mod.rs / time.rs / paths.rs / com.rs # UTC 时间、数据目录解析、COM STA 线程池(2)
  tests/fixtures/
    config.json                              # 4 个夹具文件夹（见 §4）
    icons/{app,file,folder,missing}.png      # 128×128 占位 PNG
    links/*.lnk                              # 夹具快捷方式缓存（占位字节）
```

## 2. 命令与事件注册位置

- **命令清单**：`src-tauri/src/lib.rs` 的 `tauri::generate_handler![...]`，共 17 个，与 02 §7.2 逐项一致：
  `folder_detail`、`rename_folder`、`remove_items`、`reorder_items`、`add_paths`、`pick_and_add`、`launch_item`、`open_item_location`、`close_popup`、`toggle_popup_maximize`、`undo_action`、`dismiss_action`、`popup_external_drag`、`open_app_picker`、`list_picker_apps`、`add_picker_apps`、`close_app_picker`。
  实现体全部在 `src-tauri/src/ipc/commands.rs`；M1–M5 只需替换对应函数体，命令名 / 参数名（snake_case 对应前端 camelCase）不要改。
- **事件常量**：`src/shared/ipc.ts` 的 `EVENTS`（`popup:open`、`popup:state`、`folder:updated`、`rename:open`、`toast:open`、`toast:close`、`app-picker:open`）与对应的 `onXxx()` 监听封装。
- **事件发送 helper**：`windows::emit_to_window(app, label, event, payload)`（封装 `app.emit_to`，失败写 debug 日志）。
- **Rust 内部领域事件**：`core/events.rs` 的 `DomainEvent`（`FoldersChanged` / `ItemsChanged` / `FolderRenamed` / `FolderDeleted` / `FolderRestored` / `TileMoved` / `IconReady` / `ValidityChanged` / `SettingsChanged` / `ToastRequested` / `PopupSwitchRequested`），通过 `EventBus::subscribe()` 订阅，`publish()` 广播（capacity 256）。
- **错误码**：`core/errors.rs` 的 `codes` 常量覆盖 02 §7.4 全部 15 个 code；`AppError` 序列化为 `{ code, message, detail? }`。

### M0 各命令状态

| 命令 | M0 状态 | 归属 |
|---|---|---|
| `folder_detail` | **最小只读实现**：读 ConfigStore、按 04 §8 简化规则评估 `ok/missing/unknown`、图标返回 PNG data URL（缓存缺失回退占位图） | M1 替换为完整 ReferenceService / IconService |
| 其余 1.0 命令 | 已注册，返回 `AppError { code: "INTERNAL", message: "... is not implemented yet (reserved for Mx)" }` | M1 / M3 / M4 |
| 4 个 1.1 命令 | 已注册，返回 `INTERNAL`（`reserved for M5 (v1.1)`） | M5 |

`folder_detail` 的 M0 图标 URL 使用 `data:image/png;base64,...`（可直接放进 `<img src>`），不依赖 asset 协议；M1 若改用缓存协议只需保持返回字符串可直接用于 `<img src>`。

## 3. 公共窗口 helper 用法（`src-tauri/src/windows/mod.rs`）

- 常量：`labels::{POPUP, RENAME, TOAST, APP_PICKER, ALL, PRECREATED, is_tool_window}`；尺寸常量 `POPUP_DEFAULT_SIZE` / `RENAME_SIZE` / `TOAST_SIZE` / `TOAST_ONBOARDING_SIZE` / `APP_PICKER_SIZE`。前端对应 `src/shared/windowLabels.ts`。
- `create_tool_window(app, label, "index.html", ToolWindowOptions { inner_size, resizable })`：
  - Tauri 属性：`decorations:false`、`transparent:true`、`shadow:false`、`skipTaskbar:true`、`visible:false`、`minimizable:false`、`maximizable:false`、`always_on_top:false`、`focused:false`。
  - 创建后 Win32 修正：`WS_EX_TOOLWINDOW`（不进任务栏 / Alt+Tab），去掉 `WS_EX_APPWINDOW`；去掉 `WS_MINIMIZEBOX`、`WS_MAXIMIZEBOX`、`WS_SYSMENU`；`SetWindowPos(SWP_FRAMECHANGED | NOMOVE | NOSIZE | NOZORDER | NOACTIVATE)`。
  - **不设置** `WS_EX_NOACTIVATE`（弹窗 / 小窗需要可激活；`WS_EX_NOACTIVATE` 仅用于 M2 原生磁贴）。
- `precreate_core_windows(app)`：启动时预创建并隐藏 `popup`（400×340，可缩放）、`rename`（340×160，不可缩放）、`toast`（360×56，不可缩放）。**`app-picker` 在 1.0 不创建**（1.1 由 M5 调用 helper 创建）。
- 生命周期钩子现状：`lib.rs` 的 `.on_window_event` 把四个工具窗口的 `CloseRequested` 转为 `prevent_close() + hide()`（M0 保证隐藏不销毁）；M3 / M4 需接管以实现各自的关闭状态机（尤其是 `close_popup` 的隐藏 + 取消置顶）。`RunEvent::ExitRequested` 在 `code == None` 时 `prevent_exit()`，仅托盘「退出」的 `app.exit(0)` 可以结束进程；`RunEvent::Exit` 与托盘退出路径都会调用 `ConfigStore::flush()`。
- 公共窗口创建后不会自动显示；显示前请等待前端加载完成（M3 / M4 自行约定 ready 信号）。

## 4. 夹具与启动方法

- 启用方式：命令行 `--fixtures` 或环境变量 `EASYFOLDER_FIXTURES=1`。
- 数据目录：`%TEMP%\EasyFolder-fixtures\`，**绝不触碰真实 `%LOCALAPPDATA%\EasyFolder`**。每次夹具启动都会用编译进二进制的 `tests/fixtures/` 内容覆盖写入 `config.json`、`icons/`、`links/`，保证夹具状态确定（`firstRunDone/onboardingDone = true`，不触发首次引导）。
- 开发命令（PowerShell）：
  ```powershell
  $env:EASYFOLDER_FIXTURES = "1"; pnpm tauri dev          # 或：pnpm tauri dev -- --fixtures --debug
  ```
  构建后的可执行文件：`easyfolder.exe --fixtures --debug`。
- 调试日志：`--debug` 或 `EASYFOLDER_LOG=debug`；日志在 `<dataDir>\logs\easyfolder.log`（2 MB × 3 轮转，debug 构建同时输出到 stderr）。
- 夹具文件夹 ID（`src/dev/ContractHarness.vue` 与 `PopupRoot.vue` 自检使用）：

| folderId | 名称 | 内容 |
|---|---|---|
| `11111111-1111-4111-8111-111111111111` | 新建文件夹 | 空文件夹（400×340） |
| `22222222-2222-4222-8222-222222222222` | 开发工具 | 1 项 `link`（记事本，缓存副本与目标均存在 → `ok`） |
| `33333333-3333-4333-8333-333333333333` | 学习资料 | 6 项混合（link/file/folder）：2 个 missing、1 个 `iconCache: null`、1 个超长 displayName |
| `44444444-4444-4444-8444-444444444444` | 应用（1.1） | 1 项 `shellApp`（计算器）保真回归 |

- 占位图标：`tests/fixtures/icons/{app,file,folder,missing}.png`（由 `node scripts/gen-assets.mjs` 生成），同时被 Rust `include_bytes!` 用作后端占位图。

## 5. ConfigStore 实现要点（`core/store.rs` + `core/config.rs`）

- 数据目录创建 `links/`、`icons/`、`logs/`；首次无 `config.json` 时写入默认配置（02 / 03 默认值，`tilesVisible: true`）。
- 原子写：`serialize → config.tmp（write + flush + sync_all）→ 旧 config.json 合法才复制为 config.bak.json → fs::rename 覆盖 config.json`；重命名失败清理 tmp。
- 加载顺序：
  1. `config.json` 合法（容忍 UTF-8 BOM；`version` 缺失按 1；`version > 1` → `UnsupportedVersion`）。
  2. 损坏 → 尝试 `config.bak.json`；成功则用备份内容重写 `config.json`，`recovery_notice = BackupRestored`。
  3. 都失败 → 把 `config.json` 重命名为 `config.corrupt-<UTC时间戳>.json`（重名自动加 `-2`），写默认配置，`recovery_notice = FallbackDefault`；不静默覆盖损坏文件。
  4. **版本过高（>1）**：先把原文件复制保留为 `config.unsupported.json`（保留原内容、不被后续写入覆盖），再写默认 `config.json`，`recovery_notice = UnsupportedVersion`，提示文案 key 使用 `toast.config_recovered`。
- 加载时 `sanitize_loaded`：非法 / 重复（大小写不敏感）文件夹名回退默认名序列（`新建文件夹` / `新建文件夹 N`，取最小可用序号）；popup 尺寸非正 / 非有限回退默认 400×340；缺失时间戳补当前 UTC。
- `update_immediate(f)`：持有互斥锁，clone → `f(&mut working)` → 写盘 → 成功后替换 live 快照并清空待提交去抖标记；`f` 或写盘失败时内存快照保持不变。
- `update_debounced(key, debounce, f)`：仅允许 `DebounceKey::PopupSize(id)` / `DebounceKey::TilePos(id)`；立即更新 live 快照并登记该 key 的最晚写入时间（同 key 新调用顺延截止时间）；后台 flusher 线程（`ef-config-flusher`）在到期后写盘；写失败按 500ms 重试并记日志。**写盘写的是整个 live 快照**：某个 key 到期时可能把其它尚未到期的待写变更一并落盘（不会丢失，只是提前）；`flush()` 立即落盘全部待写变更（退出时调用）。
- `snapshot()` 返回 live 快照深拷贝（包含未落盘的去抖变更）；`folder(id)` 便捷查询。
- `migrate(Value) -> Result<AppConfig, ConfigError>` 入口已备好，v1 无升级步骤，未来版本在此链式升级。

## 6. 单实例、日志、COM 与托盘（M0 空壳）

- **单实例**：`CreateMutexW("Local\\EasyFolder.SingleInstance")`，`GetLastError() == ERROR_ALREADY_EXISTS` 判定为第二实例；第二实例 `RegisterWindowMessageW("EasyFolder.ShowTiles")` + `FindWindowW("EasyFolder.SingleInstanceHost")` + `PostMessageW`（最多重试 20×50ms）后 `exit(0)`。
- 主实例监听线程 `ef-single-instance` 创建隐藏顶层宿主窗口（类 `EasyFolder.SingleInstanceHost`）并泵消息；收到唤醒后通过 `ConfigStore::update_immediate` 置 `tilesVisible = true` 并广播 `DomainEvent::SettingsChanged`（M2 接入后据此显示磁贴）；不打开任何窗口。
- **日志**：`log` crate + 自研 `RollingLogger`；`logs/easyfolder.log` 单文件 2 MB，保留 `.1/.2/.3` 三个轮转；记录启动 banner（版本 / 数据目录 / 标志）、窗口预创建、单实例唤醒、配置恢复、退出 flush。
- **panic hook**：记录 panic 位置与信息到日志并 flush 后调用默认 hook；致命启动错误（配置目录不可读 / Tauri 构建失败）通过 `MessageBoxW` 提示后退出。
- **COM STA 线程池**：`util::com::StaPool`，2 个命名线程（`ef-sta-0/1`）各自 `CoInitializeEx(COINIT_APARTMENTTHREADED)`，提供 `spawn(job)` 与 `execute(f) -> Option<R>`；M1 / M5 的 Shell 调用必须经此池。
- **托盘空壳**：图标使用应用默认图标（`icons/icon.ico` 内嵌），tooltip `EasyFolder`，仅一个右键菜单项「退出」（`show_menu_on_left_click(false)`，左键暂不处理）；退出时 `begin_shutdown()` → `flush()` → `app.exit(0)`。**M4 替换整套托盘菜单与左键切换行为**。
- **未接入的启动编排步骤**（M0 仅留钩子并写日志）：`ensure_first_run_folder`（M1）、onboarding / 恢复提示 Toast（M4）、磁贴层初始化（M2）、弹窗 / 重命名 / Toast 窗口服务（M3 / M4）。`AppState::recovery_notice` 已保存恢复提示枚举供 M4 读取（`copy_key()` 给出对应文案 key）。

## 7. 与文档的差异 / 需要后续模块注意的点

1. **`--autostart`**：M0 只解析标志并在日志 / `AppState` 中记录，暂无任何窗口 / Toast 可显示；M3 / M4 接入时需保证自启动不显示弹窗 / 重命名 / 普通 Toast。
2. **`app-picker` 权限**：capabilities 已包含 `app-picker` 窗口 label，但 1.0 运行时不创建该窗口。
3. **窗口 `CloseRequested`**：M0 统一拦截并隐藏工具窗口；M3 / M4 接入时需替换为各自状态机（如 popup 走 `close_popup()` 取消置顶；toast 取消计时器等）。
4. **`folder_detail` 简化实现**：状态评估仅做存在性检查（无运行时失效集合、无 shell:AppsFolder 校验、无图标提取）；`iconUrl` 为 data URL；M1 应替换并保留一个契约测试覆盖（可直接改写 `ipc::commands::tests::folder_detail_serves_fixture_folders`）。
5. **`TrayIconBuilder` 菜单 ID**：空壳使用 `"quit"`；M4 重写时菜单项 ID 自定，但文案沿用 01 §11 key。
6. **数据目录**：`util/paths.rs` 通过 `LOCALAPPDATA` 环境变量解析（缺失回退 `USERPROFILE\AppData\Local`，再回退 `%TEMP%`），从不使用当前工作目录；夹具模式固定 `%TEMP%\EasyFolder-fixtures`。
7. **数据写入去抖**：如上所述，整份 snapshot 落盘，某个 key 到期可能提前持久化其它 key 的待写值；`flush()` 保证全部落盘。
8. **`config.unsupported.json`**：版本过高时保留的是原 `config.json` 内容副本，原 `config.json` 被默认配置替换（避免每次启动重复拒绝且保证可写）。
9. **构建配置**：NSIS 使用 `currentUser` 安装模式（不要求管理员）；WebView2 采用 `downloadBootstrapper` 策略；未配置代码签名。
10. **pnpm**：`pnpm-workspace.yaml` 已通过 `pnpm approve-builds esbuild` 记录 `allowBuilds: { esbuild: true }`；`pnpm install` 干净通过（pnpm 12.30.1）。若使用较旧 pnpm，可在 `.npmrc` / `onlyBuiltDependencies` 中允许 esbuild 构建脚本。
11. **依赖版本（实测）**：tauri 2.13.1、windows crate 0.62.x（与 Tauri 保持一致，直接使用其 `HWND`）、Vue 3.5.x、Vite 6.4.x、TypeScript 5.7.x、vue-tsc 2.2.x、Pinia 3.0.x。
12. **placeholder 图标**：`scripts/gen-assets.mjs` 生成简易图标，非最终视觉稿；M6 发布前替换为正式设计资源（保持文件名 / 尺寸不变即可）。

## 8. 验证命令与 M0 验收对照

```powershell
pnpm install
pnpm typecheck                # vue-tsc --noEmit
pnpm build                    # vue-tsc + vite build
cd src-tauri
cargo test                    # 41 个单元测试（模型/配置/存储/事件/错误/日志/COM/IPC 契约）
cargo check / cargo build
cd ..
pnpm tauri build              # NSIS 未签名安装包（见下方实测结果）
```

M0 验收对照（03 §10）：

- [x] 空配置首次启动：`config.json` 按默认配置生成（实测：无配置启动后生成 `version:1` + 默认 settings）。
- [x] 第二次启动不产生第二实例：第二次进程 ~80ms 退出，主实例日志记录 `second instance wake-up received`，`tilesVisible` 从 `false` 持久化为 `true`（实测）。
- [x] 配置恢复：手工破坏 `config.json` 回退 `config.bak.json` 重写有效配置；两者都坏时生成 `config.corrupt-*.json` 并写默认配置（实测 + 单元测试）。
- [x] IPC 命令名 / 事件名与 02 §7 一致；`tests/fixtures/config.json` 在 Rust 侧反序列化 → 序列化 → 再反序列化一致（单元测试 `fixture_roundtrip_preserves_all_contract_fields`）；前端 `types.ts` 字段与之对应并通过 `vue-tsc`。
- [x] 夹具模式独立启动：数据只写入 `%TEMP%\EasyFolder-fixtures`，真实 `%LOCALAPPDATA%\EasyFolder` 不被触碰。
- [x] 公共窗口 helper：实测 3 个隐藏 Tauri 窗口均带 `WS_EX_TOOLWINDOW`、无 `WS_EX_APPWINDOW`、无最小化 / 最大化 / 系统菜单样式；`popup` 窗口内自检按钮 / 浏览器契约台调用 `folder_detail` 的链路已就绪（Rust 侧 `folder_detail_impl` 有夹具测试）。
- [x] 日志轮转与 `--debug` 生效；`AppError` JSON 结构符合 02 §7（单元测试）。
- [x] 构建通过：`cargo test`（41 passed）、`pnpm typecheck`、`pnpm build`、`pnpm tauri build`。
- [x] 交付本文件 `docs/decisions.md`。

### 构建实测补充

- `cargo test`：41 passed / 0 failed（含 ConfigStore 并发 / 损坏恢复 / 备份回退 / 去抖 / 迁移、模型与错误码序列化、事件总线、日志轮转、COM 池、fixture 双向反序列化、`folder_detail` 夹具数据）。
- `pnpm typecheck`：通过（vue-tsc --noEmit）。
- `pnpm build`：通过（dist 产物约 77.7 kB JS + 4.1 kB CSS）。
- `pnpm tauri build`：通过；产物 `EasyFolder_0.1.0_x64-setup.exe`（约 2.06 MiB，NSIS currentUser，未签名）。产物位于 `src-tauri/target/release/bundle/nsis/`（若设置了 `CARGO_TARGET_DIR` 则在对应 target 目录下）。
- 运行时冒烟（debug 与 release 二进制）：`--fixtures` 启动、托盘创建、3 个隐藏窗口预创建、`WS_EX_TOOLWINDOW` 样式、第二次启动唤醒并持久化 `tilesVisible=true`、损坏配置回退备份 / 双损坏生成 `config.corrupt-*.json`、release 二进制从其它工作目录独立启动均通过；测试产生的临时目录与进程已清理。

---

## 9. M1 实施记录（2026-12-23）

> 对应模块：M1 Reference & Launch Core（docs/04-reference-launch-core.md）· S5 预研见 [docs/spikes/S5.md](./spikes/S5.md)

### 9.1 实际落地文件

- `src-tauri/src/core/validate.rs`：文件夹名校验（trim、1–24 字符、控制字符 / U+2028/U+2029、大小写不敏感重名）、Windows 全路径规范化（`GetFullPathNameW`，去 `\?\` 前缀）、路径比较键 / 相对路径键、`safe_join`。
- `src-tauri/src/core/folders.rs`：`create_folder`、`rename_folder`、`delete_folder`、`reorder_items`、`move_tile`、`set_popup_size`（去抖 200ms + 按工作区夹紧）、`ensure_first_run_folder(mode)`、`folder_detail`。
- `src-tauri/src/core/references.rs`：添加入口统一管线 `add_paths`（分类 → 去重 → 复制 `.lnk`/`.url` 到 `links/` → 创建设置/引用；失败逐项进 `rejected`，不中断其它项）、`remove_items`、`evaluate_status`、`scan_lnk` / `inspect_lnk` / `normalize_lnk_cache` / `parse_url_target`、`cleanup_orphan_links`。
- `src-tauri/src/core/icons.rs`：`IconService`（2 个专用 STA 工作线程 + 同 item 去重）、`extract_icon_png`（`IShellItemImageFactory` 128px → PNG）、SHA1 缓存键（前 20 位 hex，`icons\<hash>.png`）、后台提交 `iconCache` + `folder:updated(icon)` + `IconReady`、`cleanup_orphan_icons`。
- `src-tauri/src/core/launch.rs`：`ShellLauncher` 抽象 + `ShellExecuteLauncher`（`ShellExecuteExW` + `SEE_MASK_NOCLOSEPROCESS`）、`launch_item_with` / `open_item_location_with` 测试替身接口、`launch_item_command` / `open_item_location_command`、错误映射（`ERROR_CANCELLED → LAUNCH_CANCELLED`，`FILE/PATH_NOT_FOUND → TARGET_MISSING`，其它 → `LAUNCH_FAILED`）。
- `src-tauri/src/core/undo.rs`：`UndoService`（内存令牌、单次使用、默认 TTL 5s、后台 `ef-undo-expiry` 线程自动过期 + 清理孤儿缓存）、`undo_action` / `dismiss_action`、`cleanup_orphans`（同时清理 `links/` 与 `icons/`，保护未到期令牌）。
- `src-tauri/src/core/test_support.rs`（仅测试）：临时 AppState、真实 `.lnk` 创建（`IShellLinkW` + `IPersistFile`）。
- `src-tauri/src/state.rs` 扩展：`undo` / `icons` 服务、按文件夹串行锁 `folder_lock`、运行时 `invalid_app_items` 集合、`DesktopHooks`（M2 接入点）、`popup_close_hook`（M3 接入点）、`emit_event` / `emit_folder_updated`。
- `src-tauri/src/lib.rs`：启动时调用 `undo.cleanup_now()`（启动孤儿清理）；setup 中注册 `app_handle` 并调用 `ensure_first_run_folder`（非夹具模式；`--autostart` 用 `Autostart` 模式）；onboarding 提示条仍待 M4。

### 9.2 IPC 命令状态（M1 后）

| 命令 | 状态 |
|---|---|
| `folder_detail` | 已接 M1（重新评估状态、图标缓存 / 占位 data URL） |
| `rename_folder`、`remove_items`、`reorder_items`、`add_paths`、`launch_item`、`open_item_location`、`undo_action`、`dismiss_action` | 已接 M1 真实实现（`add_paths` / `launch_item` / `open_item_location` / `undo_action` 为 async，经 `spawn_blocking`；Shell 调用在 COM STA 线程池执行） |
| `close_popup`、`toggle_popup_maximize`、`popup_external_drag` | 仍为占位（M3） |
| `pick_and_add` | 仍为占位（M4 + M1） |
| `open_app_picker`、`list_picker_apps`、`add_picker_apps`、`close_app_picker` | 仍为占位（M5，1.1） |

M1 内部接口（不经过 IPC，供 M2 / M3 / M4 直接调用 Rust 服务）：`folders::create_folder`、`folders::delete_folder`（返回 `DeleteFolderOutcome { undo_token, folder }`，M4 用于 Toast 撤销）、`folders::move_tile`、`folders::set_popup_size`、`folders::ensure_first_run_folder`、`references::add_paths`（磁贴拖放由 M2 直接调用同一函数）、`launch::launch_item_command` 等。

### 9.3 关键行为与决策

1. **事件**：core 仍广播 `DomainEvent`；同时 `AppState::emit_folder_updated` 向 `popup` 与 `app-picker` 发送前端事件 `folder:updated`（`add` / `remove` / `reorder` / `rename` / `icon` / `validity` / `delete` / `restore`）。`app_handle` 未注册时（单元测试）只广播 DomainEvent。
2. **启动成功关闭弹窗**：`launch_item_command` 成功后调用 `state.close_popup_if_registered()`；M3 通过 `AppState::set_popup_close_hook` 注册 `close_popup`。当前未注册时仅返回 `{ launched: true }`，文档记录为 M3 接入点。
3. **shellApp（1.0）**：`launch_item` 对 `shellApp` 返回 `TARGET_MISSING` 并把该 item 记入运行时失效集合（`folder_detail` 变为 `missing`）；`open_item_location` 返回 `UNSUPPORTED_ITEM`（docs/04 §6.2）。M5（1.1）替换为真实激活实现。
4. **`.lnk` 相对路径**：`scan_lnk` 只读扫描原快捷方式（`SLGP_RAWPATH` 优先、`GetPath(0)` 回退），复制后 `normalize_lnk_cache` 在缓存副本上按**原快捷方式所在目录**解析相对工作目录、写入绝对目标并 `Save`；原文件绝不改写。预研中修正了“按缓存所在目录解析相对工作目录”的错误。
5. **去重**（04 §4.5）：`file` / `folder` 按规范化绝对路径（大小写不敏感）；`link` 按解析目标 + 参数（参数区分大小写），无法解析按源快捷方式完整路径；跨类型：link 的文件系统目标与 file/folder 路径互判重复；不同文件夹之间不去重。`.lnk` 先只读解析原文件判重，重复项**不复制**缓存。
6. **撤销**：令牌仅内存、单次使用、默认 TTL 5s（`UndoService::set_ttl` 供测试缩短）；后台线程到期自动移除并清理孤儿 `links/` + `icons/`；`dismiss_action` 幂等。保护集合包含 `RemoveItems` 的条目快照与 `DeleteFolder` 的完整快照（`cacheFile` 与 `iconCache`）；`AddItems` 令牌不保护缓存（撤销添加只会删除项，不会恢复入口），因此删除文件夹后旧 `AddItems` 令牌不会阻止缓存清理。
7. **孤儿清理**：启动时（`lib.rs` 调用 `state.undo.cleanup_now()`）与令牌过期/忽略/撤销后清理；只删除未被当前配置或任何未到期令牌引用的 `links/` 文件与 `icons/` PNG。
8. **图标**：添加提交后立即返回（`iconCache: null`，`ItemView.iconUrl` 为类型占位图 data URL），后台 2 个 STA 线程提取 ~128px PNG、写 `icons/<hash>.png` 并提交；提取失败保持 `null`（UI 灰化占位）；项目在提取期间被移除/变更时丢弃结果并清理；同一 item 的并发请求合并。`folder_detail` 的 `iconUrl` 仍统一返回 data URL（缓存 PNG 或内置占位图）。
9. **默认落点**：M2 未注册 `DesktopHooks` 时 `create_folder` / `ensure_first_run_folder` 使用回退 `monitorId = "primary"`、`(64, 64)`；M2 注册后调用其 `primary_monitor_id()` / `suggest_tile_slot()`。
10. **首次启动**：`lib.rs` 在非夹具模式调用 `ensure_first_run_folder(Interactive|Autostart)`；interactive 创建默认文件夹并返回 `show_onboarding=true`（当前仅写日志，M4 接入 Toast）；`--autostart` 创建文件夹并置 `firstRunDone/onboardingDone`，不显示引导。夹具模式跳过（夹具配置已 `firstRunDone=true`）。
11. **参数校验 / 错误码**：重命名保持“名称未改变不写盘、不更新 `updatedAt`”；`reorder_items` 校验集合完全一致（缺 id / 多 id / 重复 id → `INVALID_ORDER`）；`set_popup_size` 按 `[320, max(工作区宽,320)] × [260, max(工作区高,260)]` 夹紧；`add_paths` 对不存在文件夹返回 `NOT_FOUND` 并清理已创建缓存。
12. **已知限制 / 未自动化验证**：真实 UAC 取消与无权限路径 `ACCESS_DENIED` 的真机交互测试未纳入自动用例（映射逻辑有单元测试，`ShellExecuteExW` 错误映射见 `launch::tests::shell_error_mapping`）；MSI 广告快捷方式与虚拟目标抽样留给 M6；`pick_and_add`（M4）与弹窗关闭（M3）接通后需做端到端回归。

### 9.4 M1 测试与验证

- 测试文件：`validate.rs` / `folders.rs` / `references.rs` / `undo.rs` / `icons.rs` / `launch.rs` 内单元测试（含真实 `.lnk` 创建/解析/去重/删除原文件后解析、并发 `add_paths`、撤销/过期/忽略清理、图标提取与异步提交、Shell 请求参数替身、错误映射）。
- S5 真机预研：`cargo run --example spike_s5` 全部通过（见 [docs/spikes/S5.md](./spikes/S5.md)）。
- 最终回归命令：`cd src-tauri && cargo test`（76 passed / 0 failed，连续多次运行稳定）、`pnpm typecheck`、`pnpm tauri build`（产物 `EasyFolder_0.1.0_x64-setup.exe` 约 2.20 MiB）。
- 运行时冒烟（release 二进制）：真实模式首次启动生成默认文件夹「新建文件夹」（`tile.monitorId="primary"`、`(64,64)`，`firstRunDone/onboardingDone=true`，日志记录 `first-run default folder created` 与 onboarding 待 M4）；夹具模式启动无 ERROR/panic，夹具引用的 `links/` 缓存保留，孤儿图标按预期清理；启动时孤儿 `links/orphan.lnk` 被清理。

---

## 10. M2 实施记录（2026-12-23）

> 对应模块：M2 Desktop Tile Layer（docs/05-desktop-tile-layer.md）· S2/S3 预研见 [docs/spikes/S2-S3.md](./spikes/S2-S3.md)

### 10.1 实际落地文件

- `src-tauri/src/desktop/monitor.rs`：`ensure_dpi_awareness`（Per-Monitor V2）、`enumerate_monitors`（`EnumDisplayMonitors` + `GetMonitorInfoW` 用 `MONITORINFOEXW` 取设备名 + `GetDpiForMonitor`）、`MonitorInfo`（monitor_id / 工作区物理与 DIP / 全屏物理矩形 / 主屏标记 / HMONITOR）、`monitor_by_id` / `monitor_at_point` / `primary_monitor`。
- `src-tauri/src/desktop/layout.rs`：纯几何——8 DIP 吸附夹紧、中心偏右的空位搜索 `suggest_slot`（8 DIP 网格 + 8 DIP 边距 + 不重叠）、缺失显示器磁贴临时排到主屏（不改配置）、物理磁贴矩形舍入、屏幕点到工作区 DIP 换算。
- `src-tauri/src/desktop/render.rs`：预乘 BGRA 画布（圆角矩形/圆/描边解析抗锯齿 + RGBA 合成）、图标缓存（解码 + 缩放缓存）、GDI+ 文本（两行居中省略，换行结果缓存）、预览布局（0/1/2–4/≥5）、主题配色（`SystemUsesLightTheme`）、`TileDraw` 状态（hover / pressed / drop_target / rename_highlight / highlight 脉冲）。
- `src-tauri/src/desktop/surface.rs`：每覆盖层 32bpp 预乘 DIB 表面（`CreateDIBSection` + 内存 DC）与 `UpdateLayeredWindow(ULW_ALPHA)` 呈现。
- `src-tauri/src/desktop/zorder.rs`：只读桌面宿主识别（`Progman` / `WorkerW` 含 `SHELLDLL_DefView`）、`is_overlay_group_above_host`、`place_overlay_above_host`（插入到宿主紧邻上方窗口之后）、WinEvent 前台/最小化 hook（out-of-context，回调仅 PostMessage）。
- `src-tauri/src/desktop/drop.rs`：`#[implement(IDropTarget)]`（`TileDropTarget`）+ `CF_HDROP` 路径提取（`DragQueryFileW` + `ReleaseStgMedium`）。
- `src-tauri/src/desktop/ui.rs`：桌面 STA 线程（`OleInitialize` + 自己的消息循环 + 线程内 UI 状态）、控制器窗口（去抖定时器 / 动画定时器 / 重试定时器）、每显示器覆盖窗口（`WS_POPUP` + `WS_EX_LAYERED|TOOLWINDOW|NOACTIVATE`，`SetWindowRgn` 磁贴区域）、绘制、命中、悬停/按下/拖动（5 DIP 阈值、跨屏按需创建覆盖层、Esc 取消、松手夹紧吸附）、右键原生菜单、OLE 拖放高亮/落点结果 Toast 事件、`folder:updated` 相关刷新。
- `src-tauri/src/desktop/mod.rs`：`DesktopService` 公开句柄与 `Registry`（显示器、主屏、显示磁贴 Rect、重命名高亮集合、脉冲请求）、事件桥接线程（`EventBus` → `WM_APP_REFRESH`）、`DesktopHooks` 实现（`primary_monitor_id`、`suggest_tile_slot`）。
- `src-tauri/src/state.rs` 扩展：`PopupCoordinator` trait（M3 注册）、`FolderActionHook`（M4 注册重命名/删除请求）、`desktop_service` 存放 M2 句柄供 M3/M4 取 `tile_rect` / `monitor_work_area` / `set_tile_highlight` / `pulse_tile`。
- `src-tauri/src/lib.rs`：启动前调用 `ensure_dpi_awareness`；setup 中先启动 M2（在 `ensure_first_run_folder` 之前，使默认文件夹拿到真实 monitorId 与空位），首启成功创建默认文件夹后调用 `desktop_service.pulse_tile(folder_id)`；`--fixtures` 模式下同样启动 M2 显示夹具磁贴。

### 10.2 对外接口（供 M3 / M4）

- `AppState::desktop_service() -> Option<&Arc<DesktopService>>`（lib.rs setup 中注册）。
- `DesktopService::monitor_work_area(monitor_id) -> Option<MonitorWorkArea>`、`monitor_at_point(physical_x, physical_y) -> Option<String>`、`primary_monitor_id()`、`tile_rect(folder_id) -> Option<Rect>`（当前显示位置，含缺失显示器临时回退与夹紧后的坐标；DIP 相对工作区）。
- `DesktopService::set_tile_highlight(folder_id, on)`（重命名高亮，M4 调用）、`pulse_tile(folder_id)`（0.6 秒脉冲）、`request_refresh()`。
- M3 实现 `PopupCoordinator { visible_folder(), open_popup(folder_id), close_popup() }` 并通过 `AppState::set_popup_coordinator` 或 `DesktopService::set_popup_coordinator` 注册：磁贴单击按“隐藏→打开；同文件夹→关闭；其它文件夹→切换”派发；开始拖动时若弹窗可见先 `close_popup()`。
- M4 通过 `AppState::set_rename_request_hook` / `set_delete_request_hook` 注册磁贴右键动作；未注册时重命名仅记 debug 日志，删除回退为直接调用 M1 `folders::delete_folder`（无 Toast/撤销 UI，令牌 5 秒后走既有清理）。
- 磁贴拖入结果：M2 调用 `references::add_paths(origin = desktop-drop)` 后以 `DomainEvent::ToastRequested { payload, anchor }` 发布桌面 Toast 请求（文案按 01 §11 基线：`已添加 N 项 · 撤销` / `这些项目已在文件夹中` / `暂不支持添加这个系统项目` / `快捷方式添加失败` / `无法访问该项目`）；M4 的 Toast 服务接入后负责真正显示，弹窗打开时 M2 不触发 Toast（只有磁贴接收拖放才会走到这里）。

### 10.3 关键行为与决策

1. **每显示器一个覆盖窗口**：仅当显示器有可见磁贴（或拖动中的磁贴悬停其）时创建/显示；无磁贴或 `tilesVisible=false` 时隐藏；“没有磁贴时命中区域为空”通过隐藏+重算区域实现；显示器断开时 `RevokeDragDrop` + `DestroyWindow` 移除覆盖层。
2. **窗口区域**：`SetWindowRgn` = 当前磁贴物理矩形（`tile_pixel_rect` 舍入，与命中测试一致）并集；拖动跨屏时目标覆盖层的区域临时包含浮起磁贴矩形以便绘制可见；松手后立即重建。
3. **Z 序**：只调整自己的覆盖层；插入锚点为桌面宿主紧邻上方的窗口（见 S2 实测的 `SetWindowPos` 方向）。每次修正前先检查覆盖层组是否已紧贴宿主上方；不满足才调用 `SetWindowPos(SWP_NOMOVE|NOSIZE|NOACTIVATE)`，无 `HWND_TOPMOST`、无周期轮询、无 `0x052C` / `WorkerW` 重挂。
4. **渲染与主题**：图标块中性半透明底（深色 `rgba(34,34,40,0.72)` / 浅色 `rgba(246,246,249,0.80)`），标签深色底板保证任意壁纸可读；悬停提亮、按下加深（未做缩放动画，属视觉微调差异）；重命名高亮为强调色边框；新磁贴/首启 0.6 秒强调色脉冲（30ms 帧定时器，结束自动停表）；拖放目标强调色描边 + 右上角“+”徽标。
5. **缺失项预览**：`evaluate_status` 为 `missing` 的条目不显示缓存图标（如有）也做灰化（`grayscale` + 55% 不透明度）；无缓存/`shellApp` 用内置占位图标（按类型/缺失区分）。
6. **标签**：最多 2 行、居中、第二行超长以“…”截断（逐字符贪心换行）；换行结果缓存，避免悬停/拖动重绘反复 GDI+ 测量。
7. **拖动**：开始拖动即关闭当前弹窗（若 M3 coordinator 已注册）；拖动期间不写配置，松手后仅调用一次 `folders::move_tile`；同显示器内位置刷新由配置事件驱动重算。
8. **右键菜单**：原生 `TrackPopupMenuEx(TPM_RIGHTBUTTON | TPM_RETURNCMD)`，三项文案「打开」「重命名」「删除简易文件夹」；空白区域因窗口区域不含而收不到右键（桌面菜单正常）。
9. **事件桥接**：`ef-tile-events` 线程订阅 `EventBus`（`blocking_recv`），除 `ToastRequested` / `PopupSwitchRequested` 外都向控制器窗口 Post `WM_APP_REFRESH`；桌面线程 80ms 去抖后重读 `ConfigStore` 快照并重算布局/绘制。前端 `folder:updated` 由 M1 发送，M2 不重复发送。
10. **显示器标识**：当前以 `GetMonitorInfoW` 的 `szDevice`（如 `\.\DISPLAY1`）作为 `monitor_id`（docs/05 §3 允许的“不可得时退回设备名”路径）；未实现基于 `DISPLAYCONFIG` 设备接口路径的稳定 id，跨显卡接口变更时可能需要重新适配（记录为后续改进，不阻塞验收）。
11. **运行时冒烟**：夹具模式 4 个磁贴（缺失显示器回退主屏）→ 覆盖层 2560×1504、区域 4 磁贴并集、Z 序紧贴 Progman 上方、无 ERROR/WARN/panic；真实模式首次启动在 M2 启动后创建默认文件夹，配置落盘 `monitorId="\.\DISPLAY1"`、`(736, 296)`（`suggest_slot` 在 1280×752 DIP 工作区中心偏右的结果）、`firstRunDone/onboardingDone=true`，日志显示创建默认文件夹 → 刷新 → 创建/显示覆盖层 → Z 序修正；`tilesVisible=false` 时无覆盖层，第二次启动唤醒后自动显示并完成 Z 序修正。
12. **已知限制 / 待人工验收**：动态壁纸软件共存（C1–C14）、Win+D / Explorer 重启 / 任务视图 / 虚拟桌面、真实鼠标点击/拖动/右键菜单、从资源管理器拖入（OLE）、多显示器与混合 DPI 热插拔未在本单屏环境自动化验证（见 [docs/spikes/S2-S3.md](./spikes/S2-S3.md) 的“尚需人工验收”）；`UpdateLayeredWindow` 返回成功且渲染像素有单元测试，但桌面被普通窗口遮挡时的视觉截图比对留给真机手测；文案表暂以 Rust 字面量中文实现（与 01 §11 一致），后续可统一到共享文案模块。

### 10.4 M2 测试与验证

- `cargo test`：92 passed / 0 failed（新增 `desktop::layout` / `render` / `monitor` / `surface` / `zorder` / `ui` 测试）。
- 运行时冒烟（debug 二进制，真实桌面）：覆盖层样式（layered、非 topmost、toolwindow、noactivate）、工作区尺寸、磁贴区域、Z 序紧贴桌面宿主上方、首启默认文件夹落点与 monitorId、`tilesVisible` 切换、事件桥接刷新均已验证；无 ERROR/WARN/panic。
- 最终回归：`cargo test`、`pnpm typecheck`、`pnpm tauri build`（见提交前输出）。

---

## 11. M3 实施记录（2026-12-23）

> 对应模块：M3 Popup（docs/06-popup-window.md）· 完整交接见 [docs/handoff-M3.md](./handoff-M3.md)

### 11.1 实际落地文件

- `src-tauri/src/windows/popup_geometry.rs`：弹窗尺寸夹紧（`[320, 工作区] × [260, 工作区]`）、锚定磁贴定位（下方 8 DIP 左对齐 / 不足翻上方 / 水平夹紧 / 无锚点居中）、最大化矩形、还原矩形夹紧、DIP↔物理像素换算；含纯函数单元测试。
- `src-tauri/src/windows/popup.rs`：`PopupManager`（单例 `popup` 窗口状态机）+ `PopupBackend` 抽象（生产 `TauriPopupBackend` / 测试 Fake）+ worker 线程（延迟关闭 25ms 轮询 + 140ms 宽限 + 200ms 尺寸去抖持久化）+ 文件夹删除事件线程 + `SetWindowSubclass` 拦截 `SC_MINIMIZE`；实现 `PopupCoordinator`（磁贴点击 / 拖动开始关闭）。
- `src-tauri/src/windows/mod.rs`：`create_tool_window` 支持 `on_page_load(Finished)` 回调；`precreate_core_windows(app, popup_page_load)` 为 popup 挂页面就绪钩子。
- `src-tauri/src/state.rs`：新增 `popup_manager` 句柄、`popup_page_loaded` 标志与 `mark_popup_page_loaded` / `is_popup_page_loaded`、`popup_manager()` 访问器。
- `src-tauri/src/lib.rs`：全局 `CloseRequested` 对 popup 路由到 `PopupManager::close_popup`；setup 顺序 = 预创建窗口（带 popup 页面就绪钩子）→ 启动 M2 并注册 `desktop_service` → 启动 M3 注册 `popup_manager` / `popup_close_hook` / `popup_coordinator` → 首次启动建默认文件夹 + 脉冲；若页面已先加载则补调 `on_page_loaded`。
- `src-tauri/src/ipc/commands.rs`：实现 `close_popup`、`toggle_popup_maximize`、`popup_external_drag`；`add_paths` 入口调用 `popup_manager.note_popup_activity()`。
- 前端 `src/popup/`：`PopupRoot.vue`、`stores/folder.ts`、`components/{TitleBar,FolderGrid,FolderItem,ContextMenu,DropOverlay,InlineToast}.vue` 全部替换 M0 占位；实现标题栏 / 网格 / 空状态 / 右键菜单 / 内部拖拽排序 / 外部拖入 / 内联 Toast 撤销 / 键盘 / 8 方向缩放手柄 / 最大化 / 关闭 / 主题跟随；`v1.0` 隐藏 1.1「添加应用…」入口并留注释位置。

### 11.2 关键决策与实现差异

1. **Tauri 样式复位修复（实测发现）**：Tauri 在 `show()` / `set_always_on_top()` 后会恢复 `WS_EX_APPWINDOW` 并清掉 `WS_EX_TOOLWINDOW`，导致弹窗可能进任务栏/Alt+Tab。`TauriPopupBackend` 现在在每次 `show` / `set_always_on_top` / `focus` 后重新调用 `apply_tool_window_styles`，实测弹窗 `tool=True, app=False, topmost=True`。后续修改窗口显隐逻辑时保留该修复。
2. **页面就绪**：通过 `windows::precreate_core_windows` 的 `on_page_load(Finished)` 回调通知 `AppState::mark_popup_page_loaded()`；若回调早于 manager 初始化，用标志位在 manager 注册后补发 `on_page_loaded()`；未就绪时 `open_popup` 暂存 `pending_open`，就绪后执行并发出首个 `popup:open`。
3. **可测试状态机**：`PopupBackend` trait 抽象 Tauri 窗口操作与 `left_button_down()`（生产用 `GetAsyncKeyState(VK_LBUTTON)`），单元测试用 FakeBackend 验证打开/切换/最大化/还原/失焦立即关闭/延迟关闭/宽限/外部拖拽取消/活动取消/模态抑制/尺寸去抖持久化/删除当前文件夹关闭。
4. **焦点丢失判定**：`WindowEvent::Focused(false)` 进入 `on_focus_lost`：模态抑制 >0 或外部拖拽中忽略；左键按下 → `Polling(25ms)` → 松开转入 `Grace(140ms)`；宽限期内收到 `popup_external_drag(active:true)` / `add_paths`（`note_popup_activity`）/ `open_popup` 切换则取消；到期关闭。重新获得焦点 (`Focused(true)`) 取消延迟关闭。
5. **切换不闪烁**：同窗口可见状态下切换文件夹只重设尺寸/位置/置顶/聚焦并重发 `popup:open` + `popup:state {maximized:false}`，不调用 hide/show；从最大化切换会退出最大化并使用新文件夹自定义尺寸。
6. **最大化 / 还原**：最大化前记录 `WindowMetrics`（`outer_position` + `inner_size`，物理像素）；最大化矩形使用 Tauri `current_monitor().work_area()`（当前显示器工作区，不遮任务栏）；还原夹紧到当前工作区；最大化期间忽略 `Resized` 持久化与 200ms 去抖写回；关闭时若处于最大化不写尺寸。
7. **尺寸持久化**：`Resized` 事件在 `OPEN` 状态处理：超出 `[320,260]/工作区` 时立即夹回；与 `custom_size` 差异 ≤1 DIP 视为程序化尺寸忽略；否则登记 200ms 去抖 `resize_pending`，worker 到期调用 `folders::set_popup_size` 并更新 `custom_size`；关闭/切换/最大化前 `flush_pending_resize_locked` 立即提交并 `store.flush()`。
8. **系统关闭 / 最小化**：`CloseRequested`（Alt+F4 / WM_CLOSE）在 lib 全局窗口事件与 popup 窗口事件中都转换为 `PopupManager::close_popup()`（幂等）；`SetWindowSubclass` 吞掉 `WM_SYSCOMMAND` 的 `SC_MINIMIZE`（实测 `Win+↓` 等效消息被吞、弹窗保持可见）。
9. **`popup:updated` 前端流**：收到 `folder:updated` 且 `folderId` 匹配时前端 50ms 去抖重拉 `folder_detail`；`reason=delete` 时后端事件线程已直接关闭弹窗；`folder_detail` 返回 `NOT_FOUND` 时前端兜底调用 `close_popup`。
10. **内联 Toast 与撤销**：单实例；新提示替换旧提示前先 `dismiss_action` 旧 token；自动消失时 `dismiss_action`；撤销点击先本地清空（防双击）再 `undo_action`，成功刷新列表并短暂显示「已撤销」，`UNDO_EXPIRED` 显示 `toast.undo_expired` 2.5 秒。
11. **外部拖入**：`onDragDropEvent` enter/over → `popup_external_drag(true)` + Overlay；leave/drop 结束发 `false`；drop 调 `add_paths(origin="popup-drop")` 并映射 `AddResult`（已添加/仅重复/拒绝码 → 文案与撤销 token）；`src-tauri/src/desktop/ui.rs` 桌面级 Toast 仍通过 `DomainEvent::ToastRequested` 交给 M4。
12. **未接入项（占位）**：`pick_and_add` 仍返回 `INTERNAL`（M4）；4 个 1.1 命令仍返回 `INTERNAL`（M5）；M3 尚未做 `app-picker`。
13. **运行验证**：debug（Vite 开发服务器）+ release（内嵌 dist）两种二进制均实测：点击磁贴打开（位置/尺寸/锚点翻转/水平夹紧按预期，420×360 DIP → 物理 840×720 @(1280,0)）、原地切换同 HWND 重新定位改尺寸、同磁贴关闭、最大化铺满 `(0,0)-(2560,1504)`、还原回原矩形、Esc 关闭、SC_MINIMIZE 被吞、WM_CLOSE 隐藏、弹窗样式 `WS_EX_TOOLWINDOW` 无 `WS_EX_APPWINDOW`、`alwaysOnTop` 显示期间为真隐藏取消；截图核验网格/缺失项灰化/两行省略/空状态渲染正常。
14. **已知限制**：外部拖放/右键菜单/键盘/内部拖拽/缩放手柄的真实手测、多显示器混合 DPI 待 M4/M6 真机验收（本机单屏 200%）；debug 二进制需配合 `pnpm dev`，release 独立可用；5 个新增测试套件（geometry + 弹窗状态机）计入 `cargo test` 110 项。

### 11.3 最终回归

- `cargo test`：110 passed / 0 failed。
- `pnpm typecheck`、`pnpm build`、`pnpm tauri build`：通过；安装包约 2.30 MiB。

---

## 12. M4 实施记录（2026-12-23）

> 对应模块：M4 Tray / Rename / Toast / Picker（docs/07-tray-dialogs-toast.md）· 交接见 [docs/handoff-M4.md](./handoff-M4.md)

### 12.1 实际落地文件

- `src-tauri/src/tray.rs`：`TrayController` + `setup()` 完整 6 项菜单（新建简易文件夹 / 分隔 / 显示桌面磁贴复选 / 开机自启复选 / 分隔 / 退出）、左键单击切换磁贴（250ms 去抖防双击重复触发）、订阅 `DomainEvent::SettingsChanged` 更新勾选、`quit_app` 协调退出（shutdown 标志 → 隐藏 rename/toast → 取消原生对话框 → 隐藏 app-picker → 关闭弹窗 → M2 `shutdown()` 隐藏覆盖层 → `store.flush()` → 移除托盘图标 → `app.exit(0)`）。
- `src-tauri/src/autostart.rs`：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\EasyFolder`（值 `"<exe>" --autostart`）的读取 / 写入 / 删除；启动时 `sync_config_with_registry` 以注册表实际状态校准 `settings.autostart`。
- `src-tauri/src/copy.rs`：Rust 侧原生 UI 文案表（与 `src/shared/copy.ts` 同步）。
- `src-tauri/src/windows/transient_geometry.rs`：重命名/Toast 纯几何（340×160 居中于磁贴下方/翻上方/夹紧；Toast 360×56 / 360×112 上方优先/翻下方/无锚点右下角 16 DIP；DIP↔像素）。
- `src-tauri/src/windows/toast.rs`：`ToastService`（单实例替换时先 `dismiss_action` 旧 token；Win32 `SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE | SWP_SHOWWINDOW)` + `ShowWindow(SW_SHOWNOACTIVATE)` 不抢焦点显示；后端计时线程到期失效 token + `toast:close` + 隐藏；页面未就绪先排队并在 `PageLoadEvent::Finished` 后补发 + 150ms 重发兜底竞态；`on_undo_result` 处理撤销成功 / `UNDO_EXPIRED` / 其他失败替换；`delete_folder_with_toast`；引导与恢复提示 payload）。`ToastBackend` 抽象便于单元测试。
- `src-tauri/src/windows/rename.rs`：`RenameManager`（磁贴定位 340×160 小窗、高亮联动与单实例切换、页面就绪队列、`FolderDeleted` 事件线程关闭、统一 `close()` 清理高亮、`close_if_folder` 保存成功关闭）。`RenameBackend` 抽象便于单元测试。
- `src-tauri/src/windows/picker.rs`：`pick_and_add_blocking`（`IFileOpenDialog` 在 COM STA 池执行；files：多选 + 存在校验 + 强制文件系统 + `*.lnk;*.url;*.exe` / `*.*` 过滤器；folders：`FOS_PICKFOLDERS` 多选；RAII `begin/end_modal_suppression`；`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` 记录用户切到其他进程窗口以决定 `focus_popup`；单飞 `try_begin_picker` 防重复对话框；退出时 `EnumWindows` 找到 `#32770` 对话框并 `WM_CLOSE` + 等待最多 800ms）。
- `src-tauri/src/windows/mod.rs`：导出新模块；`precreate_core_windows` 新增 rename / toast 的 `on_page_load(Finished)` 钩子。
- `src-tauri/src/state.rs`：新增 `toast_service` / `rename_manager` / `tray_controller` 句柄、`toast_page_loaded` / `rename_page_loaded` 标志与转发、`picker` 单飞标志方法。
- `src-tauri/src/lib.rs`：启动编排（注册表校准 → 预创建三窗口并挂页面钩子 → M2 → M3 → M4 Toast/Rename 服务 → 重命名/删除 hooks → 托盘 → 首次引导 → 恢复提示）；`CloseRequested` 对 rename / toast 的路由；`WindowEvent::Focused(false)` 对 rename 窗口触发取消关闭。
- `src-tauri/src/ipc/commands.rs`：`pick_and_add` 真实实现（`spawn_blocking` + `StaPool::execute`）；`rename_folder` 成功后关闭对应重命名小窗；`undo_action` 成功后通知 `ToastService`。
- `src-tauri/src/desktop/mod.rs` / `desktop/ui.rs`：`DesktopService::shutdown()` / `WM_APP_SHUTDOWN` 在退出时隐藏全部覆盖层。
- 前端：`src/rename/RenameRoot.vue`（标题、输入框自动聚焦全选、IME 组合保护、实时校验/错误提示、取消/确定/✕/Esc、Enter 提交、失焦由 Rust 关闭）、`src/toast/ToastRoot.vue`（单行提示 + 撤销按钮 / error 样式 / onboarding 标题两行布局、`role=status` + `aria-live`、监听 `toast:open` / `toast:close`）；`src/shared/copy.ts` 补充 `rename.error.failed`、`toast.undo_failed`；`capabilities/default.json` 增加 `core:window:allow-close`。

### 12.2 关键决策与实现差异

1. **托盘状态同步**：勾选状态由 `TrayController` 直接更新并同时订阅 `SettingsChanged`（覆盖第二次启动唤醒、`create_folder` 自动恢复磁贴显示等路径）；左键双击会触发两次 Click Up，用 250ms 去抖只切换一次。
2. **开机自启**：注册表为启动时的唯一事实来源；切换时先写/删注册表，成功后再持久化配置并广播；失败恢复勾选状态并显示 `toast.autostart_failed` 错误 Toast。
3. **Toast 不抢焦点**：不使用 Tauri `show()`，直接 Win32 `SetWindowPos` + `ShowWindow(SW_SHOWNOACTIVATE)` 定位/置顶/显示；隐藏用 `HWND_NOTOPMOST` + `SWP_HIDEWINDOW`；显示前后重新应用 `apply_tool_window_styles` 保持 `WS_EX_TOOLWINDOW`。
4. **页面加载竞态**：启动期引导/恢复 Toast 在 Toast WebView `Finished` 前先排队；flush 后 150ms 再发一次 `toast:open`（前端幂等替换），避免前端异步 `listen()` 尚未注册时丢失首个事件。
5. **Toast 替换与撤销**：同一时间仅一条；替换前 `dismiss_action` 旧动作 token；计时到期失效当前 token 并隐藏；`undo_action` 命令返回后由 `ToastService::on_undo_result` 按结果关闭（成功）或替换为错误 Toast（`UNDO_EXPIRED` → `toast.undo_expired` 2500ms；其他 → `toast.undo_failed`）。
6. **删除文件夹**：先取锚点（`DesktopService::tile_rect`，取不到回退配置中的 tile 位置）→ `folders::delete_folder` → `toast.folder_deleted` 5s + 撤销 token；`NOT_FOUND` 静默。`SettingsChanged`/`ToastRequested`/`FolderDeleted` 等事件各自独立订阅。
7. **重命名关闭路径**：前端 `取消`/`✕`/`Esc` 调 `getCurrentWindow().close()` → 全局 `CloseRequested` 路由到 `RenameManager::close`；点击外部走 `WindowEvent::Focused(false)`；保存成功由 `rename_folder` 命令按 folderId 关闭；目标文件夹被删除由事件线程关闭；`close()` 统一隐藏窗口、取消置顶、清除磁贴高亮，保证不泄漏。
8. **重命名校验**：前端实时做去首尾空白后的 Unicode 码点计数（与 Rust `chars().count()` 一致）与控制字符过滤/换行转空格、IME `compositionstart/end` 期间不处理 Enter/Esc；重名错误只在后端 `DUPLICATE_NAME` 后显示，确定保持可用，输入变化即清除并恢复 hint；名称未变仍调后端（后端直接返回成功不写盘）并关闭窗口。
9. **原生选择器焦点判定**：对话框打开前 `begin_modal_suppression()`；`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`（out-of-context，在对话框模态循环中回调）只要前台切到其它进程即标记 `left_app=true`；结束后 `focus_popup = !left_app`：普通取消/确认回到弹窗并重新聚焦，用户期间切到其它应用则弹窗按普通失焦关闭。重复快速调用返回 `{cancelled:true}` 直接忽略。
10. **退出顺序**：`tray::quit_app` 先 `begin_shutdown()` 拒绝后续托盘操作；重命名/Toast 直接隐藏不弹提示；取消原生选择器并等待；隐藏 `app-picker`（若 1.1 存在）；关闭弹窗；M2 覆盖层收到 `WM_APP_SHUTDOWN` 隐藏；`store.flush()`；移除托盘图标；`app.exit(0)`。未到期撤销 token 随进程结束失效，下次启动孤儿清理。
11. **首次引导与恢复提示**：`ensure_first_run_folder` 返回 `show_onboarding` 时发 `onboarding` 布局（360×112 DIP，8000ms，磁贴锚点）；`--autostart` 时 core 返回 false；恢复提示 `toast.backup_restored` / `toast.config_recovered` 8s error，锚定主屏右下角 16 DIP，通过单实例覆盖引导（若两者同时发生）。
12. **文案**：新增两个非契约 key（`rename.error.failed`、`toast.undo_failed`）已按 07 §8.2 授权同步到 01 §11 文案表、`src/shared/copy.ts` 与 Rust `copy.rs`；IPC 命令与事件清单（02 §7）未变更。
13. **构建注意**：`cargo build --release`（不带 Tauri CLI）走 devUrl（`127.0.0.1:1420`），不是可独立运行的内嵌版本；交付与冒烟必须使用 `pnpm tauri build`（自动启用 `tauri/custom-protocol`）。本次已用 `pnpm tauri build` 产出内嵌 dist 的 release 与 NSIS。

### 12.3 运行时验证（Windows 11 24H2，单屏 200% 缩放，`pnpm tauri build` 产物）

- 首次启动（隔离 `LOCALAPPDATA`）：默认文件夹创建；onboarding Toast 360×112 DIP 出现在磁贴上方 `(1208,352) 720×224 px`，截图核验标题/两行文案/文件夹图标；foreground 非 Toast（不抢焦点）；约 8s 后自动隐藏并清除置顶；配置 `firstRunDone/onboardingDone=true`；第二次启动不重复。
- `--autostart` 首次启动：创建默认文件夹与磁贴，无任何 Toast/窗口出现，不抢焦点。
- 配置损坏（无备份）：回退默认配置并创建默认文件夹；最终显示单行 error Toast（360×56 DIP）位于工作区右下角 16 DIP `(1808,1360) 720×112 px`（覆盖引导提示）。
- 右键磁贴「重命名」：小窗 `(1228,840)-(1908,1160)` 680×320 px（340×160 DIP，磁贴下方 8 DIP 水平居中），foreground 为 rename 窗口；输入框聚焦并全选；点击外部关闭并记录 `closed (focus lost)`、桌面刷新清除高亮；粘贴改名 + Enter 保存成功（配置名更新、窗口关闭、tile 刷新）；重名提交后窗口保持打开并显示红色「已经有同名文件夹」、确定仍可用。
- 删除文件夹：磁贴与配置移除；Toast 出现在原磁贴上方 `(1208,464)-(1928,576)` 720×112 px，截图核验「已删除“新建文件夹” · 撤销」+ 撤销按钮；foreground 保持原窗口（不抢焦点）；点击「撤销」后文件夹恢复、磁贴回到原位置、Toast 隐藏（日志 `undo succeeded; closed toast`）。
- 原生选择器：空文件夹弹窗「+」→「添加文件…」打开系统 `#32770` 对话框（owner=popup），弹窗保持显示（`focus lost ignored (modal suppression count=1)`）；`WM_CLOSE` 取消后对话框消失、弹窗重新聚焦并保持显示（`focus_popup=true`）；随后点击外部弹窗按普通失焦关闭（抑制计数归零）。
- 未自动化项：托盘图标点击/菜单项（新建文件夹、显示磁贴复选、开机自启复选、退出全程）；注册表实际写入（仅代码路径与命令行格式单元测试）；选择器确认选择真实文件加入文件夹（取消/焦点路径已验证，`add_paths` 由 M1 单测覆盖）；中文 IME 输入手感、多显示器/混合 DPI；均需按 docs/09 真机手测。

### 12.4 最终回归

- `cargo test`：**136 passed / 0 failed**（新增 26 项：transient geometry 9、ToastService 7、RenameManager 5、picker 2、copy 2、autostart 1）。
- `pnpm typecheck`、`pnpm build`、`pnpm tauri build`：通过；产物 `src-tauri/target/release/bundle/nsis\EasyFolder_0.1.0_x64-setup.exe`（约 2.34 MiB，未签名）。
- 临时冒烟脚本与截图位于系统临时目录，验证后已清理，未写入仓库。

---

## 13. 定位调整记录（2026-12-23）：固定桌面网格，取消磁贴拖动

### 13.1 背景与需求

- 用户反馈与更正：
  1. 拖动桌面磁贴从位置 A 到位置 B，松手时位置 A 会出现很短的残影；
  2. 项目定位更正：不再让文件夹以“可拖动的磁贴 + 弹窗”方式存在，改成像正常文件夹一样的桌面条目——可以新建，新建后像普通桌面文件一样占据桌面网格的一个位置，不可自由拖动；点击仍打开现有弹窗查看内容（用户确认选择「固定桌面网格 + 现有弹窗」）。

### 13.2 残影根因与处理

- 根因：`desktop/ui.rs` 的 `WM_LBUTTONUP` 先 `ui.drag.take()` 移除拖动状态，在 `folders::move_tile` / `ui_refresh` 写入新坐标之前就按仍为旧坐标 A 的 `ui.tiles` 重建区域并重绘；浮起磁贴在新位置 B 消失后，旧位置 A 被旧快照重绘，表现为极短的闪回。
- 处理：按新定位直接移除磁贴自由拖动（不再进入 DRAGGING），旧位置不会闪回；同时删除 `DragState`、拖动绘制/跨屏浮起/`close_popup_for_drag` 等桌面拖动路径。单击判定改为按下与抬起都在同一磁贴内、移动不超过 5 DIP；移动 ≥5 DIP 或抬起在磁贴外均取消点击。

### 13.3 固定桌面网格实现

- `desktop/layout.rs`：新增固定网格常量 `GRID_MARGIN_DIP = 16`、`GRID_GAP_X/Y = 16`、`GRID_PITCH_X_DIP = 112`（96+16）、`GRID_PITCH_Y_DIP = 132`（116+16）。`grid_slots` 从工作区左上角起按列向下、再下一列生成网格；`first_free_slot` / `suggest_slot` 返回首个空闲网格位；`nearest_free_slot` 供旧配置就近对齐；`resolve_tiles` 将有效显示器上保存的磁贴对齐到最近空网格位（已在网格位上则保持，冲突按最近空位解决），缺失显示器的磁贴临时占用主屏空网格位且不改保存坐标。
- `desktop/mod.rs`：`DesktopService::start` 在启动时把有效显示器上对齐后的坐标持久化（`update_immediate`，日志 `desktop: aligned N tile position(s) to the fixed grid`）；`DesktopHooks::suggest_tile_slot` 改为基于最新配置快照做 `resolve_tiles` 后取首个空网格位，连续快速新建不会选中同一格（也兼容夹具占位 monitorId 的临时排布）。
- `core/folders.rs`：无 M2 hooks 时的回退槽位改为网格左上角 `(16,16)`。
- `desktop/ui.rs`：移除磁贴拖动交互与拖动浮起绘制；悬停、按下、单击、右键菜单、外部拖放添加、重命名高亮、Z 序修正等保持不变。
- 契约未变：`config.json` 的 `tile.x/tile.y` 仍为相对工作区的 DIP 坐标，现在恒为网格单元左上角；IPC 命令与事件清单无变化。首次引导文案 `onboarding.line2` 从「双击启动 · 按住磁贴可拖动」改为「右键重命名或删除」（01 §11 / copy.ts / copy.rs 同步）。

### 13.4 测试与运行时验证

- `cargo test`：**138 passed / 0 failed**（layout 用固定网格测试替换旧自由搜索测试，覆盖网格顺序、满格回退、旧位置就近对齐、冲突处理；rename 测试更新回退槽位期望）。
- 运行时冒烟（`pnpm tauri build` 产物，单屏 200% 缩放）：
  - 首次启动：默认磁贴落盘 `(16,16)`（主屏网格左上角首个空位），引导 Toast 360×112 DIP 显示在磁贴下方 `(0,140)` DIP；
  - 拖动模拟（按下磁贴 → 移动 → 抬起）：配置保持 `(16,16)`、不打开弹窗；随后单击同一磁贴打开弹窗，弹窗位于磁贴下方 `(32,280)` px（400×340 DIP）；
  - 夹具模式 4 个磁贴按网格列排布 `(16,16) (16,148) (16,280) (16,412)`，夹具占位 `monitorId` 未被改写；
  - 旧配置迁移（两个有效显示器磁贴保存于 `(736,296)` / `(740,300)`）：日志 `aligned 2 tile position(s) to the fixed grid`，显示与配置均对齐为 `(688,280)` / `(800,280)`。
- 文档同步：`docs/01-product-spec.md`（定位、磁贴网格尺寸、鼠标操作、创建位置、验收主流程、onboarding.line2）、`docs/05-desktop-tile-layer.md`（§1/§2/§3/§4/§5.1/§7.3/§8/§9/§10）、`docs/handoff-M4.md` §7、README。

---

## 14. 定位重构预研记录（2026-12-23）：S-B1–S-B6

> 对应交接：[handoff-folder-repositioning.md](./handoff-folder-repositioning.md) §8；完整记录与实测数据：[docs/spikes/S-B1-B6.md](./spikes/S-B1-B6.md)；原型：`src-tauri/examples/spike_sb.rs`。
> 环境：Windows 11 24H2 x64，单屏 200% 缩放（未测多显示器/混合 DPI）。预研期间创建的桌面测试项已清理，桌面布局与初始快照零差异。

### 14.1 结论（全部可行，含降级项）

| 项 | 结论 |
|---|---|
| S-B1 网格/位置读取 | ✅ `IShellWindows → IShellBrowser → IShellView → IFolderView2`；`GetItemPosition` = 图标位图左上角物理像素（与 `LVM_GETITEMPOSITION` 一致）；`GetSpacing=(150,166)px`、`imageSize=33 DIP`（@200% → 66px）；`GetCurrentFolderFlags` 判定 `AUTOARRANGE/SNAPTOGRID`；`GetItemPosition = ((pitchX-iconPx)/2 + col×pitchX, 2 + row×pitchY)`；`Items(SVGIO_ALLVIEW)` 必须用 `SHCreateItemFromIDList` 取名字（`GetItem(index)` 顺序不一致）；`GetDefaultSpacing` 不可用。 |
| S-B2 真实图标隐藏/恢复 | ✅ 临时给 EasyFolder 文件夹加 `HIDDEN\|SYSTEM` + `SHChangeNotify(SHCNE_UPDATEDIR, 桌面)` 或 `IShellView::Refresh()`，即使开启"显示隐藏文件"也立即隐藏（`ShowSuperHidden=0` 默认）；还原属性后图标回到**首个空网格位**（位置丢失），需用 `SetRedraw(false)` + 重新显示 + `SelectAndPositionItems(保存位置)` + `SaveViewState()` + `SetRedraw(true)` 恢复（已实测）。`IShellFolderView` QI 失败、`SFVM_REMOVEOBJECT` 无效；`FWF_NOICONS` 会隐藏全部图标不可用。`ShowSuperHidden=1` 降级：透明命中区 + 原生图标。 |
| S-B3 拖动与位置回写 | ✅ `SelectAndPositionItems(..., SVSI_POSITIONITEM)` 生效并自动吸附最近网格位；`SaveViewState()` 持久化到 `Bags\1\Desktop\IconLayouts`，实测强制结束/重启 Explorer 后位置保持；目标格被占会挤走原图标 → 必须选最近**空闲**格；自动排列/排序降级未实测（避免改动用户设置），实现时按 flag 降级并记录日志。 |
| S-B4 监听与元数据 | ✅ `SHGetKnownFolderPath(FOLDERID_Desktop)`；`ReadDirectoryChangesW`（Add/Modify/RenameOld/RenameNew/Remove 全部验证）；外部改名保留 `meta.json id` 与位置、外部删除自动移除；`.easyfolder`（`0x16`）可读；视图 HWND 在 Explorer 重启后会变化需重新获取。 |
| S-B5 快捷方式 | ✅ 复用 `scan_lnk`/`parse_url_target`；`IShellLinkW` 创建文件夹 `.lnk` 解析为目录；字节复制的 `.lnk`（含参数/工作目录）`ShellExecuteExW` 启动并写 marker 成功；`.url` URL 保留；冲突命名 `名称 (2).lnk`；含 `.easyfolder` 的目标拒绝。 |
| S-B6 图标渲染 | ✅ `IShellItemImageFactory::GetImage(66×66, ICONONLY\|BIGGERSIZEOK)` 返回精确 66×66 alpha 位图（与桌面 `imageSize=33 DIP × 2` 一致）；标签字体 `Microsoft YaHei UI / -12 DIP / 400`（`SPI_GETICONTITLELOGFONT`；`SystemParametersInfoForDpi` 本环境失败）；行高 16.5 DIP、最多 2 行、图标与标签间距 4 DIP、标签宽约 148px/150px 单元；现有 GDI+ 渲染可复用。 |

### 14.2 对实现的关键约束

1. **隐藏/恢复流程**：运行时属性 `HIDDEN|SYSTEM` + 重过滤；退出/`tilesVisible=false` 恢复属性并回写保存位置（记录原始属性位，保留其它位）；崩溃后下次启动自动恢复（启动扫描包含隐藏目录，依赖 `.easyfolder\meta.json` 中保存的最后位置 fallback）。
2. **位置写回前先检查占用**：遍历全部桌面项位置，选择最近空闲格，避免挤走其它图标；写入后 `SaveViewState()` 并以 `GetItemPosition` 结果为准。
3. **自身事件去抖/过滤**：属性变更与快捷方式写入会触发目录监听事件，需过滤自触发；监听线程 + STA 池分工。
4. **标签颜色/阴影与多显示器/混合 DPI、自动排列/排序、`ShowSuperHidden=1`** 需在实施/真机阶段补验收；整体方案不阻塞进入阶段 0/1。
5. 特征需要 `windows` crate 额外 features：`Win32_System_Variant`、`Win32_System_IO`、`Win32_System_Diagnostics_Debug`、`Win32_UI_Controls`（已在 `src-tauri/Cargo.toml` 打开）。
6. **测试注意（TranslucentTB）**：预研跨 Explorer 重启验证时 20 秒内连续重启两次 `explorer.exe`，触发本机 TranslucentTB 的 30 秒两次重启保护并自行退出（出现致命错误/冲突提示、任务栏透明失效）。已重启 TranslucentTB 恢复；后续实施/QA 禁止短时间连续重启 Explorer（单次重启间隔 >30 秒）。EasyFolder 运行期不重启 Explorer，方案共存不受影响。

---

## 15. 阶段 0 定稿记录（2026-12-23）：定位重构决策确认与契约文档更新

> 对应交接：[handoff-folder-repositioning.md](./handoff-folder-repositioning.md) §9 阶段 0。预研记录见 §14 与 [spikes/S-B1-B6.md](./spikes/S-B1-B6.md)。

### 15.1 §11 待确认项按默认决定执行（已合入 01/02）

| 项 | 定稿决定 |
|---|---|
| 打开手势 | 单击打开（保持现状；集中常量/配置，后续可改双击） |
| 文件夹删除语义 | 真实文件夹整体移入回收站（`IFileOperation`/`SHFileOperation` + `FOF_ALLOWUNDO`）；不保留应用内 5 秒删除撤销 Toast；无应用内撤销体系 |
| 元数据位置 | 文件夹内隐藏目录 `.easyfolder\meta.json`（Hidden+System），`schemaVersion: 1`，`id` 为稳定 `folderId` |
| 重命名规则 | Windows 文件/文件夹命名规则（非法字符、保留名、结尾空格/点、桌面唯一）+ UI 1–24 字符上限；外部更长名称仍可显示与同步；元数据 `id` 不变 |
| 项目排序 | 默认按目录枚举顺序；`reorder_items` 写入 `meta.json.itemOrder`（可选） |
| 旧配置迁移 | 备份旧配置为 `config.legacy.json` → 为旧文件夹创建桌面真实文件夹 + 元数据 + 快捷方式；失败项记录日志并保留备份，可显示 `toast.migration_partial` |
| 桌面右键「新建」/个性化 | 暂不做；创建入口保留首次启动默认文件夹 + 托盘「新建简易文件夹」 |
| v1.1 应用选择器 `shellApp` | 延后；不阻塞基础定位；后续用 `shell:AppsFolder\<AppId>` 的 `.lnk` 实现 |

### 15.2 阶段 0 补充定稿的实现决策

1. **取消应用内撤销体系**：按 01/02 新流程精简——移除撤销令牌、`undo_action` / `dismiss_action` 命令、`UNDO_EXPIRED` 错误码、`undoToken` 字段与 Toast/内联提示的撤销按钮；文件夹删除用系统回收站恢复；添加/移除快捷方式不提供应用内撤销。旧缓存清理（`links/`）随之废弃；`icons/` 保留为弹窗图标缓存，启动可清理孤儿。
2. **`config.json` 升级为 `version: 2`**：只保留 `settings`（`autostart`/`tilesVisible`/`firstRunDone`/`onboardingDone`）；旧 `version: 1` 的 `folders/items` 仅在迁移时读取并备份为 `config.legacy.json`。
3. **`meta.json` 字段**：`schemaVersion:1`、`id`、`createdAt`、`updatedAt`、`popup{width,height}`、可选 `itemOrder`（条目文件名数组）、可选 `desktopFallback{monitorId?, col, row}`（崩溃恢复/取消隐藏后恢复桌面位置的网格单元 fallback）。
4. **条目身份**：`ItemView.id` = EasyFolder 文件夹内顶层文件名（basename，唯一、大小写不敏感）；`kind` 保留 `link`（`.lnk`/`.url`）/`file`/`folder`/`shellApp`；排除 `.easyfolder`；外部改名/删除由目录监听广播 `folder:updated`（`reason:"external"`）刷新。
5. **移除项目语义**：`remove_items` 删除 `.lnk`/`.url` 快捷方式文件；对用户直接放进 EasyFolder 的普通文件/文件夹移入回收站（避免误删，可恢复）；原目标文件/原快捷方式不受影响。
6. **桌面图标层交互定稿**（详见 02 §4.5、05）：
   - 布局读取只走 `IShellWindows → IShellBrowser → IShellView → IFolderView2`（`GetItemPosition` / `GetSpacing` / `GetViewModeAndIconSize` / `GetCurrentFolderFlags` / `GetSortColumns` / `Items(SVGIO_ALLVIEW)` + `SHCreateItemFromIDList`）。
   - 隐藏真实图标：运行时对 EasyFolder 文件夹设置 `HIDDEN|SYSTEM` + 视图重过滤（`Refresh()` 或 `SHChangeNotify(SHCNE_UPDATEDIR, FLUSH)`）；退出/隐藏/崩溃恢复时还原原始属性位并恢复位置。
   - 位置回写：`SelectAndPositionItems(..., SVSI_POSITIONITEM)` + `IShellView::SaveViewState()`；写入前检查全部桌面项占用，选最近空闲格；自动排列/排序置位时降级不写回并记日志。
   - `ShowSuperHidden=1` 时属性隐藏失效：降级为透明命中区 + 原生文件夹图标（保留点击/右键/拖动），不绘制第二个图标。
   - 不采用 `IShellFolderView` / `SFVM_REMOVEOBJECT` / `FWF_NOICONS` / 直接桌面 ListView 写入。
7. **文档同步**：`01`、`02`、`05`、`06`、`07` 已按定位重构更新为 v0.2；`src/shared/types.ts`、Rust 类型、Mock 夹具与 frontend 文案在阶段 1 同步替换（按 02 §12 流程）。

### 15.3 阶段 0 产物

- 预研：`docs/spikes/S-B1-B6.md`、`src-tauri/examples/spike_sb.rs`、`src-tauri/Cargo.toml` 额外 Windows features。
- 契约文档：`docs/01-product-spec.md`（v0.2）、`docs/02-architecture-and-contracts.md`（v0.2）、`docs/05-desktop-tile-layer.md`（v0.2）、`docs/06-popup-window.md`（v0.2）、`docs/07-tray-dialogs-toast.md`（v0.2）、`docs/README.md`、`README.md`。
- 基线验证：`cargo test` 138 passed（阶段 0 仅文档改动，无库代码改动）。

---

## 16. 阶段 1 实施记录（2026-12-23）：真实文件夹数据层 + 弹窗前端适配

> 对应交接：[handoff-folder-repositioning.md](./handoff-folder-repositioning.md) §9 阶段 1；契约：[02-architecture-and-contracts.md](./02-architecture-and-contracts.md) v0.2。Desktop 路线 B 的真实图标隐藏/网格读取/拖动将在阶段 2 完成；阶段 1 保留现有覆盖层渲染作为临时间接层（见 16.4）。

### 16.1 Core / Data 实际落地

- `core/model.rs`：`CONFIG_VERSION=2`；移除 `FolderGroup/TilePlacement/ItemRef` 等旧配置模型；新增 `FolderMeta`（`schemaVersion/id/createdAt/updatedAt/popup/itemOrder?/desktopFallback?` + 保留未知字段）、`DesktopFallback`、`FolderEntry`；`ItemView` 增加 `fileName`/`targetPath?`；`AddRejectCode::NestedFolder`；移除 `undoToken` 与 `ToastPayload.actionLabel/actionToken`。
- `core/legacy.rs`（新）：v1 旧配置（`folders/items`）只读模型。
- `core/config.rs`：v1 → v2 迁移（返回 `MigratedConfig { config, legacy }`）；`next_default_name` 改为 Windows 风格 `新建文件夹 (2)`；`is_valid_folder_name` 增加非法字符 / 保留名 / 结尾空格或点规则；新增 `is_valid_windows_folder_name`（迁移/外部名，无 24 字符限制）。
- `core/meta.rs`（新）：`.easyfolder\meta.json` 读写/校验/原子写；`.easyfolder` 目录 `HIDDEN|SYSTEM`（`0x16`）；损坏/缺失按普通文件夹处理并记日志，不覆盖不删除；`itemOrder` 清理；未知字段保留。
- `core/store.rs`：`config.json` v2 仅 settings；检测到 v1 时自动写 `config.legacy.json` 备份并升级 `config.json` 为 v2；`LoadOutcome` 携带 `legacy`；移除 debounce/links 逻辑；`RecoveryNotice::MigrationPartial`（`toast.migration_partial`）。
- `core/folders.rs`（重写）：`resolve_desktop_dir`（`SHGetKnownFolderPath(FOLDERID_Desktop)`）；顶层桌面扫描（含隐藏目录、忽略损坏/普通文件夹）；内存 `FolderEntry` 注册表；`create_folder`（真实目录 + `.easyfolder/meta.json` + 默认名去重）；`ensure_first_run_folder`；`rename_folder`（Windows 规则 + 24 字符 UI 上限 + 桌面重名检测 + 仅大小写改名两段重命名；保留 meta id）；`delete_folder`（`SHFileOperationW` + `FOF_ALLOWUNDO` 整目录回收站）；`reorder_items`（写 `meta.itemOrder`）；`set_popup_size`（写 `meta.popup`）；`update_desktop_fallback`；`folder_detail`（真实目录条目 + `itemOrder` + 状态/图标）；`start_desktop_watcher`（`FindFirstChangeNotificationW` + `WaitForMultipleObjects` 监听桌面与每个 EasyFolder 文件夹，自动重扫并广播新增/改名/删除/内容变化；忽略无变化事件、不 2s 周期扫描）。
- `core/references.rs`（重写）：保留 `scan_lnk` / `parse_url_target` / `normalize_lnk_cache`；新增 `create_lnk_file`（`IShellLinkW`）；`add_paths` 方式 A（`.lnk`/`.url` 字节复制、其余文件/文件夹/.exe 创建 `.lnk` 指向绝对路径；原始文件不动；Windows 风格 `名称 (2)` 去重命名；目标路径+参数/URL 去重；EasyFolder 嵌套拒绝 `NESTED_FOLDER`）；`remove_items`（删除 `.lnk`/`.url`；普通文件/文件夹移入回收站）；状态评估（`.lnk` 目标缺失 → missing，URL/未知 → unknown）；`inspect_item_path`。
- `core/launch.rs`（重写）：通过文件夹内真实快捷方式/文件/文件夹启动（`ShellExecuteExW` 打开 `.lnk`/`.url` 保留参数/工作目录/UAC 语义）；缺失目标 TARGET_MISSING + validity 事件；`open_item_location` 解析真实目标定位；保留 `ShellLauncher` 便于测试。
- `core/icons.rs`（简化）：`IShellItemImageFactory` 128px 图标提取与 `icons\<hash>.png` 缓存（路径+kind+status+mtime）；`folder_detail` 在 STA 上按需提取并缓存；占位图回退。
- `core/migration.rs`（新）：旧配置迁移到桌面真实文件夹 + `.easyfolder/meta.json`（沿用旧 UUID id / popup / createdAt 尽量保留）；`.lnk`/`.url` 从旧 `links/` 或 originPath 复制；普通文件/文件夹生成 `.lnk`；`shellApp` 记录失败待 1.1；失败计数并 `toast.migration_partial`，保留 `config.legacy.json`；名称冲突 `名称 (2)` 去重。
- `core/validate.rs`：`validate_new_name` 使用 Windows 命名规则（非法字符/保留名/结尾空格或点）+ 24 字符上限 + 重名检测（输入 trim）。
- `core/undo.rs`：删除（取消应用内撤销体系），`core/mod.rs` 移除 `undo`；`state.rs` 移除 `UndoService`，新增 `desktop_dir`、`folder_cache`、`recycle_hook`（可被测试替换）、watcher/migration 标志；移除 `DesktopHooks` trait。
- `util/com.rs`：新增 `in_sta_worker()` 线程局部标记；`folders/references/launch/migration` 在已在 STA worker 内时直接执行 Shell 调用，避免 `pick_and_add` 在 STA 中嵌套 `add_paths`/`folder_detail` 自锁（已加回归测试）。
- `core/test_support.rs`：`temp_state` 使用独立 `data/` 与 `Desktop/` 临时目录并安装 mock 回收站 hook（不触碰真实回收站）。

### 16.2 IPC / 启动 / 窗口适配

- `ipc/commands.rs`：移除 `undo_action` / `dismiss_action`；`remove_items` 返回 `{removedIds}`；其余命令签名与契约对齐（`folder_detail` / `rename_folder` / `reorder_items` / `add_paths` / `pick_and_add` / `launch_item` / `open_item_location` / M3/M5 命令保持）。
- `lib.rs`：解析真实桌面目录（fixtures 使用 `<fixtures>/Desktop`）；启动扫描桌面（含隐藏遗留）；执行旧配置迁移；注册命令移除 undo；桌面/弹窗/Toast/重命名/托盘启动顺序保持；首次启动创建真实文件夹；启动桌面监听；`--fixtures` 生成 v2 配置 + 4 个真实 fixture EasyFolder 文件夹 + 快捷方式（不再写 `links/` 缓存）。
- `windows/popup.rs`：从 `folders::find_entry` 取 `meta.popup` 尺寸；缺文件夹/删除事件关闭弹窗；resize 持久化写入元数据。
- `windows/rename.rs`：从 `folders::folder_entry` 取当前名称；锚点 `tile_rect`（阶段 2 前无锚点时居中）。
- `windows/toast.rs`（重写简化）：Toast 单例/计时/不抢焦点/替换逻辑保留；移除撤销令牌、`actionToken`、`on_undo_result` 与 `dismiss_action`；新增 `show_recovery_notice` 兼容 `MigrationPartial`；`delete_folder_with_toast` 改为回收站删除（成功无撤销 Toast，失败显示 `toast.folder_delete_failed`）。
- `windows/picker.rs`：真实文件夹存在性校验改用 `folder_entry/find_entry`；确认后走 `references::add_paths`（创建快捷方式）。
- `desktop/mod.rs` + `desktop/ui.rs`（**阶段 1 临时间接层**）：覆盖层从 `folders::list_folders` 取 EasyFolder 身份/名称，按主屏旧固定网格（96×116）临时排布并保留原 `render.rs` 磁贴渲染/点击/右键/拖放/Toast；移除 9 宫格预览与 `tile.x/y` 配置依赖；`DesktopService::restore_real_icons()` 为空占位。**真实桌面图标隐藏/恢复、真实布局读取、桌面图标级绘制、拖动+网格吸附+位置回写未在阶段 1 实现，属于阶段 2**。
- `copy.rs`：同步新文案（`已添加 N 项`、`toast.nested_folder`、`toast.folder_delete_failed`、`toast.migration_partial` 等）；移除撤销文案常量。

### 16.3 前端（弹窗 / 重命名 / Toast）适配

- `src/shared/types.ts`：按 02 v0.2 更新（`FolderMeta`/`AppConfig v2`/`ItemView.fileName,targetPath`/`AddRejectCode NESTED_FOLDER`/无 undoToken/无 Toast action 字段/`FolderUpdatedReason` 以 `external` 替代 `restore`）。
- `src/shared/ipc.ts`：移除 `undo_action` / `dismiss_action` 及类型。
- `src/shared/copy.ts`：新增 `rename.error.invalid_name`、`toast.nested_folder`、`toast.folder_delete_failed`、`toast.migration_partial`；更新 `popup.empty.hint`、`toast.added_to_tile`、`onboarding.line1`；移除撤销类 key。
- `src/popup/stores/folder.ts`：移除内联撤销/关闭旧 token 逻辑；`removeItems` 仅提示；`handleAddResult` 增加 `NESTED_FOLDER` 文案映射；`showToast` 仅 tone/duration。
- `src/popup/components/InlineToast.vue`、`src/toast/ToastRoot.vue`：移除撤销按钮与 `undo_action` 调用。
- `src/rename/RenameRoot.vue`：新增 Windows 非法字符（`< > : " / \ | ? *`）、保留设备名（`CON/PRN/AUX/NUL/COM1-9/LPT1-9`）、结尾点校验与 `rename.error.invalid_name` 提示；后端 `INVALID_NAME`/`DUPLICATE_NAME` 分别映射。

### 16.4 验证与遗留

- `cargo test`：**126 passed / 0 failed**（新增/重写 core/config/meta/folders/references/launch/migration/icons 与 UI 适配测试，含 watcher 外部增改删与 STA 嵌套防死锁回归）。
- `pnpm typecheck`、`pnpm build`：通过（`dist` 约 121 kB JS + 15 kB CSS）。
- 阶段 1 未做/留待后续：
  1. **阶段 2（Desktop）**：真实桌面图标网格/位置读取、真实图标 `HIDDEN|SYSTEM` 隐藏与恢复（含崩溃恢复/位置 fallback）、桌面图标级绘制（66px 文件夹图标+徽标+标签）、拖动 + 网格吸附 + `SelectAndPositionItems`/`SaveViewState` 位置回写、多显示器/DPI/Explorer 重启同步、`ShowSuperHidden=1` 与自动排列/排序降级、退出恢复真实图标。当前覆盖层仍为旧磁贴渲染 + 固定网格临时适配。
  2. **运行期真机冒烟**（`pnpm tauri build` 产物）：真实桌面文件夹创建/改名/回收站删除、资源管理器内改动同步、弹窗添加/移除/启动、旧配置迁移、崩溃遗留隐藏恢复等需阶段 2/3 真机回归。
  3. `docs/03-foundation-config.md`、`docs/04-reference-launch-core.md`、`docs/08-app-picker-v1.1.md`、`docs/09-qa-release.md` 仍保留旧模型细节，按阶段 2/3 收尾同步；`docs/01/02/05/06/07` 已为 v0.2 权威版本。

---

## 17. 阶段 2 实施记录（2026-12-23）：桌面图标融合（Desktop / Native）

> 对应交接：[handoff-repositioning-phase2.md](./handoff-repositioning-phase2.md)；契约：[02-architecture-and-contracts.md](./02-architecture-and-contracts.md) §4.5、[05-desktop-tile-layer.md](./05-desktop-tile-layer.md) v0.2。阶段 2 替换阶段 1 的临时间接层（旧 96×116 磁贴 + 固定网格），覆盖层全面切换到真实桌面图标几何。

### 17.1 Shell 视图集成（`desktop/shell.rs`，新增）

- 全部 Shell/COM 调用在 `AppState::com` STA 池执行（`desktop::mod::run_on_sta` 包装：已在 worker 或池不可用时内联，避免自锁）；COM 对象在单个 job 内获取/释放，不跨线程持有。
- `desktop_view()`：`CoCreateInstance(ShellWindows)` → `FindWindowSW(CSIDL_DESKTOP, SWC_DESKTOP, SWFO_NEEDDISPATCH)` → `IServiceProvider::QueryService(SID_STopLevelBrowser)` → `IShellBrowser::QueryActiveShellView()` → `IFolderView2` + `IShellView::GetWindow()`。
- `read_layout()`（只读）：`GetViewModeAndIconSize`（imageSize DIP）、`GetSpacing`（物理步长，失败时回退 150×166 并记录/防御）、`GetCurrentFolderFlags`、`GetSortColumnCount`、`Items(SVGIO_ALLVIEW)` + `SHCreateItemFromIDList`（`SIGDN_NORMALDISPLAY` / `SIGDN_FILESYSPATH`）+ `GetItemPosition`；`ClientToScreen(view_hwnd)` 得到视图客户区原点，布局位置统一为**虚拟屏幕物理像素**（= view_origin + GetItemPosition）。`DesktopLayout::writeback_degraded()` 判断 `FWF_AUTOARRANGE` / `sort_columns > 0`。
- `hide_paths()`：读当前属性 → `restore_attrs = attrs & !(HIDDEN|SYSTEM)` → `SetFileAttributesW(attrs | DIRECTORY | HIDDEN | SYSTEM)` → 任一变化即 `SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW|SHCNF_FLUSH, desktop)`。
- `restore_and_reposition()`：`IFolderView2::SetRedraw(false)` → 逐项恢复属性（`Some(attrs)` 或崩溃恢复用 `current & !(HIDDEN|SYSTEM)`）→ `SHChangeNotify` → 轮询视图枚举直到成功清属性的目标出现（`[15,25,50,100,150,250,400,500,500]ms`，上限约 2s）→ 对出现项（`saved_pos` 转客户区坐标）调用 `SelectAndPositionItems(SVSI_POSITIONITEM)` → 有定位时 `SaveViewState()` → 读最终 `GetItemPosition` 转回屏幕坐标返回 → `SetRedraw(true)`（确保 Redraw 一定恢复）。视图不可用时仍会清除隐藏属性，避免永久隐藏。
- `move_item()`：再次读取 flags/sort；降级时返回 `Degraded{reason, final_pos?}`（不写回，隐藏项 final_pos=None）；正常路径在 `SetRedraw(false)` 内：若目标为 `HIDDEN|SYSTEM`（我们隐藏的）→ 先临时清隐藏 + notify + `wait_for_view_item`（上限约 1.5s）→ 找 pidl → `SelectAndPositionItems`（目标转客户区）→ `SaveViewState` → 80ms 后读最终 `GetItemPosition` 转屏幕坐标 → 若原为隐藏则恢复 `HIDDEN|SYSTEM` + notify → `SetRedraw(true)`。任一步失败返回 `Failed` 并保证重新隐藏 + Redraw 恢复。
- `extract_icons()`：`IShellItemImageFactory::GetImage(SIZE{px,px}, ICONONLY|BIGGERSIZEOK)` → `GetObjectW/GetDIBits` → BGRA→RGBA；尺寸不等于请求 px 时 Lanczos3 缩放；失败返回 None。
- `show_super_hidden_enabled()`：读 `HKCU\...\Explorer\Advanced\ShowSuperHidden` DWORD（默认 0）。
- 路径匹配 `same_path()`：忽略大小写与结尾分隔符（Unicode 小写比较）。

### 17.2 纯几何（`desktop/layout.rs` 重写）

- `icon_px_for(image_size_dip, scale) = round(imageSize × scale)`；`GridGeom{icon_px, spacing, scale, monitor_origin}`：`x0 = (pitchX - iconPx)/2`、`y0 = round(1 DIP × scale)`、`cell_to_abs` / `abs_to_cell`。
- `hit_rect_px`：单元格宽 `pitchX`，高 `iconPx + 4 DIP×scale + 2 × 16.5 DIP×scale`（不超过 `pitchY`）——窗口区域、hover/拖动命中统一使用。
- `nearest_free_cell(target_abs, geom, work_rect, occupied)`：在目标显示器工作区（扣除任务栏）内枚举完整落入的网格图标位，排除与任一占用位重叠（`|Δx| < pitchX && |Δy| < pitchY`）的格子，按到目标距离（再按 row/col）取最优；无空闲返回 None。
- `fallback_from_abs` / `abs_from_fallback`：`meta.desktopFallback` 网格单元与像素互转（以显示器 bounds 原点为基准）。`abs_to_work_dip` 屏幕像素 → 相对工作区 DIP。
- 删除阶段 1 固定 96×116 网格函数与对应测试；`core/model.rs` 移除 `TILE_WIDTH/TILE_HEIGHT/TILE_SNAP/WORK_AREA_MARGIN`。

### 17.3 渲染（`desktop/render.rs` 重写）

- `TileDraw`：`x/y`（图标左上角 DIP，相对工作区）、`size_dip`（imageSize）、`pitch_x/y_dip`、`icon_key`、`hovered/pressed/drop_target/highlight/rename_highlight`、`floating`、`hit_only`。`render_overlay` 在 `hit_only` 时跳过该图标（透明命中区）。
- 图标：`IconStore::insert_rgba/has`；每图标先取 `ef:<path>` 键缓存，缺失回退 `PH_FOLDER` 占位图；`ensure_icons` 在 STA 批量提取缺失项，失败/夹具模式把占位图缓存到真实键下（避免重复提取）。绘制位置 `(x*scale, y*scale)`、尺寸 `round(size_dip*scale)`。
- 徽标：`draw_badge`（icon_px 的 17.5% 半径、82%/74% 位置、白环 + accent 圆 + 白色 E 条块；hover/drop 提亮；floating 时随透明度）。
- 标签：`RenderResources::new` 读取 `SPI_GETICONTITLELOGFONT`（face/size_dip/weight，失败回退 Microsoft YaHei UI / 12 DIP / 400）；GDI+ `GdipDrawString`/`GdipMeasureString`，最多两行居中 + 第二行省略号；行高 16.5 DIP×scale、间距 4 DIP×scale、最大宽度 `pitchX - 1 DIP×scale`；白色文字 + 暗色阴影；换行缓存 `(name, max_w, font_px)`。`theme_colors(light)` 目前仅影响 hover/pressed/accent 色调。
- 状态视觉：悬停/按下圆角底板；重命名高亮与拖入目标 = accent 半透明底 + 2.5px 边框，拖入目标另加右上角 “+” 圆徽；新图标高亮 = accent 边框脉冲；拖动 ghost 以 0.88 透明度在目标显示器绘制。

### 17.4 覆盖层线程（`desktop/ui.rs` 重写）

- **状态**：`positions: HashMap<folderId, (abs_x, abs_y)>`（唯一位置缓存，跨隐藏/改名保留）；`hidden: HashMap<folderId, HiddenRecord{path, restore_attrs}>`；`layout: Option<LayoutState{view_hwnd, image_size_dip, spacing, flags, sort_columns}>`；`drag: Option<DragState{folder_id, press_monitor, start_screen, grab_offset, dragging, float_abs, orig_abs}>`；`sync_retries`、`last_written_fallback`、`startup_recovery_done`、`show_super_hidden`。
- **`refresh_inner`**：读 settings/monitors/folders → 清理已删除 folder 的状态 → 改名时把 `hidden` 记录的 `path` 更新为新路径（id/属性不变）→ 非 fixtures 时 `reconcile_real`：
  1. `read_layout`（失败：记录日志、保留旧覆盖、调度 220ms 重试）；
  2. 从视图更新已知位置；
  3. 首次刷新崩溃恢复：对磁盘上带 `HIDDEN|SYSTEM` 的 EasyFolder 执行 `restore_and_reposition(restore_attrs=None, saved_pos=fallback 反算)`，再重读布局更新位置；
  4. `tilesVisible=false`：有隐藏记录则 `restore_hidden_icons`（恢复属性+位置）并重读布局；`ShowSuperHidden=1`：同样恢复已隐藏项并进入降级；否则：对**当前出现在视图中的** EasyFolder（含已隐藏但再次可见的）执行 `hide_paths`，更新隐藏记录与位置，`persist_fallbacks`（仅在 meta 的 fallback 不同且与内存缓存不同时写 `update_desktop_fallback`）；
  5. 保存 `LayoutState`、同步 `Registry.hidden_icons`；若仍有 folder 缺位置 → 调度重试。
- **fixtures**：`refresh_fixtures` 用 `SIM_ICON_SIZE_DIP=33`、`SIM_PITCH_X/Y_DIP=75/83` 在主屏按列优先首空位分配位置；不读写 Shell/属性；`drop_drag_at` 在 fixtures 下本地 `nearest_free_cell` 吸附并更新内存位置。
- **`build_tiles_from`**：按 `positions` + 目标显示器（`monitor_at_point(abs)`）计算 DIP `x/y`、`size_dip=imageSize`、`pitch_dip=spacing/scale`、`icon_px`、hit rect、`hit_only=show_super_hidden`；`IconTile::rect()` 即 `Registry.display_tiles`（`tile_rect` 锚点 = imageSize DIP 正方形）。
- **覆盖层与区域**：`tilesVisible` 时确保所有显示器都有覆盖层窗口（延迟显示）；`region_local_for_monitor` = 各图标 hit rect 的并集 + 拖动中 cursor 所在显示器的 ghost hit rect；`sync_overlays_visibility` 设置 `SetWindowRgn` 并按区域有无显示/隐藏；每次拖动 mousemove（即使同显示器）都重算区域与 ghost 位置（窗口区域同时裁剪分层窗口内容）。
- **拖动**：`WM_LBUTTONDOWN` 命中 hit rect 记录 `grab_offset` 并 `SetCapture`（按下视觉）；`WM_MOUSEMOVE` 超过 5 DIP（按按下显示器 scale）进入拖动，关闭可见弹窗（`popup_coordinator.visible_folder().is_some()` → `close_popup`），启动 40ms `TIMER_DRAG` 轮询 Esc；拖动中 ghost 绘制于 cursor 所在显示器；`WM_LBUTTONUP` 拖动结束 → `drop_drag_at`；未拖动且同图标内抬起 → `handle_tile_click`；`WM_CAPTURECHANGED`/Esc → 取消并重绘原位；`drop_drag_at` 流程：设备/缩放 → 读取最新布局（降级/占用）→ 工作区夹紧 + 最近空闲格（占用 = 非 EasyFolder 视图项 + 其它 EasyFolder 位置 + 仅存在于 positions 的项）→ 同格直接返回 → `move_item` → 按结果更新 `positions` + `persist_fallback_for` → `refresh_inner`（先更新位置状态再重绘，无旧位置残影）。
- **同步**：`TIMER_ZORDER` 在 Z 序修正后执行 `sync_layout_if_changed`（前台/Win+D 事件）：比较 view HWND、imageSize、spacing、flags、sort_columns、`ShowSuperHidden`、可见 EasyFolder 位置/新增可见项/缺失位置，任一变化触发 `ui_refresh`。
- **`ensure_icons`**：收集 `(key, path, px)` 缺失项 → STA `extract_icons` → `insert_rgba`；缺失/失败/夹具把 `PH_FOLDER` 占位图写入同一键。跨显示器拖动 ghost 若尺寸未缓存则临时占位。
- **M3/M4 兼容**：`tile_rect` 返回真实图标矩形；`drop_drag_over/leave/drop` 改按 hit rect 命中，Toast 锚点使用图标矩形；点击语义（开/切换/关）与右键菜单保持不变。

### 17.5 生命周期与锚点

- `desktop/mod.rs`：`Registry.hidden_icons: Vec<HiddenSnapshot{folder_id, path, restore_attrs, saved_pos}>`（UI 线程每次刷新/恢复后写入）；`DesktopService::restore_real_icons()` 同步调用 `shell::restore_and_reposition` 并清空快照；`shutdown()` 先恢复再投递 `WM_APP_SHUTDOWN`。
- `tray::quit_app` 既有顺序（transient/picker/popup → `desktop.shutdown()` → flush → remove tray → exit）无需改动即获得同步恢复；`lib.rs` 的 `RunEvent::Exit` 增加 `restore_real_icons()` 兜底。
- `windows/popup_geometry.rs`：`TileAnchor` 增加 `height_dip`；`popup.rs::anchor_and_work` 传 `rect.height`；移除 `TILE_HEIGHT` 依赖与 `tile_width_px`；重命名/Toast 通过 `rect_anchor` 自动使用真实图标宽高。

### 17.6 验证与遗留

- `cargo test`：**137 passed / 0 failed**（比对阶段 1 的 126 基线：新增 layout 9、shell 4、render 5、ui 5，移除旧固定网格/磁贴渲染测试；`shell::read_layout` 为只读真实视图探测，无 Explorer 会话时容忍 Err）。
- `pnpm typecheck`、`pnpm build`：通过（121.37 kB JS / 15.00 kB CSS）。
- `--fixtures --debug` 启动冒烟（`EASYFOLDER_FIXTURES=1`）：日志确认模拟网格位置（DIP x=21，y=1/84/167/250）、覆盖层创建/显示/置于 Progman 上方；截屏确认 66px 图标 + E 徽标 + 白色两行标签渲染正确。未触碰真实 Shell/桌面属性。测试后恢复 Win+D 窗口并结束进程。
- **未做真机验证**：真实桌面上的隐藏/恢复/拖动回写/退出/崩溃恢复/Explorer 重启/`ShowSuperHidden`/自动排列/多显示器/`pnpm tauri build`；本机真实桌面无 EasyFolder 且真实配置仍为 v1，启动真实实例会触发旧配置迁移与桌面改动，留待阶段 3 经确认后执行。
- 已知限制（详见 `handoff-repositioning-phase2.md` §5）：`GetSpacing` 单一步长（混合 DPI 副屏以最终 Explorer 位置为准）、跨 scale ghost 占位图、自动排列+隐藏模式不写回、隐藏项定位需临时反隐藏（最多约 1.5s）、恢复轮询上限约 2s、标签/徽标视觉待真机截图微调。

---

## 18. 阶段 3 准备记录（2026-12-23）：文档同步 + 发布构建验证

> 对应交接：[handoff-repositioning-phase2.md](./handoff-repositioning-phase2.md) §3；验收清单：[09-qa-release.md](./09-qa-release.md) §6。

### 18.1 文档同步（v0.2）

- `docs/03-foundation-config.md`：更新为 v0.2 工程现状——ConfigStore v2（仅 settings）、`config.legacy.json` / `config.unsupported.json` / `config.corrupt-*` 恢复、实际目录树（`desktop/shell.rs`、`layout/render/ui`、`windows/*`、`util/com`）、隔离 fixtures（4 个真实 EasyFolder 在 `<fixtures>/Desktop`）、启动/退出编排（DesktopService、崩溃恢复、退出同步恢复 + `RunEvent::Exit` 兜底）、日志/错误、验收基线。
- `docs/04-reference-launch-core.md`：重写为真实文件夹 + 方式 A 模型——桌面扫描/注册表、创建/重命名/回收站删除（无撤销）、`reorder_items`、`set_popup_size`、`update_desktop_fallback`、`folder_detail`；`add_paths`（`.lnk`/`.url` 字节复制、其余 `IShellLinkW` 生成 `.lnk`、去重键、冲突命名 `名称 (2)`、嵌套拒绝）；`remove_items`（快捷方式删除 / 普通项回收站）；`scan_lnk` / `parse_url_target` / `create_lnk_file`；`launch_item` / `open_item_location` 与错误映射；icons（128px、缓存键、占位图）；状态评估；迁移（`links/` 缓存 / `originPath` / 名称清洗 / 失败计数）；目录监听（`FindFirstChangeNotificationW` + 内容签名）；测试清单与实际实现对齐。
- `docs/08-app-picker-v1.1.md`：更新为 v0.2——`shellApp` 以 `shell:AppsFolder\<AppId>` 的 `.lnk` 快捷方式实现（真实目录条目、分类为 `link`、非文件系统 `targetPath` → `unknown`、去重按 target、图标复用 `icons\` 缓存、移除即删 `.lnk`、无撤销）；取消 `ItemRef` / `iconCache` / 撤销令牌描述；明确 1.1 延后、v1.0 四个命令返回 `not_implemented`。
- `docs/09-qa-release.md`：重写为 v0.2——质量策略（临时目录 + mock 回收站 + 桌面红线）、DoD、门禁（阶段 0–3）、与动态壁纸共存 C1–C14（加入隐藏/恢复/无双图标/退出恢复）、系统级测试矩阵（自动化 137 项 + `--fixtures` 冒烟）、**阶段 3 真机验收清单**（交接 §10 全项 + 阶段 2 增补：`ShowSuperHidden`、自动排列/排序、崩溃恢复、Explorer 重启、拖动持久化、跨屏、DPI、动态壁纸；含前置备份/属性残留检查 PowerShell 命令）、性能目标、打包发布清单（卸载保留 `%LOCALAPPDATA%\EasyFolder` 与桌面真实文件夹）、已知限制（12 条）、风险登记、阶段 3 准备状态。
- `docs/README.md` 文档地图标注 03/04/08/09 为 v0.2；根 `README.md` 进度更新为「阶段 3 准备中 + NSIS 已构建 + 真机待确认」。

### 18.2 发布构建验证

- `cargo test`：137 passed / 0 failed（无代码改动，回归）。
- `pnpm typecheck`、`pnpm build`：通过（121.37 kB JS + 15.00 kB CSS）。
- `pnpm tauri build`：通过——前端 dist 构建 + Rust `release` profile（约 1m32s）+ `makensis`；产物 `src-tauri/target/release/bundle/nsis\EasyFolder_0.1.0_x64-setup.exe`（2.37 MiB，x64，NSIS currentUser，WebView2 downloadBootstrapper）。未在干净 Win11 虚拟机做安装 / 升级 / 卸载冒烟（留待发布前）。

### 18.3 阶段 3 待执行（需用户确认，会触碰真实桌面）

- 按 `docs/09-qa-release.md` §6 真机验收：前置备份（`%LOCALAPPDATA%\EasyFolder` 备份 + 桌面属性快照）→ 启动真实实例（会触发 v1 配置迁移并创建真实文件夹）→ 逐项勾选 6.2–6.8 → 退出 / 崩溃恢复与残留属性检查 → 收尾清理测试文件夹。
- 遵循约束：Explorer 重启单次且间隔 > 30 秒；`ShowSuperHidden`、自动排列 / 排序、显示隐藏文件等开关测后恢复；不触碰原文件。
- 真机验收通过后：按 §7 性能目标记录测试报告、按 §8 发布清单在干净虚拟机做安装包冒烟、更新 `handoff-repositioning-phase3.md` 与 `decisions.md` 收尾记录。

---

## 19. 阶段 3 真机验收与修复记录（2026-12-23）

> 对应报告：[qa-phase3-device-report.md](./qa-phase3-device-report.md)；验收前备份：`%USERPROFILE%\EasyFolder-qa-backup\EasyFolder-20261223-201157`。

### 19.1 真机验收（单显示器 200% 缩放，Windows 11 24H2）

- 使用 `pnpm tauri build` 产出的 release 实例（`--debug` + `EASYFOLDER_LOG=debug`）在真实桌面执行验收清单（docs/09 §6）。验证通过：旧配置 v1→v2 迁移（`config.legacy.json` + 2 个真实文件夹）、隐藏属性 `HIDDEN|SYSTEM` (0x16) 与桌面图标级渲染（66px 图标 + E 徽标 + 标签）、单击打开/切换/外击关闭弹窗（下方优先、底部/边缘上翻与夹紧）、右键菜单（打开 / 重命名 / 删除整个真实文件夹进回收站）、拖动 + 网格吸附 + 空闲格避让 + `SelectAndPositionItems`/`SaveViewState` 回写 + fallback 持久化、Esc 取消、托盘左键显示/隐藏（属性恢复 0x10 / 重新隐藏 0x16）、外部内容添加与条目启动（`notepad.lnk` 启动 Notepad 并关闭弹窗）、外部新建/改名/删除 EasyFolder 同步、Explorer 单次重启（Z 序重排 + 视图 HWND 变化重同步）、`ShowSuperHidden=1` 降级、自动排列降级、托盘退出恢复（2/2）、任务管理器强杀后的崩溃恢复（fallback 位置恢复 + 重新隐藏）、`--autostart` 不显示任何临时窗口且前台保持 `Progman`、空闲 10s CPU 增量 0.000s / WorkingSet 79.0 MB / Private 26.2 MB。
- 未能真机验证（见报告 §4）：外部 OLE 拖放（合成输入无法可靠触发 Explorer OLE 拖拽，`drop` 代码未改动）、多显示器/混合 DPI/分辨率变化、动态壁纸共存 C1–C14、桌面图标大/中/小切换与按名称排序、原生选择器 `pick_and_add` 流程、干净 VM 安装/卸载冒烟。

### 19.2 验收发现并修复的问题（`desktop/render.rs`、`desktop/ui.rs`）

1. **标签字体 DPI 二次缩放**：PMv2 感知进程中 `SPI_GETICONTITLELOGFONT.lfHeight` 返回已按系统 DPI 缩放的值（本机 200% 为 -24），旧逻辑当作 DIP 再乘显示器 scale → 48px 字号，5 字名称被挤成 2 行且字形重叠。修复：`load_label_font` 用 `GetDpiForSystem()` 把 `lfHeight` 归一化回 DIP（`(-lfHeight) / (sys_dpi/96)`），移除 `label_font_px` 占位函数；新增回归测试 `cjk_folder_name_fits_one_line_at_200_percent`（24px/148px 下「新建文件夹」须单行）。
2. **降级透明命中区无法命中**：layered window（`UpdateLayeredWindow`）中 alpha=0 像素鼠标完全穿透，`ShowSuperHidden=1` 降级时 `hit_only` 清空表面导致点击/拖动直达原生图标。修复：`hit_only` 图标在命中格内绘制 alpha=1 的不可见填充（`Canvas::fill_rounded_rect(..., [0,0,0,1])`）；测试改为断言命中格内 alpha=1、格外 alpha=0、最大 alpha=1。修复后降级模式点击开弹窗、拖动由覆盖层接管并走 `move_item` 可见路径（不临时反隐藏）。
3. **自动排列/排序降级策略调整**：原实现保持隐藏图标，自动排列重排可见图标后覆盖层位置陈旧且与真实图标重叠。修复：`reconcile_real` 新增 `degrade_visible` 状态——`ShowSuperHidden=1` 或 `layout.writeback_degraded()`（auto-arrange/sort）时恢复隐藏的真实图标，覆盖层只绘制透明命中区并跟随从视图读取的真实位置；拖动仍返回 `Degraded` 跳过写回（`drop_drag_at` 以真实位置回填）；自动排列关闭后重新隐藏并恢复正常覆盖绘制。
4. **隐藏项与可见项同格冲突**：自动排列开启再关闭后，隐藏 EasyFolder 的跟踪位置可能与 Explorer 重排后的可见图标同格（真机出现覆盖图标压在其它桌面图标上）。修复：`repair_hidden_conflicts` 在隐藏分支刷新时检查每个隐藏项位置是否与可见桌面项冲突（`|Δx|<pitchX && |Δy|<pitchY`），冲突则用 `shell::move_item` 将隐藏项迁到最近空闲格（临时反隐藏 → 定位 → 重新隐藏）并更新 `positions` / `desktopFallback`。真机验证：把一个可见桌面项移入隐藏格后触发 watcher 刷新 → 日志 `conflicts … re-homing to (1392, 334)` → `re-homed hidden folder … to (1392, 334)`，fallback 更新 col9/row2，其它桌面项不受影响。
5. **健壮性改进**：`persist_fallbacks` 在隐藏/降级分支结束后统一执行（降级拖动、原生重排也会同步 fallback）；`TIMER_RETRY` 在 Z 序重试成功后调用 `sync_layout_if_changed()`，使 Explorer 重启后的视图 HWND 变化无需等待下一次前台事件即可自动重同步。
6. **构建产物注意**：直接 `cargo build --release` 的 exe 不会嵌入前端（弹窗加载 devUrl → 127.0.0.1 拒绝连接）；发布必须使用 `pnpm tauri build` 的输出。

### 19.3 回归与现场还原

- `cargo test`：**138 passed / 0 failed**（无警告）；`pnpm typecheck`、`pnpm build` 通过；`pnpm tauri build` 通过（NSIS `EasyFolder_0.1.0_x64-setup.exe`，2.38 MiB）。
- 现场还原：桌面测试文件夹（QAFolder、新建文件夹）移入回收站；`%LOCALAPPDATA%\EasyFolder` 从验收前备份恢复（config v1、2 空文件夹）；桌面图标位置用验收前 61 项快照还原并复核 diff 0；`ShowSuperHidden=0`、自动排列关闭（flags 0x40200224）、无残留进程；QA 日志另存 `%USERPROFILE%\EasyFolder-qa-backup\qa-easyfolder.log`，截图/脚本在 `%TEMP%\ef-qa\`。

---

## 20. 拖动流畅度与残影修复记录（2026-12-23）

> 对应交接：[handoff-drag-smoothness.md](./handoff-drag-smoothness.md)；报告：[qa-drag-smoothness-report.md](./qa-drag-smoothness-report.md)；设计更新：[05-desktop-tile-layer.md](./05-desktop-tile-layer.md) §2 / §4 / §5.3 / §9。

### 20.1 根因与修复

1. **逐帧全屏重绘 + 动态区域（A/D）**：`desktop/ui.rs` 新增独立拖动 ghost 分层窗口（复用窗口类 `EasyFolder.TileOverlay`，懒惰创建、空闲隐藏、置于覆盖层组上方且永不置顶）：拖动开始渲染一次约 `pitchX × cellHeight` 的精灵并显示，拖动中每个 `WM_MOUSEMOVE` 只 `SetWindowPos`，跨显示器几何/缩放变化时才重绘该小表面；基础覆盖层仅在拖动开始移除原图标、结束/取消恢复/落点重绘一次；`region_local_for_monitor` 不再包含 ghost，拖动期间不再调用 `SetWindowRgn`。`desktop/zorder.rs` 新增 `place_window_above_overlays`。
2. **渲染热路径（A/G）**：`desktop/render.rs` 新增按图块精灵缓存 `RenderResources::tile_sprites`（key = 图标键 / 名称 / scale / 尺寸 / 步长 / 状态标志 / 主题）；`render_tile_cell` 在单元格大小的缓冲上绘制状态底板 + 图标 + 徽标 + GDI+ 标签并缓存；`render_overlay` 改为 `buf.fill(0)` + 逐 tile `blit_premultiplied` 拷贝精灵；新图标脉冲动画（`highlight > 0.01`）绕过缓存逐帧渲染；`layout::cell_height_px` 统一 cell 高度计算。
3. **松手阻塞（B/E）**：`drop_drag_at` 用释放光标重算 `release_float = cursor - grab_offset`（不再用可能滞后的 `drag.float_abs`）；先用缓存占用格（`reconcile_real` 记录的 `desktop_item_abs` + 其它 EasyFolder 位置）即时计算落点、更新 `positions` 并轻量重建/重绘（无 Shell 调用），再把 `read_layout + 占用计算 + shell::move_item` 交给 `state.com.spawn` 异步执行；结果通过 `Arc<Mutex<Vec<DropCompletion>>>` 队列 + `WM_APP_DROP_DONE` 回投 UI 线程。成功且落点=预览时不再触发全量 `refresh_inner`，仅写 `desktopFallback` 并刷新 registry 隐藏快照（保证退出恢复位置正确）；落点不同时轻量重绘；降级/失败才刷新；`drop_in_flight` 计数串行化在途写回，结束后经 `resume_deferred_work` 补做延后的刷新/布局同步。
4. **反隐藏闪影（C）**：`shell::move_item` 恢复 `HIDDEN|SYSTEM` + `SHChangeNotify` 后、`SetRedraw(true)` 前用轻量 `view_contains_path` 轮询（`wait_for_view_item_gone`，最长约 380 ms）确认条目已离开视图枚举；固定 `sleep(80ms)` 改为 `wait_for_item_position`（命中目标或连续两次稳定即返回，约 16–30 ms）。
5. **拖动期间阻塞式同步（F）**：`sync_layout_if_changed` 与 `TIMER_REFRESH` / `TIMER_SYNC` 在 `drag.is_some()` 或 `drop_in_flight > 0` 时分别置 `layout_sync_pending` / `refresh_pending` 并跳过，恢复后重新排定去抖定时器；`TIMER_ZORDER` 的 `do_zorder_fix` 同时校正 ghost 位置；`tick_animation` 在拖动中不提交基础覆盖层重绘。
6. **ghost 清理与状态收敛**：`refresh_inner` 在拖动失效或 `tiles_visible=false` 时隐藏 ghost；`WM_CAPTURECHANGED` / Esc / `WM_APP_SHUTDOWN` 隐藏 ghost；`rebuild_tiles_light` 用上次 `folders` 快照重建 tiles、registry（`display_tiles` + `hidden_icons.saved_pos`）并同步区域/重绘。

### 20.2 验证

- `cargo test`：**142 passed / 0 failed**（基线 138 + 新增 4：`desktop::render::tests::{tile_sprites_are_cached_per_state_and_skip_hit_only, cell_sized_ghost_render_matches_full_surface_crop}`、`desktop::ui::tests::{release_float_uses_release_cursor_and_not_stale_move, drop_target_snaps_release_point_to_nearest_free_grid_cell}`；扩展 `layout::hit_rect_covers_icon_and_two_label_lines_within_cell` 的 `cell_height_px` 断言）；`cargo check` 无警告。
- `pnpm typecheck`、`pnpm build` 通过；`pnpm tauri build` 通过（NSIS `EasyFolder_0.1.0_x64-setup.exe`，2.39 MiB）。
- `--fixtures --debug` 拖动冒烟：日志确认 `drag ghost window created`、`drag ghost … (150×140 px, scale 2)`、`drop … cursor=(1000,600) last_float=release_float=(967,567) moves=19 avg_move_us=764`、`fixture drag: moved folder … locally to (942,500)`（符合 150×166 网格；平均每次鼠标移动处理 0.764 ms，含首帧 ghost 精灵生成）；进程正常结束。
- 未执行真实桌面模式人工体感回归（本次未触碰真实桌面配置与布局；需按 docs/09 §6.1 备份后由真机验收执行，步骤见 QA 报告 §3）。

### 20.3 回归风险与约束

- 覆盖层仍永不 TOPMOST、不进入桌面窗口树、不调整其它进程窗口 Z 序；ghost 使用同一窗口类并置于覆盖层组上方、普通窗口下方；不抢焦点、不进任务栏 / Alt+Tab。
- 新增辅助 ghost 窗口空闲时隐藏，不注册拖放；退出 / `WM_APP_SHUTDOWN` 隐藏。
- 拖动中不再维护 ghost 的窗口区域（鼠标已被 `SetCapture` 捕获，命中不依赖区域）；`ShowSuperHidden=1` 降级模式仍显示 ghost 反馈，落点走 `Degraded` 刷新路径。

---

## 21. 全局设置界面与自定义文件夹图标（2026-12-23）

> 需求：新增全局设置界面（同步影响所有简易文件夹外观）：弹窗圆角 / 直角、界面主题（跟随系统 / 浅色 / 深色 / 景深 / 透明）、弹窗内图标大小，并附加强用功能（专属文件夹图标、开机自启、恢复默认外观）；将根目录 `FolderIco.jpg` 转换为桌面文件夹 `.ico` 并应用到 EasyFolder 创建的文件夹。契约更新见 [02](./02-architecture-and-contracts.md) §3/§5/§7、[01](./01-product-spec.md) §1–§3/§7/§11、[06](./06-popup-window.md) §3.1/§3.3、[07](./07-tray-dialogs-toast.md) §1–§3。

### 21.1 设置模型与后端

- `core/model.rs`：`AppSettings` 新增 `theme: UiTheme`（`system|light|dark|depth|transparent`，默认 `system`）、`popup_corners: PopupCorners`（`rounded|square`，默认 `rounded`）、`grid_icon_size: u32`（默认 48，夹紧 `32..72`）、`custom_folder_icon: bool`（默认 `true`）；新增 `SettingsPatch` 局部更新负载。旧 v2 配置缺字段时由 `serde(default)` 填默认值，不升版本号。
- `settings.rs`：`update_settings` 校验/夹紧并原子持久化；`autostart` 先写注册表；`customFolderIcon` 变化时对全部 EasyFolder 应用/移除图标；发布 `DomainEvent::SettingsChanged` 并调用 `state.notify_settings_changed()` 全局 `emit("settings:changed")`。`apply_folder_icons_on_startup` 在启动扫描/迁移后同步全部已有文件夹。
- `core/folder_icon.rs`：内置 `resources/easyfolder-folder.ico`；`ensure_folder_icon` 幂等写入 `.easyfolder\easyfolder.ico` + `desktop.ini`（UTF-16 LE BOM，`[.ShellClassInfo] IconResource=.easyfolder\easyfolder.ico,0`，标记 `; EasyFolder custom icon`），设置 `desktop.ini` 为 Hidden+System、文件夹加 Read-only，并 `SHChangeNotify(SHCNE_UPDATEITEM, PATHW|FLUSH)`；已有非本应用 `desktop.ini` 绝不覆盖；`remove_folder_icon` 只移除带标记的 `desktop.ini`/图标并清除 Read-only；相对路径在重命名后仍有效。
- `core/folders.rs`：`create_real_folder` 新建后应用图标；外部 watcher 发现新 EasyFolder 时按设置应用/移除图标；`is_reserved_name` 同时屏蔽 `.easyfolder` 与 `desktop.ini`，弹窗列表与 ContentSignature 不再把 `desktop.ini` 当条目。
- `desktop/ui.rs`：`icon_key` 改为 `ef:{ico|std}:{path}`，设置切换时自动重新从 Shell 提取新图标并重建精灵。
- `windows/settings.rs` + capability：新窗口 label `settings`（720×680 DIP，居中，不置顶、不因失焦关闭，关闭仅隐藏复用）。**首次创建在后台线程执行**（同步 IPC/托盘回调中创建 WebView2 窗口会阻塞事件循环）；`capabilities/default.json` 加入 `settings`。托盘新增「设置…」项（`tray.settings`）。
- IPC：`get_settings` / `update_settings` / `open_settings` / `close_settings`；事件 `settings:changed`（全局）。

### 21.2 前端

- `shared/appearance.ts` + `mountWindow.ts`：所有窗口挂载前 `get_settings` 应用外观并监听 `settings:changed`；`applyAppearance` 设置 `<html data-theme>`、`--ef-radius-window`（12px / 0px）、`--ef-grid-icon`（32–72px）并跟随系统主题变化。
- `shared/styles/tokens.css`：重写为 `data-theme` 四套完整 token：`light`、`dark`、`depth`（半透明深蓝玻璃 + 光斑渐变 + 文字阴影）、`transparent`（低不透明度底色 + 文字阴影/描边）；新增 `--ef-panel` / `--ef-window-bg` / `--ef-panel-shadow` / `--ef-input-bg` 等，弹窗菜单与拖拽浮层使用 `--ef-panel` 保证可读性。
- `settings/SettingsRoot.vue`：设置界面包含外观（5 主题卡片、边角分段、图标大小滑块 32–72 实时预览）、桌面文件夹（专属图标开关 + 图标预览）、通用（开机自启、恢复默认外观）；乐观预览 + 后端返回校准，失败回滚并提示；状态 pill「已保存」；`Esc` / 关闭按钮隐藏窗口；标题区可拖动。
- 弹窗：`TitleBar.vue` 增加设置齿轮按钮（`open_settings`）；`FolderItem.vue` / `FolderGrid.vue` 图标尺寸与最小列宽改用 `--ef-grid-icon`；`RenameRoot.vue` / 面板壳层适配 `--ef-window-bg` / 阴影 / 主题文字变量。
- 文案：`copy.ts` 新增 `tray.settings`、`popup.settings`、`settings.*`；`copy.rs` 新增 `TRAY_SETTINGS`。类型与 IPC 包装：`types.ts` / `ipc.ts` / `windowLabels.ts` 同步。

### 21.3 图标转换（FolderIco.jpg → ICO）

- 1024×1024 JPEG：四角泛洪去除白底（阈值 28）生成透明 alpha；裁切蓝色文件夹主体（排除右下角水印，内容 bbox 约 787×756）、加 8% 留白居中为正方形；Lanczos 输出多尺寸 ICO（16/24/32/48/64/128/256，`src-tauri/resources/easyfolder-folder.ico`，约 51.5 KB）；另存 256 PNG 预览 `src/assets/easyfolder-folder.png` 供设置界面展示。

### 21.4 验证

- `cargo test`：**149 passed / 0 failed**（新增 `model::app_settings_defaults_and_roundtrip_appearance`、`folder_icon` 3 项、`folders::new_folder_gets_custom_icon_and_desktop_ini_is_not_an_item`、`settings` 2 项；更新 `references` 目录计数排除 `desktop.ini`）；`cargo check` 无警告。
- `pnpm typecheck`、`pnpm build` 通过；`pnpm tauri build` 通过（NSIS `EasyFolder_0.1.0_x64-setup.exe`，2.49 MiB）。
- `--fixtures --debug` release 冒烟（未触碰真实桌面/配置）：
  - 启动日志 `folder icon: startup sync enabled=true changed=4 failed=0`；夹具文件夹出现 `desktop.ini`（属性 `0x26` Hidden+System）与 `.easyfolder\easyfolder.ico`，文件夹属性 `0x11`（DIRECTORY+READONLY）；`SHGetFileInfo` 抽取图标像素为蓝色（`91,151,221`）。
  - 弹窗标题栏齿轮 → 日志 `settings: window created and shown`，弹窗失焦正常关闭；设置窗口截图确认 5 主题卡片 / 边角 / 滑块 / 图标预览 / 专属图标开关布局正常；关闭隐藏、再次打开日志 `settings: window shown (reused)`。
  - 点击「浅色」→ `config.json` 更新 `theme:"light"` 且设置窗口即时切浅色；点击「景深」→ `theme:"depth"` 深蓝玻璃视觉；点击「透明」→ `theme:"transparent"`；点击「直角」→ `popupCorners:"square"`；滑块值 64 → `gridIconSize:64` 且预览图标变大；关闭专属文件夹图标 → `customFolderIcon:false`、日志 `applied changed=4 failed=0`、4 个夹具文件夹的 `desktop.ini`/`easyfolder.ico` 被移除；重新打开 → `changed=4` 恢复；「恢复默认外观」→ `theme:"system", popupCorners:"rounded", gridIconSize:48`。
- 未在真实桌面模式执行最终人工验收（避免未备份触碰真实桌面与配置）；真机建议：确认资源管理器中 EasyFolder 真实文件夹显示专属蓝色文件夹图标、运行期覆盖图标提取到该图标（叠加既有 EasyFolder 徽标）、切换主题 / 边角 / 图标大小后弹窗即时变化、关闭专属图标后真实文件夹恢复系统默认图标。

### 21.5 已知限制

- `depth` / `transparent` 的 `backdrop-filter` 在 Tauri 透明 WebView2 窗口中对桌面背景的模糊效果取决于 WebView2 合成（通常不会模糊窗口外桌面）；两种主题仍通过半透明底色与渐变提供景深 / 通透观感，文字保持高对比。
- 已有非本应用 `desktop.ini` 的 EasyFolder 文件夹不会强制覆盖图标（保留用户自定义）；`.ico` 随文件夹内的 `.easyfolder` 移动，跨机器复制文件夹同样有效。
- 设置窗口首次打开需冷启动 WebView2，约需数百毫秒；首次创建走后台线程避免阻塞主线程。

---

## 22. 弹窗条目拖出到桌面与复制快捷方式到桌面（2026-12-23）

> 契约更新：[02](./02-architecture-and-contracts.md) §7.1–§7.2、[01](./01-product-spec.md) §7.3/§11、[06](./06-popup-window.md) §3.5/§3.8。

### 22.1 后端

- `core/model.rs`：新增 `DesktopExportResult { desktopName, desktopPath }`。
- `core/references.rs`：
  - `move_item_to_desktop(folder_id, item_id)`：校验条目后把真实条目从 EasyFolder 文件夹 `fs::rename` 到桌面顶层（保持文件名，不删除/不覆盖）；检测用户桌面 + 公共桌面（fixtures 模式除外）同名冲突，冲突返回 `DUPLICATE_NAME` 并保留原条目；更新 `meta.updatedAt`、从 `meta.itemOrder` 移除该条目、更新缓存、发布 `ItemsChanged` 与 `folder:updated`（reason `remove`），并向 Shell 桌面发送更新通知。
  - `copy_item_shortcut_to_desktop(folder_id, item_id)`：保留文件夹内原条目不动；`.lnk` / `.url` / `.appref-ms` 原样复制文件到桌面，其它文件/文件夹在 STA 池用 `IShellLinkW` 生成指向真实路径的 `.lnk`；桌面（含公共桌面）重名时使用 Windows 风格 `名称 (2)` 后缀（`unique_name`），不覆盖。
  - 新增单元测试：`move_item_to_desktop_moves_file_and_prunes_item_order`、`copy_shortcut_to_desktop_keeps_original_and_uses_windows_suffix`。
- `ipc/commands.rs` + `lib.rs`：注册 `move_item_to_desktop`（同步）与 `copy_item_shortcut_to_desktop`（`spawn_blocking` 异步）。

### 22.2 前端

- `popup/components/FolderItem.vue`：`pointerdown` 时在条目根元素上 `setPointerCapture`，`pointerup` / `pointercancel` 释放；修复了拖拽移出窗口后收不到 `pointerup` 的问题，且不改变普通点击/双击的点击目标。
- `popup/components/FolderGrid.vue`：拖拽时指针离开网格会清空 `dragTargetIndex`（避免误触排序）；`pointerup` 判定视口坐标是否在弹窗 `[0, innerWidth) × [0, innerHeight)` 之外：
  - 窗口外松手（默认）→ `move_item_to_desktop`：把条目移动到桌面并刷新列表；
  - 窗口外松手且按住 Ctrl → `copy_item_shortcut_to_desktop`：保留原条目并复制快捷方式到桌面；
  - 窗口内松手 → 继续原有内部排序逻辑。
- `popup/components/ContextMenu.vue`：项目菜单新增「复制快捷方式到桌面」「移到桌面」（与「从文件夹移除」分组）。
- `popup/stores/folder.ts`：新增 `moveItemToDesktop` / `copyShortcutToDesktop`，成功刷新/提示 `popup.toast.moved_to_desktop` / `popup.toast.shortcut_copied`，失败用后端错误文案提示（同名冲突/权限/快捷方式创建失败）。
- `shared/types.ts` / `ipc.ts` / `copy.ts`：同步新类型、命令包装与文案 key。

### 22.3 验证

- `cargo test`：**151 passed / 0 failed**；`pnpm typecheck` / `pnpm build` 通过；`pnpm tauri build` 通过（NSIS `EasyFolder_0.1.0_x64-setup.exe`，2.50 MiB）。
- `--fixtures --debug` release 运行时验证（自动化鼠标/键盘）：
  - 打开「学习资料」弹窗后，把 `说明.txt` 从弹窗内拖到弹窗外的桌面区域松手 → `说明.txt` 出现在夹具桌面顶层、从 `学习资料` 中移除，弹窗保持打开并显示内联提示「已移到桌面：说明.txt」；日志与文件系统一致。
  - 右键 `子文件夹` → 菜单显示「打开 / 打开所在位置 / 复制快捷方式到桌面 / 移到桌面 / 从文件夹移除」；键盘选择「复制快捷方式到桌面」→ 夹具桌面生成 `子文件夹.lnk`，`学习资料/子文件夹` 原目录保留，提示「已复制快捷方式到桌面：子文件夹.lnk」。
- 真实桌面实例已使用新构建重启，6 个已整理 EasyFolder 位置与覆盖图标正常（`hidden=6`）；其它桌面项不受影响。

### 22.4 说明与限制

- 拖出到桌面通过文件系统移动完成，桌面图标由 Explorer 放入下一个空闲网格位（不会精确落在鼠标松手坐标）；若拖放目标是桌面以外的窗口，松手仍按“拖出弹窗”处理并把条目移到桌面。
- 「移到桌面」遇到桌面同名项目时不会覆盖或重命名，直接拒绝并提示；仅在「复制快捷方式到桌面」时自动使用 `名称 (2)` 后缀。
- Ctrl + 拖出弹窗与右键「复制快捷方式到桌面」等价；仅对 `.lnk` / `.url` / `.appref-ms` 原件按字节复制，其余文件/文件夹生成新的 `.lnk` 指向原件，原本体始终保留。

---

## 23. 重启后位置重排 & 复制快捷方式图标丢失修复记录（2026-12-24）

> 对应交接：[handoff-restart-reorder-and-copy-icon.md](./handoff-restart-reorder-and-copy-icon.md)（问题 B P0 / 问题 A P1）。本次只做代码修复与自动化验证，**未重启系统、未触碰真实桌面布局**；真机重启/拖动测试由用户执行。

### 23.1 问题 B：重启后 EasyFolder 位置被重排（P0）

- `desktop/shell.rs`：`restore_and_reposition` 改为逐项校验（`RestoreItemOutcome` / `RestoreOutcome`）：
  - 记录每项 `attrs_restored`、`seen_in_view`、`positioned`、`save_view_state_ok`、`final_pos`、`matches_saved_pos`（±2 px）、`rehidden`、`error`；`ok()` 要求属性已恢复且（有 `saved_pos` 时）已定位、`SaveViewState` 成功、最终位置与保存位置一致；
  - `SaveViewState` 后轮询 `GetItemPosition` 直至收敛再读回校验（替换固定 60 ms sleep）；
  - 新增 `RestorePolicy::{RehideOnFailure, KeepVisibleOnFailure}`：退出/会话结束/崩溃恢复失败时把文件夹重新设回 `HIDDEN|SYSTEM`，让下次启动走已验证的「崩溃恢复 + desktopFallback」路径；视图不可用且需要定位时直接保持隐藏；
  - 日志改为真实结果：`desktop: {context}: total=… attrsRestored=… seen=… positioned=… saveViewState=ok|failed|n/a matched=… failed=… rehidden=…`，失败项逐条 warn（不再把属性恢复数当成功）。
- `desktop/restore_state.rs`（新增）+ `<data_dir>\desktop-restore-state.json`：仅记录**已验证恢复成功**的 `folderId → { path, pos, restoredAt }`；失败不覆盖历史标记，文件夹消失时在启动阶段清理。启动纠偏规则：
  - 仅当（a）标记位置 = `desktopFallback`（上次干净恢复）、（b）没有其它可见 EasyFolder 仍在自己的 fallback 上（否则视为用户手动移动）、（c）所有位移项的实际位置正好是桌面「最先 N 个空闲网格」（列优先、按占用排除非 EasyFolder 项，`layout::grid_cells_col_major`）时，判定为 Explorer 重启重排并 `SelectAndPositionItems + SaveViewState` 拉回 fallback；
  - 目标格被其它桌面项占用 → `FreezeFallback`（不覆盖旧 fallback）；其它情况 `AdoptLive`（用户合法移动，更新 fallback）。
  - 现场数据验证特征：14 个非 EasyFolder 项占满 col0 row0–8 + col1 row0–4 后，6 个重排文件夹落在 col1 row5–8 + col2 row0–1，与规则完全吻合。
- `desktop/mod.rs`：`restore_real_icons`（托盘退出 / `RunEvent::Exit` 兜底）改用 `RehideOnFailure`，详细日志 + 更新恢复标记；仅从隐藏快照移除已校验恢复的项，失败且仍隐藏的项保留以便安全网重试 / 下次启动崩溃恢复。
- `desktop/ui.rs`：
  - 控制器窗口新增 `WM_QUERYENDSESSION`（提前同步恢复并返回 TRUE）/ `WM_ENDSESSION` 处理，调用 `restore_for_session_end`：在 Explorer 仍可用时完成恢复、校验、记录标记，失败项保持隐藏并留在 registry 供 `RunEvent::Exit` 重试；
  - 启动首轮 `reconcile_real`：崩溃恢复改用逐项校验（失败的隐藏项在 overlay 中按 fallback 位置继续跟踪）；随后执行启动 fallback 纠偏；自动排列/排序降级时不做位置纠偏；重建/刷新布局并用权威布局更新 `positions`；清理失效标记；
  - `UiState.fallback_frozen`：未解决/纠偏失败的文件夹禁止 `persist_fallbacks` 覆盖历史 `desktopFallback`，仅在用户显式拖动成功（`apply_drop_completion`）时解除并写回新位置。
- `desktop/shell.rs` 新增 `notify_desktop_item_created`（`SHCNE_CREATE` + `FLUSH` 后补 `SHCNE_UPDATEDIR`），供问题 A 使用。

### 23.2 问题 A：复制快捷方式到桌面偶发默认图标（P1）

- `core/references.rs`：
  - `.lnk` 复制改为重建：`read_lnk_payload`（`scan_lnk` 扩展读取 `iconLocation/iconIndex/description/showCmd/hotkey`）→ 路径规范化（`%VAR%` 展开；相对 target / workingDirectory / icon 以源 `.lnk` 目录为基准转绝对；图标相对路径找不到时回退目标目录，仍找不到则省略让 Shell 从目标推导）→ `create_lnk_from_payload`（`SetPath/SetArguments/SetWorkingDirectory/SetIconLocation/SetDescription/SetShowCmd/SetHotkey/Save`）；无法解析（URL / `shell:` / 无文件系统目标）或重建失败时回退字节复制；
  - `.url` 复制：`rewrite_url_icon_bytes` 仅当 `IconFile=` 为相对路径（或 `%VAR%`）时改写为绝对路径并保持 UTF-16LE BOM / UTF-8 BOM / UTF-8 编码与 CRLF；绝对路径或非 UTF-8 字节流按原字节复制；
  - 普通文件/文件夹生成 `.lnk`（`create_lnk_file`）：显式 `SetWorkingDirectory(target 父目录)`；对 exe/com/dll/ico/scr/cpl 设置 `SetIconLocation(target, 0)`，文档/文件夹不设图标以保留系统关联/文件夹图标；
  - `copy_item_shortcut_to_desktop` 增加 info/warn 日志：`folder / item / method (rebuilt-lnk|copied-verbatim|url-normalized-icon|new-lnk) / target / icon / dest / elapsed_ms / error`；复制完成后调用 `shell::notify_desktop_item_created(dest)`（`SHCNE_CREATE|SHCNF_FLUSH` + 目录刷新），替代仅 `SHCNE_UPDATEDIR`。
- 新增单元测试覆盖：`create_lnk_file` 工作目录与 exe 图标、`.lnk` 相对路径/图标解析与重建、`.url` 相对 `IconFile` 改写与编码保持、普通 exe 复制生成含图标/工作目录的 `.lnk`。

### 23.3 验证与待用户真机确认

- `cargo test`：**165 passed / 0 failed**（151 基线 + 14 新增：`restore_state` 6、`layout::grid_cells_col_major`、`shell::restore_outcome_only_counts_verified_positions_as_ok`、`references` 6）；`cargo check --all-targets` 无警告。
- `pnpm typecheck`、`pnpm build` 通过；`pnpm tauri build` 通过（NSIS `EasyFolder_0.1.0_x64-setup.exe`，2.55 MiB）。
- 未执行真实桌面/系统重启/真实快捷方式复制验证（按要求不触发系统重启、不触碰真实桌面）；用户真机回归建议：
  1. 将 6 个 EasyFolder 拖到右下角 → 托盘退出 → 查看日志 `desktop: exit restore: ... positioned=6/6 saveViewState=ok matched=6/6 failed=0` → 重启系统 → 启动后日志无 `matches restart-reflow`（位置未变）；若出现重排，应能看到 `startup: folder … matches restart-reflow … restoring fallback` 并拉回右下角；
  2. 带应用直接重启：应出现 `desktop: session ending — restoring …` 且 `session-end restore … failed=0`；若失败应看到 `rehidden=true` 且重启后由 `crash recovery` 还原；
  3. 退出后在资源管理器手动移动某个 EasyFolder → 启动应用：日志 `startup: adopting live position …`，图标停在手动位置且 fallback 更新；
  4. 连续复制任意条目到桌面 20 次（含 `.lnk` / `.url` / 普通 exe / 文件夹）：桌面图标与源条目一致，无默认通用图标；日志可定位每次 `method` 与图标路径。
- 已知限制：重启重排特征依赖 `desktopFallback` 记录与「最早空闲格」集合匹配，极端情况下（单文件夹用户恰好把图标手动拖到最早空闲格）可能被判定为重排并拉回 fallback；多显示器按主显示器优先、再按位置排序的填充顺序模拟。
