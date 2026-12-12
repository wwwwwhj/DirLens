# 目录说明器实施与验收进度

## 2026-12-13 · V0.7.4 复审修订

针对 2843afa 复审。多步读取在同一 SQLite 事务内完成，目录翻页按新版本的游标恢复。软件占用按原始路径区分大小写，增长按产品 ID 分组。目录列表保留路径识别标记。采集任务异常退出时将采集中快照标记为失败。

本轮 Rust 测试 44 项通过，5 项默认忽略。全目标 Clippy 严格检查和前端构建通过。Windows 10 万目录合成验收通过，新增检查覆盖第 129 个子目录保存标注后的选中行和详情恢复。未运行真实 Everything、回收站和安装器流程。

## 2026-12-13 · V0.7.4 审查修订

基于提交 07101e6，统一快照增长与软件占用的候选裁决，修正目录采集截断、补算大小写冲突、跨页选择、预览过期和路径定位。重新识别使用独立写连接，保留事务回滚。Windows 验收流程使用隔离设置，关闭自动补算以验证手动流程。

补充包移除了开发机专用 npm 路径，Codex 运行时父目录以 followup 包为准。下方历史验收数量仅对应当时版本。回收站缺少显式配额时继续保守限制，原因和处理方法见 README。

本次验证通过前端生产构建、Rust 41 项测试和 Clippy 全目标零警告检查。另有 5 项默认忽略的实机或交互测试未运行。Windows 调试版使用 100,000 条合成目录完成手动补算、分页、主题切换、标注保存、取消与重启恢复，结果为 `PASS_LOGIC_ONLY`。本轮未验证真实 Everything、原生回收与安装卸载。34 个命令在构建清单、注册表、窗口权限和前端调用中一致。362 条内置规则与 199 条补充规则的 ID 无重复。

保留已核验的版本限定路径，避免扩大到未经核验的版本。补充包与内置包有三个目标重合，删除建议均为禁止删除，覆盖范围或说明不同。保留原始计划和设计文件。SDK 回复使用随机 ID 降低猜测风险，未把它视为发送方身份认证。

## V0.1 实施与验收进度

执行第 00–07 轮。实施依据为 `docs/implementation-plan.md`，原始 `docs/windows-folder-inspector-codex-plan.md` 保留且内容相同。

**V0.1 Windows x64 安装、便携版和三项 SDK 补验均为 `PASS_WINDOWS`。第 08 轮已实现只读清理计划预览。**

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

## V0.1 收尾时的下一阶段入口

第 09 轮的回收站执行、确认收据及逐项复核属于下一阶段。第 08 轮的候选清单仅供预览，后续执行阶段须由后端保存计划并复核文件身份及状态。

## 2026-12-05 里程碑与补验

- `master` 的本地里程碑为 `96127cf`。已核对安装包、便携包和实施方案的哈希。仓库原始方案副本及 IDE 配置保留在提交之外。
- 使用普通用户桌面复跑 `cargo test --manifest-path src-tauri/Cargo.toml --locked --offline real_sdk_queries_scopes_and_replaces_pending_reply -- --ignored --nocapture`，`PASS_WINDOWS`。Everything SDK2 实际返回 1.4.1.969，C 和 E 分别可见 310,359 与 444,528 个目录，两者各返回 1,024 条首批结果。缺 SDK、目录大小未索引、空结果、Unicode 长路径和同窗口替代取消通过。
- 创建临时 Windows 桌面后，两次启动独立的 Everything 1.4.1.1032 便携副本，均未出现可连接的默认 IPC 窗口。`Get-VM` 返回当前账号权限不足。索引加载中、启用目录大小索引、客户端无响应仍分别为 `BLOCKED_ENV`。已结束本次启动的测试副本，既有实例运行正常。
- 新增 `scripts/verify-everything-edge.ps1` 和受控状态原生测试。默认测试四项、全目标 Clippy 和 PowerShell 语法检查通过。脚本在现有桌面实际检测到已有默认实例并拒绝启动第二个客户端，此保护为 `PASS_WINDOWS`。三个受控状态尚未在独立环境运行，第 08 轮仍未启动。

