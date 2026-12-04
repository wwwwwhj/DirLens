# V0.1 实施与验收进度

执行第 00–07 轮。实施依据为 `docs/implementation-plan.md`，原始 `docs/windows-folder-inspector-codex-plan.md` 保留且内容相同。

**Windows x64 安装版和便携版的发布及主要使用流程均为 `PASS_WINDOWS`。独立的 SDK 极端状态用例为 `BLOCKED_ENV`。第 08 轮未启动。**

## 实际环境

2026-12-04（北京时间）。Windows 11 x64 10.0.22631，Intel Core i9-13900HX（24 核、32 线程）、31.8 GiB RAM，两块 NVMe SSD，C、E 为 NTFS。PowerShell 7.6.0，Rust MSVC 1.98.1，VS Build Tools 18.10.12201.205，Node 24.19.0，npm 12.0.2，WebView2 149.0.4022.80。实际原生验收在用户 Windows 桌面运行，进程非管理员。Everything 默认实例通过 SDK2 返回 1.4.1.969、数据库已就绪、目录大小和属性索引均未启用。具体结果仍可能返回属性。

隔离执行身份下初次真实 SDK 测试返回 `ipc_unavailable`，普通用户桌面直接查询成功。隔离环境的 npm 用户级缓存不可写，Cargo 的 Schannel 请求缺凭证。构建使用仓库私有 npm/Cargo 缓存；Cargo 下载缺失条目时从官方 crates 索引与分发端点获取，锁文件仍使用 crates.io 来源，未改用户级配置或 Git 设置。真实数据与合成数据的运行记录分开。

## 各轮记录

| 轮次 | 本轮实现 | 实际命令、结果和限制 |
| --- | --- | --- |
| 00 环境与约定 | 初始化目录，复制执行方案到指定路径，固定 Tauri 2.12、React 19、TS 6、Vite 8 和 SQLite 依赖。 | `rustc -Vv`、`rustup show`、`node -v`、`npm -v`、`vswhere`、`Get-Process Everything`，以及用户会话的 `Get-CimInstance`、`Get-PhysicalDisk`、`Get-Volume`。`PASS_WINDOWS`。用户 Everything 配置和 Git 设置保持原样。 |
| 01 桌面骨架 | 具有中文三栏、类型化 IPC、本地窗口权限与无远程页面能力的 Tauri 程序。debug 明确标识合成数据并隔离数据目录。 | `npm run typecheck`、`cargo check --locked --offline`、Tauri 的 x64 `build --ci --no-bundle`。前端构建 `PASS_LOGIC_ONLY`，发布 WebView2 与真实 IPC `PASS_WINDOWS`。Vite 报告主 JS chunk 约 747 kB。 |
| 02 Everything | 只加载应用资源中的官方 x64 SDK2。单一线程、消息窗口、非阻塞回复、代次、超时和同窗口替代取消。 | `cargo test --manifest-path src-tauri/Cargo.toml --locked --offline real_sdk_queries_scopes_and_replaces_pending_reply -- --ignored --nocapture`。`PASS_WINDOWS`。并发 C/E 查询分别首批 1,024 条，总数310,083 / 444,441；测试当天实际索引了中文、空格、emoji、超过 260 UTF-16 单元的仓库测试路径并逐宽字符对照。验证了缺 SDK、空结果、大小未索引、默认 IPC 缺失、替代查询收到回复和新查询可用。当前索引加载中、已启用大小索引和客户端不响应的实机分支 `BLOCKED_ENV`。 |
| 03 库存和分页 | 目录级 SQLite、短事务、快照与 revision、范围校验、页限 200 和 512 KiB、虚拟树与表、取消保留旧快照。 | `cargo test --manifest-path src-tauri/Cargo.toml --locked --offline` 中的范围/游标/重启测试 `PASS_LOGIC_ONLY`。发布 EXE 真 C 盘范围、`C:\Windows` 子目录、翻页/筛选、取消、重启 `PASS_WINDOWS`。树每分支预览 40 项，其余在中栏分页。快照记录一次采集窗口内的索引可见数据。 |
| 04 软件清单 | Known Folders、HKLM/HKCU 两种注册表视图、当前用户 AppX/MSIX 以及多源证据。 | 便携版和安装版通过 Rust IPC 分别读取 607 和 608 条 Windows 登记，`C:\Windows` 返回 `FOLDERID_Windows` 来源与保护策略。`PASS_WINDOWS`。当前账户之外的包、便携程序和未报告的安装路径可能缺失。 |
| 05 规则与标注 | 21 条具官方来源的内置规则、独立归属/用途/建议、冲突和未知；本地标注带观察时间及按需身份复核。 | Rust 的路径边界、用途继承、候选冲突回归 `PASS_LOGIC_ONLY`。实际目录说明和 UI 保存标注、重启读取 `PASS_WINDOWS`。历史身份无法验证时标为待确认。 |
| 06 报告和基线 | 选中目录或完整快照报告、CSV 公式前缀处理、应用占用、日志轮转、缓存上限。 | `node scripts/windows-flow.mjs … real` 操作真实 Windows 保存对话框，写出并检查 JSON/CSV，`PASS_WINDOWS`。显式 debug fixture `node scripts/windows-flow.mjs … fixture` 采集 100,000 条并仅渲染 15 条、分页 200 条，`PASS_LOGIC_ONLY`。初版 310,083 条的 SQLite 占约 513 MiB，随后按快照去重重复证据并复测两代。 |
| 07 发布与总验收 | 交付 Windows x64 安装包和便携包，附官方 SDK2 x64 DLL 及许可。 | `node node_modules/@tauri-apps/cli/tauri.js build --ci --no-bundle`；`scripts/package-portable.ps1`；`scripts/package-installer.ps1 -MakeNsis <makensis.exe>`；在解压位置执行 `scripts/windows-flow.mjs … real`，执行 `scripts/verify-installer.ps1`。便携和当前用户安装、DLL 核对、Windows WebView2、完整流程及卸载均 `PASS_WINDOWS`。Tauri CLI 默认 NSIS 工具链本次 `BLOCKED_ENV`。官方工具传输超时，官方插件压缩包哈希匹配但被 Windows 防护拦截。发布安装包使用本机现有 NSIS 3.11 和项目的简短安装脚本，使用系统已有的 WebView2。 |

