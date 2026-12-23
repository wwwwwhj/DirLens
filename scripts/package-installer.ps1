param(
    [string]$Output = 'artifacts',
    [string]$Compiler
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
$version = & "$PSScriptRoot/release-version.ps1"
$name = "dir-lens-$version-windows-x64"
$outputDir = (Resolve-Path -LiteralPath $Output).Path
if (!$Compiler) {
    $Compiler = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
    if (!$Compiler) {
        $Compiler = @('.work/InnoSetup/ISCC.exe', "$env:ProgramFiles/Inno Setup 7/ISCC.exe",
            "${env:ProgramFiles(x86)}/Inno Setup 6/ISCC.exe") | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    }
}
if (!$Compiler) { throw '请安装 Inno Setup 或通过 -Compiler 指定 ISCC.exe。' }
$work = [IO.Directory]::CreateDirectory((Join-Path $PWD '.work')).FullName
$temp = (New-Item -ItemType Directory -Path (Join-Path $work "setup-$([guid]::NewGuid())")).FullName
try {
    # 两种发行方式使用同一批二进制文件，安装版只替换发行标记。
    [IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $outputDir "$name.zip"), $temp)
    $stage = Join-Path $temp $name
    foreach ($binary in 'dir-lens.exe','dir-lens-cli.exe','dir-lens-updater.exe') {
        if ((Get-Item -LiteralPath (Join-Path $stage $binary)).VersionInfo.ProductVersion -cne $version) {
            throw "$binary 版本不匹配。"
        }
    }
    & $Compiler /Q "/DVersion=$version" "/DStage=$stage" "/O$outputDir" 'packaging/installer.iss' | Out-Host
    Get-FileHash -LiteralPath (Join-Path $outputDir "$name-setup.exe")
} finally {
    $target = (Resolve-Path -LiteralPath $temp).Path
    if ([IO.Path]::GetDirectoryName($target) -ne $work -or
        ((Get-Item -LiteralPath $target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw '临时安装包目录不在预期位置。'
    }
    Remove-Item -LiteralPath $target -Recurse -Force
}
