# EasyFolder 开发文档（总览）

> 文档版本：v0.2（2026-12-23 定位重构：真实文件夹 + 路线 B 自绘桌面图标）
> 状态：阶段 0–2 已完成；阶段 3 真机验收已执行（核心链路通过，修复 4 处问题）；阶段 3 遗留的拖动流畅度/残影问题已修复并通过自动化/夹具冒烟（真实桌面人工体感回归待执行，见 [qa-drag-smoothness-report.md](./qa-drag-smoothness-report.md)）；已新增全局设置窗口（主题/边角/图标大小/专属文件夹图标/开机自启）与专属文件夹图标（`FolderIco.jpg` 转换的多尺寸 ICO，见 [decisions.md](./decisions.md) §21）；剩余干净虚拟机安装包冒烟等收尾项（见 [qa-phase3-device-report.md](./qa-phase3-device-report.md)）
> 适用版本：EasyFolder 1.0（应用选择器见 08 文档，属于 1.1）

> 定位重构交接（权威决策）：[handoff-folder-repositioning.md](./handoff-folder-repositioning.md)
> 预研结论（S-B1–S-B6）：[spikes/S-B1-B6.md](./spikes/S-B1-B6.md)
> 阶段 0 + 阶段 1 交接报告：[handoff-repositioning-phase1.md](./handoff-repositioning-phase1.md)
> 阶段 2 交接报告（桌面图标融合）：[handoff-repositioning-phase2.md](./handoff-repositioning-phase2.md)
> 阶段 3 真机验收报告：[qa-phase3-device-report.md](./qa-phase3-device-report.md)
> 拖动流畅度/残影修复报告：[qa-drag-smoothness-report.md](./qa-drag-smoothness-report.md)
> 重启位置重排 & 复制快捷方式图标丢失（已修复并经用户真机确认可用，见 [decisions.md](./decisions.md) §23）：[handoff-restart-reorder-and-copy-icon.md](./handoff-restart-reorder-and-copy-icon.md)

## 1. 项目一句话

EasyFolder 是 Windows 11 桌面上的「简易文件夹」：桌面顶层的一个**真实文件夹**（内含隐藏 `.easyfolder\meta.json` 与指向原目标的 `.lnk` / `.url` 快捷方式），未启动软件时就是普通文件夹；启动后应用在其真实桌面图标位置绘制带 EasyFolder 标识的桌面图标级覆盖层并接管点击 / 拖动 / 右键；单击打开一个轻量小窗口查看和启动内容，双击项目启动，点窗口外部或按 Esc 立即收起。

它不移动、不删除任何原文件；不嵌套、不最小化、不进任务栏和 Alt+Tab，只服务工作时的桌面。

## 2. 已冻结的关键决策（定位重构后）

| 决策点 | 结论 |
|---|---|
| 平台 | 仅 Windows 11 24H2（build 26100）及以上，x64；不管 Windows 10、23H2 及更早版本 |
| 运行形态 | 托盘常驻、无主窗口；桌面覆盖层 + 临时弹窗 + 临时小窗（重命名 / 提示 / 1.1 应用选择器） |
| 产品定位 | EasyFolder = 桌面顶层真实文件夹 + `.easyfolder\meta.json` 元数据；文件夹身份由元数据 `id` 决定，内容由真实目录决定 |
| 收纳模型（方式 A） | 往 EasyFolder 添加文件/文件夹/应用时，在真实文件夹内生成或复制 `.lnk` / `.url` 快捷方式指向原目标；不移动、不删除原文件；软件未运行时可直接在资源管理器使用 |
| 桌面呈现（路线 B） | 真实文件夹图标留在桌面；EasyFolder 运行时用原生覆盖层在真实图标位置绘制同尺寸/同位置/同标签的桌面图标级外观（带 EasyFolder 标识，非预览磁贴），临时隐藏自身真实图标并接管交互；退出/崩溃可恢复 |
| 拖动与位置 | 恢复桌面图标级拖动：松手吸附资源管理器真实网格、选最近空闲格、写回真实头像位置并持久化（`SelectAndPositionItems` + `SaveViewState`） |
| 打开手势 | 默认左键单击（集中配置，后续可改双击） |
| 弹窗行为 | 单例复用、默认 400×340 DIP、可缩放、点击外部关闭（拖入延迟宽限）、无最小化、不进任务栏/Alt+Tab；尺寸写入元数据 `meta.json.popup`，位置不记 |
| 删除语义 | 删除真实文件夹整体移入回收站；无应用内 5 秒撤销；添加/移除快捷方式不提供应用内撤销 |
| 嵌套与最小化 | 不支持嵌套 EasyFolder；弹窗没有最小化；覆盖层和弹窗都不进任务栏、不进 Alt+Tab |
| 桌面层 | 覆盖层用 **Rust 原生分层窗口**实现，按显示器划分；Tauri / WebView2 只负责弹窗、重命名框、提示条、1.1 应用选择器；覆盖层永不置顶，不进入桌面窗口树 |
| 与动态壁纸共存 | 不向 `Progman` 发 `0x052C`、不创建/重挂 `WorkerW`、不修改桌面宿主；只在事件驱动下按需修正覆盖层 Z 序；与用户动态壁纸软件按 09 第 4 节真机验收 |
| 技术栈 | Tauri 2 + Rust（stable，MSVC）+ Vue 3 + TypeScript + Vite + Pinia 为基线；前端框架若更换，Rust 侧契约不变 |
| 创建与重命名 | 首次启动默认真实文件夹 + 托盘「新建简易文件夹」；默认名 `新建文件夹`，重名按 Windows 习惯 `(2)` 递增；右键覆盖图标弹 Tauri 小输入框重命名真实目录（Windows 命名规则 + 1–24 字符上限） |
| 文件添加入口 | 拖到覆盖图标；拖进打开的弹窗；弹窗「+」里的「添加文件…」「添加文件夹…」原生选择器；1.1 增加「添加应用…」 |
| 桌面右键「新建」/个性化 | 暂不做；创建入口保留托盘与首次启动；未来可由 Shell 扩展补充 |
| 应用选择器 | 放在 1.1；1.0 数据模型保留 `shellApp` 类型，不提供入口 |

