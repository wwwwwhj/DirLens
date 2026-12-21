param(
    [string]$MakeNsis = 'makensis.exe',
    [string]$Release = 'src-tauri/target/release',
    [string]$Output = 'artifacts'
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
$compiler = (Get-Command $MakeNsis -CommandType Application).Source
$releaseDir = (Resolve-Path -LiteralPath $Release).Path
$outputDir = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($Output, (Get-Location).Path)).FullName
$version = (Get-Content -LiteralPath src-tauri/tauri.conf.json -Raw -Encoding utf8 | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw '无效的发布版本。' }
$installer = Join-Path $outputDir "dir-lens-$version-windows-x64-setup.exe"
$icon = (Resolve-Path -LiteralPath src-tauri/icons/icon.ico).Path
& $compiler /VERSION
& $compiler '/INPUTCHARSET' 'UTF8' "/DRELEASE=$releaseDir" "/DINSTALLER=$installer" "/DAPP_ICON=$icon" "/DAPP_VERSION=$version" (Join-Path $PSScriptRoot 'dir-lens.nsi')
Get-FileHash -LiteralPath $installer -Algorithm SHA256
