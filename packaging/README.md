# 打包 Windows x64 安装版与便携版

在项目根目录使用 PowerShell 7。安装包使用 [Inno Setup](https://jrsoftware.org/isdl.php)，发布签名需要 OpenSSL 3。安装版与便携版共用 Cargo 版本、主程序、CLI、更新程序和 SDK。仅本地打包可执行下面三步，只需要便携版时可跳过最后一步。

```powershell
.\build.ps1
.\scripts\package-portable.ps1
.\scripts\package-installer.ps1
```

版本号来自 `Cargo.toml`。上传前核对产物和压缩包内程序的版本。

```powershell
$version = & .\scripts\release-version.ps1
$zip = "artifacts\dir-lens-$version-windows-x64.zip"
$expected = (Get-Content -LiteralPath "$zip.sha256" -Encoding utf8 -Raw).Split(' ')[0]
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) {
    throw '便携包 SHA-256 不匹配'
}
```

## 一键发布到 GitHub Releases

首次发布前用 `gh auth status --hostname github.com` 检查 [GitHub CLI](https://cli.github.com/) 登录状态。未登录时运行 `gh auth login --hostname github.com`，使用有 DirLens 仓库写入权限的账号。

1. 在 `Cargo.toml` 设置更高的正式版本号，例如 `1.0.2`。打包和发布脚本仅接受三段数字的正式版本号。运行 `cargo check` 同步 `Cargo.lock`，完成测试。
2. 提交改动并按平时的方式将提交同步到 GitHub。脚本不会提交代码或执行 Git 推送。工作区必须干净，当前提交必须能在 `wwwwwhj/DirLens` 查到。
3. 在项目根目录运行以下命令。说明会同时显示在 GitHub 和应用内更新弹窗。

```powershell
.\scripts\release.ps1 -Publish -Notes '优化空间分析性能，修复目录识别问题。'
```

脚本会构建安装版和便携版，生成并验证 Ed25519 清单签名，核对两个包的 SHA-256，最后调用 [gh release create](https://cli.github.com/manual/gh_release_create)。若远端尚无 `v<版本号>` 标签，GitHub 会在当前提交上创建它。已有同名发布或标签指向其他提交时会停止。更新清单的通道固定为 `stable`。

成功后终端会输出发布链接。每次只上传六个文件，分别是本版本的 `.zip`、`-setup.exe`、`.zip.sha256`、`SHA256SUMS`、`update.json` 和 `update.json.sig`。如果上传中断，请先检查 [Releases](https://github.com/wwwwwhj/DirLens/releases) 中是否留下草稿。不要将不同构建的附件混用，也不要修改已签名的 JSON 或重新压缩 ZIP。

## 仅本地打包和签名

省略 `-Publish` 即可在 `artifacts` 生成同一套文件，无需登录 GitHub。多行说明可以从 UTF-8 文本文件读取。

```powershell
.\scripts\release.ps1 -Notes (Get-Content -Raw -Encoding utf8 .\release-notes.md)
```

私钥默认位于 `$HOME\.dirlens-signing\update.pem`，也可用 `-Key` 指定。请独立安全备份私钥，勿放入仓库或分发。脚本会检查私钥是否匹配编译时内置的 `packaging/update-public.hex`。编译器未加入 PATH 时可用 `-Compiler` 指定 ISCC.exe。`-Offline` 仅控制 Cargo 构建，和 `-Publish` 一起使用时仍会访问 GitHub。

从 1.0.0 起，客户端只接受更高正式版本的签名清单。签名覆盖两个包的名称、大小、SHA-256、版本、通道和更新说明。签名私钥与 Windows Authenticode 证书独立。已有用户依赖内置公钥，直接替换它会让旧客户端无法接收新签名。

## 更新兼容性

便携包必须保留 `dir-lens-<版本号>-windows-x64/` 顶层目录。`portable-files.txt` 同时用于打包和原地更新，主程序排在最后。不要将运行产生的 `data`、`tools`、更新工作目录或用户自己的规则文件打入发布包。旧版更新器只能安装它已知的文件，增删必需文件时要先安排兼容版本。

更新器在主程序退出后重新验签。便携版替换失败会尝试恢复原程序文件，意外中断后通过 `.dirlens-update\runner.exe` 重试。安装版用 Inno Setup 在当前用户范围内升级。程序文件的恢复不回退数据库，修改数据库格式的版本需额外验证向前迁移。

更新依赖时，用 `cargo tree --locked --target x86_64-pc-windows-msvc -e normal,build` 核对[第三方声明](../THIRD_PARTY_NOTICES.txt)中的组件与版本，并检查上游许可和 NOTICE。
