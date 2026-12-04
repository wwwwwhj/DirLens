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
$outputDir = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($Output)).FullName
$installer = Join-Path $outputDir 'folder-inspector-0.1.0-windows-x64-setup.exe'
$icon = (Resolve-Path -LiteralPath src-tauri/icons/icon.ico).Path
& $compiler /VERSION
& $compiler "/DRELEASE=$releaseDir" "/DINSTALLER=$installer" "/DAPP_ICON=$icon" (Join-Path $PSScriptRoot 'folder-inspector.nsi')
Get-FileHash -LiteralPath $installer -Algorithm SHA256
