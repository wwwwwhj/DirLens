<h1 align="center">DirLens 目录镜</h1>

<p align="center">
  <strong>看清磁盘空间用在哪，了解目录用途，追踪占用变化。</strong>
</p>

<p align="center">
  Windows x64 · 预览版 &nbsp; | &nbsp;
  <a href="https://github.com/wwwwwhj/DirLens/releases">下载预览版</a> ·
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

1. **打开目录镜**。从 [Releases](https://github.com/wwwwwhj/DirLens/releases) 下载 Windows x64 便携包，完整解压到可写目录，运行 `dir-lens.exe`。请保留 `vendor\everything` 目录。
2. **连接 Everything**。已有完整版可直接启动，也可以选择已有的 `Everything.exe`。首次使用可点击「安装便携版」，下载 [Everything 1.4.1.1032 x64 多语言完整版](https://www.voidtools.com/Everything-1.4.1.1032.x64.zip)。首次索引时请在 Everything 中确认权限。
3. **采集快照**。等默认实例的索引就绪后，选择驱动器并点击「采集快照」。再次采集后，可在「历史对比」查看变化。

点击右上角齿轮打开「全局设置」，无需先选择驱动器或连接 Everything。保存或放弃更改后，点击「返回」或按 Alt + ← 回到原来的视图。

## 数据与迁移

快照和设置默认保存在程序旁的 `data` 目录。Everything 便携版默认安装到 `tools\Everything`，也可另选位置。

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

## 主要依赖

| 项目 | 用途 |
| :--- | :--- |
| [Everything SDK](https://www.voidtools.com/support/everything/sdk/) | 通过 IPC 查询 [Everything](https://www.voidtools.com/) 文件索引 |
| [CPUI](https://github.com/DEEIX-AI/cpui) | 桌面界面、目录树和空间分布图渲染 |
| [SQLite](https://www.sqlite.org/) · [rusqlite](https://github.com/rusqlite/rusqlite) | 本地快照存储与查询 |
| [Serde](https://serde.rs/) · [serde_json](https://github.com/serde-rs/json) | CLI 分析结果的 JSON 序列化 |

## 许可证

DirLens 采用 [MIT 许可证](LICENSE)。第三方组件及其许可见[第三方开源声明](THIRD_PARTY_NOTICES.txt)。
