# DirLens Windows 包管理器发布清单

此目录保存 **Scoop** 与 **WinGet** 发布清单，结构与版本由 `scripts/render-packaging.ps1` 根据 `Cargo.toml` 同步维护。

## 文件说明

- `scoop/dir-lens.json`：Scoop 清单，分发便携压缩包并自动生成 `dir-lens-cli.exe` PATH shim 与 `DirLens 目录镜` 开始菜单快捷方式。
- `winget/DirLens.DirLens.yaml`：WinGet 主版本清单。
- `winget/DirLens.DirLens.installer.yaml`：WinGet 安装包清单（指向 NSIS 用户级安装程序 `dir-lens-<version>-windows-x64-setup.exe`；安装后 `dir-lens-cli.exe` 与 `skills/dir-lens/` 位于 `%LOCALAPPDATA%\Programs\DirLens`）。
- `winget/DirLens.DirLens.locale.en-US.yaml`：WinGet 英文元数据。
- `winget/DirLens.DirLens.locale.zh-CN.yaml`：WinGet 简体中文元数据。

## 渲染与校验

DirLens 采用 [MIT 许可证](../LICENSE)。便携包和安装包都包含 `LICENSE`、[第三方开源声明](../THIRD_PARTY_NOTICES.txt) 和 `vendor/everything/` 下的 SDK 许可与版权声明。更新依赖时，请按 `cargo tree --locked --target x86_64-pc-windows-msvc -e normal,build` 核对声明中的版本、许可证和上游 NOTICE。发布前请核实仓库地址。

仅检查模板结构、版本、下载地址和摘要格式时可运行下列命令。此检查允许全零占位，不读取产物。

```powershell
pwsh -NoProfile -File scripts/render-packaging.ps1 -Check
```

使用同一发布构建生成两个包，核对内容后，从实物生成清单并校验。将 `<owner>/<repo>` 换成实际发布仓库。

```powershell
pwsh -NoProfile -File scripts/render-packaging.ps1 -RepoSlug "<owner>/<repo>" -Artifacts artifacts
pwsh -NoProfile -File scripts/render-packaging.ps1 -RepoSlug "<owner>/<repo>" -Check -Artifacts artifacts
```

也可用 `-PortableHash` 和 `-InstallerHash` 显式填入两个 SHA-256。发布前仍需用 `-Check -Artifacts artifacts` 对照产物。
