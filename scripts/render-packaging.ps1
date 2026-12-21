param(
    [string]$RepoSlug = 'dir-lens/dir-lens',
    [string]$PortableHash,
    [string]$InstallerHash,
    [string]$Artifacts,
    [switch]$Check
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

$tauri = Get-Content -LiteralPath 'src-tauri/tauri.conf.json' -Raw -Encoding utf8 | ConvertFrom-Json
$version = $tauri.version
if ($version -notmatch '^\d+\.\d+\.\d+$') {
    throw "无效的应用版本号: $version"
}
if ($RepoSlug -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$') {
    throw "无效的 RepoSlug 格式: $RepoSlug"
}

$scoopPath = 'packaging/scoop/dir-lens.json'
$wingetVersionPath = 'packaging/winget/DirLens.DirLens.yaml'
$wingetInstallerPath = 'packaging/winget/DirLens.DirLens.installer.yaml'
$wingetZhPath = 'packaging/winget/DirLens.DirLens.locale.zh-CN.yaml'
$wingetEnPath = 'packaging/winget/DirLens.DirLens.locale.en-US.yaml'

foreach ($f in @($scoopPath, $wingetVersionPath, $wingetInstallerPath, $wingetZhPath, $wingetEnPath)) {
    if (-not (Test-Path -LiteralPath $f)) {
        throw "缺少清单文件: $f"
    }
}

$zipName = "dir-lens-$version-windows-x64.zip"
$setupName = "dir-lens-$version-windows-x64-setup.exe"
$baseUrl = "https://github.com/$RepoSlug/releases/download/v$version"

if ($Artifacts) {
    if ($PortableHash -or $InstallerHash) { throw '指定产物目录时不接受外部摘要。' }
    $PortableHash = (Get-FileHash -LiteralPath (Join-Path $Artifacts $zipName) -Algorithm SHA256).Hash
    $InstallerHash = (Get-FileHash -LiteralPath (Join-Path $Artifacts $setupName) -Algorithm SHA256).Hash
}
foreach ($hash in $PortableHash, $InstallerHash) {
    if ($hash -and $hash -notmatch '\A[A-Fa-f0-9]{64}\z') { throw '无效的 SHA-256。' }
}

$instRaw = Get-Content -LiteralPath $wingetInstallerPath -Raw -Encoding utf8
foreach ($field in 'InstallerUrl', 'InstallerSha256') {
    if ([regex]::Matches($instRaw, "(?m)^[ \t]*$field[ \t]*:").Count -ne 1) {
        throw "WinGet 安装清单必须恰好包含一个 $field 字段。"
    }
}

$scoop = Get-Content -LiteralPath $scoopPath -Raw -Encoding utf8 | ConvertFrom-Json
if ($Check) {
    if ($scoop.version -ne $version) {
        throw "Scoop 清单版本 ($($scoop.version)) 与 tauri.conf.json ($version) 不一致"
    }
    if (-not ($scoop.bin -contains 'dir-lens-cli.exe')) {
        throw "Scoop 清单缺少 dir-lens-cli.exe 入口"
    }
    foreach ($wf in @($wingetVersionPath, $wingetInstallerPath, $wingetZhPath, $wingetEnPath)) {
        $raw = Get-Content -LiteralPath $wf -Raw -Encoding utf8
        if ($raw -notmatch "(?m)^PackageVersion:\s*$([regex]::Escape($version))\s*$") {
            throw "WinGet 清单 $wf 的 PackageVersion 与 $version 不一致"
        }
    }
    if ($instRaw -notmatch '(?m)^InstallerType:\s*nullsoft\s*$') {
        throw "WinGet 安装清单缺少 InstallerType: nullsoft 声明"
    }
    $portable = $scoop.architecture.'64bit'
    if ($portable.url -cne "$baseUrl/$zipName" -or $portable.hash -notmatch '\A[A-Fa-f0-9]{64}\z' -or
        $instRaw -cnotmatch "(?m)^[ \t]*InstallerUrl:[ \t]*$([regex]::Escape("$baseUrl/$setupName"))[ \t]*\r?$" -or
        $instRaw -cnotmatch '(?m)^[ \t]*InstallerSha256:[ \t]*([0-9a-fA-F]{64})[ \t]*\r?$') {
        throw '清单中的下载地址或 SHA-256 字段不正确。'
    }
    $actualInstallerHash = $Matches[1]
    if (($PortableHash -and $portable.hash -ne $PortableHash) -or
        ($InstallerHash -and $actualInstallerHash -ne $InstallerHash)) {
        throw '清单与指定的发布摘要不符。'
    }
    if ($Artifacts) {
        Write-Host "Both package hashes verified for version $version."
    } else {
        Write-Host "Manifest structure verified for version $version. Packages not checked."
    }
    return
}

$scoop.version = $version
$scoop.homepage = "https://github.com/$RepoSlug"
$scoop.architecture.'64bit'.url = "$baseUrl/$zipName"
$scoop.architecture.'64bit'.extract_dir = "dir-lens-$version-windows-x64"
if ($PortableHash) {
    $scoop.architecture.'64bit'.hash = $PortableHash.ToLowerInvariant()
}
$scoop.autoupdate.architecture.'64bit'.url = "https://github.com/$RepoSlug/releases/download/v`$version/dir-lens-`$version-windows-x64.zip"
[IO.File]::WriteAllText((Resolve-Path $scoopPath), ($scoop | ConvertTo-Json -Depth 8) + "`n", [Text.UTF8Encoding]::new($false))

foreach ($wf in @($wingetVersionPath, $wingetInstallerPath, $wingetZhPath, $wingetEnPath)) {
    $raw = Get-Content -LiteralPath $wf -Raw -Encoding utf8
    $raw = [regex]::Replace($raw, '(?m)^PackageVersion:\s*.*$', "PackageVersion: $version")
    $raw = [regex]::Replace($raw, 'https://github\.com/[^/\s]+/[^/\s]+', "https://github.com/$RepoSlug")
    if ($wf -eq $wingetInstallerPath) {
        $raw = [regex]::Replace($raw, '(?m)^([ \t]*InstallerUrl:[ \t]*).*$', "`$1$baseUrl/$setupName")
        if ($InstallerHash) {
            # 用明确的组边界，避免把数字开头的摘要误解为捕获组编号。
            $raw = [regex]::Replace($raw, '(?m)^([ \t]*InstallerSha256:[ \t]*).*$', ('${1}' + $InstallerHash.ToUpperInvariant()))
        }
    }
    [IO.File]::WriteAllText((Resolve-Path $wf), $raw, [Text.UTF8Encoding]::new($false))
}

Write-Host "Rendered Scoop and WinGet manifests for version $version ($RepoSlug)."