## 2026-12-05 SDK 补验通过及第 08 轮

用户退出平时使用的客户端后，在原普通用户桌面和同一 Windows 11 x64 主机启动仓库自己的 Everything 1.4.1.1032 便携副本。运行 `pwsh -NoProfile -File scripts/verify-everything-edge.ps1 -PortableExecutable .work/portable-index/Everything.exe -Output .work/sdk-edge-interactive`。`.work/sdk-edge-interactive/sdk-edge.json` 记录三项均为 `PASS_WINDOWS`。

| 补验 | 实机结果 |
| --- | --- |
| 数据库加载中 | 约 129 ms 后观察到 `loading`，版本可读，`dbLoaded=false`。 |
| 目录大小启用 | 约 6.72 s 后观察到 `ready` 和 `folderSize=true`，查询的自建目录返回 4,096 字节。 |
| 客户端无响应 | 暂停测试副本的 IPC 线程，约 828 ms 后返回 `unavailable` 和 `ipc_unavailable`。随后恢复线程并退出该副本。 |

第 08 轮首批采用一条规则 `npm-debug-logs-v1`，仅处理当前用户 Windows 默认 npm 日志目录的 `*-debug-0.log` 文件。保留最新一份以及创建或修改未满 30 天的文件。其他候选规则需要独立核实目录、重建或保留条件，本轮减少规则数量。计划记录快照代次、规则版本、NTFS 卷和文件身份、时间、属性及逻辑字节。计划五分钟过期，生成期间快照变化会取消返回。界面只提供预览，后端未注册确认、回收或删除命令。

`cargo test --manifest-path src-tauri/Cargo.toml --locked --offline` 五项通过。第 08 轮的 `windows_preview_fixes_candidates_and_excludes_unsafe_paths` 在 Windows 自建临时目录与独立 SQLite 记录上通过，覆盖保护及非精确路径、真实 junction、硬链接、写占用、旧规则、重复输入、逻辑字节和预览后新增。Windows 文件系统部分为 `PASS_WINDOWS`，目录记录由测试创建。`cargo clippy --manifest-path src-tauri/Cargo.toml --locked --offline --all-targets -- -D warnings` 和 `npm run build` 通过。

使用 `node node_modules/@tauri-apps/cli/tauri.js build --ci --no-bundle` 生成第 08 轮 Windows x64 EXE，将 EXE 和同级 `vendor` 目录打成独立便携包 `artifacts/folder-inspector-plan-preview-windows-x64.zip`，SHA-256 `b0428dba437f2a7700931fb820a29da7c0b93d79307915ce490da19ee5aaf53d`。解压后的发布版执行 `node scripts/windows-flow.mjs .work/round08-preview-package/folder-inspector.exe .work/windows-round08-preview-retry real`，结果 `PASS_WINDOWS`。首次回归期间真实索引变动，应用正确发布了部分状态，完整流程断言因未取得完整快照失败。一次重试完成双次采集、浏览、标注、两个本地报告、取消和重启，首轮真实 C 盘 310,498 项。通过实际 Tauri IPC 检查了保护目录被跳过、旧版本拒绝、执行命令不可调用。本机当前用户没有默认 npm 日志目录，符合条件的正向候选清单以真实 Windows 临时文件测试验证，未用真实用户日志走查正向界面。

## 2026-12-10 阶段二 M1–M5 · V0.2.0

验收在普通 Windows 11 x64 用户桌面运行，Node 24.19.0。真实流程启动从最终便携 ZIP 解压的 Release EXE，连接 Everything 1.4.1.969 的默认实例。SDK 报告文件大小已索引，目录大小及属性索引关闭。本轮使用本地依赖缓存，`Cargo.lock`、`package.json` 和 `package-lock.json` 的 SHA-256 保持原值。

