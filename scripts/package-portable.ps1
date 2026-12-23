param(
    [string]$Release = 'target/release',
    [string]$Output = 'artifacts',
    [string]$SupplementalRules
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
$release = (Resolve-Path -LiteralPath $Release).Path
$outputDir = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($Output, (Get-Location).Path)).FullName
$version = & (Join-Path $PSScriptRoot 'release-version.ps1')
foreach ($binary in 'dir-lens.exe','dir-lens-cli.exe','dir-lens-updater.exe') {
    if ((Get-Item -LiteralPath (Join-Path $release $binary)).VersionInfo.ProductVersion -cne $version) {
        throw "$binary 版本与 Cargo.toml 不符。"
    }
}
$name = "dir-lens-$version-windows-x64"
$zip = Join-Path $outputDir "$name.zip"
$work = [IO.Directory]::CreateDirectory((Join-Path (Get-Location) '.work')).FullName
$temporary = (New-Item -ItemType Directory -Path (Join-Path $work "portable-$([guid]::NewGuid().ToString('N'))")).FullName
try {
    $stage = Join-Path $temporary $name
    foreach ($file in Get-Content -LiteralPath 'packaging/portable-files.txt' -Encoding utf8) {
        $from = if ($file -like '*.exe' -or $file -like 'vendor/*') {
            Join-Path $release $file
        } elseif ($file -eq 'portable.flag') {
            'packaging/portable.flag'
        } else {
            $file
        }
        $dest = Join-Path $stage $file
        [IO.Directory]::CreateDirectory((Split-Path -Parent $dest)) | Out-Null
        Copy-Item -LiteralPath $from -Destination $dest
    }
    if ((& (Join-Path $stage 'dir-lens-cli.exe') --version) -cne "dir-lens-cli $version") {
        throw 'CLI 版本与发布版本不符。'
    }
    if ($SupplementalRules) {
        Copy-Item -LiteralPath $SupplementalRules -Destination (Join-Path $stage 'supplemental-rules.json')
    }
    Compress-Archive -LiteralPath $stage -DestinationPath $zip -Force
    $digest = Get-FileHash -LiteralPath $zip -Algorithm SHA256
    "$($digest.Hash.ToLowerInvariant())  $name.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding utf8NoBOM
    $digest
} finally {
    $target = (Resolve-Path -LiteralPath $temporary).Path
    if ([IO.Path]::GetDirectoryName($target) -ne $work -or
        ((Get-Item -LiteralPath $target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw '临时打包目录不在预期位置。'
    }
    Remove-Item -LiteralPath $target -Recurse -Force
}
