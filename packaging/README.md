# 打包 Windows x64 预览版

在项目根目录使用 PowerShell 7。当前只发布便携包及对应的 SHA-256 文件。

```powershell
.\build.ps1
.\scripts\package-portable.ps1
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

在 [DirLens Releases](https://github.com/wwwwwhj/DirLens/releases) 用 `v<版本号>` 标记对应提交，勾选 **Pre-release**，上传 `.zip` 和 `.zip.sha256`。不要将运行产生的 `data` 或 `tools` 目录打入发布包。

更新依赖时，用 `cargo tree --locked --target x86_64-pc-windows-msvc -e normal,build` 核对[第三方声明](../THIRD_PARTY_NOTICES.txt)中的组件与版本，并检查上游许可和 NOTICE。
