param([string]$Release = 'src-tauri/target/release', [string]$Output = 'artifacts')
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
$release = (Resolve-Path -LiteralPath $Release).Path
$outputDir = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($Output)).FullName
$stage = Join-Path $outputDir 'folder-inspector-0.1.0-windows-x64'
[IO.Directory]::CreateDirectory($stage) | Out-Null
$resources = Join-Path $stage 'vendor/everything'
[IO.Directory]::CreateDirectory($resources) | Out-Null
Copy-Item -LiteralPath (Join-Path $release 'folder-inspector.exe') -Destination $stage -Force
foreach ($file in 'Everything64.dll','LICENSE.txt','NOTICE.md') {
    Copy-Item -LiteralPath (Join-Path $release "vendor/everything/$file") -Destination $resources -Force
}
Copy-Item -LiteralPath README.md -Destination $stage -Force
Compress-Archive -LiteralPath $stage -DestinationPath "$stage.zip" -Force
Get-FileHash -LiteralPath "$stage.zip" -Algorithm SHA256
