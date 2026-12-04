# Windows 验收矩阵

将独立测试缓存、截图和报告保留在 `.work`。测试只读取真实目录，Unicode 边界对象由验收脚本创建。使用同一个普通用户桌面会话运行应用与 Everything，默认实例 IPC 可用。NSIS 和 WebView2 使用实际 Windows 运行时。

| 验收项 | 操作与判断 |
| --- | --- |
| SDK 和连接条件 | `scripts/verify-windows.ps1 -RunNativeSdkTest`。查看实际版本、就绪和能力。另用测试桌面或 VM 验证缺 DLL、客户端关闭、索引加载和启用/禁用大小场景。每类失败应显示对应诊断，空结果应可作为一次零目录的查询正常完成。 |
| 代次和取消 | 原生测试以真实 SDK 同时查询 C、E 两个范围，验证回复隔离，并向同一回复窗口发送零条结果的替代查询。完整流程会开始、取消、核对旧快照、再次完整采集。观察低速索引时的 `cancelling`、`faulted` 和部分状态。 |
| 缓存和虚拟化 | 真实 C 盘走查子目录、筛选、分页与重启。使用 debug EXE 和 `-Fixture -RunFullFlow` 输入十万条合成记录，观测每页及 DOM 数量。 |
| 证据和标注 | 查看 `C:\Windows` 的 FOLDERID 来源、其他软件登记、字段缺失及未知状态。检查边界用例的 Rust 回归、保存标注并重启，确认后台证据与历史标注仍分别呈现。 |
| 报告 | 流程脚本操作真实 Windows 保存对话框，写入独立测试目录。解析 JSON、检查 CSV 及两种报告的标注与元数据。现有文件使用系统对话框另选名称。 |
| 打包 | `scripts/package-installer.ps1 -MakeNsis <makensis.exe>`。运行 `scripts/verify-installer.ps1`，以普通权限安装、校验 HKCU 登记和 DLL SHA-256、启动 WebView2、执行完整流程并卸载。卸载验收核对留存的本机分析数据和无关哨兵文件。便携版需要实际解压后按同一流程测试。 |
| 性能 | 完整流程保存 `flow.json` 和 `samples.jsonl`。进程采样记录应用进程、WebView2 子进程及同会话 Everything。Everything 的 CPU 和 I/O 变化混有同时间的后台活动，进程 I/O 计数包含缓存与 IPC。 |

便携版流程命令示例：

```powershell
node scripts/windows-flow.mjs '解压目录/folder-inspector.exe' '.work/便携版本次验收' real
```

命名实例、Lite、客户端断开或默认 IPC 被策略拦截时，程序不会自行改变客户端设置。为复核极端状态，使用可独立控制 Everything 的 Windows 测试用户或 VM。
