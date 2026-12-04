# Windows 目录归属与用途分析工具：Codex 执行方案

版本：1.0  
编制日期：2026-12-04（北京时间）  
技术路线：Tauri 2 + Rust + React / TypeScript  
首发平台：Windows x64  
首个交付版本：V0.1，只读目录说明器  
第二个交付版本：V0.2，有限范围的回收站清理

## 阅读与执行方式

这是一份供 Codex 实施的项目规格与任务队列，不是已实现软件的验收报告。

1. 将本文件放入目标仓库的 `docs/implementation-plan.md`，或直接作为附件交给 Codex。
2. 首次执行范围为第 00–07 轮，完成可运行的 V0.1；连续执行各轮，常规实现选择自行决定。
3. 第 08–10 轮是已经设计好的 V0.2 队列，须在 V0.1 的真实 Windows 验收通过后执行。开发期间允许对真实用户目录进行只读索引、归因和报告；修改、删除、迁移等测试只允许作用于程序创建的专用测试数据。产品使用中对真实用户文件的处理，必须经软件内的具体计划确认。
4. 后续研究项不属于默认开发范围，不能为了“完整”提前塞入首版。
5. 若在已有项目中实施，先读取现有说明和代码，保留用户改动；以下目录组织允许按现有工程调整，产品边界和验收要求不变。

---

## 1. 对两份建议的综合取舍