| 阶段 | 实施和最终验收 |
| --- | --- |
| M1 · 容量与零扫盘占用 | Win32 列出 3 个驱动器。SDK2 查询 C/E 首批各 2,048 条，C 盘下一批 16,384 条用时 25 ms，替代回复通过。C 盘根目录直接文件 5 项、`C:\Windows` 40 项、`C:\Program Files` 1 项，含中文、空格及 `&` 的自建路径直接文件分页通过。SQLite v2 使用 WAL，维护父目录索引、大小状态与三份完整快照上限。`PASS_WINDOWS`。 |
| M2 · 知识库与归因 | Schema 2、规则版 `2026.12.10.2`，共 332 条规则。组件 Trie、文件归因、系统保护、SQLite v2→v3 和分类去重合计均通过。Release 归因基准处理 100,000 条合成路径用时 78 ms。归因基准 `PASS_LOGIC_ONLY`，真实 C 盘统计 `PASS_WINDOWS`。 |
| M3 · 树形工作台 | 原地展开目录与直接文件、键盘、两种分页、单位、百分比、详情证据、明暗主题、筛选、JSON/CSV 和标注重启均通过。Release `PASS_WINDOWS`。Debug fixture 100,000 条采集用时 5.675 s，采样时 DOM 挂载 24 行，含预渲染行，`PASS_LOGIC_ONLY`。 |
| M4 · 回收站 | `C:\Users` 显示系统组件、用户内容、不可删除。有大小的垃圾视图将占用最大结果放到首位。真实 WebView2 验证保护目录空计划、无效收据、陈旧快照与未公开命令均被拒绝。真实回收仅在专用原生测试执行，20 字节文件收到非空回收站项证据，原样还原，残留 0 项。占用、身份变化、缺回收标志、取消及预览后新增文件均通过保护断言。`PASS_WINDOWS`。 |
| M5 · 打包 | `npm run typecheck`、`npm run build`、Rust fmt 和全目标 Clippy 通过。默认 Rust 测试 14 项通过，4 项默认忽略，其中两项真实 SDK 测试和一项专用回收测试分别运行通过。离线 Release 构建、ZIP 解压、EXE 与三份 SDK 资源哈希核对均通过。本机 NSIS 3.11 构建安装包成功。 |

### 同机前后性能与占用

| 实测项 | V0.1 便携版基线 | V0.2 解包 Release | 变化 |
| --- | ---: | ---: | ---: |
| 首次可操作 | 1.28 s | 0.917 s | 约快 28% |
| 采集开始到首批目录可见 | 2.09 s | 0.701 s | 约快 66% |
| C 盘完整目录采集 | 36.262 s / 310,083 项 | 11.995 s / 314,828 项 | 耗时降低约 67% |
| 首份完整采集缓存 | 433.7 MiB | 333.0 MiB | 减少约 23% |
| 搜索输入到结果出现 | 413 ms | 423 ms | 增加 10 ms |
| 重启到界面可操作 | 1.07 s | 0.648 s | 约快 39% |
| 从文件索引补算目录大小 | — | 7.702 s / 1,164,588 条文件记录 | V0.2 新增 |

两次采集的索引内容随时间变化。V0.1 缓存值来自当时发布首份快照的测量，V0.2 值取首份发布后和补算前的 SQLite、WAL 与 SHM 合计 349,167,616 字节。搜索时间包含防抖及采样间隔。补算后发现 320 个非重叠顶层候选，合计 5,368,880,756 逻辑字节。

### 知识库覆盖率

以两次便携版完整 C 盘快照为分母，对验收 SQLite 只读聚合，仓库仅记录计数。

| 指标 | V0.1 · 21 条规则 / 310,083 项 | V0.2 · 332 条规则 / 314,828 项 |
| --- | ---: | ---: |
| 带至少一条内置规则证据 | 19 项 / 0.006% | 288,419 项 / 91.61% |
| 用途已知 | 19 项 / 0.006% | 8,127 项 / 2.58% |
| 归属有证据或线索且无冲突 | 12,685 项 / 4.09% | 197,394 项 / 62.70% |
| 至少一个维度有结构化分类 | — | 214,042 项 / 67.99% |

规则证据包含父目录保护和归属上下文；其中 139,638 项分类为系统核心或系统组件。垃圾 2 项、疑似垃圾 6,898 项、可重建缓存 207 项、日志或临时文件 148 项。规则证据与分类覆盖率衡量解释数据，清理可执行性由四项受控策略和逐项复核另行决定。