纯逻辑回归四项通过，原生 SDK 测试随后单独在桌面运行通过。`cargo fmt --check`、`cargo clippy --locked --offline -- -D warnings`、`npm run typecheck` 均通过。两次原生导出自动化初次失败于 Windows 保存对话框控件识别，改用精确 Win32 控件后，实际便携版报告与重启成功。

## 性能基线和复测

| 实测指标 | 便携版 `PASS_WINDOWS` | 安装版 `PASS_WINDOWS` |
| --- | --- | --- |
| 首次可操作 / 首批目录可见 | 1.28 s / 2.09 s | 1.50 s / 2.09 s |
| 首轮 310,083 个目录 / 同范围再次采集 | 36.26 s / 35.42 s | 36.96 s / 33.50 s |
| 搜索输入到结果 / 取消后端状态可见 | 413 ms / 150 ms | 426 ms / 139 ms |
| 重启到界面可操作 | 1.07 s | 0.89 s |
| 一份完整快照的 SQLite / 两份完整快照的 SQLite | 433.7 MiB / 870.0 MiB | 433.7 MiB / 870.0 MiB |

证据去重将同规模首份数据库从约 513 MiB 降到 433.7 MiB。快照最多保留四份完整版本，SQLite 页面预算约 2 GiB。达到数据库上限或分页索引变化时保留上份有效缓存。原生 SDK 测试已确认替代回复；完整流程中的取消发生在批次间，因此采用 `cancelled_between_batches`。合成 100,000 条的最终 debug 采集为 3.94 s，首页 200 条、DOM 渲染 15 条，状态为 `PASS_LOGIC_ONLY`。

便携版完整验收采了 53 个进程样本，覆盖两轮采集、浏览和导出。应用峰值常驻约 78 MiB，WebView2 同时常驻合计峰值约 474 MiB，Everything 样本峰值约 621 MiB。样本窗口首末 CPU 累计差值分别约 5.09 s、0.50 s、24.19 s。应用 I/O 读写分别约 1.39 GiB、1.99 GiB，WebView2 约 10.3 MiB、10.2 MiB，Everything 约 613 KiB、63 KiB。进程传输字节数包含缓存及 IPC，Everything 数值混有同期后台活动。首轮与复采时间反映整条数据通路，筛选时延包含输入防抖和采样间隔。

临时记录及截图包含本机数据，只保留在 `.work/windows-portable-final`、`.work/windows-installer-final`、`.work/windows-synthetic-final`。验收脚本和口径见 `docs/verification/windows.md`。

## 发布产物

- `artifacts/folder-inspector-0.1.0-windows-x64-setup.exe`，3,181,802 字节。SHA-256 `026d184bc3936eb41dd614ed60144d4a301af10bb622623933d4dfb724022523`。
- `artifacts/folder-inspector-0.1.0-windows-x64.zip`，包含已验收的同一应用二进制与 SDK2 资源。SHA-256 `35f00142571ef555182d36c790ca8cf9c0b556a9f6bd1ad799a18f9eb0b1f865`。

安装器和应用均未签名。已验收 Windows 11 x64 的普通用户桌面；其他 Windows 版本、命名实例、Lite、自定义 IPC 条件和其他 SDK 极端状态不作通过结论。安装版本依赖系统已安装 WebView2。

## 下一阶段入口

使用独立测试账户或 VM 补验当前索引加载中、启用目录大小索引和客户端无响应等环境用例。完成剩余门禁后，以 `docs/implementation-plan.md` 第 08 轮作为 V0.2 入口，仅开始清理计划预览。