## 3. 文档地图

| 文档 | 内容 | 主要读者 |
|---|---|---|
| [01 产品规格](./01-product-spec.md) | 用户可见的全部交互、文案 key、边界状态、版本范围（v0.2 定位重构） | 所有模块 |
| [02 架构与接口契约](./02-architecture-and-contracts.md) | 技术栈、窗口清单、Z 序与桌面图标层交互契约、元数据/配置 Schema、IPC 命令 / 事件、错误码、单位约定、预研清单（权威契约） | 所有模块（**权威契约**） |
| [03 基础骨架与配置（M0）](./03-foundation-config.md) | Tauri 工程骨架、IPC 注册、配置存储 v2 / `meta.json`、单实例、日志、Mock 夹具（v0.2） | M0 |
| [04 引用与启动核心（M1）](./04-reference-launch-core.md) | 文件夹/快捷方式核心：真实文件夹管理、方式 A 快捷方式创建/复制/解析/启动、去重、失效、旧数据迁移（v0.2） | Core |
| [05 原生桌面覆盖层（Desktop）](./05-desktop-tile-layer.md) | 原生分层窗口、桌面布局读取、真实图标隐藏/恢复、绘制、命中测试、拖动 + 网格吸附 + 位置回写、Z 序管理器、与动态壁纸共存 | Desktop / Native |
| [06 弹窗（M3）](./06-popup-window.md) | Tauri 弹窗窗口管理（定位 / 尺寸 / 最大化 / 关闭状态机）与 Vue 弹窗 UI（展示真实文件夹条目） | M3 |
| [07 托盘、重命名小窗与提示（M4）](./07-tray-dialogs-toast.md) | 托盘菜单、自启动、首次启动引导、重命名小窗（真实目录）、Toast、原生文件 / 文件夹选择器（创建快捷方式） | M4 |
| [08 应用选择器（M5，1.1）](./08-app-picker-v1.1.md) | `shell:AppsFolder` 枚举、开始菜单 + 商店应用列表、多选、添加（`shell:AppsFolder\<AppId>` 的 `.lnk` 快捷方式）、失效处理（v0.2，延后到 1.1） | M5 |
| [09 测试、验收与发布](./09-qa-release.md) | 测试矩阵、阶段 3 真机验收清单、与动态壁纸共存验收、性能目标、打包发布、已知限制（v0.2） | 集成方 / QA / 所有模块 |
| [阶段 3 真机验收报告](./qa-phase3-device-report.md) | 真机验收逐项结果、发现与修复（4 项）、未验证项、现场还原记录 | 集成方 / QA / 所有模块 |
| [阶段 3 遗留问题：拖动卡顿/残影交接](./handoff-drag-smoothness.md) | 用户真机调试反馈的覆盖图标拖动卡顿/残影：现象、相关代码路径、可能原因排序、测量步骤、修复方向与验收标准 | Desktop / Native |
| [拖动流畅度与残影修复报告](./qa-drag-smoothness-report.md) | 独立 ghost 窗口 / 图块精灵缓存 / 释放光标落点 / 异步 STA 写回 / 反隐藏闪影修复的验证结果与真机待确认步骤 | 集成方 / QA / Desktop |
| [修复记录：重启后位置重排 & 复制快捷方式图标丢失](./handoff-restart-reorder-and-copy-icon.md) | 2026-12-24 用户反馈：复制快捷方式偶发默认图标与重启后 EasyFolder 回左上角；根因分析与交接原文保留，修复已实施并经用户真机确认可用（`desktop/shell.rs` 逐项校验 + 失败重新隐藏 + `WM_QUERYENDSESSION`、`desktop/restore_state.rs` 启动纠偏、`core/references.rs` `.lnk` 重建/`.url` IconFile 规范化/SHCNE_CREATE），见 decisions.md §23 | Desktop / Native |

