# Windows V0.7.5 验收矩阵

使用同一台 Windows x64 电脑的普通用户桌面启动应用与 Everything 完整版默认实例。机器需要已有 WebView2 Runtime、Rust MSVC 工具链、`node_modules` 和离线 Cargo 缓存。验收数据和报告写入仓库 `.work/`，测试完保留少量截图和汇总，清理本轮的解包、报告、WebView2 状态及 SQLite 目录。

| 状态 | 含义 |
| --- | --- |
| `PASS_WINDOWS` | 使用真实 Windows 组件、Everything SDK、WebView2 或资源管理器，且本项的断言通过。 |
| `PASS_LOGIC_ONLY` | 编译、单测或合成数据流程通过。合成流程可以使用真实 WebView2，数据和功能边界仍按合成环境验证。 |
| `BLOCKED_ENV` | 缺少本机组件、会话权限或可用的真实测试环境。记录具体原因，恢复环境后再跑。 |
| `FAIL` | 实际操作或断言失败。检查日志与截图，修复后重跑。 |

## 离线构建和原生测试

```powershell
$env:CARGO_HOME = (Resolve-Path .work/build-cargo).Path
$env:npm_config_offline = 'true'
$env:npm_config_cache = (Resolve-Path .work/npm).Path
npm run typecheck
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --offline --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline real_sdk_queries_scopes_and_replaces_pending_reply -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --locked --offline real_sdk_direct_file_queries -- --ignored --nocapture
cargo build --manifest-path src-tauri/Cargo.toml --locked --offline --release --features tauri/custom-protocol
pwsh -NoProfile -File scripts/package-portable.ps1
```

单元测试不执行真实文件清理。手动核对当前完整快照中的目录和文件，分别点击「打开目录」和「打开所在目录」，确认资源管理器进入相应目录，且没有运行文件。历史记录只读。移除单份旧快照后，核对当前快照、其他盘及已保存标注仍然存在。

## 从 ZIP 解包运行 WebView2

选择一个全新的 `.work/` 验收目录。脚本临时使用回环调试端口，并为报告操作真实 Windows 保存对话框。

```powershell
$version = (Get-Content src-tauri/tauri.conf.json -Encoding utf8 -Raw | ConvertFrom-Json).version
$name = "folder-inspector-$version-windows-x64"
$run = ".work/verification-$([guid]::NewGuid())"
Expand-Archive -LiteralPath "artifacts/$name.zip" -DestinationPath "$run/unpacked"
$release = "$run/unpacked/$name"
node scripts/windows-flow.mjs "$release/folder-inspector.exe" $run/real real
cargo build --manifest-path src-tauri/Cargo.toml --locked --offline --features tauri/custom-protocol
New-Item -ItemType Directory -Path $run/debug
Copy-Item -LiteralPath src-tauri/target/debug/folder-inspector.exe -Destination $run/debug
Copy-Item -LiteralPath "$release/vendor" -Destination $run/debug -Recurse
node scripts/windows-flow.mjs $run/debug/folder-inspector.exe $run/fixture fixture
```

Release 发行版会忽略 `--fixture`。合成流程用配套 Debug EXE、同一份前端构建和解包后的 SDK 资源，以测试实际 WebView2 上的 100,000 条虚拟化、目录与文件分页和显示交互。合成和真实流程检查旧清理命令均不可用，验证当前快照不能被单独移除。合成数据禁止打开资源管理器，真实流程核对入口和无效目录编号。

| 阶段 | 验收项 |
| --- | --- |
| M1 | 驱动器容量、C/E 查询隔离、SDK 替代取消、2,048 / 16,384 批次、根与含空格/Unicode 路径的直接文件、安全分页、零扫盘大小补算、快照保留。 |
| M2 | 规则 schema、Trie、Windows 核心保护、目录和文件归因、SQLite v2→v3、分类过滤、非重叠候选统计和 100,000 条归因性能。覆盖率分开列出已知用途和结构化分类。 |
| M3 | 原地展开、键盘、独立子目录/文件分页、单位与百分比、详情与证据、筛选、浅深色、保存标注、JSON/CSV、取消复采、重启。 |
| M4 | `C:\Users` 分类、垃圾视图默认大小降序、维护建议、资源管理器入口、拒绝旧清理命令和无效目录编号。 |
| M5 | 从 ZIP 核对 EXE、DLL 及许可文件哈希；从解包的 Release 运行真实流程；记录首屏、采集、大小补算和缓存数据；保持依赖锁定，清理专用目录。 |

## 定期快照与空间分析

调试构建启用 `tauri/custom-protocol` 后，可在 PowerShell 7 中执行以下命令。验收目录需为新路径。

```powershell
$output = '.work/scheduled-' + [guid]::NewGuid().ToString('N')
node scripts/windows-flow.mjs src-tauri/target/debug/folder-inspector.exe $output fixture --scheduled
```

脚本仅在隔离的合成卷配置中写入已到期的计划，不点击首次采集按钮。验证自动采集、补算、重启后快照保留、目录分布、大文件候选、开发环境和定期快照设置。合成模式不启动 Everything 工作线程，不读取本机软件清单、同名进程和服务，不探测合成目录的真实文件身份。脚本还会检查草稿拦截、窗口最大化与还原、侧栏折叠、小窗口详情和矩形图联动。合成验收不代表真实软件的残留判定效果。

## 安装包与受控环境补验

已有 `makensis.exe` 时可运行 `pwsh -NoProfile -File scripts/package-installer.ps1 -MakeNsis '<本机 makensis.exe 路径>'`。如需验证安装和卸载，请使用隔离 Windows 测试账户。`scripts/verify-installer.ps1` 会创建并移除该账户的安装登记和开始菜单快捷方式，应先确认该账户没有已安装版本。

索引加载中、目录大小索引已开启和客户端无响应等分支需要独立控制默认实例。可在隔离账户或 VM 复用已有官方便携客户端，运行 `pwsh -NoProfile -File scripts/verify-everything-edge.ps1 -PortableExecutable '<本机 Everything.exe 路径>'`。脚本会拒绝在已有默认实例的桌面启动测试副本。

验收脚本记录 `flow.json`。真实流程还可记录进程样本，Everything 的采样值可能混有同时间的后台活动。通过口径和本机实测见 [实施与进度记录](../progress.md)。
