# V0.1 实施与验收进度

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