冲突处理规则：产品行为以 **01** 为准，类型 / JSON / IPC / 窗口名 / 错误码以 **02** 为准。模块文档与 01/02 冲突时，先按 01/02 执行，并由集成方修订文档。定位重构以 `handoff-folder-repositioning.md` 与 01/02 v0.2 为准。

## 4. 模块划分与工作区认领

| 模块 | 范围 | 建议目录（M0 初始化时冻结） | 依赖 | 对应文档 |
|---|---|---|---|---|
| **Core / Data**（M0 + M1） | 工程骨架、共享类型、IPC 注册、设置存储、单实例、日志、真实文件夹扫描与监听、`.easyfolder\meta.json`、创建/重命名/回收站删除、快捷方式创建/复制/解析/去重/启动、旧配置迁移、弹窗图标缓存 | `src-tauri/src/core/{model,config,events,errors,store,folders,references,icons,launch}.rs`、`src-tauri/src/ipc/**`、`src/shared/**`、`src/main.ts` | 无 | 03、04 |
| **Desktop / Native** | 原生覆盖层、桌面 Shell 视图布局读取、真实图标隐藏/恢复、桌面图标级绘制、命中测试、拖动 + 网格吸附 + 位置回写、Z 序 / 桌面宿主管理、显示器与 DPI、目录事件与布局同步 | `src-tauri/src/desktop/**` | Core | 05 |
| **M3 Popup** | 弹窗窗口管理（Rust）+ 弹窗 UI（Vue）：定位到覆盖图标、尺寸写入元数据、最大化、关闭状态机、拖放添加、排序、启动 | `src-tauri/src/windows/popup*.rs`、`src/popup/**` | Core、Desktop | 06 |
| **M4 Tray / Transient UI** | 托盘与自启动、首次启动引导、重命名小窗（真实目录）、Toast、原生文件 / 文件夹选择器（创建快捷方式） | `src-tauri/src/{tray,autostart,copy}.rs`、`src-tauri/src/windows/{rename,toast,picker,transient_geometry}.rs`、`src/rename/**`、`src/toast/**` | Core、Desktop、M3 | 07 |
| **M5 App Picker（1.1）** | 应用枚举、选择器窗口与 UI、`shellApp` 添加与启动 | `src-tauri/src/core/apps.rs`、`src-tauri/src/shell_ui/app_picker*.rs`、`src/app-picker/**` | Core、M3、M4 契约 | 08 |
| **M6 QA / 集成 / 发布** | 集成验收、Z 序与壁纸共存测试、打包发布、文档维护 | 各模块联合，集成方主导 | 全部 | 09 |

目录只是边界约定。**各工作区只改自己名下的目录**；需要改公共契约（`src/shared/types.ts`、`core/model.rs`、IPC 命令 / 事件、错误码、窗口 label）时，先在契约文档提出变更，由集成方合入后其他模块再跟进。M0 初始化仓库时可以把上表细化为实际文件清单。

## 5. 依赖关系与推荐顺序

```text
Core / Data（骨架 / 契约 / 设置 / 真实文件夹 / 快捷方式 / 迁移）
  │
  ├── 弹窗 Popup（Rust 窗口管理 + Vue UI）
  ├── 托盘 / 重命名 / Toast / 选择器
  └── Desktop / Native（读取 core 快照与桌面布局；覆盖层 + 隐藏/恢复 + 拖动回写）
  │
  └── 集成 → QA / 打包 → v1.0
                              │
                              └── 应用选择器（1.1）
```

推荐节奏（定位重构阶段）：