### V0.2.0 发布产物

| 产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `artifacts/folder-inspector-0.2.0-windows-x64.zip` | 4,833,615 | `413d17fca6b29b99b80e06526a34376109be4769f82e57f432366a36c15012a0` |
| `artifacts/folder-inspector-0.2.0-windows-x64-setup.exe` | 3,396,595 | `51c0ec0c6220bf107049de168d12410d75ca8119aec29e255beeefc61cc305af` |

解包后核对 `folder-inspector.exe` 的文件产品版本为 0.2.0，SHA-256 为 `d09f76d55f044c51adc5cf93028dadee72aae2a4858e3c1063cb2617010f7646`。`Everything64.dll` SHA-256 为 `81b5be18126acd2c2b913f8f4a821e476b18393cdd3debd03387c50afd8db88f`，`LICENSE.txt` 和 `NOTICE.md` 也与仓库资源逐一匹配。

### 验收范围与本机收尾

- 两份聚合日志和三张验收截图保留在 `.work/m5-verify/`，本轮解包、WebView2 配置、导出文件与 SQLite 均已清理。此前的验收档案和离线构建缓存保留。
- 安装器已构建，未在本轮普通账户写入安装登记或开始菜单。本轮独立默认实例受控状态测试为 `BLOCKED_ENV`，现有真实会话用于常规验收，未替换用户运行的 Everything 实例。早期受控补验另见上文。
- Vite 仍提示主 JS chunk 超过 500 kB，npm 仍提示现有 `ELECTRON_MIRROR` 配置键。构建通过，发布文件未签名。
- 复现命令和验收边界见 [Windows V0.2 验收矩阵](verification/windows.md)。

## 2026-12-10 · AI 工具与模型目录说明

规则版升级为 `2026.12.10.3`，schema 仍为 2。新增 28 条规则，内置规则总数从 332 增至 360，覆盖 Codex（5）、Ollama（6）、Hugging Face（9）、Playwright（2）、PyTorch（3）、Whisper（1）和 ModelScope（2）；另补充原有 Cursor 混合目录与 User 状态目录的保留指引。用途、删除影响和官方管理方法继续使用原有 `summary`、`impact`、`precondition` 和 `source` 字段展示、保存及导出。

新增规则中 25 条为 `do_not_delete`，3 条为 `official_tool_only`。会话、配置、凭据、模型内容、版本引用、上传暂存和浏览器客户端引用分别解释。模型及数据集不作为垃圾计入清理容量；管理命令只作为指引展示。环境变量及 Python API 的覆盖位置需在实际运行环境人工核对，没有增加路径探测、迁移、命令执行或清理策略。四类清理策略、执行实现及规则匹配生产代码均保持不变。

验证为 `PASS_LOGIC_ONLY`：规则模块 6 项测试、AI 规则清理拒绝测试和现有四类策略边界测试通过，`cargo fmt --check` 通过。仅新增 2 项回归，覆盖路径组件与通配符边界、状态及凭据保护、重解析属性；25 个新增目录规则样例全部被清理授权检查拒绝，分类汇总清理候选为 0。JSON 数量与 UTF-8 检查通过，原有规则仅修改 `cursor-data` 和 `cursor-user`，其余保留。

未执行真实软件清理、官方管理命令或 GUI 验收，也未重新打包发行文件。使用新构建后，已有快照可通过规则管理中的「重新识别当前快照」应用新知识，或重新采集。默认路径、环境变量覆盖和版本差异的边界见 [知识库说明](../rules/README.md)。

## 2026-12-10 · V0.4.0 预览构建

按用户要求将 npm、Cargo、Tauri 及项目锁文件中的版本统一为 `0.4.0`，更新随包 README 和安装验收脚本的默认产物名称。使用已有依赖与本机 NSIS 3.11 构建 Windows x64 便携版和当前用户安装包，包含规则版 `2026.12.10.3` 的 360 条说明规则。

