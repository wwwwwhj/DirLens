# Windows 内置知识库

`builtin.json` 使用 `schemaVersion: 2`。`ruleVersion` 随中文说明和匹配规则独立发布。每条规则标注来源，按 `systemScope`、`junkClass`、`deletability`、`riskLevel` 与 `softwareCategory` 分类，并提供 `summary`、`impact` 和 `precondition`。无需设置前提时使用 `null`。这些字段描述采集时的路径观察与人工核对条件。

| 规则模式 | 匹配方式 |
| --- | --- |
| `exact` | 匹配根变量下的完整路径。`file: true` 指定文件规则。 |
| `reparse_point` | 精确匹配目录路径，且该目录的索引属性必须含重解析点标记。只保护入口，不继承到子项，也不解析链接目标。 |
| `wildcard` | `*` 匹配恰好一个完整路径组件。例如 `Packages/*/TempState`。 |
| `prefix` | 在整个子树提供归属和基础上下文。直接清理意见只适用于命中的具体路径。 |
| `explain_subtree` | 给匹配目录及其后代提供用途与管理指引。`*` 匹配一个完整路径组件。仅允许说明或保护，不授权清理。 |

根变量优先使用 Windows Known Folder API 返回的位置。`Temp` 使用当前进程的有效本地 `TEMP`，缺失时尝试本地应用数据目录下的 `Temp`；自定义位置仅提供待核对说明。`DriveRoot` 匹配正在分析的本机盘符卷根。命中路径规则意味着布局匹配，软件是否已安装仍以软件登记来源为准。Trie 分别匹配系统解析出的绝对路径和卷根相对路径。浏览器配置、项目依赖和云端同步目录可能因版本、设置或重定向而移动。

系统核心保护覆盖其子树。仅 Windows 根下明确列出的精确例外可获得独立维护建议，系统核心子树的保护仍优先。用户备注与分类单独保存。名称启发式产生疑似线索和重建影响，待评估项目不会进入清理容量估算。`.git` 和 `ext4.vhdx` 的名称线索会保守保护可能的版本库与虚拟磁盘。

分类汇总统计快照内的目录。字节估算仅纳入已明确处理方式的垃圾、缓存、日志和临时数据候选，排除包含已索引保护项的候选，父候选已入选时跳过后代。未知大小另计，字节值为已知顶层候选的递归逻辑大小合计。索引缺项、硬链接、压缩和云占位符都可能造成实际释放空间与估算相差。迁移 v2 快照保留历史归因，新增分类以 `unknown` 表示，重新采集才应用当前规则。

来源以 Microsoft Learn、Microsoft Support 和软件官方文档、官方代码库为主。360 安全卫士和浏览器产品页面用于核对产品归属；Winapp2 与 BleachBit 的上游仓库提供跨版本路径线索。产品首页及通用文档有时只确认产品或功能，路径仍按常见布局处理。中文作用、删除影响与保留条件独立撰写，链接不代表来源项目认可本项目的分类。查看和预览只读取已保存的结果。用户确认清理后，程序才会把清单中的文件移入回收站。

## 内置快照规则

「C 盘清理」仅使用 [DiskAcc 文件规则](cleanup/diskacc.json)，刷新时只匹配 Everything 返回的 C 盘文件。清单不包含自建目录候选、补充模板、卸载项目或没有具体文件路径的系统操作。

微信、QQ、大文件和疑似重复使用所有已挂载卷的清理专用快照，每卷一份。疑似重复先汇总各卷文件，再按文件名和大小分组，保留至少有两份的组。

微信和 QQ 专项逐卷解析账号位置。某类根目录在配置和默认位置均未找到时，按该类原始目录名补查快照，仍须满足账号、子目录和文件条件。补查命中可能来自备份，一律列入需确认项。C 盘清理不使用这项补查。

### 原始推荐分级

运行 `python scripts/import_diskacc.py <导出目录>` 更新内置表。使用 2026-12-30 23:59:23 的完整导出，需包含 decoded、scripts/all/refs、scripts/refs 和 scripts/wechat/common。导入时核对已转译脚本的内容摘要，扫描时不执行脚本。当前表有 2,501 组、9,039 条条件。C 盘清理包括主表 8,866 条普通文件条件、Defender 和 EdgeCore 两条旧版本条件、微信 43 条条件。独立微信专清有 92 条条件，QQ 专清有 36 条。

C 盘清理从 `ksoftdeepclean` 取软件 70005042 的微信日志和微信缓存两项。独立微信专清使用 `kwcdeepclean`，QQ 专清使用 `kqqdeepclean`。各自按对应轻量规则表里的 UUID 关联 `scripts/all/refs/<UUID>/Scan.lua`。同号规则按来源隔离，例如独立微信专清的 1018 代表接收的办公文档。只有规则和排序分段的 `selected` 均为 1 才能默认勾选。公众号、收藏和表情等额外要求确认。

| 微信规则 | 扫描范围 |
| --- | --- |
| 1001 应用日志 | WeChat 和 WeChatAppStore 日志目录的直接文件，以及 xwechat 日志目录下最多三层的指定日志后缀 |
| 1002 小程序日志 | WeChat 日志目录下 wx 开头的子目录中的 xlog 文件 |
| 1003 软件更新缓存 | 用户与公共应用数据目录下 Tencent/WeChat/patch 的直接文件 |
| 1017 资讯缓存 | 脚本列出的七处浏览器目录内匹配 data_、f_ 前缀的文件，深度 5。两处 WmpfCache 目录按 cachedata 后缀匹配，深度 2 |
| 1018 旧版本缓存 | 刷新时核对系统盘微信安装位置和登记版本，只匹配版本更低的 `[版本]_tmp` 目录，深度 10 |

账号分支依据公共函数定位 WeChat Files、xwechat_files、WeChatAppStore Files 和 Tencent Files。微信 4.0 排除 all_users、Backup 和 WMPF，QQ 只匹配数字账号。1002 和 1003 增加账号分支，1004、1005、1006、1015、1016 分别匹配小程序、公众号、其他图片和缓存、表情、朋友圈。宿主版本未知，账号目录的通配分支保留旧版后缀保护。手机备份、依赖 QQ 安装程序的插件和依赖登记版本的更新缓存跳过。

[大文件和疑似重复规则](cleanup/sizes.json) 来自 `klargecleanup` 和 `kdupcleanup` 的按类型后缀规则。使用各自的大小门槛、排除后缀、可解析的系统和用户路径以及通配路径。非系统卷也保留白名单保护。未转译动态软件目录、指定目录扫描和智能勾选。大文件只供手动选择，疑似重复仅按同名同大小列出，不能用来确认内容相同。

EdgeCore 规则 `70005478/5` 对应脚本 `8ACDEDD7-D2EC-48D3-A4BB-39B1365C956E`。从清理页刷新 C 盘时，按 Edge 卸载命令定位应用，取卸载登记、当前用户 BLBeacon（有值时）和 msedge.exe 的最低四段版本，在内存中定位对应的 EdgeCore 版本目录。缺少卸载登记或主程序版本、索引里没有该版本目录时跳过。仅列入同级较旧四段版本目录下的文件，递归深度为 10。

主表项目 `defsel=1` 且操作等级缺省或为 1 时默认勾选。等级 2、3 和非默认项需要确认。同一文件命中多条规则时优先保留需确认的等级，只计一次。按每条路径自己的时间条件过滤，不从组名推断时间限制。导入和扫描均不读取历史命中名单或其他提示表。

按索引中的文件名、深度、时间和排除条件筛选。每卷在开始匹配文件前确定统一的时间基准，不沿用目录分析的禁止删除或仅限官方工具标签。重解析入口、离线文件、按数据访问召回和用户自定义规则仍排除。单独的 0x40000 属性位不阻断整棵目录。

下述[目录与文件模板](cleanup/templates.json)和[扩展条件](cleanup/retention.json)保留给其他卷的目录分析。C 盘清理共用路径解析和状态判断，不从这些表追加文件。

### 目录与文件

基础模板只沿快照内的父子关系展开。`%enum%` 表示已有的一级子目录，递归最多 5 层。修改年龄以快照完成时间为准，按分钟比较。时间缺失、无效或晚于快照时，不满足任何有时间限制的条件。纯数字文件名的日志可能属于数据库，不能只凭 `.log` 后缀判断用途。

命中限定文件类型、排除项或时间的模板时，按快照复查整棵候选目录。文件索引不完整、文件数为零或超过 4,096、属性缺失或特殊、发现不满足限制的文件时，撤掉整目录候选，继续按具体文件名、深度和时间匹配。仅路径相符的目录单列对照，排除已计入的目录、保护项、特殊入口及重复占用。

### 保留条件与跨盘证据

保留规则逐段匹配目录，支持文件名、通配符和正则表达式。递归不超过声明深度，最多 20 层。未明确深度时只核对直接文件。时间上限不含边界，下限包含边界。版本条件只比较同一父目录中的数值版本，保留最高版。要求登记版本时还必须找到唯一有效值和对应目录。

以下位置映射和下载、卸载条件用于旧快照的扩展规则。内置 1,081 个位置或字段映射，涵盖 720 个注册表映射、218 个 INI、30 个 SQLite 设置、26 个 XML 设置、6 个 JSON、6 个多来源、61 个下载表、11 个任务或配置字段和 3 个组件清单。新清理页只定向查询聊天资料位置和文件规则需要的条件。设置文件须在 Everything 索引中，大小为 1 字节至 4 MiB，修改时间和大小仍与索引一致。跳过重解析点、离线和按需加载文件。SQLite 只在内存中查询指定普通表和列，最多取 64 行，不执行源表 SQL。未解析的路径、无效组件和不属于已验证快照的目标跳过。配置值只用于本次定位。

