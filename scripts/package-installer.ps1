param(
    [string]$MakeNsis = 'makensis.exe',
    [string]$Release = 'target/release',
    [string]$Output = 'artifacts'
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
$compiler = (Get-Command $MakeNsis -CommandType Application).Source
$releaseDir = (Resolve-Path -LiteralPath $Release).Path
$outputDir = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($Output, (Get-Location).Path)).FullName
$version = & (Join-Path $PSScriptRoot 'release-version.ps1')
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw '无效的发布版本。' }
foreach ($binary in 'dir-lens.exe','dir-lens-cli.exe') {
    if ((Get-Item -LiteralPath (Join-Path $releaseDir $binary)).VersionInfo.ProductVersion -cne $version) {
        throw "$binary 版本与 Cargo.toml 不符。"
    }
}
$installer = Join-Path $outputDir "dir-lens-$version-windows-x64-setup.exe"
$icon = (Resolve-Path -LiteralPath assets/icon.ico).Path
& $compiler /VERSION
& $compiler '/INPUTCHARSET' 'UTF8' "/DRELEASE=$releaseDir" "/DINSTALLER=$installer" "/DAPP_ICON=$icon" "/DAPP_VERSION=$version" (Join-Path $PSScriptRoot 'dir-lens.nsi')
Get-FileHash -LiteralPath $installer -Algorithm SHA256