`node node_modules/@tauri-apps/cli/tauri.js build --ci --no-bundle` 通过，覆盖 TypeScript 类型检查、Vite 生产构建和 Rust Release 构建。随后两份打包脚本通过。解压 ZIP 后核对 EXE 的 ProductVersion 与 FileVersion 均为 `0.4.0`，EXE、Everything SDK DLL 及两份许可与构建目录中的文件 SHA-256 全部匹配，随包说明包含正确版本与规则数量。

| 产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `artifacts/folder-inspector-0.4.0-windows-x64.zip` | 5,175,608 | `03ded1df5e25b0b692d6dfbae6982765d37a9568c0dc11d9fe2483bd25790808` |
| `artifacts/folder-inspector-0.4.0-windows-x64-setup.exe` | 3,648,394 | `85f7589288077940840d98a555516dbb97f7c7bcd68ae1b541e4a1711aaa859f` |

已解压的便携程序位于 `artifacts/folder-inspector-0.4.0-windows-x64/folder-inspector.exe`，校验清单为 `artifacts/SHA256SUMS-0.4.0.txt`。本轮未进行实际安装、卸载、GUI 全流程或真实清理验收，未重复上一轮已通过的规则回归。构建仍有现存的 JS chunk 大小和 npm `ELECTRON_MIRROR` 配置提示，产物均未签名。

## 2026-12-10 · V0.5.0 预览构建

本版包含「待解释」页的占用排序、同类子目录合并和从选中路径创建自定义解释规则。TypeScript、Vite 和 Rust Release 构建通过，使用 NSIS 3.11 生成当前用户安装包。便携版解压后核对 EXE 版本为 `0.5.0`，并比对 EXE、Everything SDK 和许可文件的 SHA-256。已启动解压后的 Release 程序，确认「待解释」页可打开，默认按占用降序并启用合并，规则编辑入口可见。

| 产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `artifacts/folder-inspector-0.5.0-windows-x64.zip` | 5,178,872 | `34f7b24114fd08774707254f6257f8ba5ab3b31323690480531d6dfc878ed63c` |
| `artifacts/folder-inspector-0.5.0-windows-x64-setup.exe` | 3,651,715 | `944b46cc910d417953239d019e3e47fc26ff1e493c651c7af6a37aef0037c1c3` |

已解压的便携程序位于 `artifacts/folder-inspector-0.5.0-windows-x64/folder-inspector.exe`。两份产物均为未签名构建，本轮未实际运行安装包。

## 2026-12-10 · V0.6.0 预览构建

本版包含同盘快照对比、目录和软件变化榜，以及仅一次可见的目录列表。TypeScript、Vite 和 Rust Release 构建通过，使用 NSIS 3.11 生成当前用户安装包。已核对便携 EXE 的文件版本和产品版本均为 `0.6.0`，并比对 ZIP 中的 EXE、Everything SDK 和许可文件。使用解压后的 Release 程序和独立合成快照验证了目录去重、软件净增长、可见性变化、手动换选快照和跨盘拒绝。

| 产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `artifacts/folder-inspector-0.6.0-windows-x64.zip` | 5,224,849 | `7faf0ef6e5a257aaeea9a5d3c48fab8e39675742cb2f741d45baf3b214d622c8` |
| `artifacts/folder-inspector-0.6.0-windows-x64-setup.exe` | 3,681,530 | `5b97bafbcfcdab65baab2eb95fd0bc05a4ab4596680efa474c641064335cb4ea` |

已解压的便携程序位于 `artifacts/folder-inspector-0.6.0-windows-x64/folder-inspector.exe`。两份产物均为未签名构建，本轮未实际运行安装包。

## 2026-12-10 · V0.7.0 预览构建

本版包含规则版 `2026.12.10.4` 的 362 条说明规则，补充了 Yarn Classic 缓存和 JetBrains 用户插件子树，并在「待解释」中增加按软件分组。未确认归属的 WSL 目录继续待核验，自动清理范围保持不变。

TypeScript、Vite 和 Rust Release 构建通过，使用 NSIS 3.11 生成当前用户安装包。核对程序的文件版本和产品版本均为 `0.7.0`，ZIP 和安装包提取出的 EXE、Everything SDK 与许可文件均与 Release 构建一致。分别启动两份包解出的程序，以独立的合成快照验证软件分组、清除分组和打开规则草稿。未在当前 Windows 账户实际安装或卸载。