1. **阶段 0（已完成）**：S-B1–S-B6 预研；确认 §11 决策；更新 01 / 02 / 05 / 06 / 07 契约文档。
2. **阶段 1（已完成，2026-12-23）**：Core 真实文件夹管理 / 监听 / 元数据 / 快捷方式 / 迁移 / IPC 类型；弹窗前端与选择器适配；共享类型与 Rust 类型同步（见 `decisions.md` §16）。
3. **阶段 2（已完成，2026-12-23）**：Desktop Shell 视图集成（`desktop/shell.rs`）、真实图标隐藏/恢复与崩溃恢复、桌面图标级绘制（图标+徽标+系统字体标签）、拖动 + 网格吸附 + 位置回写、显隐/退出/Explorer 重启/DPI/`ShowSuperHidden` 降级（见 `decisions.md` §17、`handoff-repositioning-phase2.md`）。
4. **阶段 3（进行中，2026-12-23）**：文档 03/04/08/09 已同步 v0.2；`cargo test` 151 passed、`pnpm typecheck/build`、`pnpm tauri build`（NSIS 2.50 MiB）通过；真机验收核心链路通过并修复 4 处问题（见 `docs/qa-phase3-device-report.md`）；阶段 3 遗留的拖动流畅度/残影问题已修复（见 `docs/qa-drag-smoothness-report.md`、`decisions.md` §20，真实桌面人工体感回归待执行）；全局设置窗口与专属文件夹图标已实现（见 `decisions.md` §21，夹具冒烟通过，真实桌面人工验收待执行）；弹窗条目拖出到桌面（移动）与复制快捷方式到桌面已实现并通过夹具运行时验证（见 `decisions.md` §22）；剩余干净 Win11 虚拟机安装/卸载冒烟、动态壁纸共存（需壁纸软件环境）、多显示器等未测项。

## 6. 所有模块共同遵守的规则

- **不移动、不重命名、不删除任何原文件或原快捷方式。** 写入范围仅限已识别 EasyFolder 真实文件夹内部（`.lnk` / `.url` 副本、`.easyfolder\meta.json`）与 `%LOCALAPPDATA%\EasyFolder\`；删除文件夹/普通条目只移入回收站。
- **桌面图标层最小侵入**：只读读取桌面布局；只对 EasyFolder 自身条目临时隐藏（`HIDDEN|SYSTEM`）与同步位置，必须可恢复、崩溃可恢复；不触碰其它桌面图标或桌面窗口树。
- **前端不直接读写文件系统。** 所有配置、元数据、快捷方式、图标、启动都经 Rust core；前端通过 02 定义的 IPC 命令 / 事件访问。
- **单一写入者。** 所有修改串行经过 core，原子写入，带备份与损坏恢复。
- **覆盖层永不 `TOPMOST`。** 不修改桌面窗口树；不做全局低级钩子的输入拦截；不周期性无条件调整 Z 序。
- **权限保持 `asInvoker`。** 不要求管理员；目标程序需要提权时由系统 Shell 触发 UAC，用户取消不算错误状态。
- **单位统一为 DIP**（设备无关像素），相对各显示器工作区左上角；物理像素换算只在原生层按 Per-Monitor V2 DPI 进行。
- **仅中文界面，文案 key 见 01 第 11 节。** 颜色、间距、圆角基线见 06；v1.0 不做主题设置与毛玻璃。
- **没有网络、没有遥测、没有账号。** 所有数据都在本机 `%LOCALAPPDATA%\EasyFolder` 与桌面 EasyFolder 文件夹内。
- **Tauri WebView 只承载 UI**：弹窗、重命名框、提示条、1.1 应用选择器；不为桌面覆盖层创建 WebView2 实例。

## 7. 术语

| 术语 | 含义 |
|---|---|
| **EasyFolder** | 桌面顶层带 `.easyfolder\meta.json` 的真实文件夹；`folderId` = 元数据 `id`；不能嵌套 |
| **覆盖图标** | 运行期由原生覆盖层在真实文件夹图标位置绘制的桌面图标级 EasyFolder 外观，带 EasyFolder 标识 |
| **弹窗** | 单击覆盖图标后出现的临时 Tauri 窗口：标题栏、最大化 / 还原、关闭，无最小化；展示真实文件夹条目 |
| **项目（条目）** | 真实文件夹顶层的一个条目：`link`（`.lnk` / `.url`）、`file`、`folder`、1.1 预留 `shellApp` |
| **元数据** | `.easyfolder\meta.json`（Hidden+System 目录）：schemaVersion、id、时间、popup、可选 itemOrder、可选 desktopFallback |
| **桌面宿主** | 承载桌面壁纸 / 桌面图标视图的 Explorer 顶层窗口层（不同 Windows 11 版本为 `Progman` 或相关 `WorkerW` 结构）。EasyFolder 只读取、不修改 |
| **普通窗口** | 浏览器、资源管理器、游戏等应用窗口（非置顶、非桌面） |
| **M0–M5 / Desktop** | 03–08 文档对应的开发模块；Desktop 为 05 文档对应的原生桌面覆盖层模块 |
| **1.0 / 1.1** | 1.0 为首个发布版本（无应用选择器）；1.1 增加开始菜单 + 商店应用选择器 |
