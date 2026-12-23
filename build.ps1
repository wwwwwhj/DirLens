# 发布目录内同时准备主程序、只读 CLI 和相邻 SDK，避免拷走 exe 后无法连接索引。
[CmdletBinding()]
param([switch]$Offline)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$sdk = Join-Path $root 'vendor/everything'
$dll = Join-Path $sdk 'Everything64.dll'
if ((Get-FileHash -LiteralPath $dll -Algorithm SHA256).Hash -ne '81B5BE18126ACD2C2B913F8F4A821E476B18393CDD3DEBD03387C50AFD8DB88F') {
    throw 'Everything64.dll 与项目记录的 SDK 校验值不符，请核对 vendor/everything/NOTICE.md'
}
$target = Join-Path $root 'target'
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$options = @()
if ($Offline) { $options += '--offline' }
cargo build --manifest-path $manifest --target-dir $target --workspace --release --locked @options
if ($LASTEXITCODE -ne 0) { throw 'CPUI 构建失败' }

$release = Join-Path $target 'release'
$vendor = New-Item -ItemType Directory -Path (Join-Path $release 'vendor/everything') -Force
foreach ($file in 'Everything64.dll', 'LICENSE.txt', 'NOTICE.md') {
    Copy-Item -LiteralPath (Join-Path $sdk $file) -Destination $vendor.FullName
}
Get-Item -LiteralPath (Join-Path $release 'dir-lens.exe'), (Join-Path $release 'dir-lens-cli.exe'), (Join-Path $release 'dir-lens-updater.exe')