| 产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `artifacts/folder-inspector-0.7.0-windows-x64.zip` | 5,258,268 | `a614ebcde6de63f6d118381a3dbc3a4d8098a518bb0634cc2c40dcf6cbf8163d` |
| `artifacts/folder-inspector-0.7.0-windows-x64-setup.exe` | 3,696,998 | `65376b4aeca9189332ea3960d0784df10b7f31eca824577adbd9b0418a183072` |

已解压的便携程序位于 `artifacts/folder-inspector-0.7.0-windows-x64/folder-inspector.exe`，校验清单位于 `artifacts/SHA256SUMS-0.7.0.txt`。两份产物均未签名。

### 0.7.0 · C 盘快照批量补规则

用 0.7.0 重新识别现有快照，按软件汇总待解释目录；排序时在同组内跳过已被上级覆盖的大小。核对官方资料后，将 21 条规则作为可合并导入的 [0.7.0 补充规则](../rules/verified-windows-0.7.0.json) 保存，并通过应用导入实际用户配置。新规则仅提供说明或保护。

2026 年 12 月 10 日 15:37 的 C 盘快照（ID 5）重新识别完成，目录数仍为 300,924，修订号从 24 更新至 25。按未折叠目录数，待解释从 91,121 条降到 66,553 条；其中 18,060 条由 0.7.0 原有的 Yarn、JetBrains 子树规则解释，6,508 条由本批规则解释。21 条补充规则中，20 条在该快照产生归因，`Writerside2024.3/options` 没有命中。前后清理候选分类路径集合相同，WSL 待核验分支的分类不变。

### 0.7.0 · 按占用和 AI 优先核验

根据同一快照的目录大小倒序与单独的 AI 目录清单，补充 Office 即点即用程序、Codex 运行依赖与应用数据、Devin、Antigravity、Claude Code，以及本机非默认的 npm 缓存。20 条[补充规则](../rules/verified-ai-and-size-windows-0.7.0.json)全部命中；先在相同 Windows 用户的快照副本核验，再通过 0.7.0 合并到本机配置并重新识别原快照。

C 盘快照（ID 5）修订号从 25 更新至 26，目录数仍为 300,924，未折叠的待解释目录由 66,553 条降到 59,568 条，减少的 6,985 条均命中新规则。清理候选路径集合与 WSL 的未确认分类均与修改前一致。

### 0.7.0 · 高占用与 AI 目录第二轮补充

按相同优先级核对 Android Studio、Adobe Camera Raw、Postman、NVIDIA NGX、Codex 旧运行依赖及 Windows 应用包数据，再补充 DaVinci Resolve 的 LUT 和本机调试符号路径。[本批规则包](../rules/verified-followup-windows-0.7.0.json)共 22 条，新增 21 条并更新 1 条既有规则，均在快照中命中。先以当前 Windows 用户身份验证快照副本，再合并到本机并通过 0.7.0 重新识别。

C 盘快照（ID 5）修订号从 26 更新至 27，目录数仍为 300,924，未折叠的待解释目录由 59,568 条降到 58,056 条。清理候选路径集没有变化，WSL 未确认分支的分类与修改前一致。DaVinci Resolve 的 `Support/plugins` 及腾讯、WPS 未核实的大分支继续待解释。

### 0.7.0 · 定向核验微信日志、Resolve 共享组件与 WPSDrive

[三条补充规则](../rules/verified-wechat-resolve-wps-windows-0.7.0.json)分别说明微信 `xwechat/log`、Resolve `Support/plugins` 和 `WPSDrive`。微信只读取文件元数据；Resolve 以本机 Blackmagic Design 安装包文件表核对 44 个文件；WPSDrive 以 Windows 的 `WPSCloudProvider` 登记确认归属。未确认 WPS 文件的同步完成状态，也未触发同步。

