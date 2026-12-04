# 目录说明器 V0.1

Windows x64 上的本地只读目录工具。使用 Everything 已有索引浏览目录，通过 Windows 软件登记、Known Folders 和内置规则解释归属和用途。标注、分析缓存、诊断日志和报告保存在本机。

## 运行 Windows 版

安装版使用 `folder-inspector-0.1.0-windows-x64-setup.exe`，为当前用户安装，可从开始菜单启动及从 Windows 应用设置卸载。安装器和应用未签名，需要系统已安装 x64 WebView2 Runtime。

便携版可以直接解压运行。

1. 解压整个压缩包，保留 `folder-inspector.exe` 与 `vendor/everything` 的目录关系。
2. 以普通账号运行 Everything 完整版的默认实例，等待索引就绪。应用使用 Windows x64 WebView2 Runtime。
3. 打开 `folder-inspector.exe`。右上角查看版本、字段、连接状态和本机占用。连接后选择盘符并点击「采集目录」。
4. 在左侧展开分支，使用中间的搜索、排序和筛选。右侧显示归属、用途、证据和本机标注。软件页分别提供 Windows 软件登记和当前快照里的关联目录。
5. 导出时选择目录或整个完整快照，选 JSON 或 CSV 并在系统对话框指定一个新的本地文件名。报告会包含本机路径和已保存标注。

Everything 的目录大小索引由用户决定是否启用。缺少大小或字段仍可浏览。显示的大小为递归逻辑大小，目录之间有父子重叠，软件和用途统计按目录条数展示。快照范围是 Everything 当前索引可见的本地驱动器范围，可能存在排除项。数据库来自一段时间内的分页观察。刷新失败或取消时保留已有有效快照；可使用右上角诊断中的「清除分析缓存」释放本应用的分析数据，用户标注会保留。

## 构建和验收

```powershell
npm ci
npm run typecheck
node node_modules/@tauri-apps/cli/tauri.js build --ci --no-bundle
pwsh -File scripts/package-portable.ps1
pwsh -File scripts/package-installer.ps1 -MakeNsis 'C:\path\to\makensis.exe'
```

使用普通 Windows 用户桌面运行原生验收。专用 Unicode 测试路径所在驱动器需要纳入 Everything 索引。完整流程在 `.work` 下写入专用状态、报告和基线。验收脚本使用 WebView2 的本机回环调试端口，常规运行无需该端口。

```powershell
pwsh -File scripts/verify-windows.ps1 -RunNativeSdkTest -RunFullFlow
pwsh -File scripts/verify-installer.ps1
node node_modules/@tauri-apps/cli/tauri.js build --ci --debug --no-bundle
pwsh -File scripts/verify-windows.ps1 -Executable src-tauri/target/debug/folder-inspector.exe -Fixture -RunFullFlow
```

实施方案见 `docs/implementation-plan.md`，真实验收记录和下一阶段入口见 `docs/progress.md`。首次使用时请将报告保存到你选择的文件夹。当前版本提供目录说明、标注和报告，分析对象保持只读。
