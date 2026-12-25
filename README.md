<h1 align="center">DirLens 目录镜</h1>

<p align="center">
  <strong>看清磁盘空间用在哪，了解目录用途，追踪占用变化。</strong>
</p>

<p align="center">
  Windows x64 · 正式版 &nbsp; | &nbsp;
  <a href="https://github.com/wwwwwhj/DirLens/releases/latest">下载最新版</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#从源码构建">从源码构建</a> ·
  <a href="https://github.com/wwwwwhj/DirLens/issues">反馈问题</a> ·
  <a href="LICENSE">MIT</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/space-dark.png">
  <img src="assets/readme/space.png" alt="空间分析页用矩形面积表示目录大小，右侧按占用排序，设计素材以 68 GB 排在首位" width="100%">
</picture>

DirLens 读取 [Everything](https://www.voidtools.com/) 已有的文件索引，在本地生成磁盘快照。打开「空间分析」，双击色块就能逐层查看子目录。也可以按软件汇总占用，或在「开发环境」里查看各项目的依赖和构建产物。

| 目录详情 | 历史对比 |
| :--- | :--- |
| [![构建产物的目录详情，列出关联软件、用途和重建成本](assets/readme/directory-details.png)](assets/readme/directory-details.png) | [![两份快照的目录增长排行，设计素材由 56 GB 增至 68 GB](assets/readme/history.png)](assets/readme/history.png) |
| 选中一个陌生目录，查看它可能属于哪个软件，以及移除后会有什么影响。 | 对比同一驱动器的两份快照，找出占用增加最多的目录。图中的「设计素材」增加了 12 GB。 |

<p align="center"><sub>截图使用示例数据，点击缩略图可查看原图。</sub></p>

## 快速开始

1. **打开目录镜**。从[最新正式版](https://github.com/wwwwwhj/DirLens/releases/latest)选择 Windows x64 安装包（`-setup.exe`）或便携包（`.zip`）。安装版默认只为当前用户安装。便携版请完整解压到可写目录，运行 `dir-lens.exe`，保留 `vendor\everything` 目录和更新程序。
2. **连接 Everything**。已有完整版可直接启动，也可以选择已有的 `Everything.exe`。首次使用可点击「安装便携版」，下载 [Everything 1.4.1.1032 x64 多语言完整版](https://www.voidtools.com/Everything-1.4.1.1032.x64.zip)。首次索引时请在 Everything 中确认权限。
3. **采集快照**。等默认实例的索引就绪后，选择驱动器并点击「采集快照」。再次采集后，可在「历史对比」查看变化。

点击右上角齿轮打开「全局设置」，无需先选择驱动器或连接 Everything。保存或放弃更改后，点击「返回」或按 Alt + ← 回到原来的视图。

在「常规设置 → 外观与目录树」中可调整启动窗口的宽高和居中方式，保存后下次启动生效。默认居中打开，尺寸为 1400 × 880 逻辑像素，最小为 760 × 580。开启「记住上次窗口尺寸」后，程序会使用上次关闭前未最大化时的大小。关闭此选项可重新使用手动设置的宽高。「恢复默认尺寸」会关闭尺寸记忆，保留居中选项。

## 应用内更新

在「全局设置 → 关于与更新」中检查更新。从 1.0.0 起，目录镜只提示更新到更高的正式版。默认启动时每天最多自动检查一次，可随时关闭。自动检查只请求 GitHub 的公开发布信息，不上传目录或快照。

安装版和便携版的更新请求默认跟随 Windows 代理设置，包含系统自动配置脚本。使用本机代理时，可以在「更新代理」输入 HTTP 或混合端口（如 `7897` 或 `127.0.0.1:7897`），点击「应用代理」。手动模式仅连接本机代理，代理不可用时不会切换为直连。点击「自动检测」可恢复系统设置并刷新检测结果。代理软件的分流规则仍会影响 GitHub 的实际访问线路。

遇到临时网络故障时，更新请求最多自动重试 4 次。下载中断或退出应用后，重新检查更新并点击下载即可继续。断点按更新包的 SHA-256 保存在数据指引目录中。如果服务器不支持续传，应用会重新下载完整包。安装前仍会验证清单签名、文件大小和 SHA-256。

选择「下载更新」，确认后点击「重启并更新」。请先保存编辑、完成或取消数据迁移并退出 CLI。便携版会在原目录替换发布文件，安装版会调用安装程序。若更新意外中断，关闭程序后按提示运行程序目录中的 `.dirlens-update\runner.exe` 重试。

**从 0.9.0-preview.2 升级**时，安装版和便携版都可以直接在应用内检查更新。

**从 0.9.0-preview.1 或更早的便携版升级**时，请关闭目录镜和 CLI，把新版便携包内层文件夹中的内容覆盖到原来 `dir-lens.exe` 所在的位置。保留原有 `data`、`tools` 和自定义文件，不要把旧数据复制到新目录。后续即可在应用内更新。安装版请使用独立目录，不会自动接管原便携版数据。

## 数据与迁移

便携版的快照和设置默认保存在程序旁的 `data` 目录，安装版默认使用 `%LOCALAPPDATA%\DirLens`。两种版本均沿用原有数据迁移指引。Everything 便携版默认安装到 `tools\Everything`，也可另选位置。

在「历史对比」中，点击目录名或左侧箭头就能原地展开、收起分支。可以同时展开多个目录，例如从 `C:\Users` 展开到用户目录，对照 `AppData` 和 `Downloads` 的变化。点击矩形图中的目录色块也会定位并展开该目录。父目录占用已包含子项，两份快照都有完整文件清单时还能看到直属文件的变化。「仅前次可见」和「仅后次可见」也可能由索引范围变化造成。

右键当前完整快照中的目录，选择「更新此目录及子项」，即可从 Everything 重新读取这部分目录和文件，并同步上级目录的占用。快照编号、整盘采集时间和采集时的磁盘已用空间保持不变。点击底栏「局部更新」或在「历史对比 → 快照管理」中展开记录，可查看更新路径、时间和大小变化。目录详情显示最近一次覆盖该路径的采集时间。

局部更新会影响这份快照的历史对比结果。要保留更新前的完整数据，请先采集一份新快照。若目标目录已消失、索引返回异常或任务取消，原数据会保留。

局部更新直接写入原快照，临时空间主要用于改动页的回滚日志和所选目录的索引数据，无需复制整份快照。若提示快照正忙，请等其他查询结束后重试。更新后首次查看软件占用、空间洞察等分析时，可能需要重新计算汇总。

在「历史对比 → 快照管理」中可以移除当前驱动器的单份历史快照。「全局设置 → 数据维护」可查看所有驱动器的标注草稿，也可清除所有驱动器的分析缓存。

**要保留历史快照，请在「全局设置 → 数据目录」中迁移，并按提示重启。** 直接复制 `data` 或整个程序目录会改变快照文件标识，已有快照可能无法打开。更新程序时保留原有 `data` 目录即可。

> **清理前请核对目录用途。** 目录镜只提供维护建议，不会删除或移动被分析的文件，也不会执行维护命令。显示的逻辑大小可能与实际可释放空间不同。

## 从源码构建

安装支持 Rust 2024 的 x64 MSVC 工具链和 Windows SDK，然后在项目根目录打开 PowerShell 7。

```powershell
.\build.ps1
.\target\release\dir-lens.exe
```

构建产物还包含只读命令行工具 `dir-lens-cli.exe`，支持 JSON 输出。运行 `dir-lens-cli.exe --help` 查看命令，或参考 [Agent 使用指南](skills/dir-lens/SKILL.md)。

安装包、便携包和签名更新清单的生成方法见[发布指南](packaging/README.md)。

## 主要依赖

| 项目 | 用途 |
| :--- | :--- |
| [Everything SDK](https://www.voidtools.com/support/everything/sdk/) | 通过 IPC 查询 [Everything](https://www.voidtools.com/) 文件索引 |
| [CPUI](https://github.com/DEEIX-AI/cpui) | 桌面界面、目录树和空间分布图渲染 |
| [SQLite](https://www.sqlite.org/) · [rusqlite](https://github.com/rusqlite/rusqlite) | 本地快照存储与查询 |
| [Serde](https://serde.rs/) · [serde_json](https://github.com/serde-rs/json) | CLI 分析结果的 JSON 序列化 |

## 许可证

DirLens 采用 [MIT 许可证](LICENSE)。第三方组件及其许可见[第三方开源声明](THIRD_PARTY_NOTICES.txt)。