以当前 Windows 用户身份在副本验证后，已合并到本机并重新识别原 C 盘快照（ID 5）。修订号从 27 更新到 28，目录数仍为 300,924；未折叠的待解释目录由 58,056 降至 58,050。清理候选路径集合和 WSL 未确认分类均不变。

### 0.7.0 · 微信运行环境和 WPS 扩展组件

根据 C 盘快照优先核对微信 `radium`、`xplugin` 和 WPS `addons`。将 9 条[用途及保护规则](../rules/verified-wechat-wps-extensions-windows-0.7.0.json)合并到本机，规则证据为运行中进程的路径关联、官方组件清单和代表性二进制的有效签名。WPS `listV3` 等证据不足的分支维持原分类。

先以同一个 Windows 用户在快照副本验证，再用 0.7.0 重新识别原 C 盘快照（ID 5）。修订号从 28 更新至 29，目录数仍为 300,924。9 条规则全部命中，未折叠的待解释目录从 58,050 降到 49,697；清理候选路径集合、WSL 分类、微信日志和 WPSDrive 分类均与修改前一致。

### 0.7.0 · 企业微信与 Lenovo 组件

按原 C 盘快照（ID 5）的占用核验 `RoamingAppData/Tencent/WXWork`、`ProgramData/Lenovo/LeAppStore` 和 `ProgramData/Lenovo/LVAPRCU`，将 16 条[说明与保护规则](../rules/verified-wxwork-lenovo-windows-0.7.0.json)合并到本机。核验包括企业微信活动进程及腾讯签名二进制、联想应用商店安装器签名、联想语音本地快搜的安装清单与签名程序，不读取凭据、聊天或数据库内容。

快照副本验收通过后，用 0.7.0 重新识别原快照，修订号从 29 更新到 30，目录数保持 300,924。16 条规则全部命中，未折叠的待解释目录由 49,697 降至 48,630。清理候选路径集合、未确认的 WSL 分支，以及企业微信 `AIModel`、Lenovo `LStoreSoftsCache` 和 `AddinDatas` 的分类均保持不变。

### 0.7.0 · 抖音直播伴侣、CapCut 与夸克

按占用核验 `%APPDATA%\webcast_mate`、`%LOCALAPPDATA%\CapCut` 和 `%LOCALAPPDATA%\Quark`，将 20 条[说明及保护规则](../rules/verified-mate-capcut-quark-windows-0.7.0.json)合并到本机。新增说明涵盖直播礼物动效和应用资源包、CapCut 编辑资源和资源数据库、夸克浏览器配置和智能体运行依赖。未核验具体用途的直播伴侣 `model`、CapCut `Videos` 和夸克智能体 `cache` 未改动。

快照副本验收通过后，用 0.7.0 重新识别原 C 盘快照（ID 5）。修订号从 30 更新到 31，目录数仍为 300,924。20 条规则全部命中，未折叠的待解释目录由 48,630 降至 39,665。清理候选路径集合和未确认的 WSL 分支分类保持不变。

### 0.7.0 · 微信开发者工具、百度网盘与 Devin

按占用核验微信开发者工具的安装组件、代码与插件资料，百度网盘本机模块，以及 Devin 桌面编辑器的缓存、历史、ACP 数据库和诊断日志。29 条规则中，23 条保存在[通用规则包](../rules/verified-devtools-netdisk-devin-windows-0.7.0.json)，6 条只匹配本机微信开发者工具配置目录。应用签名、安装文件和目录结构可核对；未读取本地项目、会话或网盘数据库内容。

以当前 Windows 用户在快照副本验收后，用 0.7.0 将 29 条规则合并到本机并重新识别原 C 盘快照（ID 5）。修订号从 31 更新到 32，目录数仍为 300,924；29 条规则全部命中，未折叠的待解释目录由 39,665 降至 37,785。清理候选路径集合、WSL 分类及保留待核验的相邻分支与修改前一致。

### 0.7.0 · NVIDIA App、Magpie 与 Microsoft Edge