刷新时按卷身份去重。微信和 QQ 的配置可指向其他盘，配置文件通过 Everything 的直接子项查询定位，账号、目录深度、版本和链接条件在目标卷上核对。设置值只在本次匹配中使用，查看清单时不补读配置，也不自动刷新。

卸载分支涉及 892 个软件项目、1,810 个登记检查和 945 条进程名条件。只在同卷、同来源的上一份完整快照中有对应软件登记，当前完整软件目录中已无登记，且内置注册表键、进程和服务检查都没有发现该软件时才给出线索。无法核实的模块名、缺少历史、拒绝访问或检查不完整时跳过。登记变化仍可能来自改名、升级或安装位置变化。

软件状态按应用名查找 25 组检测定义。登记、目录、文件三种证据分别标注。仅有应用目录或 Windows 根目录时不能据此断定软件已安装。

更新检查读取 [IsBusy](https://learn.microsoft.com/en-us/windows/win32/api/wuapi/nf-wuapi-iupdateinstaller-get_isbusy) 和 [RebootRequired](https://learn.microsoft.com/en-us/windows/win32/wua_sdk/isysteminformation-properties)。服务只查询是否已停止。状态未知、更新忙碌、需要重启或服务未停止时，相应扩展条件不产生匹配，保持对整目录候选的限制。不触发更新、不强制访问、不结束进程、不停止服务。

下载记录只关联快照中已核实的具体文件。20 处后续判断直接挂在对应的任务条件下（`follow`），独立检查文件掩码、时间和大小。同目录的其他文件不会因这条记录入选。同级有同名非空目录也不能证明压缩包已完整解压。

「刷新」依次读取所有可用卷。当前卷的目录路径在内存中分块共享前缀，排序后用于展开规则。大文件和疑似重复的最低门槛都是 2 MiB。程序让 Everything 返回达到门槛的文件以及目录规则范围内的所有文件，逐页核对，匹配当前页时最多预取下一页。目录范围包含盘根、分支太多或无法安全表达时，退回整卷分页读取。命中结果按卷和标签每 2,048 个命中项压缩为一块，共用规则说明。疑似重复候选先在内存中跨盘分组，再压缩成组的文件。清理库只写入卷信息和清单，所有已完成卷在同一事务中提交。清单校验包含程序版本、内置规则和自定义规则。旧版完整清理快照可继续按原规则读取。合成测试覆盖新增版本、文件大小和日期边界、桌面与下载保护、卷根安装包、精确任务文件名和快照修订后的失效。

扩展规则按深度展开后，还会复查与排除、时间、状态和卸载条件相交的候选目录。无法完整核实或遇到限制时撤掉整目录候选。符合具体掩码或正则条件的普通命中可按文件勾选。仅凭通配全部、下载任务、可选项、卸载推断或其他提示产生的线索按父目录汇总，保留原件。保护项、仅限官方工具的目录、归因冲突、特殊入口与自定义规则优先。

变更规则后运行 `cargo test --locked --lib cleanup_`，检查匹配表达式、应用关联、快照修订、文件边界和保护条件。条件数无法直接换算为实际命中率。

## 规则更新记录

### 2026.12.29.1 · 补充应用目录与日志

在第 11 份 C 盘快照中核对了联想设备中心 `oldvirs` 的 80 个文件。仅在完整索引中，直接文件全部符合已知名称和六位时间后缀且含 `crithash.db` 历史文件时列出该目录。旧病毒库可能用于回退，请保留原件。另加 Apple 组件、XMind、向日葵 3 条逐文件日志规则。腾讯游戏截图、邮件附件和笔记备份未按整目录纳入。

### 2026.12.28.6 · 混合目录逐文件核对

沿用 199 条只读目录规则，另加 29 条文件规则。仅检查指定父目录的直接文件。按文件全名、日期格式、扩展名或缓存块命名匹配。路径中的 `{number}` 仅展开快照里 5 至 12 位数字组成的一级目录。QQ 临时表情还需早于或等于快照完成时间减 7 天，缺失时间、无效时间和未来时间均跳过。其他文件不套用此期限。

文件索引不完整时跳过文件组。排除已计入的候选目录、系统核心保护、禁止删除、自定义归因及冲突。排除重解析、离线或按需加载的文件和目录入口。匹配结果单列在「文件核对（不计入）」，不改变快照归因或候选目录总量。例如 Intel GCC 仅列日期日志，保留同目录的数据库。网易 UU 仅列两种日志，保留程序组件。

历史样本按路径逐文件复核。基线的 35,663 条路径中，12,327 条位于候选目录，17,719 条受保护，2,113 条涉及特殊入口，1,730 条未见于快照。余下 1,774 条逐项复核如下。各项互斥，保留原因是本项目的判断。

| 复核结果 | 路径数 | 依据 |
| --- | ---: | --- |
| `fileReview` | 1,010 | 文件规则匹配，逐条核对了导出路径与快照大小 |
| `personal` | 250 | 笔记、备份、邮件附件、截图或未识别表情 |
| `applicationState` | 273 | 浏览器配置、会话、应用数据库及关联文件 |
| `installation` | 88 | 安装、更新和运行组件 |
| `security` | 83 | 安全软件数据、系统权限相关数据 |
| `specialFile` | 5 | 文件自身有按需加载等特殊属性 |
| `unverified` | 65 | 其余路径的布局或用途仍待验证 |

本次快照文件组总计 72,220,671 字节。比对仅验证同一批样本，未覆盖其他机器。未提供路径的汇总项不能用于推断具体文件。

历史样本另有 8,117 次目录打开失败，涉及 7,932 个不同路径。快照中可找到的 7 个目录均受保护或带重解析点。失败记录不能证明目录存在，不参与匹配。

### 2026.12.28.5 · 更新安装包、诊断日志和应用缓存

将一次独立扫描导出的路径与本机快照逐文件核对后，补充 19 条只读扫描规则，共 199 条。外部结果只提供路径线索，目录镜独立匹配内置规则，不加载外部清理组件。未提供文件路径的汇总项、快照中不存在的路径和个人文件均不用于扩大目录匹配范围。

六个已知桌面应用的更新器可能在根目录保留 `installer.exe`。只有文件索引完整、根目录有该安装包且其余文件符合更新布局时，才按整个更新目录统计。父项入选后不再重复计算 `pending`。混有其他文件时，仍按原有子目录规则单独判断。

补充 Windows 更新跟踪日志、调试符号缓存、Intel 调校工具日志、百度网盘组件日志、远程桌面缓存、QQ 音乐更新组件、联想应用商店图标和部分网页缓存。需要核验文件布局的目录沿用 4,096 个文件的上限。保护项、链接、离线和按需加载目录继续排除在候选之外。所有容量仅表示快照中的目录占用。

### 2026.12.28.4 · 小程序脚本缓存、内嵌网页缓存和联想日志

将微信小程序的 `applet/codecache` 纳入只读扫描。为 WeGame QBCore109、WeMail 的 CEF 组件和联想电脑管家补充 10 条网页缓存规则，另补两处联想运行日志，共 180 条 `scanOnly` 规则。路径根据本机快照中的 `.cachedata`、缓存索引、数据分块和日志文件名核对。仅匹配指定子目录，排除邮件附件、小程序用户数据、Cookie 和网站存储。

### 2026.12.28.3 · 直播伴侣、WeGame 和联想组件

为已有的直播伴侣 WatchDog 故障转储说明标记 `scanOnly`。新增 WeGame 加载组件的两处日志和联想电脑管家扩展组件的 CEF 网页缓存，共 167 条只读扫描规则。根据本机快照的路径、文件名和扩展名核对。规则不覆盖下载根目录、整套浏览器配置或邮件附件缓存。

### 2026.12.28.2 · 补充扫描路径和保护项对照

为 90 条已有说明和 3 条新规则标记 `scanOnly`，共 163 条只读扫描规则。补充 IDE 索引和日志、pnpm 元数据、应用内网页缓存、临时下载和待安装更新等。仅供核对的目录继续保留未知删除判断。NVIDIA Streamline 和联想应用商店 cicada 按本机快照布局推断用途，只有文件索引完整、全部文件符合对应转储或安装包命名特征且不含特殊属性时才列出。为限制读取量，这两个目录超过 4,096 个文件时跳过。

JetBrains 索引和日志、部分浏览器和编辑器缓存只在命中明确目录规则时才可区分上层保护与独立保护。快照和当前规则都必须证明受保护子项仅继承了同一应用上层规则。自定义保护、独立保护、归属冲突、链接及离线等特殊目录仍阻止计入。还原定制包、.NET 原生映像等保护项单列展示，不参与候选数量、占用及比例统计。

目录打开失败只能说明曾尝试访问该路径。项目级风险提示不能替代逐文件筛选条件。

### 2026.12.28.1 · 垃圾清理只读扫描

为 68 条已有说明和 2 条新增日志规则标注 `scanOnly`。扫描只在规则本身命中时列出目录，保留 `explain_only` 和 `unknown` 删除判断。子目录仍可继承说明。扫描结果不回写历史快照，也不改变原有 CLI 洞察的统计口径。

根据快照目录结构与文件扩展名复核 WebView2、Chromium 分区缓存、Crashpad 和联想组件的路径。[联想电脑管家日志说明](https://iknow.lenovo.com.cn/detail/185078)确认了 devicecenter 日志位置。[联想应用商店说明](https://iknow.lenovo.com.cn/detail/195276)介绍了日志用途，独立 LeAppStore 路径根据本机布局推断。

扫描跳过已知为空的目录、受保护的目录和含受保护子项的父候选。快照标明的重解析点、离线或按需加载目录及其后代不计入候选。已计入父目录时跳过子目录，部分大小和未知大小单独计数。

### 2026.12.24.8 · 企业办公、360 组件、Windows 应用包和第三方软件

新增 259 条规则，总计 1,718 条。其中 195 条保护资料或程序，64 条只说明用途。另改写 3 条旧说明，未增加清理候选。按现有快照的逻辑大小逐级核对，新增匹配最深到 `AppData` 下第 10 级。遇到重解析点停止。版本、账号、项目及重复资源分组沿用上层说明。

- **iTransfar 和钉钉**。在两个客户端的账号分组中都观察到 `dingtalk.db`、`members.db`、`calendar_v2.db` 等文件，工作台应用、下载包和展开目录也吻合。结合[专属钉钉说明](https://help.aliyun.com/zh/idaas/eiam/user-guide/dedicated-dingtalk-sso)判断布局相似。软件登记没有直接绑定 iTransfar 路径，因此保留归属不确定性。依据[阿里云离线包说明](https://help.aliyun.com/zh/document_detail/159596.html)和同级清单解释 `EAppFiles`，不可单凭 .amr 扩展名判断语音内容。账号位置只匹配一层，未读取数据库或日志正文。
- **360 浏览器组件**。`secoresdk/360se6/Application` 和 `greencore/softmgr/secore/Chrome-bin` 都有浏览器程序库、安装程序及界面资源，入口分别是 `360secore.exe` 和 `360greencore.exe`。结合 [360 社区对运行组件的答复](https://bbs.360.cn/thread-16186499-1-1.html)及[软件管家对内核依赖的说明](https://bbs.360.cn/forum.php?mod=viewthread&tid=16190217)解释对应分支。只在具体程序路径标注组件归属。没有确认哪款产品安装了它们，也不能推断两个版本可以互换。
- **Windows 应用包**。对 16 个包使用完整包系列名称，区分[记事本未保存的标签页](https://blogs.windows.com/windows-insider/2023/08/31/new-updates-for-snipping-tool-and-notepad-for-windows-insiders/)、[便笺同步状态](https://support.microsoft.com/en-us/windows/apps/stickynotes/where-did-my-sticky-notes-go)、[Clipchamp 媒体副本](https://support.microsoft.com/en-us/clipchamp/why-does-clipchamp-store-temporary-files-on-my-computer)及反馈附件等。`Client.CBS/AppData/CacheStorage` 内有 [.edb 数据库文件](https://learn.microsoft.com/en-us/windows/win32/extensible-storage-engine/extensible-storage-engine-files)，不能套用网页缓存说明。包的通用设置、临时文件和网络缓存仍按原规则处理。
- **网页资料**。仅在已核对的层级和应用分支解释 [WebView2 用户数据](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)及独立浏览会话。分别说明网页资源、登录状态、本地存储和离线数据，未把应用标识或工作区编号写成固定路径。通用 WebView2 规则不指定宿主软件。
- **第三方程序和工作资料**。按[Electron 打包方式](https://www.electronjs.org/docs/latest/tutorial/application-distribution/)区分运行时直接读取的归档和下载包。结合 [VS Code 会话](https://code.visualstudio.com/docs/agents/run/sessions/manage-sessions)、[Photoshop 神经滤镜](https://helpx.adobe.com/photoshop/desktop/effects-filters/neural-filters/neural-filters-faq.html)和索引中可见的文件类型，区分编辑记录、插件资料、模型及可以重新生成的预览资源。程序组件按配套关系保留。未证实用途的目录不按名称猜测删除风险。

### 2026.12.24.7 · 浏览器、开发工具和音视频应用的本机资料

新增 198 条规则，共 1,459 条。其中 152 条保护资料或程序，46 条只解释用途。另修订 14 条旧规则，没有新增清理候选。沿用已有的网页存储、代码索引和编辑器设置说明，只在已核对的产品路径中匹配。

**风险调整**。将 `Microsoft/Office/16.0/Wef` 从低风险、有条件清理改为保护。快照中加载项的 WebView2 资料同时有 Cookie、IndexedDB 和网页缓存。[微软的排障说明](https://learn.microsoft.com/office/dev/add-ins/testing/clear-cache)指出，单删清单可能使所有加载项无法加载。需要重置时先保留工作，按微软的步骤处理。下文旧版分类只作历史记录。

| 分支 | 新增 | 核验依据和适用范围 |
| --- | ---: | --- |
| Google | 38 | 按 [Chrome 浏览资料](https://support.google.com/chrome/answer/2392709)和[扩展存储](https://developer.chrome.com/docs/extensions/reference/api/storage)区分扩展程序、设置、网站数据库与会话。浏览资料仅细分核对过的 Default。Android Studio 的索引和插件规则限定在本次核对的 2024.2 目录。 |
| Microsoft | 47 | 参考 [Edge 浏览资料](https://support.microsoft.com/en-us/edge/view-and-delete-browser-history-in-microsoft-edge)、[WebView2 存储](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/clear-browsing-data)及下文既有 Edge 组件清单核验。另区分 [Word 默认模板](https://support.microsoft.com/en-gb/word/change-the-normal-template-normal-dotm)、[Office 云字体](https://support.microsoft.com/en-us/office/fonts/cloud-fonts-in-office)和 [LLVM-MinGW 编译工具](https://github.com/mstorsjo/llvm-mingw)。不推断模型的具体调用页面。 |
| pnpm | 10 | 根据 [pnpm 仓库](https://pnpm.io/cli/store)、[共享依赖链接](https://pnpm.io/11.x/global-virtual-store)和[元数据缓存](https://pnpm.io/13.x/cli/cache-prune)，分开说明依赖内容、索引、链接、临时命令及 pnpm 自身的程序。版本目录并存无法证明旧版已停用。 |
| Devin | 25 | 结合[会话恢复](https://docs.devin.ai/cli/essential-commands)、[SQLite 写入日志](https://www.sqlite.org/wal.html)和既有桌面端核验，区分会话主库、写入日志、共享文件、摘要、编辑器状态备份与内置浏览器。只匹配指定文件，未读取对话内容。 |
| 抖音直播伴侣 | 25 | 在既有签名核验基础上，结合[直播伴侣功能](https://streamingtool.douyin.com/anonymous)及实际文件类型，区分礼物包中的视频、动效配置、直播源设置和运行组件。`gecko_cache` 下有语音识别和 AI 辅助程序。不能据此推断每个模型对应的具体效果。 |
| 微信开发者工具 | 32 | 结合[小程序调试说明](https://github.com/TencentCloudBase/skills/blob/main/skills/miniprogram-development/references/devtools-debug-preview.md)与此前核对过的安装器签名和包布局，分开说明更新包、工具代码、基础库、编译结果、编辑器备份和本地调试数据。配置标识只匹配一层，不绑定具体账号。 |
| CapCut | 21 | 结合 [CapCut 字体说明](https://www.capcut.com/help/material-of-text)、[特效可用性说明](https://www.capcut.com/help/template-unavailable)及此前的本机核验，分别说明草稿、视频、素材库、特效模型、预览缩略图和波形。没有把 CapCut 的布局照搬给 JianyingPro，也不推断草稿是否已经同步。 |

以 `AppData` 的直接子目录为第一级。按快照逻辑大小逐层查看，遇到重解析点停止。新增匹配最深到第 11 级。重复的版本、散列和项目目录沿用上层说明。产品文档用于核对功能，具体路径还依据索引文件名、文件类型及既有核验记录。命中规则不能证明程序在用、资源仍可下载或存在可用备份。

### 2026.12.24.6 · AppData 中的开发工具、网页资料和插件

新增 132 条规则，共 1,261 条。其中 87 条保护资料或程序，45 条只解释用途。另修订 JetBrains 本地插件目录的说明。没有新增清理候选，也没有放宽原有清理条件。

从 `AppData` 的直接子目录算第一级。下面列出的深度是新增规则最深的匹配位置。继续核对下层文件名和类型时，遇到用途相同的内部结构就沿用上层说明。账号、工作区标识和版本分组只在指定位置匹配一层，不根据编号判断新旧副本能否替代。

| 分支 | 新增 | 最深 | 核对结果 |
| --- | ---: | ---: | --- |
| JetBrains 的 Local 和 Roaming | 35 | 7 | 对照[代码结构索引](https://plugins.jetbrains.com/docs/intellij/stub-indexes.html)、[索引诊断](https://support.jetbrains.com/hc/en-us/articles/40158208479762-Indexing-diagnostics-101)和[查询控制台](https://www.jetbrains.com/help/datagrip/query-consoles.html)，区分可重建的分析结果、无法补记的诊断报告和用户写的 SQL。Local 的插件目录还出现过程序库和预览图。Roaming 里的插件按实际功能说明，多平台程序随插件一起保护。 |
| WPS 加载项 | 18 | 11 | [WPS 智能工具箱案例](https://www.wps.cn/learning/room/d/287332)和既有加载记录支持识别插件池。`download.7z` 仅匹配包目录内的同名文件。`listV3` 依据索引中的 `pluginlist.plg`、`ids` 等说明清单用途，不推断具体编号。结合 [CEF 存储说明](https://cef-builds.spotifycdn.com/docs/115.3/structcef__settings__t.html)检查面板资料，`cef/*/cache` 包含网站数据，只有再下一层的 `Cache` 解释为网页资源缓存。 |
| 微信小程序及企业微信运行组件 | 31 | 10 | 结合[微信小程序接口](https://github.com/wechat-miniprogram/api-typings)、[腾讯 MMKV](https://github.com/Tencent/MMKV)和 [SQLite 写入日志](https://www.sqlite.org/wal.html)，区分用户文件、临时文件、本地状态、基础库和数据库。微信与企业微信的启动接口和运行程序分别匹配。页面包的用途依据索引中的脚本、样式和模板判断，不推断具体小程序或存储内容。 |
| Codex 应用包的 LocalCache | 48 | 13 | 根据 [Windows 应用包重定向](https://learn.microsoft.com/en-us/windows/uwp/porting/desktop-to-uwp-behind-the-scenes)、[浏览器用户资料](https://chromium.googlesource.com/chromium/src/+/HEAD/docs/user_data_dir.md)和 [Java 语言服务](https://github.com/eclipse-jdtls/eclipse.jdt.ls)，区分命令行程序、桌面日志、分开的浏览会话和工作区元数据。其他程序的 `EBWebView` 只说明 WebView2 用途，不根据所在应用包指定软件归属。 |

文档和上游源码用于核对功能，具体路径还结合快照里的目录结构和文件名。不能由路径确认本地数据已同步、旧组件已停用或故障日志已无用。已有快照保留采集时的归因，使用包含新规则的版本重新采集后才会更新。

### 2026.12.24.5 · AppData 中的应用资料和运行组件

从 `AppData` 的直接子目录 `Local`、`Roaming` 和 `LocalLow` 算第一级，按快照占用逐级核对至第四级，遇到重解析点停止。新增 242 条规则，共 1,129 条。其中 176 条保护资料或程序，66 条只说明用途。另修订 57 条已有规则，未新增清理候选。

- **开发工具**。JetBrains 的索引可以重建，[本地历史](https://www.jetbrains.com/help/idea/local-history.html)却可能保存未提交代码的唯一旧版本。区分 `Local` 下暂存的插件包和 `Roaming` 下实际加载的插件。[WinGet 的便携应用目录](https://github.com/microsoft/winget-cli/blob/master/doc/Settings.md)可以直接存放程序，删除后原有命令可能失效。
- **Linux 虚拟磁盘**。根据 [WSL 的默认存储位置](https://github.com/microsoft/WSL/blob/d310478aff641972adb83ff36d1e782362de5452/src/windows/common/WslCoreConfig.cpp)和[磁盘说明](https://learn.microsoft.com/en-us/windows/wsl/vhd-size)，保护 `Local/wsl`，仅将 `wsl/*/ext4.vhdx` 文件识别为虚拟磁盘。不能从目录名推断发行版或使用状态。
- **内置浏览器**。对照 [Chromium 用户资料布局](https://chromium.googlesource.com/chromium/src/+/HEAD/docs/user_data_dir.md)和 [WebView2 用户数据说明](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)，区分网页缓存、登录状态和本地网站数据。快照中 `Steam/htmlcache/Default` 含 `History`、`Web Data` 等文件名，故将整个 `htmlcache` 从有条件清理改为保护，并同步修正安装目录下的维护提示。下文旧版分类仅作历史记录。
- **应用扩展和本地资料**。结合[腾讯产品说明](https://www.tencent.com/Who%20we%20are/)、[WPS 加载项示例](https://www.wps.cn/learning/room/d/248919)、快照中的文件名和既有核验记录，分别说明微信和企业微信的插件、小程序环境、日志及 WPS 加载项。Codex 和 Devin 的运行程序、会话、编辑历史也分开说明。产品文档有时只能证明功能，具体路径还需结合已核对的布局。未将账号、工作区标识或未知应用的同名子目录写成通用规则。

### 2026.12.24.4 · 用户主目录里的应用和开发工具

按 `UserProfile` 下一级至四级目录的实际布局核对，新增 203 条规则，共 887 条。其中 177 条保护资料或程序，26 条只说明用途。另改写 25 条已有说明，保留原匹配条件和风险等级。本批没有新增清理候选。

- **对话和工作成果**。区分 Codex 的[本地历史数据库](https://github.com/openai/codex/blob/968b7400427309832ef8574308d3b51673a34d49/codex-rs/state/src/sqlite.rs)、[独立工作区](https://developers.openai.com/codex/app/worktrees/)、插件和 Windows 沙箱。数据库只匹配已核对的文件名，不把版本号或其他 SQLite 文件一概认作聊天记录。不能根据两种存储位置同时存在推断互为备份。
- **共享目录**。[Gemini CLI 会话](https://geminicli.com/docs/cli/session-management/)可以在 `.gemini/tmp/*/chats`，而 [Antigravity](https://antigravity.google/docs/hooks/) 把任务记录放在同一主目录的其他分支。对照[会话存储问题报告](https://discuss.ai.google.dev/t/corrupted-conversation-file-causes-silent-chat-failure-history-loss/142054)和快照，只解释对话目录，不假定特定数据库格式。`.agents/skills` 也不绑定单一产品。
- **插件、依赖和程序**。结合 [Gradle 目录布局](https://docs.gradle.org/current/userguide/directory_layout.html)、[Cargo 用户目录](https://doc.rust-lang.org/cargo/guide/cargo-home.html)、[ZCode 存储说明](https://github.com/zai-org/ZCode/blob/main/docs/settings-storage-management.md)、[DeepSeek Harness 桌面运行环境](https://github.com/deepseek-ai/deepseek-harness/blob/master/apps/desktop/README.zh.md)和 [Cline 数据布局](https://docs.cline.bot/getting-started/config)区分下载副本、实际加载的程序、原始会话和索引。已有工具维护建议只适用于原规则指定的路径。
- **云盘和兼容入口**。`WPSDrive` 的布局来自索引及 [WPS 社区案例](https://bbs.wps.cn/topic/45618)。[WPS 双向同步说明](https://help.wps.cn/c/wps-cloud-service-cjwt/2114603221812502530)仅适用于启用对应同步方式的文件，不代表所有本地删除都会同步。[Cockpit Tools](https://github.com/jlcodes99/cockpit-tools) 的新旧入口可能共用资料。快照未解析链接目标，也不能用目录名判断云端状态。
- **证据范围**。各条的 `source` 有时只说明产品功能，具体位置还参考了快照中程序名、文件类型和目录组合。例如 FFmpeg 的安装路径可自选，QClaw 的子目录只按观察到的 [OpenClaw 布局](https://docs.openclaw.ai/cli/backup)解释。共享的 `tools`、`bin`、`logs` 只识别已核对的子路径。账户编号、项目名、会话标识和本机测试目录不进入规则。版本、哈希或日期分组下的同类内容沿用上层说明。

### 2026.12.24.3 · 用途和删除影响

改写前两批涉及的 121 条规则说明，仍为 684 条。匹配范围、风险等级和清理条件不变。

写说明时，读者应能从前两项判断自己会失去什么。

- `summary` 说明哪个程序在这里存什么、平时做什么操作会用到它。避免只重复目录名或分类。
- `impact` 说明删除后具体会发生什么，哪些内容能自动重建、需要重新下载或登录，哪些只能从备份恢复。遇到链接，区分移除入口和删除目标文件的后果。
- `precondition` 写明操作前要核对什么。无法确认的用途或恢复方式应说明不确定之处，不能仅凭目录名断言可以删除。

### 2026.12.24.2 · 用户主目录下的共享数据

新增 67 条内置规则，共 684 条。其中 55 条保护资料和运行依赖，12 条只解释用途。本批没有新增清理候选。以下路径都相对于 `UserProfile`。

- `.cache`、`.config`、`.local`、`.local/share` 和 `.local/state` 只匹配目录本身。说明参考 [XDG 目录规范](https://specifications.freedesktop.org/basedir/)，具体应用可能采用其他布局。未读取环境变量指向的目录。原有模型、容器、Claude Code 版本等子规则继续独立生效。
- `.cache/codex-runtimes` 的路径依据来自[之前核验的运行清单](verified-ai-and-size-windows-0.7.0.json)和已发布快照中的依赖布局。[产品说明](https://openai.com/index/introducing-the-codex-app/)仅确认产品背景。区分主运行包、原生工具、Node.js、Python、插件、备份与语言服务，不推断当前版本。只在 `.cache/pkg` 父目录说明 [pkg 原生模块落盘机制](https://github.com/yao-pkg/pkg/blob/v6.3.0/prelude/bootstrap.js)，不把散列目录名绑定到某个应用。
- [Magpie 文件布局](https://github.com/yetone/magpie/blob/main/docs/reference.md#files)区分两处目录。配置根下有[会话切换前的副本](https://github.com/yetone/magpie/blob/main/internal/sessions/codex_provider.go)、[自动备份与导入前备份](https://github.com/yetone/magpie/blob/main/docs/subsystems/sync-backup.md)、路由和调用统计。缓存根下单独识别 Bun、安装缓存、宿主脚本、模型列表及部分解析结果。版本化路径只匹配已核对的格式。
- OpenCode 的工具入口在 [v1.0.210](https://github.com/anomalyco/opencode/blob/v1.0.210/packages/opencode/src/global/index.ts) 和 [v1.3.0](https://github.com/anomalyco/opencode/blob/v1.3.0/packages/opencode/src/global/index.ts) 分别使用数据根与缓存根下的 bin。RubyGems 的[旧版规格缓存](https://github.com/ruby/rubygems/blob/v3.4.20/lib/rubygems/defaults.rb)和[用户安装、签名材料](https://github.com/ruby/rubygems/blob/master/lib/rubygems/defaults.rb)也分开说明。文件路径仅在文件匹配时生效。
- [gdown](https://github.com/wkentaro/gdown/blob/main/gdown/download.py) 可在缓存根下保存 Cookie。[Claude Code 更新记录](https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md#21277)说明了下载暂存区的用途。`vscode-ripgrep` 对照 [get-ripgrep 0.0.3](https://www.npmjs.com/package/@joshua.litt/get-ripgrep/v/0.0.3) 的 `dist/downloadRipGrep.js`，不推定 VS Code 是唯一使用者。

### 2026.12.24.1 · Windows 用户目录与凭据

本版新增 53 条规则，共 617 条。另沿用 `win-app-package-local` 的 ID，将应用包的 `LocalCache` 从疑似垃圾改为保护。没有新增清理候选。

- 使用 [Windows 已知文件夹](https://learn.microsoft.com/windows/win32/shell/knownfolderid) 解析联系人、收藏夹、链接、游戏存档、保存的搜索、用户程序、网络和打印机快捷方式、最近项目、发送到、开始菜单及模板。用户配置文件和 `AppData` 只说明父目录，子目录仍独立匹配。
- 兼容入口限定在 `UserProfile`、`Documents` 或 `LocalAppData` 下，区分中英文开始菜单名称。仅名称相同、属性缺失或只有离线属性均不命中。单独使用 CLI `explain` 时没有索引属性，请用 `analyze` 查看快照归因。[Windows 兼容链接](https://learn.microsoft.com/windows/win32/vss/junction-points)和[重解析点](https://learn.microsoft.com/windows/win32/fileio/reparse-points)说明了为何不能凭该标记断定实际目标。
- [应用包数据](https://learn.microsoft.com/windows/uwp/get-started/fileio-learning-track)区分 `LocalState` 和 `LocalCache`。不参与备份的数据也可能包含唯一副本。保留更深层应用专属规则。
- 凭据保护覆盖 SSH、Kubernetes、AWS、Azure、GnuPG、Docker 上下文、可能的 Tauri 签名材料和[本项目默认签名目录](../scripts/release.ps1)。Windows 下分别说明[用户凭据与保护目录](https://learn.microsoft.com/en-us/fslogix/tutorial-configure-profile-containers)、[密钥存储](https://learn.microsoft.com/windows/win32/seccng/key-storage-and-retrieval)、证书、保管库及登录状态。路径仅提供用途线索，不确认存在密钥、账户、有效会话或备份。

规则随程序编译。使用包含本版规则的程序重新识别当前完整快照或重新采集后，已保存的解释才会更新。

### 早期规则版本

规则版 `2026.12.21.1` 将会改变状态的命令从维护前提中移出，仅在选中目录、核对规则和运行状态后展示。旧快照保留原解释，可通过重新识别应用新规则。

规则版 `2026.12.17.2` 共 **564 条**内置规则（在 `2026.12.17.1` 基础上对齐 Mole Windows 权威路径与防呆边界，净增 94 条高精确度子目录规则，总计较 `2026.12.13.1` 的 362 条新增 202 条）：

- **Mole Windows 权威对齐与冲突收紧**：修正 `LocalAppData/SquirrelTemp` 路径（移除多余 `Temp` 层级）；将 `.mix/archives`、`.stack/snapshots`、`ProgramFilesX86/Steam/appcache`、`JianyingPro/User Data/Cache`、`CapCut/User Data/Cache`、`Teams EBWebView` 根、`cursor-agent` 根、`MSBuild` 根与 `pypoetry/Cache/virtualenvs` 收紧为受保护规则（`do_not_delete`），防止误清全局工具、登录态或素材库。
- **精细化可清缓存叶子补全**：拆分并补充 `Teams EBWebView/*/Cache`、`cursor-agent/versions`、`pypoetry/Cache/{artifacts,cache}`、`.cargo/registry/cache`、`.rustup/downloads`、`go/pkg/mod/cache`、`JetBrains/*/index`、`WER/{ReportArchive,ReportQueue}`、`VulkanCache`、`NVIDIA/DisplayDriver`、`NVIDIA app OTA`、剪映/CapCut `CEF` 缓存、`飞书/Lark/QQ NT`、游戏平台（`Epic/EA/GOG/Ubisoft/Battle.net`）及 `Kiro/CodeBuddy/Notion/Obsidian` 等 94 条精细缓存/日志叶子规则，同时将 `LocalAppData/Steam/htmlcache` 对齐为可按条件清理的浏览器缓存。
- **AI CLI 与新兴 AI 编辑器**：保留并完善 Claude Code（`.claude` 配置/会话保护、`.local/share/claude/versions` 多版本二进制、`.local/bin` 通用用户启动器、`.local/state/claude` 安装锁状态）、Codex 独立包（`.codex/packages/standalone`）、Cursor Agent（仅 `versions`）、GitHub Copilot CLI（`copilot/pkg/win32-x64` / `win32-arm64`）、Trae、Qoder、T3 Code（含 `Partitions/*/Cache`）与 Zed 缓存规则。
- **现代开发工具链与编辑器**：涵盖 VS Code / VS Code Insiders、`vscode-cpptools`、TypeScript 语言服务器 ATA 缓存、`node-gyp`、`electron`、`pyenv`、`pytest_cache`、NuGet 插件缓存、MSBuild、Visual Studio `ImageCache`、`mise`、Podman 容器存储（`.local/share/containers`）、Terraform 插件缓存、`gcloud` 日志、GitHub CLI（保护 `hosts.yml` 等凭据）、Hex/Mix/Stack/Opam 及 Sublime Text 缓存。
- **浏览器通道、办公、云盘与安装器暂存**：涵盖 Chrome Beta/Canary、Edge Beta/Dev、Vivaldi、Firefox `startupCache`/`shader-cache`、Office Web Add-ins（`Wef`）、Outlook 脱机通讯簿、OneDrive 安装日志、Google `DriveFS` 保护及日志、Autodesk 缓存、`LocalAppData/SquirrelTemp`、DirectX 管线着色器缓存、Discord PTB/Canary 与 Vesktop。
- **反向防呆经验强化**：明确标注 Gradle 锁文件禁止构建期间手删、Maven `.m2/repository` 默认保留、GPU 着色器清理后的首次编译卡顿影响、包管理器优先使用官方 CLI 命令（如 `pnpm store prune`、`uv cache clean`、`go clean -cache`）以及 `Downloads` 目录中的 `.exe` 可能是便携版程序而不可视作普通安装包。

规则版 `2026.12.13.1` 原有 362 条规则（在 `2026.12.10.4` 基础上收紧了 `Windows/Panther`、盘符根 `NVIDIA`/`AMD` 及微信、剪映、Steam、Chrome/Edge 缓存的分类与保护级别）。在已有的 AI 工具、模型与运行环境说明之外，包含两条目录子树说明：

- Yarn Classic：`%LOCALAPPDATA%\Yarn\Cache\v6` 是 v6 格式的依赖缓存，按 [官方缓存文档](https://classic.yarnpkg.com/en/docs/cli/cache) 使用 `yarn cache dir` 核对。路径基于 [Windows 缓存根](https://github.com/yarnpkg/yarn/blob/v1.22.22/src/util/user-dirs.js) 和 [缓存版本定义](https://github.com/yarnpkg/yarn/blob/v1.22.22/src/constants.js)。不匹配 `Yarn\Data\global`，也不增加清理候选。
- JetBrains：`%APPDATA%\JetBrains\<产品><版本>\plugins` 是 [默认用户插件目录](https://www.jetbrains.com/help/idea/directories-used-by-the-ide-to-store-settings-caches-plugins-and-logs.html#plugins-directory)。插件子树按程序文件保护，在 [Settings → Plugins → Installed](https://www.jetbrains.com/help/idea/managing-plugins.html#uninstall-plugin) 管理。自定义 `idea.plugins.path` 需按实际配置核对。

规则仍沿用 schema 2，用 `summary` 解释用途、`impact` 解释重建或丢失风险、`precondition` 展示管理指引、`source` 记录官方依据。未能确认发行版归属的 WSL 目录继续待核验。

| 范围 | 说明与管理原则 |
| --- | --- |
| Codex | 识别默认 `.codex`、会话、归档、配置及文件凭据。会话和凭据按持久数据保护；归档不代表垃圾，不读取凭据内容。 |
| Cursor | 保留用户配置、工作区状态和本地历史，避免把混合应用目录整体视为缓存。 |
| Ollama | 区分安装、日志更新、模型、清单和内容数据；模型通过 `ollama ls`、`ollama ps` 核对，再由用户使用模型管理命令处理。 |
| Hugging Face | 区分 Hub 仓库、共享内容、快照、引用、Xet、下游 assets 与令牌；Hub 清理先使用 `hf cache` 的只读查询或 `--dry-run`，不将其套用于上传暂存或整个根目录。 |
| Playwright | 浏览器属于运行依赖，保留客户端引用；在已有项目环境中检查安装列表，通过对应版本的官方命令管理。 |
| PyTorch、Whisper、ModelScope | 模型和数据集按用户资源保留，说明实际路径检查与官方存储配置方式；改变配置不等于已经迁移旧文件。 |

表中的 AI 与开发环境目录不会标记为可直接删除。仅三个精确根目录（Ollama 模型、Hugging Face Hub、Playwright 浏览器）标记 `official_tool_only`，其余均为 `do_not_delete`。模型根使用 `user_content`、浏览器运行时使用 `program_files`，不会被当成垃圾、缓存、日志或临时数据纳入清理容量估算；后续用户自定义规则的结果另计。

根变量仍只解析现有 Windows Known Folders。新规则不读取 `CODEX_HOME`、`OLLAMA_MODELS`、`HF_HOME`、`HF_HUB_CACHE`、`HF_XET_CACHE`、`HF_ASSETS_CACHE`、`HF_TOKEN_PATH`、`PLAYWRIGHT_BROWSERS_PATH`、`TORCH_HOME`、`XDG_CACHE_HOME` 或 `MODELSCOPE_CACHE` 的目标，也不探测 Python API 的自定义目录。指引中的变量仅提示人工核对实际运行环境；重定向目录可通过已有自定义规则解释。不同版本的命令能力需以本机 `--help` 为准，不假定变更环境变量会自动迁移已有数据。

更新后需重新采集，或在规则管理中对已有快照重新应用规则，才会更新已保存的归因。日志、临时文件、崩溃转储和浏览器缓存只提供维护建议。

### 0.7.0 可导入的 Windows 补充规则

[`verified-windows-0.7.0.json`](verified-windows-0.7.0.json) 可在 0.7.0 的「软件解释 → 导入 JSON」中合并，然后对完整快照运行「重新识别当前快照」。各条规则使用 Windows 已知根目录和稳定 ID，无需填写用户名，也不必替换已有规则。规则包只补用途、保护和管理指引。

| 软件 | 已核对的路径与用途 | 官方依据 |
| --- | --- | --- |
| NVIDIA Streamline | `ProgramData/NVIDIA/Streamline/Client-Win64-Shipping`：本机观察到按事故分目录的 `.dmp`。只解释这个宿主分支，不归类相邻的 NGX。 | [Streamline 异常处理](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuide.md#6-exception-handling) |
| Visual Studio | `ProgramData/Microsoft/VisualStudio/Packages`：安装器维护的组件包和相关状态。 | [Visual Studio 包缓存维护](https://learn.microsoft.com/visualstudio/install/disable-or-move-the-package-cache) |
| JetBrains IDE | `RoamingAppData/JetBrains` 仅解释父目录；为列出的产品版本单独说明 `options`。插件沿用内置规则。 | [JetBrains IDE 的配置与插件目录](https://www.jetbrains.com/help/idea/directories-used-by-the-ide-to-store-settings-caches-plugins-and-logs.html) |
| Playwright | `LocalAppData/ms-playwright` 下快照中实际出现的浏览器及配套二进制版本。保留 `.links` 原规则，未将其他分支一并归类。 | [Playwright 浏览器路径与维护](https://playwright.dev/docs/browsers)及[运行时注册表源码](https://github.com/microsoft/playwright/blob/main/packages/playwright-core/src/server/registry/index.ts) |
| pnpm | `LocalAppData/pnpm-cache`：包元数据、`dlx` 缓存和部分安装验证结果，与 `store` 分开。 | [pnpm `cacheDir` 文档](https://pnpm.io/settings/other#cachedir) |
| Yarn Classic | `LocalAppData/Yarn/Data` 仅解释父目录，`Data/global` 子树是全局安装；下载缓存仍由其他规则说明。 | [Yarn 全局安装管理](https://classic.yarnpkg.com/en/docs/cli/global)、[Windows 数据路径](https://github.com/yarnpkg/yarn/blob/v1.22.22/src/util/user-dirs.js)与[全局安装路径定义](https://github.com/yarnpkg/yarn/blob/v1.22.22/src/constants.js) |

腾讯、WPS 和 DaVinci Resolve 尚缺细分目录用途的证据，本批不归类这些支路。`LocalAppData/wsl` 的发行版归属仍待核验。

[`verified-ai-and-size-windows-0.7.0.json`](verified-ai-and-size-windows-0.7.0.json) 是下一批可合并导入的 0.7.0 规则。先按待解释目录的递归逻辑大小倒序排查，同组父子目录不重复计量；AI 工具和运行依赖另外过一遍，不因低于通用占用排序的门槛而跳过。厂商根目录和用户根目录只是排查入口，不能把总大小都算作已解释或可清理空间。

| 范围 | 本批确认的内容与依据 |
| --- | --- |
| Microsoft Office | 本机即点即用安装登记和程序文件指向同一 Office 根。解释共享安装根与 `root` 下的程序文件；通过 [Office 官方修复流程](https://support.microsoft.com/office/repair-an-office-application-7821d4b6-7c1d-4205-aa0e-a6b40c5bb88b)维护。 |
| Codex | [Codex 桌面应用说明](https://openai.com/index/introducing-the-codex-app/)配合本机运行清单和文件布局，区分 `.cache/codex-runtimes`、`LocalAppData/OpenAI/Codex` 的运行依赖和 [Windows 应用包数据](https://learn.microsoft.com/windows/apps/develop/data/store-and-retrieve-app-data)。`LocalCache` 不因名称而被视为可丢弃；未推定旧运行包已无人使用。 |
| Devin | 本机 `RoamingAppData/Devin/cli` 有会话数据库及配套文件。依据 Devin 的[用户级配置](https://docs.devin.ai/cli/reference/configuration/global-vs-local)、[会话恢复](https://docs.devin.ai/cli/essential-commands)和[日志路径](https://docs.devin.ai/cli/troubleshooting)，区分应用数据、会话状态与日志。 |
| Antigravity | 本机安装登记与程序资源相符，按 [Google 桌面安装程序](https://antigravity.google/download/)维护，和 Roaming 中的用户数据分开。 |
| Claude Code | 区分[本机安装二进制](https://code.claude.com/docs/en/setup)、[用户技能](https://code.claude.com/docs/en/skills)、[插件](https://code.claude.com/docs/en/plugins/overview)与[本地会话](https://code.claude.com/docs/en/data-usage)。不读取会话内容。 |

Codex 和 Devin 的本机布局只按已核对的具体分支匹配。未确认归属的 WSL，以及缺少子目录用途证据的腾讯、WPS、DaVinci Resolve 和 NVIDIA NGX 继续待核验。

### 0.7.0 · 高占用与 AI 目录的第二轮补充

[`verified-followup-windows-0.7.0.json`](verified-followup-windows-0.7.0.json) 是上一批之后合并导入的规则包。其中沿用原 ID 更新了 Codex 运行包规则，已识别的当前运行包仍使用更具体的原规则。这批只增加说明或保护，不将目录纳入现有清理候选。

| 软件 | 本轮路径与依据 |
| --- | --- |
| Android Studio | [Google 的 Windows 路径说明](https://developer.android.google.cn/studio/troubleshoot?hl=en)区分 `LocalAppData` 的系统目录和 `RoamingAppData` 的用户配置；另说明本机 2024.2 的索引、缓存与插件。 |
| Adobe Camera Raw | [Adobe 的镜头校正说明](https://helpx.adobe.com/x-productkb/multi/lens-profile-support.html)与 [DNG 相机配置说明](https://helpx.adobe.com/camera-raw/desktop/dng-and-file-formats/digital-negative.html)，配合本机 `CameraProfiles`、`LensProfiles` 的目录布局和文件类型。 |
| Postman | 本机安装登记与 `Postman/app-<版本>` 对应，按 [Postman 安装文档](https://learning.postman.com/docs/getting-started/installation/install-app/)维护；`Roaming` 下的应用数据沿用已有规则。 |
| NVIDIA NGX | [NVIDIA NGX 编程指南](https://docs.nvidia.com/ngx/programming-guide/index.html)说明图形功能与更新模块；快照中的 `NGX/models` 有 DLSS 等功能对应的版本化分支。只解释该子树，不扩展到整个 NVIDIA 数据根。 |
| Codex | 据本机 `previous-*` 下的依赖结构说明旧运行目录；依据 [MSIX 的 AppData 映射说明](https://learn.microsoft.com/windows/msix/desktop/desktop-to-uwp-behind-the-scenes)和本机布局，对 Windows 应用包中已核对的分支分别提供说明。 |
| DaVinci Resolve | [Blackmagic 的调色说明](https://www.blackmagicdesign.com/products/davinciresolve/color)和本机的 `.cube` 等文件确认 `Support/LUT`。同级的 `Support/plugins` 具体用途仍待核验。 |
| Windows 调试符号 | 本机 `C:/Symbols` 符合 [Microsoft 的调试符号存储布局](https://learn.microsoft.com/windows-hardware/drivers/debugger/symbol-path)。实际符号服务器和使用者仍以调试器设置为准。 |

腾讯、WPS 的大分支目前缺少具体用途与维护边界的证据，未加入本批规则。WSL 归属仍待核验。

### 0.7.0 · 微信日志、Resolve 共享组件与 WPSDrive

[`verified-wechat-resolve-wps-windows-0.7.0.json`](verified-wechat-resolve-wps-windows-0.7.0.json) 可合并导入 0.7.0。本批只说明用途或保护数据。

| 路径 | 核验结论与边界 |
| --- | --- |
| `RoamingAppData/Tencent/xwechat/log` | 本机读取目录元数据，找到 `.xlog`、`.ini` 和 `.mmap` 类文件；[腾讯 Mars](https://github.com/Tencent/mars)将 Xlog 说明为日志组件。只解释日志子树，不读取日志正文，不把 Xlog 通用配置当作微信实际保留周期。 |
| `ProgramData/Blackmagic Design/DaVinci Resolve/Support/plugins` | 已安装的 Blackmagic Design DaVinci Resolve `20.2.20010` 的 Windows Installer 文件表包含该路径，44 个文件的名称和长度与磁盘逐一匹配（42 个 `.bin`、2 个 `.dll`）。说明为已部署的共享程序资源；没有把 `.bin` 逐项归为 AI 模型，也不覆盖其他插件或渲染缓存位置。[Blackmagic Design 支持入口](https://www.blackmagicdesign.com/support/family/davinci-resolve-and-fusion) |
| `UserProfile/WPSDrive` | Windows 的 `WPSCloudProvider` 在该路径下登记了同步根，足以确认用途。已枚举的文件没有返回可用于确认同步完成的 Cloud Files 状态，未据此推断文件上传完成或未完成。只保护父目录，不替子项判定状态。[Windows 同步根](https://learn.microsoft.com/uwp/api/windows.storage.provider.storageprovidersyncrootmanager) · [Windows 占位文件状态](https://learn.microsoft.com/windows/win32/api/cfapi/ne-cfapi-cf_placeholder_state) |

归属未确认的 `LocalAppData/wsl` 沿用原分类。

### 0.7.0 · 微信运行环境和 WPS 扩展组件

[`verified-wechat-wps-extensions-windows-0.7.0.json`](verified-wechat-wps-extensions-windows-0.7.0.json) 可在 0.7.0 中合并导入。本批根据官方资料及本机进程、数字签名、目录结构核验。只读取必要的元数据，不读取微信、网页或 WPS 文档正文。

| 范围 | 本轮确认的用途与证据 |
| --- | --- |
| `RoamingAppData/kingsoft/wps/addons` | WPS Office 扩展组件及其本机数据。运行中的 WPS 进程从 `pool` 加载了插件管理组件，抽查的 PDF、云办公和视频组件二进制通过金山签名核验。`pool` 按版本化程序依赖保护；`data` 含本机运行数据和内嵌组件资料，仍按混合数据保护。具体子目录作用未证实的 `listV3` 等维持原分类。[WPS 加载项官方文档](https://open.wps.cn/documents/app-integration-dev/wps365/client/wpsoffice/wps-integration-mode/wps-addin-development/addin-overview) 说明产品的扩展机制，不规定本机路径。 |
| `RoamingAppData/Tencent/xwechat/radium` | 本机 `WeChatAppEx` 进程明确引用该路径。`users` 可见小程序资源及持久状态，`web/profiles` 可见 IndexedDB、Local Storage 和缓存等。分别说明和保护两支；不把整个目录当缓存。[微信小程序本地存储](https://developers.weixin.qq.com/miniprogram/dev/api/storage/wx.setStorage.html) · [微信 web-view](https://developers.weixin.qq.com/miniprogram/dev/component/web-view.html) |
| `RoamingAppData/Tencent/xwechat/xplugin` | 微信客户端扩展组件及管理数据。[腾讯 Windows 组件更新清单](https://dldir1v6.qq.com/weixin/Windows/XPlugin/updateConfigWin.xml)中列有 `RadiumWMPF`、`WeChatOCR` 和 `XFilesOfficeReader`，本机对应二进制的腾讯签名有效。`Plugins` 子树按版本化程序依赖保护，不推断 `info`、`config` 中各文件的具体用途。 |

本批没有新增清理候选。微信日志、WPSDrive 和归属未确认的 WSL 分支仍使用原有分类。

### 0.7.0 · 企业微信与 Lenovo 组件

[`verified-wxwork-lenovo-windows-0.7.0.json`](verified-wxwork-lenovo-windows-0.7.0.json) 可在 0.7.0 中合并导入。官方资料用于核对产品和功能；Windows 目录的具体归属还核对了本机进程、签名、安装清单或快捷方式。

| 路径 | 核验范围 |
| --- | --- |
| `RoamingAppData/Tencent/WXWork` | 本机活动进程 `WXWork.exe`、`wecom-agent.exe` 或 `WXWorkWeb.exe` 引用了这里。腾讯签名的 `libcef.dll`、`WeChatAppEx.exe` 和功能二进制分别对应嵌入式网页、小程序、OCR、邮箱、微盘、文档转换和 Flutter 运行依赖；`Log` 只说明用途，`wwmapp` 只说明观察到的会议 WebView 及混合状态。具体用途未核验的 `AIModel` 不改分类。[企业微信](https://work.weixin.qq.com/) · [Chromium Embedded Framework](https://bitbucket.org/chromiumembedded/cef/src/master/README.md) |
| `ProgramData/Lenovo/LeAppStore` | 快捷方式指向有效 Lenovo 签名的应用商店通知程序。`cicada` 下三份 `.exe` 的原始文件名均为 `StoreInstaller.exe`，并通过 Lenovo 签名核验；同级 `logs` 为诊断资料。没有判定安装包版本是否已废弃，也未归类 `LStoreSoftsCache` 的内部数据。[联想应用商店](https://lestore.lenovo.com/) |
| `ProgramData/Lenovo/LVAPRCU` | 根据 `AddinManifest.xml`、Lenovo 签名目录和 `VoiceLocalSearch.exe` 的产品信息核验 `Addins/VoiceAddinSearch` 为联想语音本地快搜加载项。其目录内存在数据库，未打开数据库，也未判定它是可重建索引；`AddinDatas` 等同级分支继续待核验。[联想语音](https://lva.lenovo.com.cn/) |

本批不扩充清理范围，也不更改归属未确认的 WSL 目录。

### 0.7.0 · 抖音直播伴侣、CapCut 与夸克

[`verified-mate-capcut-quark-windows-0.7.0.json`](verified-mate-capcut-quark-windows-0.7.0.json) 是可合并导入的规则包。目录用途以本机安装登记、签名、目录结构和文件元数据核验；官方文档用于确认产品及功能，不据此推断所有 Windows 路径或文件的保留周期。

| 路径 | 已核验的范围 |
| --- | --- |
| `RoamingAppData/webcast_mate` | 本机启动程序为有效签名的抖音直播伴侣。`gift` 的抽查目录同时包含媒体素材和动效配置或渲染资源；`gecko_cache/resources` 中可见资源包及元数据，`WatchDog` 和 `logs` 可见崩溃转储与日志。`model` 的具体用途未核验。[直播伴侣官网](https://streamingtool.douyin.com/) · [抖音直播互动能力](https://open.douyin.com/platform/resource/docs/ability/douyin-live-sdk/introduction/) |
| `LocalAppData/CapCut` | 本机登记和签名确认是 CapCut 桌面版。`User Data/Cache` 下区分特效资源、图像相关条目和资源数据库，`Resources` 可见字体、场景及调色文件；未读取数据库，也未将同级 `Videos` 归为可清理或可重建。[CapCut 桌面版](https://www.capcut.com/tools/desktop-video-editor) |
| `LocalAppData/Quark` | 本机安装登记的程序为阿里巴巴签名的 `quark.exe`。`Default` 是浏览器配置；`quark-agent/resources` 已确认的子项包括 Python 和 Node.js 包、Python 运行时及包管理器。智能体的 `cache`、任务分支和其他用户数据未细分，现有浏览器清理分类沿用原规则。[夸克帮助](https://www.quark.cn/documents/help/get-started) · [Chromium 用户数据目录说明](https://chromium.googlesource.com/chromium/src/+/HEAD/docs/user_data_dir.md) |

没有新增清理候选。WSL 归属未核验的目录仍保持原分类。

### 0.7.0 · 微信开发者工具、百度网盘与 Devin

[`verified-devtools-netdisk-devin-windows-0.7.0.json`](verified-devtools-netdisk-devin-windows-0.7.0.json) 的 23 条通用规则可合并导入。另有 6 条规则只匹配核验过的本机微信开发者工具配置目录，生成的 JSON 留在 `.work/batch-wechat-baidu-devin-070/local-devtools-profile-rules.json`，不把本机配置标识写入通用规则。

| 路径 | 已核验的范围 |
| --- | --- |
| `LocalAppData/微信开发者工具/User Data` | 本机安装登记与腾讯签名核实了工具归属；经核验的本机配置中，`WeappApplication` 的两份 `.exe` 是腾讯签名有效的 Windows 安装器。另区分 `WeappCode` 的代码和包、`WeappVendor` 与 `WeappForeignPkgs` 的依赖、`WeappPlugin` 的插件资料和 `Default` 的网页状态，不把这些目录当成可统一移除的缓存。`WeappCache` 未细分。[微信开发者工具文档](https://developers.weixin.qq.com/miniprogram/dev/devtools/devtools.html) |
| `RoamingAppData/baidu/BaiduNetdisk` | 根据本机安装登记与发行方签名，核验了 `module` 的内嵌网页、AI 运行、图片查看、播放、语音及配套程序库。`BrowserEngine` 内还包含数据库等状态资料。未读取数据库，也不凭此判断同步状态或某个模型的用途；`AutoUpdate` 分类未改。[百度网盘](https://pan.baidu.com/) |
| `RoamingAppData/Devin` | 本机安装代码、文件类型和目录结构支持区分桌面网页缓存、`CachedData`、内嵌浏览器分区、本地历史、ACP 消息数据库、全局状态及诊断日志。现有 `cli` 和未核验的 `WebStorage` 不改分类。[Electron 应用数据文档](https://www.electronjs.org/docs/latest/api/app) · [VS Code 本地历史](https://code.visualstudio.com/updates/v1_66#_local-history) · [Devin ACP](https://docs.devin.ai/cli/acp/zed) |

这些规则只提供说明或保护；未确认的 WSL 分支继续待核验。

### 0.7.0 · NVIDIA App、Magpie 与 Microsoft Edge

[`verified-nvidia-magpie-edge-windows-0.7.0.json`](verified-nvidia-magpie-edge-windows-0.7.0.json) 的 32 条通用规则可合并导入。另有 1 条只匹配本机核验过的 NVIDIA 下载器子目录，保存在 `.work/batch-nvidia-magpie-edge-070/local-nvidia-downloader-rule.json`。本批只说明用途或保护资料。

| 路径 | 已核验的范围 |
| --- | --- |
| `ProgramData/NVIDIA Corporation/NVIDIA App/UpdateFramework` | `ota-artifacts` 含 NVIDIA 签名有效的应用安装程序、嵌入式浏览组件和图像处理组件；`plugins` 中的更新框架 DLL 也通过 NVIDIA 签名核验。只确认更新用途，未判定版本是否过期。`UXD`、`NvBackend` 等相邻分支仍待核验。[NVIDIA App](https://www.nvidia.com/en-us/software/nvidia-app/) |
| `ProgramData/NVIDIA Corporation/Downloader` | `latest` 是安装工作集，包含 NVIDIA App、FrameView、ShadowPlay 等安装组件。另有一个标识化子目录实际存放 NVIDIA 签名有效的 NVIDIA App 安装程序，只匹配该本机目录。保留 `Downloader` 父目录的内置分类；目录名 `latest` 不代表当前公开发布版本。[NVIDIA App 更新说明](https://www.nvidia.com/en-us/software/nvidia-app/release-highlights/) |
| `UserProfile/.config/Magpie`、`UserProfile/.cache/Magpie` | 已安装的是 yetone 的 AI 工具 Magpie。[官方目录定义](https://github.com/yetone/magpie/blob/0e10cea432560061a1b675aae694b3f2d107aca2/internal/appdir/appdir.go)区分持久资料和本机缓存；[`trash/codex-provider`](https://github.com/yetone/magpie/blob/0e10cea432560061a1b675aae694b3f2d107aca2/internal/sessions/codex_provider.go)保存切换提供方前的会话文件副本。另区分路由历史、调用留存、调用解析缓存、提供方图标和 [Bun 运行时](https://github.com/yetone/magpie/blob/0e10cea432560061a1b675aae694b3f2d107aca2/internal/plugin/bun.go)。安装目录的 `webview-profile` 确认了 `RoamingAppData/magpie-windows-amd64.exe` 是应用的 WebView2 数据目录；保留其内部原有缓存分类。`models` 等未核验分支不改动，未读取会话正文。 |
| `LocalAppData/Microsoft/Edge` | 依据 [Microsoft 的用户数据目录说明](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-browser-policies/userdatadir)区分本地数据根、默认配置、扩展和网站持久存储。根据本机组件清单确认 `ProvenanceData` 是图像分类模型、`ProvenanceDataTensors` 是输入向量；另核验语言检测和中文实体抽取组件，不推断这些模型的具体功能入口。依据 Chromium 源码核验 [组件包缓存](https://chromium.googlesource.com/chromium/src/+/HEAD/chrome/browser/component_updater/chrome_component_updater_configurator.cc)、[Widevine](https://chromium.googlesource.com/chromium/src/+/HEAD/chrome/browser/component_updater/widevine_cdm_component_installer.cc)与[子资源过滤规则](https://chromium.googlesource.com/chromium/src/+/HEAD/chrome/browser/component_updater/subresource_filter_component_installer.cc)。保留已有清理分类；`Edge Wallet` 和配置内的 `Default/EntityExtraction` 仍待核验。未读取浏览数据正文。 |

未确认的 `LocalAppData/wsl` 维持原分类。验收逐路径比较清理候选，并单独比较 Edge 缓存和 NVIDIA Downloader 父目录。

### 0.7.0 · NVIDIA 后端与日志、Magpie 模型列表、Edge Wallet

[`verified-nvidia-backend-magpie-models-edge-wallet-windows-0.7.0.json`](verified-nvidia-backend-magpie-models-edge-wallet-windows-0.7.0.json) 可在 0.7.0 中合并导入。此批只补用途说明和保护。

| 路径 | 已核验的范围 |
| --- | --- |
| `LocalAppData/Microsoft/Edge/User Data/Edge Wallet` | 本机版本目录的清单名为 `Edge Wallet`。结账、钱包和本地化子目录包含 HTML、脚本与语言资源。说明为浏览器界面组件；未读取存储的付款资料，也不根据文件存在判定功能当前可用。[Microsoft Edge Wallet Checkout 政策](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-policies/edgewalletcheckoutenabled) |
| `LocalAppData/NVIDIA Corporation/NVIDIA App/NvBackend` 与 `ProgramFiles/NVIDIA Corporation/NVIDIA App/NvBackend` | 用户目录包含配置、日志和运行资料；单独说明 `ApplicationOntology` 的 NVIDIA 签名组件及配套数据，以及 `Recommendations` 的按游戏组织的设置和翻译资料。安装目录中的 `NvBackend64.dll`、`NvBackendAPI64.dll` 等通过 NVIDIA 签名核验。`DAO` 与 `ApplicationState` 的内部用途仍待核验。[NVIDIA App FAQ：游戏推荐设置](https://www.nvidia.com/en-us/software/nvidia-app/faq/) |
| `ProgramData/NVIDIA Corporation/NVIDIA App/UXD` 与其 `LocalAppData` 对应目录 | 实际文件为按进程命名的 `.log` 和 `.log1`，区分共享日志和当前用户日志。未读取日志正文，未判断采集内容、保留周期或上传状态。[NVIDIA App](https://www.nvidia.com/en-us/software/nvidia-app/) |
| `UserProfile/.cache/Magpie/models` | [Magpie 文件布局](https://github.com/yetone/magpie/blob/0e10cea432560061a1b675aae694b3f2d107aca2/docs/reference.md#files)和[目录源码](https://github.com/yetone/magpie/blob/0e10cea432560061a1b675aae694b3f2d107aca2/internal/catalog/live.go)明确将其用于缓存提供方返回的模型列表。核对了本机 JSON 类型和模型列表结构；这些是目录元数据，不是模型权重。 |
| `ProgramData/NVIDIA Corporation/NVIDIA App/NvBackend` | 共享目录中的 `config.xml` 根元素是 `BackendConfiguration`，只说明共享配置用途，不推断个别配置项。 |

未确认的 WSL 归属、Edge 的 `Default/EntityExtraction` 与 NVIDIA 后端中证据不足的子目录维持原分类；已有缓存和清理候选以逐路径核对为准。

### 0.7.0 · AppData 中的影刀、OpenFilm 与 LLVM-MinGW

[`verified-appdata-shadowbot-openfilm-winget-windows-0.7.0.json`](verified-appdata-shadowbot-openfilm-winget-windows-0.7.0.json) 的 12 条规则可合并导入。先核对 AppData 里实际待解释的子目录，占用采用快照中的递归逻辑大小，父子目录不重复计量。

| 路径 | 已核验的范围 |
| --- | --- |
| `LocalAppData/ShadowBot` | [影刀官方下载](https://www.yingdao.com/download)与本机安装登记确认产品归属。`Update` 的完整安装包和补丁包均通过杭州分叉智能科技有限公司签名核验；`cache/packages` 有 wheel 和压缩归档。`CEF`、`CEF_Main` 的 `User Data` 分别包含通过 Google 签名核验的 Widevine DLL。[CEF 项目](https://github.com/chromiumembedded/cef) · [Python wheel 规范](https://packaging.python.org/en/latest/specifications/binary-distribution-format/) |
| `LocalAppData/openfilm-desktop-updater` | 本机 `app-update.yml` 的缓存目录名和[官方 Windows 更新源](https://openfilm.dev/download/desktop/win/x64/latest.yml)吻合。根目录有安装器和差分更新块映射；`pending` 的安装器与本地 `update-info.json` 记录的 SHA-512 一致。该比对只确认本地文件与元数据一致，不判定包的发布签名或当前安装状态。[OpenFilm 桌面版](https://openfilm.dev/) · [Electron 更新器源码](https://github.com/electron-userland/electron-builder/blob/master/packages/electron-updater/src/DownloadedUpdateHelper.ts) |
| `LocalAppData/Microsoft/WinGet/Packages/MartinStorsjo.LLVM-MinGW.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe` | 本机 WinGet 登记的包 ID、安装路径和版本 `23.1.1-20260908` 与[官方 WinGet 清单](https://github.com/microsoft/winget-pkgs/tree/master/manifests/m/MartinStorsjo/LLVM-MinGW/UCRT/23.1.1-20260908)及[上游发行包](https://github.com/mstorsjo/llvm-mingw/releases/tag/20260908)吻合。说明为已安装的 LLVM-MinGW UCRT 便携工具链与包管理资料，只匹配该包，不改变其他 WinGet 软件分类。 |

影刀 `Users` 及两处 CEF 的 `cache` 不改分类；未确认的 WSL 归属继续待核验。更新目录只说明用途，不增加清理候选。

### 0.7.0 · AppData 中的 Forza Horizon 4、Steam 与 DeepSeek Harness

[`verified-appdata-forza-steam-dsh-windows-0.7.0.json`](verified-appdata-forza-steam-dsh-windows-0.7.0.json) 的 16 条规则可合并导入，只补充说明和保护。

| 路径 | 已核验的范围 |
| --- | --- |
| `LocalAppData/ForzaHorizon4` | [Steam 产品页](https://store.steampowered.com/app/1293830/Forza_Horizon_4/)与本机游戏登记确认归属。已安装程序内出现 `GraphicsCache`、`DrivatarGlobalCache` 与 CEF 标记。`scratch/GraphicsCache` 的四个 `.dat` 文件分别以车辆或赛道命名，只确认图形缓存用途，不判断内部格式或重建条件。`DrivatarGlobalCache` 确认为本机缓存分支；CEF 仅解释父目录，未读取存档或玩家记录。 |
| `LocalAppData/Steam` | [Valve 客户端更新记录](https://store.steampowered.com/oldnews/?feed=steam_client)说明其 Chromium 内嵌浏览器；本机 Steam WebHelper 的 Valve 签名有效。根据本机文件结构与 Chromium 的[磁盘缓存结构](https://chromium.googlesource.com/chromium/src/+/HEAD/net/disk_cache/blockfile/disk_format.h)和 [JavaScript 编译缓存源码](https://chromium.googlesource.com/chromium/src/+/HEAD/content/browser/code_cache/generated_code_cache_context.cc)区分网页缓存和脚本缓存。另说明两处 Widevine、组件包缓存及 IndexedDB；未读取浏览数据。`htmlcache` 父目录和已有缓存路径仍沿用原分类。 |
| `LocalAppData/@deepseek-aidsh-desktop-updater` | 已安装 DeepSeek Harness 的更新配置指向[官方 Windows 更新源](https://download.deepseek.com/dsh-desk/feeds/win-x64/stable.yml)。根目录与 `pending` 中的两份安装器均通过 DeepSeek 签名核验，SHA-512 也分别与官方清单中的 `0.2.2-rc.5` 安装包一致；只说明更新用途，不推断两份文件各自的安装状态或是否还能移除。 |

Forza 的 `LiveryCache`、`User_`、`User_PCLocalStorageDirectory` 和归属未确认的 WSL 维持原分类。此次不增加清理候选。