已阅读用户提供的 [Gemini 分享回答](https://share.gemini.google/zPhjn7FcCgJ2)。其中分层归因、复用 Everything、元数据优先、开源规则参考都具有价值；以下是实施时的取舍，而不是对参考项目的完整代码审计。

| 建议方向 | 本方案决定 |
| --- | --- |
| Tauri / Rust / React | 采用。Rust 负责系统集成与业务判断，React 负责有界数据的展示和交互。 |
| 初期复用 Everything | 采用。正式首版只实现一条 Everything SDK 数据通路，ES 仅用于开发诊断。 |
| 本地规则、软件信息、按需检查分层归因 | 采用，并改为多证据融合；不同证据可以相互补充或冲突，不是第一层命中就无条件停止。 |
| 固定的全盘扫描秒数、安装包大小 | 不作为保证。记录目标机器、索引状态、数据规模和实际测量结果。 |
| 同盘隔离完全没有写入 | 修正。通常不复制整份文件内容，但仍有元数据、日志等写入；同盘回收或隔离也通常不立即释放空间。 |
| 任意应用目录搬到 D 盘后建立联接即可无感运行 | 不纳入通用功能。更新器、权限、服务、云同步和应用状态可能不兼容；以后只研究应用官方支持的迁移方式。 |
| AI 给未知目录兜底，并缓存为规则 | 降为后续可选的解释草稿。AI 输出不获得事实证据等级或文件操作权限。 |
| 正式版本必然自研 MFT | 改为有需求才做的独立后续研究。Everything 适配器与业务核心解耦即可。 |

额外纠正：全量哈希主要增加文件读取、CPU 和 I/O 时间，不能直接等同于大量写入磨损。抽样哈希只能筛选候选，不能证明文件完全相同；查重不进入首版。

Everything 的 NTFS 初始索引与增量更新应区分：MFT 用于建立基础索引，USN 用于维护变化。[S01] USN 记录没有创建软件身份，所以“精确还原每个历史目录的创建者”不属于可承诺目标。[S02]

## 2. 产品目标与范围

### 2.1 用户需要得到的结果

用户选中一个目录后，应尽量能看到：

- 路径、数据来源、观察时间、索引覆盖说明。
- 可能关联的软件或系统组件，允许多个候选。
- 用途：程序、配置、用户数据、依赖、构建产物、缓存、日志、临时数据、安装恢复数据、混合用途或未知。
- 为什么这样判断：安装路径、包信息、具体规则、用户确认等证据。
- 归属和用途各自的可信程度。
- 当前处理建议、前提条件及影响；“知道属于谁”不自动转化为“可以清理”。

不承诺所有目录都能归因。未知、未分析、证据冲突、未索引、访问受限必须分别显示。

### 2.2 V0.1 必须完成

1. Windows x64 可启动的 Tauri 桌面程序，中文优先，文本通过可扩展的语言资源组织。
2. 真实 Everything 连接、版本和能力诊断、目录查询。
3. 当前索引可见范围内的目录浏览、搜索、排序、筛选。
4. 当前用户和系统级的软件登记信息、Known Folders、适用的应用包信息。
5. 少量有来源、经过审校的用途规则。
6. 目录解释、证据、冲突和未知状态；用户可标记或纠正解释。
7. 目录级缓存、手动刷新、数据时间标记、可取消任务。
8. JSON / CSV 报告导出、软件自身占用和日志保留说明。
9. 发布构建及真实 Windows 验收记录。

### 2.3 V0.1 排除项

- 删除、移动、截断文件，注册表清理，磁盘搬家，创建 junction。
- 自动卸载软件、强杀进程、接管 ACL、管理员常驻服务。
- 自研 MFT、USN 常驻索引、内核驱动、全盘 ETW 记录。
- 内容哈希、全文搜索、缩略图、文件内容向量化。
- LLM 自动归因、云端分析、自动上传路径或报告。
- 规则商店、自动更新执行规则、跨平台功能。

“只读”指对被分析对象不做修改；本应用仍会写自己的有限配置、缓存和日志，不宣传零写入。

### 2.4 V0.2 的限制

只对少量已审核的、当前用户拥有的、明确可再生的缓存或符合保留策略的日志文件生成计划，并尝试移入 Windows 回收站。

系统目录、未知用途、混合用户数据、数据库、凭据、开发项目、Docker/WSL 虚拟磁盘等不进入通用清理。V0.2 不提供永久删除、清空回收站或通用目录搬家，不依赖提权来完成清理。

## 3. 固定技术选择

实施时查询各项目官方资料，选择互相兼容的稳定版本并锁定；不要把本文编写时的补丁版本当作永恒约束。

| 层次 | 选择 | 约束 |
| --- | --- | --- |
| 桌面壳 | Tauri 2 | 本地页面；明确应用命令权限；普通用户权限运行。 |
| 前端 | React + TypeScript + Vite | 不引入额外 Web 服务；使用本地 IPC。 |
| UI | Ant Design 的常规表单/弹窗 + CSS | 延续用户熟悉的前端方式；目录结果使用专门的虚拟化列表，不把全量树交给控件。 |
| 数据请求 | TanStack Query | 管理分页和详情缓存；键包含范围、筛选、排序和数据代次。 |
| 虚拟化 | `@tanstack/react-virtual` | 树按展开分支扁平化；只渲染可见行。[S03] |
| 核心 | Rust stable，MSVC 工具链 | 可测试的业务核心与 Windows 适配层分开。 |
| Windows API | 微软 `windows` crate | 按需开启 Win32 / COM / WinRT feature。[S04] |
| 索引适配 | 官方 Everything SDK2 | 首先支持可连接的默认实例；不混用 SDK3 的函数签名与语义。 |
| 数据库 | SQLite + `rusqlite` | 仅 Rust 访问数据库；单独 DB worker，参数化 SQL。[S05] |
| 序列化/规则 | `serde` / `serde_json`，JSON | 一个规则格式；不增加脚本语言和复杂 DSL。 |
| 错误/诊断 | 类型化错误 + 有上限的本地日志 | 错误码与中文说明分离；日志默认不倾倒完整文件列表。 |

前端格式采用 UTF-8、单引号、分号、`printWidth: 100`、`bracketSpacing: false`。Windows 原生路径在后端使用无损宽字符表示；文件编码习惯不等于路径 API 必须使用 UTF-8。[S06]

暂不引入 Rayon、自研 NTFS crate、SQL 插件、Node sidecar 或多个重叠的 Windows API 封装。只有测得具体瓶颈再增加并行计算依赖。

## 4. 代码边界与架构

### 4.1 模块建议

| 模块 | 责任 |
| --- | --- |
| `src/features/inventory` | 目录树、结果表格、搜索与筛选。 |
| `src/features/explanation` | 关联软件、用途、证据与用户修正。 |
| `src/features/diagnostics` | Everything 状态、任务、性能和自身数据。 |
| `src/features/cleanup` | V0.2 的计划与逐项结果。V0.1 不注册执行入口。 |
| `src/lib/ipc` | 类型化 IPC 请求与错误翻译。 |
| `src-tauri/crates/core` | 领域模型、规则匹配、证据合并、计划策略；不依赖 Tauri 或 Windows。 |
| `src-tauri/crates/platform-windows` | Everything、注册表、包信息、路径、Shell 操作。 |
| `src-tauri/src/services` | 任务、数据库、查询、归因、导出和计划协调。 |
| `src-tauri/src/commands` | 薄 IPC 入口，参数校验和服务调用。 |
| `rules` | 经审校的规则、schema、来源与许可记录。 |
| `fixtures` | 明确标为测试数据的库存、规则与路径案例。 |
| `docs/verification` | 每轮实现与真实验证结果。 |

允许合并目录减少样板，但保留这些职责边界。

### 4.2 数据流

```mermaid
flowchart TD
    A["Everything 目录记录"] --> D["Rust 目录与归因服务"]
    B["Windows 软件信息"] --> D
    C["版本化用途规则"] --> D
    D --> E["SQLite：目录缓存与证据"]
    E --> F["分页查询与聚合"]
    F --> G["React 目录与解释界面"]
    G --> H["V0.2 清理计划"]
    H --> I{"执行前重新核验"}
    I -->|"满足条件"| J["Windows 回收站操作"]
    I -->|"条件变化"| G
```

### 4.3 基本原则

- UI 不能直接调用 SDK、执行 SQL 或操作任意文件路径。
- 扫描和规则计算不在 UI 线程执行；把函数标为 `async` 不会自动让阻塞 FFI / SQLite 变成异步。
- 任务队列有界，查询有代次，旧结果不能覆盖新视图。
- 数据源可替换，但首版只建设一个正式索引适配器。
- 测试 provider 仅在测试或显式开发模式启用，界面必须有测试标记；真实连接失败不自动切换 mock。

## 5. 数据模型与接口契约

### 5.1 必须分开建模的概念

| 模型 | 必须表达的内容 |
| --- | --- |
| `ProviderStatus` | SDK 是否可加载、连接状态、实际版本、默认实例连接条件、索引就绪、可用字段、错误。 |
| `InventorySnapshot` | 范围、来源、开始/完成时间、代次、完整/部分/取消状态、目录数量、覆盖限制。 |
| `DirectoryEntry` | 节点 ID、父节点、后端原生路径、展示路径、属性状态、可选大小、数据时间。 |
| `SoftwareRecord` | 应用标识、名称、发布者、版本、登记来源、安装路径、所属用户范围。 |
| `Attribution` | 软件候选列表、归属可信度、用途及其可信度、冲突、处理建议。 |
| `Evidence` | 类型、来源标识、规则/软件版本、观察时间、可展示解释、作用范围。 |
| `UserAnnotation` | 用户更正、备注、忽略；不能因此取得删除许可。 |
| `CleanupPlan` | V0.2：计划 ID、固定条目清单、规则版本、身份与状态、影响、确认状态和失效条件。 |
| `CleanupItemResult` | V0.2：逐项成功/跳过/失败/取消/未知，实际原因，是否已核实回收。 |

归属可信度与用途可信度采用可解释等级，例如：`strong_evidence`、`supported`、`heuristic`、`unknown`、`conflicting`。这些是证据等级，不是统计概率。

用途至少包含：`program`、`configuration`、`user_data`、`dependency_store`、`build_output`、`cache`、`log`、`temporary`、`installer_recovery`、`mixed`、`unknown`。

处理策略至少包含：`protected`、`explain_only`、`official_tool_only`、`manual_review`、`eligible_under_conditions`。策略由独立的、已验证的执行规则产生，不能仅从用途枚举推导。

### 5.2 路径与大小

- Windows 路径保存在后端 `PathBuf/OsString`；前端使用展示文本和 `nodeId`。
- 有损显示的路径不能被重新拼成执行路径；必要时 SQLite 存储 UTF-16LE 原始字节。
- `nodeId` 是全局唯一的记录 ID，读取与修改同时核对其所属 `snapshotId` 和范围。它不天然等于跨快照稳定的文件系统身份。
- 用户标注另行绑定后端无损路径、来源范围和观察时间；主动标注时可按需取得文件身份。没有可靠身份时不承诺随重命名迁移；发现路径替换或无法确认对象连续性时，历史标注降为待重新确认的备注，不作为当前对象的强证据或清理许可。
- SDK2 不能直接为每个结果提供通用 NTFS file ID；模型中的文件身份允许未知。只在后续计划生成/执行前，对少量候选取得卷和文件身份。
- 不能用简单小写转换或字符串前缀实现路径安全边界；处理路径组件、实际卷和重解析状态。
- 大小以整数保存；IPC 中使用明确的十进制字节字符串或经过边界校验的数值表示，避免 JavaScript 超过安全整数后的精度丢失。
- `null` 与 `0` 不同。大小附带 `indexed/estimated/not_indexed/unavailable` 等状态。

### 5.3 只读接口

```text
get_provider_status() -> ProviderStatus
start_inventory(scope) -> JobId
get_job_status(jobId) -> JobStatus
cancel_job(jobId) -> CancellationStatus
query_directories(snapshotId, filters, sort, cursor, limit) -> DirectoryPage
get_directory_detail(snapshotId, nodeId) -> DirectoryDetail
get_summary(snapshotId, grouping) -> Summary
refresh_software_catalog() -> JobId
set_user_annotation(snapshotId, nodeId, expectedRevision, annotation) -> AnnotationResult
export_report(snapshotId, selection, format) -> ExportResult
get_app_data_status() -> AppDataStatus
```

后端设置 `limit` 上限。导出只写用户选择的目标文件，不通过网页、云 API 或任意 shell 命令发送内容；CSV 应处理公式注入风险，导出为数据而不是可执行表达式。

### 5.4 V0.2 接口

```text
build_cleanup_plan(snapshotId, nodeIds, policyVersion) -> PlanPreview
confirm_cleanup_plan(planId, expectedRevision) -> ConfirmationReceipt
execute_cleanup_plan(planId, confirmationReceipt) -> JobId
get_cleanup_result(jobId) -> CleanupResult
```

确认收据只能在后端生成，绑定固定计划、版本与当前会话，单次使用。它是工作流控制，不是替代路径复核的安全凭据。不得提供 `delete(path)`、`runShell(command)` 之类通用执行入口。

## 6. Everything 接入的具体要求

### 6.1 SDK 和客户端是两项不同依赖

1. 用户安装 Everything，不代表已安装 SDK DLL。
2. 从官方 SDK 下载物取得头文件和 DLL；记录来源、下载物 hash、许可与架构。
3. 首版应用进程为 x64，对应 x64 DLL。不能把 DLL 位数与用户 Everything 客户端位数混为一谈。
4. DLL 仅从受控的应用资源绝对路径加载，避免当前目录/PATH 搜索。
5. 开发模式和打包模式都验证资源路径和 DLL 加载。
6. 保留 SDK 要求的 LICENSE/NOTICE；官方 SDK 示例和许可说明作为依据。[S07]

### 6.2 先串行拥有 SDK，再实现异步查询

SDK2 使用进程全局状态，不能让多个 Tauri command 交错修改搜索条件。[S08]

由单一专用 worker 独占 SDK、回复窗口、消息循环和结果缓冲：

```text
设置查询参数 -> 发送查询 -> 接收匹配回复 -> 复制结果 -> 完成本次工作
```

- 所有 Set / Query / GetResult 操作都由这个 worker 串行执行。
- worker 使用 `Idle / Querying / Cancelling / Faulted` 状态机。等待查询时仍泵送 Windows 消息并处理取消、截止时间和关闭控制；不得阻塞在普通队列接收、锁或等待当前任务结束的 future 上。业务查询串行，取消替代查询是当前任务的控制操作。先检查回复窗口/ID 与当前代次，再让 SDK 接收有效回复并复制结果；过期回复不能改写当前结果状态。
- 结果指针在 worker 内复制成 Rust 自有数据后再发送到其他线程。
- FFI 以实际 `Everything.h` 为准，确认调用约定、BOOL 宽度、参数和布局。
- 只用 Unicode W 版本；路径缓冲按实际长度分配，不固定为 260 字符。
- 技术验证可以先用同步查询；正式交互采用 SDK2 非阻塞查询和 Win32 reply window，不能把同步调用包一层 future timeout 就宣称可取消。[S09]
- 使用 request ID / generation 丢弃迟到回复；正确实现同一 reply window 的替代查询取消机制并在 Windows 上验证。[S10]
- 超时应区分应用停止等待、取消请求已发送、底层取消是否已确认。无法确认时进入明确故障状态，不并发复用仍在进行的状态。
- 不终止用户的 Everything，不自动重建索引、不修改 Everything 配置、不删除 USN 日志。

### 6.3 能力和失败状态

需要区分以下状态：

- SDK 缺失、DLL 加载或架构错误。
- 客户端未连接/IPC 不可用。
- 数据库加载中。
- 已就绪。
- 所需字段未索引。
- 查询超时、取消或失败。
- 当前连接方式不支持的命名实例、已知 Lite 限制。

仅存在 Windows Service 不作为客户端已就绪的证据。通过实际 API 返回值和错误码诊断；不能根据 IPC 失败单独断言用户装的是 Lite 或某个命名实例。

使用 `Everything_IsDBLoaded`、`Everything_IsFileInfoIndexed` 等实际可用接口；检查返回字段，不把请求过字段视为已经获得字段。[S11][S12]

大小未索引时显示未知，提供设置说明；不偷偷遍历全盘补齐。默认实例之外的兼容支持是后续单独任务，不自动改用户配置。

### 6.4 数据范围与一致性

- 首先导入目录级记录和必要属性，不复制 Everything 全部文件索引。
- 有界批次导入，目录级 SQLite 缓存用于后端筛选、归属聚合及快照；不会因为反复点击 UI 全量重写。
- 已完成快照不可变，刷新创建新快照，成功后切换当前有效快照。采集中预览带 `revision`；分页游标绑定 snapshot/revision/filter/sort，revision 变化时显式失效并重新查询，不能继续使用位置已变化的旧游标。
- Everything 查询不是磁盘事务快照。多批分页时目录可能增删，至少去重、标记采集起止时间、处理部分结果；不要声称全盘绝对一致。
- 快照“完整”只表示本次计划的采集任务成功结束；本次没出现的目录不能仅据此认定为已删除或卸载残留。
- SDK ready 不证明没有索引排除项。显示“当前索引可见范围”，未知覆盖不伪造为 100%。
- 失败或取消的采集不能覆盖上一份完整缓存为“0 项”；保留旧数据并标记过期或部分更新。
- UI 首屏可在后台导入未完成时工作，且明确数据尚在增加。

## 7. 归因规则的实施方式

### 7.1 证据来源

按成本从低到高执行，但证据可以互相校验：

1. Known Folders 与系统保护目录说明。
2. HKLM/HKCU Uninstall，覆盖适用的 32/64 位视图。
3. 当前用户的 MSIX/AppX 包信息；跨用户权限不足时记录局限。
4. 经审核的具体应用路径规则。
5. 用户手动标注。
6. 后续按需检查 EXE/DLL 的版本资源、签名或限定大小的应用元数据文件。
7. 更后期才是 ETW 观察结果。

卸载登记中的名称/发布者模糊相似只产生弱候选。无登记不能证明应用已卸载；便携版、非当前用户安装、残缺登记、共享组件都可能造成缺失。[S13]

禁止使用 `Win32_Product` 作为软件盘点手段，因为它可能触发一致性检查和修复。[S14]

### 7.2 规则结构

每条规则至少具有：

- `id`、`schemaVersion`、`ruleVersion`、平台与适用软件版本。
- 受控根变量，例如 LocalAppData / RoamingAppData / ProgramData / UserProfile。
- 按路径组件匹配的精确位置或受限 glob；不支持任意 shell 表达式。
- 软件候选、用途、中文解释、作用范围。
- 必要证据条件、排除范围、冲突处理。
- 来源链接、核验时间、来源许可、验证状态。
- 重建成本和可能影响。
- 独立的处理建议；默认 `explain_only`。

首批规则可控制在约 20–30 条的工作量上限，覆盖系统结构、常用应用和用户的 Java/Node/IDE 开发环境；允许少于预算，不为凑数添加猜测规则。

### 7.3 匹配和继承

- 父目录的关联软件可作为子目录候选线索。
- 父目录的用途、可信等级和清理许可不无条件继承给所有子目录。
- 已知混合目录保留 `mixed`；继续分解到有依据的子目录。
- 系统保护规则优先，用户标记和第三方规则都不能绕过。
- 同等强度证据冲突时显示冲突，不静默取第一条。
- 证据来自规则时显示规则版本和原始来源。
- 用户确认记录为用户确认，不伪装成操作系统确认或进程观测。

### 7.4 外部规则如何使用

Winapp2 / CleanerML 用来发现目录知识和设计规则结构。首版只手工审校少量条目，不执行第三方规则的删除、截断、注册表或 process 动作。[S15][S16]

解析器代码的许可证与规则数据许可证分开记录。FluentCleaner 的 MIT 代码不意味着其读取的所有规则数据也成为 MIT。[S17]

`.m2`、`.gradle`、Node 包目录、IDE 数据、Docker/WSL 等首先用于说明，不能整个目录归入安全清理。可重建的前提也应说明，例如依赖仍可获取、项目和锁文件完整。

## 8. UI、性能与磁盘负担

### 8.1 页面布局

首版核心界面采用三栏：

- 左栏：范围与目录树，按需展开。
- 中栏：目录列表，名称、关联软件、用途、索引大小、可信程度、状态。
- 右栏：解释与证据、影响说明、用户备注。

提供目录视图、软件视图、待解释视图。软件视图可以帮助查看同一应用分散在多个目录的数据；不应简单累计父目录与子目录的递归大小。

默认状态朴素准确。未知不是危险；大目录不是垃圾；不提供夸大的健康分数和“一键修复全部”入口。

### 8.2 有界工作量

以下是工程预算起点，不是已测性能承诺，调整须记录原因：

- 前端默认每页 200 条，后端限制每页最多 1000 条，同时限制序列化后的大小。
- 进度事件合并发送，例如每 200 毫秒最多一次；完成/失败事件可立即发送。
- 高频输入去抖；每个请求绑定范围与 generation。
- 树只展开可见分支，结果表只渲染可见行；筛选、排序和聚合在 Rust/SQLite 完成。
- 默认不自动执行整盘补扫、哈希、缩略图、签名批量校验。
- 可通过内存中的十万条合成目录记录测试 UI；禁止为了测试在磁盘创建十万个真实文件。

### 8.3 SQLite 与日志

- 一个数据库写入队列，短批次事务；不按单个目录事件各提交一次。
- 目录缓存、用户标记、规则证据与操作记录区分用途，但首版无需拆成多个数据库。
- WAL 是可选的并发机制，仍然有写者和 checkpoint；保持可靠的持久性设置，不以关闭同步换漂亮数据。[S18]
- 不每次启动 VACUUM，不每次打开目录写完整快照。
- 日志滚动限量；默认只记录必要错误和任务摘要，不记录全盘路径列表。
- 展示自身数据目录、缓存大小、日志大小和清理分析缓存入口；排除自身活动造成的循环记录。
- 报告导出默认本地保存；路径脱敏可选，导出前说明范围。

### 8.4 统计口径

至少区分逻辑大小、实际分配大小、可清理候选大小、已回收大小、系统空闲空间变化。

硬链接、稀疏文件、压缩、重解析点和索引排除会影响统计；按需核验候选，不为首页数字对每个文件打开句柄。[S19]

软件聚合和用途聚合采用不重叠目录范围或明确的独占统计，不能把父目录递归大小与子目录大小再次相加。无法准确拆分时显示估计和未知，不造出精确总数。

### 8.5 性能验收记录

记录目标机器的 OS、CPU、内存、磁盘类型、Everything 版本、索引就绪情况和条目规模，并至少测：

- UI 首次可交互时间。
- 首批真实目录出现时间。
- 目录导入完成时间。
- 筛选、展开、取消的响应情况。
- 本应用及相关 WebView 进程的峰值内存、CPU、I/O。
- Everything 进程因本次任务产生的额外负担；不能只量自己进程就声称零 I/O。
- 同一场景重复操作的增量成本。

先记录基线，再设合理回归阈值；不承诺任何机器都在 2–5 秒完成全盘分析。

## 9. V0.2 清理计划与执行

### 9.1 计划先固定具体文件

只有满足版本化执行规则的条目才能进入计划。计划包含具体文件集合，而非“执行时再递归删除某个父目录”。

记录：原生路径、必要的卷/文件身份、大小与时间、规则版本、前提、排除条件、预期影响、计划创建时间。

- 嵌套和重复候选先去重。
- 预览后新增的文件不自动纳入。
- 规则改变、路径替换、身份变化、重要状态变化使相关条目失效。
- 用户确认针对这份具体计划；取消后不继续安排后续文件操作。

### 9.2 执行前复核

- 核验当前权限、路径组件、真实对象身份与重解析状态。
- 链接可以作为节点展示，但首版清理不沿 junction/symlink 递归，不处理无法可靠判定的其他 reparse point。
- 云占位符、远程位置、支持情况未知的文件系统和需提权对象先跳过。
- 跳过占用或状态已变化的文件；不杀进程、接管权限或修改 ACL。
- 不把一次 canonicalize 当成完整 TOCTOU 防护。Shell 的路径操作与此前检查仍有竞争窗口，因此 V0.2 限定用户级明确文件清单，不提供管理员递归删除。

### 9.3 回收站与结果

使用 Windows Shell `IFileOperation`，在正确初始化的 COM 工作线程执行。[S20]

- 请求回收语义并保留不可回收时的阻止/警告机制；无法证明可回收就失败或跳过。
- 绝不使用 `remove_file/remove_dir_all` 作为回收失败的兜底。
- 不自动接受永久删除提示。
- 记录逐项回调结果，并在批次结束后检查 `GetAnyOperationsAborted`；批次 HRESULT 成功不代表所有条目成功。[S21]
- “已核实回收”要求实际删除回调成功，并取得 `PostDeleteItem` 中的回收站新对象或其它已经验证的回收证据；仅 HRESULT 成功或源路径消失都不够。[S30] 事后核验不能阻止已经发生的永久删除，因此仍必须在执行前/执行中拒绝不可回收分支，无法保证时保持禁用。
- 中断或崩溃后，对不确定项标记未知并复核，不能自动重放删除操作。
- 首版恢复体验可以是“打开回收站并提供原路径/时间提示”；没有实现和验证应用内恢复时，不显示伪恢复按钮。
- 同盘回收或隔离不直接等于释放空间；空闲空间变化也可能受其他进程影响。

若无法证明不可回收时不会永久删除，该执行器不得进入可用状态，只能交付计划预览部分，并明确标为“V0.2 执行能力未完成/受阻”，不能据此宣称 V0.2 已完成。

## 10. Tauri 权限与本地数据边界

1. 日常 UI、索引和归因维持普通权限。
2. 明确配置应用自定义 command 的权限和可调用窗口；不能以为放了 capabilities 文件就自动限制所有自定义命令。Tauri 官方说明自定义 invoke commands 的默认行为需要特别处理。[S22]
3. Rust 服务再次验证参数、计划、规则和路径；前端 UI 状态不能成为唯一授权依据。
4. 不授予前端任意删除、任意 shell、任意 SQL 能力。
5. 规则说明和路径按纯文本展示，避免不受信任的 HTML。
6. 不加载远程页面调用本地文件能力；打开来源链接交给外部浏览器。
7. 规则更新不携带可执行脚本；首版规则随应用发布，用户标注仅存在本机。
8. 第一版没有云模型、遥测和自动上传；后续接入模型时单独设计可见的数据范围和授权。

## 11. 分轮实施队列

每轮报告：完成内容、关键文件、验证命令与结果、已知限制、下一轮。失败应先定位并修复；不要为了继续排队隐藏失败或删测试。

### 第 00 轮：环境与工程约定

**目标**：明确实际可开发和可验证的边界。

**工作**：

- 识别新仓库/已有仓库，读取已有约定，保留用户改动。
- 检测 Windows/非 Windows、Node/包管理器、Rust MSVC、Build Tools、WebView2、Everything 实际版本和运行状态。
- 锁定依赖版本，记录架构决定与首版范围；Windows 前置条件按 Tauri 官方资料核对。[S23]
- 建立 `docs/progress.md` 和验证记录模板。

**验收**：环境状态真实可见；没有 Windows 时明确列出不能完成的原生验证，不把 Linux 构建当 Windows 通过。

**给 Codex 的轮次指令**：

> 执行第 00 轮。读取本方案和现有仓库，完成环境诊断、依赖和目录约定，建立进度与验证记录。常规选择自行决定，不重构已有无关代码；记录真实阻塞及可继续部分。

### 第 01 轮：桌面骨架与领域模型

**目标**：桌面程序启动、IPC 有类型、领域核心可独立测试。

**工作**：

- 建立 Tauri 2 + React/TS + Vite 应用，主界面三栏骨架、中文资源和错误状态。
- 定义第 5 节的 V0.1 模型与读取接口。
- 建立 Rust core、Windows adapter、service、commands 边界。
- 开发模式可展示明确标注的 fixture；真实模式不静默使用 fixture。
- 配置最小命令权限，建立参数上限和结构化错误。

**验收**：可启动；界面调用真实 Rust command；模拟模式标识明确；没有删除或任意 shell 入口。

**轮次指令**：

> 执行第 01 轮。完成桌面骨架、领域模型、类型化 IPC 和明确标识的开发 fixture。保证界面到 Rust 的真实调用，保留后续 Everything 接口，不创建伪扫描成功状态。

### 第 02 轮：真实 Everything SDK 适配

**目标**：在真实 Windows 上获取目录，并处理实际连接错误。

**工作**：

- 安全引入官方 SDK，完成许可证和 DLL 资源记录。
- 实现单 worker、Unicode FFI、数据库与字段能力探测。
- 完成非阻塞消息查询、请求代次、取消和超时状态。
- 先支持 SDK2 默认实例；其它条件显示明确诊断。
- 不修改用户 Everything 设置，不递归扫描兜底。

**验收**：两种不同查询并发到达时结果不串；中文/空格/emoji/长路径不乱码截断；客户端未运行、未就绪、大小未索引与查询为空可区分；取消后旧回复不覆盖新查询。

**轮次指令**：

> 执行第 02 轮。按官方实际头文件实现 Everything SDK2 单 worker 适配，完成真实查询、能力诊断、Unicode、非阻塞回复和取消。不得把逐函数互斥锁或 future timeout 冒充整个查询的隔离/取消；必须提供 Windows 运行证据。

### 第 03 轮：目录库存、缓存与浏览

**目标**：可浏览真实目录，数据量增长时仍保持有界工作。

**工作**：

- 导入目录级元数据到分代缓存，后台批量提交。
- 实现目录树懒加载、后端分页/筛选/排序、虚拟化结果表。
- 展示采集时间、部分/过期状态、未知大小和覆盖限制。
- 取消/失败保留上一份有效缓存；范围变化不串数据。
- 展开分支不触发全盘扫描或全量数据库重写。

**验收**：真实 C 盘索引目录可搜索和展开；IPC 页大小有上限；首屏不等待所有目录归因；重启后缓存身份和时间状态正确。

**轮次指令**：

> 执行第 03 轮。完成真实目录库存、目录级 SQLite 缓存和分页虚拟化浏览。标明索引可见范围及采集代次；取消、失败、缺失字段必须准确展示，禁止把全量目录 JSON 推入 React。

### 第 04 轮：软件清单与证据模型

**目标**：软件关联来自可追溯事实。

**工作**：

- Known Folders、HKLM/HKCU 安装登记、32/64 位视图、适用的包 API。
- 软件条目去重与多个安装来源保留；记录当前用户范围。
- 精确安装路径匹配、系统目录语义、弱名称候选。
- 归属、用途和处理建议分离；缺登记保留不确定性。

**验收**：任一强关联可展开证据；便携程序/无安装路径不被误判卸载残留；不调用 Win32_Product。

**轮次指令**：

> 执行第 04 轮。构建真实 Windows 软件清单和证据融合，展示判断来源与局限。精确证据、模糊候选、未知和冲突分开处理，保持归属与清理策略独立。

### 第 05 轮：用途规则、人工修正与保护范围

**目标**：让目录解释有实际价值，并能逐步完善。

**工作**：

- 实现受限 JSON 规则 schema、匹配、排除和冲突规则。
- 规则按约 20–30 条的工作量预算组织，不凑数量。
- 优先系统结构与常见开发环境；每条规则记录来源/许可/验证状态。
- 增加解释面板、用户备注/纠正/忽略、规则版本显示。
- 系统保护优先；清理许可不随父目录继承。

**验收**：有来源且有边界案例的规则才进入 builtin；配置/用户数据与缓存可区分；用户修正持久化但不能获得执行权限；外部规则动作不执行。

**轮次指令**：

> 执行第 05 轮。完成用途规则、冲突解释和用户修正。只引入可追溯、已审校的规则；参考 Winapp2/CleanerML 时先作为知识线索，不执行其动作，不按规则数量评价完成度。

### 第 06 轮：产品闭环、报告与性能基线

**目标**：用户能够从发现目录到看懂用途完成一次有效使用。

**工作**：

- 完成目录/软件/待解释视图、筛选和详情联动。
- JSON/CSV 本地导出；报告携带范围、时间、未知和证据说明。
- 自身数据占用、有限日志与缓存管理。
- 使用合成元数据做规模验证，并在 Windows 真实索引上记录性能。
- 修正父子目录重复计数、过期结果、缓存无限增长等问题。

**验收**：十万条合成目录数据不需要全部渲染；取消/切换范围正确；无默认内容读取；性能记录包含环境和口径，不编造宣传数字。

**轮次指令**：

> 执行第 06 轮。补齐只读产品闭环、报告导出和自身占用管理，测量真实 Windows 性能。使用合成元数据验证规模，禁止为了测试创建海量真实文件；只优化已证实的瓶颈。

### 第 07 轮：V0.1 总验收与修正

**目标**：交付可安装、可说明目录的只读版本。

**工作**：

- Windows 发布构建，验证 packaged DLL 路径、WebView2 和普通权限启动。
- 完整走通连接、浏览、解释、筛选、用户标记、导出、取消、重启。
- 核对最小必要测试集，修复确实存在的问题。
- 记录已支持环境、未验证环境、索引限制和规则覆盖。

**完成定义**：真实目录可用、证据可见、未知准确、后台任务有界、Windows 产物能运行；没有删除入口。只有真实 Windows 验收通过，才可把 V0.1 标为完成并进入第 08 轮。

**轮次指令**：

> 执行第 07 轮，对第 00–06 轮做总验收并修正。逐项区分真实 Windows 通过、仅逻辑测试通过、环境未验证、失败；不能靠 mock、空实现或跳过原生测试宣布完成。交付 V0.1 产物、验证记录和已知限制。

### 第 08 轮：清理计划，保持不执行

**前置条件**：V0.1 真实 Windows 验收通过。

**目标**：少量具体规则能生成可复核的文件清单。

**工作**：

- 首批选择 3–5 类已核实的用户级缓存/旧日志规则；不足时减少数量。
- 明确可再生证据、保留条件、运行状态和排除范围。
- 实现固定条目清单、身份/状态记录、规则版本、计划过期与逐项影响。
- 增加清理计划界面；仍不注册文件删除执行入口。

**验收**：仅生成计划；保护目录、配置、未知、冲突、父目录泛化、路径越界和重复项被正确处理；预览后新增文件不纳入。

**轮次指令**：

> 执行第 08 轮，仅实现清理计划。选择少量可验证的用户级规则，固定具体文件清单、身份和规则版本；完成越界、冲突、重复和过期处理，不执行真实文件操作。

### 第 09 轮：Windows 回收站执行器

**目标**：在专用测试夹完成可确认的回收流程。

**工作**：

- 正确初始化 COM，使用 IFileOperation 和逐项反馈。
- 执行前复核，确认收据、取消、部分成功和错误处理。
- 不可回收即阻止/失败；没有永久删除 fallback。
- 记录中断后的未知状态，提供回收站手动恢复引导。
- 自动化用专用测试夹，真实用户目录只做只读预览。

**验收**：测试文件确实进入回收站且可手动恢复；占用/拒绝访问/链接替换/不可回收/取消时不发生静默永久删除；批次成功不会掩盖逐项失败。

**轮次指令**：

> 执行第 09 轮。实现并在 Windows 专用临时测试目录验证回收站执行器，包括逐项结果、取消、计划过期和不可回收失败。不得以任何方式对真实用户资料进行破坏性测试，也不得回退永久删除。

### 第 10 轮：V0.2 总验收与边界修正

**目标**：交付有限、可解释、受控的处理能力。

**工作**：

- 串联“说明—计划—确认—复核—回收—结果”。
- 回归路径边界、重解析点、陈旧计划、部分失败和恢复说明。
- 验证权限配置和后端校验，确认打包产物无任意删除或 shell 入口。
- 核对空间口径、日志预算、无提权清理和未知处理。

**完成定义**：至少一类已核实的用户级文件规则，在真实 Windows 专用测试数据上走通计划、确认、回收、逐项核验和手动恢复；所有允许执行的规则都具备证据与 Windows 测试。无法满足安全失败语义的对象保持禁用，用户明确看见处理范围、影响和实际结果。若全部执行路径禁用，只能标记计划预览已完成，V0.2 执行能力仍为未完成或受阻。

**轮次指令**：

> 执行第 10 轮，做 V0.2 总验收与修正。重点检查越界、重解析点、过期计划和不可回收路径，使用测试数据完成恢复验证；对不能可靠支持的能力明确禁用，不扩大清理范围来美化成果。

## 12. 最小必要测试集与验证诚实性

### 12.1 V0.1

1. 两个不同范围的查询不串状态；旧回复不覆盖新回复。
2. 中文、空格、emoji、长路径；无法无损表示的名字不成为错误执行路径。
3. SDK 缺失、客户端不在、数据库加载中、缺字段、取消、部分结果。
4. 规则边界：`App` 与 `Application`，缓存与配置，父子继承，冲突，缺安装登记。
5. 显示目录解释不触发默认内容读取/哈希；展开分支不触发全盘补扫。
6. 缓存事务失败、任务中断、重启后数据时间与状态正确。
7. 真 Windows 发布产物的真实 SDK 集成；合成规模数据的虚拟化验证。

### 12.2 V0.2

1. 保护目录、范围外路径、路径穿越、reparse point、计划替换。
2. 固定条目清单；执行时不包含预览后新出现的文件。
3. 文件身份变化、规则版本变化、占用、拒绝访问和取消。
4. 回收不可用不能退化永久删除；批次与逐项结果一致。
5. 专用测试夹的回收与手工恢复；中断后未知项不盲目重放。

不为纯样式、图标或转发函数堆砌测试。扩大测试只为解决明确剩余风险。

### 12.3 结果状态必须真实

每个验收项只能使用以下状态之一：

- `PASS_WINDOWS`：在记录的 Windows 环境真实验证。
- `PASS_LOGIC_ONLY`：只通过纯逻辑、fixture 或非 Windows 测试。
- `BLOCKED_ENV`：依赖或平台不足，尚未验证。
- `FAIL`：实际失败。

Linux/macOS 上的 `cargo check`、前端构建、测试 provider 不等于 Windows 原生能力通过。非 Windows 环境可以继续核心实现、适配代码和 Windows CI/验收脚本，但不得给原生阶段写假绿色结论。

参考命令应由实际 package scripts 和 workspace 配置确定，例如前端 typecheck/build、`cargo fmt --check`、`cargo clippy`、`cargo test`、Windows Tauri 发布构建。不能复制不存在的命令后声称已运行。

## 13. 可选后续研究，默认不执行

| 顺序 | 能力 | 进入条件 |
| --- | --- | --- |
| E1 | 目录增长趋势和快照对比 | V0.1 稳定；先存有限目录摘要，并考虑索引覆盖变化。 |
| E2 | ETW 短时写入观察 | 有真实未知目录调查需求；记录覆盖时段、事件丢失与资源预算。 |
| E3 | Everything SDK3 / 命名实例兼容或选定目录降级枚举 | 默认实例限制实际影响用户；单独测试，不自动扫描整个盘。 |
| E4 | 可选 AI 解释草稿 | 本地证据不足且用户明确选择；展示发送内容，结果不升级为自动执行规则。 |
| E5 | 自研 NTFS/USN provider | Everything 依赖成为经过验证的产品障碍；单独评估基线/增量衔接、权限、日志缺口和特殊文件。 |
| E6 | 官方支持的存储迁移、重复文件检查 | 每类应用单独验证，不提供对任意目录的无损迁移承诺。 |

`usn-journal-rs` 和 `ntfs-ng` 可以作为 E5 的研究候选。前者当前的官方说明区分 FSCTL 枚举与独立的 raw MFT 读取项目；后者提供 NTFS/MFT 解析能力。两者都不直接提供本项目完整的持续索引、归因和清理服务。[S24][S25]

## 14. 交给 Codex 的总控提示词

```text
请把附件《Windows 目录归属与用途分析工具：Codex 执行方案》作为本项目实施依据。

固定采用 Tauri 2 + Rust + React/TypeScript。先读取当前仓库和已有约定，保留用户改动；新项目则按方案初始化。默认 UTF-8，界面中文优先。

本次连续执行第 00–07 轮，交付 V0.1 只读目录说明器。每轮完成实现、必要验证和修正后继续，不在常规选择上反复询问。将进度写入 docs/progress.md，并为各轮记录实际环境、命令、结果和限制。

重点完成真实 Everything SDK 接入、软件清单、多证据归因、用途规则、未知与冲突状态、分页虚拟化、可取消任务和本地报告。SDK 全局状态由单 worker 管理，正式交互使用已验证的非阻塞/取消机制；所有文件操作身份由后端掌握。

V0.1 不实现删除或搬家，不自行添加 MFT 引擎、ETW 常驻监控、云 AI、全盘哈希和管理员服务。模拟数据只能在明确标识的测试/开发模式使用。

不得用前端构建成功、Linux cargo check、跳过 Windows adapter 或 mock 结果代替真实 Windows 验收。环境不具备时，继续可验证的实现与验收脚本，明确标为 BLOCKED_ENV；不进入依赖该验收的破坏性阶段。

发现缺陷先修复，不删除测试或放宽约束来宣布完成。只在真实权限、缺失必要信息或无法安全继续的阻塞上说明问题。完成后给出可运行产物、关键变更、实际验证结果、已知限制和下一阶段入口，不停留在方案复述。
```

V0.1 通过后，使用以下续接提示词：

```text
基于当前仓库和 docs/progress.md，按实施方案连续执行第 08–10 轮，完成 V0.2 的具体计划预览和 Windows 回收站处理。保留 V0.1 只读能力。

实现和自动验证只操作程序创建的专用临时测试数据，真实用户目录只做只读分析。文件执行仅接受后端固定计划，用户确认后重新核验；不可回收、权限不足、路径或身份变化时跳过/失败，不永久删除兜底、不提权、不杀进程。

真实 Windows 验证缺失或失败的执行路径保持禁用；交付真实验证记录和恢复说明，不能宣称未实现的自动回滚或已释放空间。
```

## 15. 官方资料与参考项目

以下来源用于核验机制和参考设计；文中的任务范围、预算和验收条件是本方案提出的工程要求。

| 编号 | 资料 | 支撑内容 |
| --- | --- | --- |
| S01 | [Everything 开发者解释 MFT 与 USN](https://www.voidtools.com/forum/viewtopic.php?t=12371) | 基线与增量机制。 |
| S02 | [Microsoft USN_RECORD_V2](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-usn_record_v2) | 不包含创建软件身份。 |
| S03 | [TanStack Virtual](https://tanstack.com/virtual/latest/docs/introduction) | 虚拟化基础。 |
| S04 | [Microsoft Rust for Windows](https://learn.microsoft.com/en-us/windows/dev-environment/rust/rust-for-windows) | 官方 Windows Rust 绑定。 |
| S05 | [rusqlite](https://docs.rs/rusqlite/latest/rusqlite/) | Rust SQLite 接口。 |
| S06 | [Rust OsStrExt](https://doc.rust-lang.org/stable/std/os/windows/ffi/trait.OsStrExt.html) | Windows 宽字符路径的无损转换。 |
| S07 | [Everything SDK](https://www.voidtools.com/support/everything/sdk/)；[开发者许可与目录大小说明](https://www.voidtools.com/forum/viewtopic.php?p=20943) | IPC 依赖、SDK 集成和目录大小。 |
| S08 | [Everything SDK2 全局状态说明](https://www.voidtools.com/forum/viewtopic.php?t=17852) | 整个查询序列的隔离。 |
| S09 | [Everything_Query](https://www.voidtools.com/support/everything/sdk/everything_query/) | 阻塞/非阻塞接口要求。 |
| S10 | [Everything 查询取消机制](https://www.voidtools.com/forum/viewtopic.php?t=14938) | 相同 reply window 的替代查询。 |
| S11 | [Everything_IsDBLoaded](https://www.voidtools.com/support/everything/sdk/everything_isdbloaded/) | 就绪与 IPC 诊断。 |
| S12 | [Everything_IsFileInfoIndexed](https://www.voidtools.com/support/everything/sdk/everything_isfileinfoindexed/) | 字段能力检测。 |
| S13 | [卸载注册表字段](https://learn.microsoft.com/en-us/windows/win32/msi/uninstall-registry-key)；[软件盘点局限](https://learn.microsoft.com/powershell/scripting/samples/working-with-software-installations) | 安装信息与不完整性。 |
| S14 | [Microsoft：Win32_Product 副作用](https://learn.microsoft.com/en-us/troubleshoot/windows-server/admin-development/windows-installer-reconfigured-all-applications) | 避免触发安装校验/修复。 |
| S15 | [Winapp2](https://github.com/MoscaDotTo/Winapp2) | 规则知识参考及数据许可。 |
| S16 | [BleachBit CleanerML](https://docs.bleachbit.org/cml/cleanerml/) | 声明式规则、匹配范围与执行动作。 |
| S17 | [FluentCleaner](https://github.com/builtbybel/FluentCleaner) | Winapp2 解析器及共享 core 参考，MIT。 |
| S18 | [SQLite WAL](https://www.sqlite.org/wal.html) | 写入、并发及 checkpoint。 |
| S19 | [Hard Links and Junctions](https://learn.microsoft.com/en-us/windows/win32/fileio/hard-links-and-junctions)；[稀疏文件大小](https://learn.microsoft.com/en-us/windows/win32/fileio/obtaining-the-size-of-a-sparse-file) | 大小口径与链接。 |
| S20 | [IFileOperation flags](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags) | 回收和操作标志。 |
| S21 | [GetAnyOperationsAborted](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-getanyoperationsaborted) | 成功返回也可能存在中止。 |
| S22 | [Tauri Capabilities](https://v2.tauri.app/security/capabilities/) | 自定义 command 权限。 |
| S23 | [Tauri Windows 前置条件](https://v2.tauri.app/start/prerequisites/) | MSVC Build Tools、WebView2。 |
| S24 | [usn-journal-rs](https://github.com/wangfu91/usn-journal-rs) | 后续枚举/USN 研究。 |
| S25 | [ntfs-ng](https://docs.rs/ntfs-ng/latest/ntfs_ng/) | 后续原始 NTFS/MFT 研究。 |
| S26 | [MangoDisk](https://github.com/harry0703/MangoDisk)；[其规则设计文档](https://github.com/harry0703/MangoDisk/blob/main/src-tauri/crates/mangodisk-core/rules/README.md) | Tauri/Rust 实现参考，前端是 Vue/TS，GPL-3.0；重点学边界与规则结构。 |
| S27 | [BCUninstaller](https://github.com/BCUninstaller/Bulk-Crap-Uninstaller) | 软件识别和残留候选，Apache-2.0。 |
| S28 | [WinDirStat 更新记录](https://github.com/windirstat/windirstat/blob/master/CHANGELOG.md) | MFT、硬链接、空间交互参考。 |
| S29 | [Czkawka Core](https://github.com/qarmin/czkawka/blob/master/czkawka_core/README.md) | Rust 核心与 UI 分离，Core 为 MIT。 |
| S30 | [IFileOperationProgressSink::PostDeleteItem](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperationprogresssink-postdeleteitem) | 逐项实际结果与回收站新对象。 |

参考开源项目时先记录具体版本/提交及所用文件的许可证。借鉴架构不等于直接复制实现，也不等于对其安全性作出背书。

第一阶段的成功标准：目录解释有证据，未知状态真实，Windows 数据通路可运行，软件自身的资源开销可观察。第二阶段才增加经过验证的处理能力。