按 C 盘待解释目录占用核验 NVIDIA App 的更新产物、NVIDIA Downloader 的安装工作集、Magpie 的 Codex 会话副本和 Bun 运行时，以及 Edge 的默认配置、持久存储和浏览器组件。33 条规则中，32 条保存在[通用规则包](../rules/verified-nvidia-magpie-edge-windows-0.7.0.json)，另 1 条精确匹配本机核验的 NVIDIA App 安装程序所在目录。依据和边界见[规则说明](../rules/README.md)。

在快照副本验收后，用 0.7.0 合并规则并重新识别 2026-12-10 15:37 的原 C 盘快照（ID 5）。修订号从 32 更新到 33，目录数仍为 300,924。33 条全部命中，共覆盖 3,508 个目录；未折叠的待解释目录由 37,785 降至 34,856。清理候选逐路径比较，新增与移除均为 0；Edge 的 43 个原有缓存或诊断路径、NVIDIA Downloader 的父目录及归属未确认的 WSL 分类均保持不变。

### 0.7.0 · NVIDIA 后端与日志、Magpie 模型列表、Edge Wallet

新增 [9 条规则](../rules/verified-nvidia-backend-magpie-models-edge-wallet-windows-0.7.0.json)，区分 NVIDIA App 的 `NvBackend` 安装程序与用户状态、`UXD` 日志、Magpie 的提供方模型列表，以及 Edge Wallet 的版本化界面资源。通过官方资料、本机签名、文件类型和组件清单核验；未读取 NVIDIA 日志、后端数据库或浏览器付款资料。

快照副本验收通过后，用 0.7.0 合并规则并重新识别原 C 盘快照（ID 5，修订号 33 → 34，目录数仍为 300,924）。9 条规则全部命中，共覆盖 231 个目录；未折叠的待解释目录由 34,856 降至 34,790。清理候选新增和移除均为 0；Edge 原有缓存和诊断路径、未确认的 WSL、`DAO`、`ApplicationState` 和 `Default/EntityExtraction` 分类均未改动。

### 0.7.0 · AppData 中的影刀、OpenFilm 与 LLVM-MinGW

先查 AppData 实际待解释的大子目录。合并的 [12 条规则](../rules/verified-appdata-shadowbot-openfilm-winget-windows-0.7.0.json)说明影刀签名的更新包、Python 依赖和内嵌浏览器组件，OpenFilm 桌面更新目录，以及 WinGet 安装的 LLVM-MinGW UCRT 便携工具链。核验使用厂商资料、安装登记、包签名或更新元数据，不根据更新文件推断可删除状态。

快照副本验收通过后，用 0.7.0 重新识别原 C 盘快照（ID 5，修订号 34 → 35，目录数仍为 300,924）。12 条规则全部命中，266 个目录退出「待解释」：影刀 17、OpenFilm 2、LLVM-MinGW 247。当前用户 AppData 的未折叠待解释目录由 20,118 降至 19,852，全盘由 34,790 降至 34,524。清理候选新增和移除均为 0；其他 WinGet 路径、影刀 `Users` 与原有 CEF 缓存、归属未确认的 WSL 维持原分类。

### 0.7.0 · AppData 中的 Forza Horizon 4、Steam 与 DeepSeek Harness

新增 [16 条规则](../rules/verified-appdata-forza-steam-dsh-windows-0.7.0.json)，核验 Forza Horizon 4 的车辆和赛道图形缓存、Steam 内嵌浏览器的网页及脚本缓存、组件和 IndexedDB，以及 DeepSeek Harness 的桌面更新资料。Forza 程序标记、Steam WebHelper 签名、Chromium 源码、DeepSeek 官方清单和安装器签名用于核对用途；未读取存档或浏览数据正文。

快照副本验收通过后，用 0.7.0 重新识别原 C 盘快照（ID 5，修订号 35 → 36，目录数仍为 300,924）。16 条规则全部命中，30 个目录退出「待解释」：Forza Horizon 4 5 个、Steam 23 个、DeepSeek Harness 2 个。AppData 待解释目录由 19,852 降至 19,822，全盘由 34,524 降至 34,494。清理候选新增和移除均为 0；Steam 的 7 个既有缓存路径、未确认的 WSL 和 Forza 用户存储等分支仍沿用原分类。
