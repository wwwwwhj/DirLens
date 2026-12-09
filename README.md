# 目录说明器 V0.2

Windows x64 本地磁盘占用分析与受控清理工具。应用使用 Everything 的现有索引读取目录和直接子文件，结合 Windows 软件登记、Known Folders 与 **332 条内置规则**说明用途、系统归属、删除风险和维护条件。分析缓存、标注和诊断日志保存在本机。

## 在 Windows 运行

1. 解压 `folder-inspector-0.2.0-windows-x64.zip`，保留 `folder-inspector.exe` 与 `vendor/everything` 的目录关系。应用需要系统已安装 x64 WebView2 Runtime。
2. 以普通账号启动 Everything 完整版的默认实例，等索引就绪后启动应用。点击左侧驱动器和顶部「采集目录」。左下角可查看连接能力和本机应用数据占用。
3. 在类 Codex 工作台的树形表格中原地展开目录与文件，支持键盘导航和分页。搜索或应用分类筛选时，界面显示扁平结果。可切换明暗主题、自动/GB/MB/KB/B 单位，以及「占父目录」与「占磁盘已用」两种比例口径。
4. 选中目录或文件，在详情栏查看来源、作用、删除影响和清理前提。可为目录保存本地标注，并将选中目录或完整快照导出为 JSON 或 CSV。报告包含本机路径和标注，请自行选择保存位置。

如需安装版，可使用 `folder-inspector-0.2.0-windows-x64-setup.exe` 为当前用户安装，并从 Windows 应用设置卸载。便携版和安装版均为未签名构建。

### 占用与受控清理

目录采集、直接子文件浏览和大小补算走 Everything 索引。卷容量来自 Win32。Everything 已索引文件大小时，可用「补算目录大小（不扫盘）」从文件索引汇总目录。未知大小显示为 `--`。占用为逻辑大小，受到索引可见性、硬链接和采集期间变化的影响。清理候选估算按非重叠顶层目录计算，移动到回收站后可用空间可能保持不变。

V0.2 支持预览四类已审校路径中的候选文件：旧 npm 调试日志、当前用户临时文件、用户崩溃转储，以及 Chrome/Edge 的 `Cache_Data`。预览列出固定文件清单、大小、跳过项和五分钟有效期。确认后后台逐项核对文件身份和状态，仅执行 Windows 回收站操作。可取消剩余项目，并在 Windows 回收站按原路径和删除时间手动还原。

采集失败或取消时，保留已有有效快照。「清除分析缓存」会保留本地标注。

## 离线构建

需要仓库已有的 `node_modules`、离线 Cargo 缓存、Rust MSVC 工具链和系统 WebView2 Runtime。在 PowerShell 7 中执行：

```powershell
$env:CARGO_HOME = 'E:\codespace\self\shit-clean\.work\build-cargo'
$env:npm_config_offline = 'true'
$env:npm_config_cache = (Resolve-Path .work/npm).Path
npm run typecheck
npm run build
cargo build --manifest-path src-tauri/Cargo.toml --locked --offline --release --features tauri/custom-protocol
pwsh -NoProfile -File scripts/package-portable.ps1
```

打包脚本将产物和 SHA-256 输出到 `artifacts/` 与终端。已有 NSIS 时，可额外运行 `pwsh -NoProfile -File scripts/package-installer.ps1 -MakeNsis '<本机 makensis.exe 路径>'`。

[Windows 验收矩阵](docs/verification/windows.md)列出可复现命令和测试范围。[实施与进度记录](docs/progress.md)保留各版本实测、覆盖口径及发布产物哈希。
