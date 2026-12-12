param(
    [string]$Installer = '',
    [string]$Output = ('.work/installed-' + [guid]::NewGuid().ToString('N'))
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
if (-not $Installer) {
    $version = (Get-Content -Raw -Encoding utf8 src-tauri/tauri.conf.json | ConvertFrom-Json).version
    $Installer = "artifacts/folder-inspector-$version-windows-x64-setup.exe"
}
$exe = (Resolve-Path -LiteralPath $Installer).Path
$folder = [IO.Path]::GetFullPath($Output)
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\FolderInspectorDesktop'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) '目录说明器.lnk'
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $shortcut)) {
    throw '请选择新的验收输出目录，当前用户应没有已安装版本或同名快捷方式。'
}
[IO.Directory]::CreateDirectory($folder) | Out-Null
$install = Join-Path $folder 'program'
$uninstall = Join-Path $install 'uninstall.exe'
$desktopExe = Join-Path $install 'folder-inspector.exe'
try {
    $process = Start-Process -FilePath $exe -ArgumentList '/S', "/D=$install" -Wait -PassThru -WindowStyle Hidden
    if ($process.ExitCode -ne 0 -or !(Test-Path -LiteralPath $desktopExe)) { throw "Windows 安装失败，退出码 $($process.ExitCode)" }
    $registration = Get-ItemProperty -LiteralPath $key
    if ($registration.InstallLocation -ne $install -or $registration.UninstallString -ne ('"' + $uninstall + '"') -or !(Test-Path -LiteralPath $shortcut)) { throw '安装登记或当前用户快捷方式不正确。' }
    $hash = (Get-FileHash -LiteralPath (Join-Path $install 'vendor/everything/Everything64.dll')).Hash
    if ($hash -ne '81B5BE18126ACD2C2B913F8F4A821E476B18393CDD3DEBD03387C50AFD8DB88F') { throw '安装后的 SDK DLL SHA-256 不符。' }
    foreach ($notice in 'LICENSE.txt', 'NOTICE.md') {
        if (!(Test-Path -LiteralPath (Join-Path $install "vendor/everything/$notice"))) { throw "未安装 $notice" }
    }
    node scripts/windows-flow.mjs $desktopExe (Join-Path $folder 'flow') real
} finally {
    if (Test-Path -LiteralPath $uninstall) {
        $marker = Join-Path $install 'unrelated-sentinel.txt'
        'uninstaller must preserve this file' | Set-Content -LiteralPath $marker -Encoding utf8
        $process = Start-Process -FilePath $uninstall -ArgumentList '/S' -Wait -PassThru -WindowStyle Hidden
        $due = (Get-Date).AddSeconds(10)
        while ((Test-Path -LiteralPath $desktopExe) -and (Get-Date) -lt $due) { Start-Sleep -Milliseconds 120 }
        if ($process.ExitCode -ne 0 -or (Test-Path -LiteralPath $desktopExe) -or (Test-Path -LiteralPath $uninstall) -or (Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $shortcut) -or !(Test-Path -LiteralPath $marker) -or !(Test-Path -LiteralPath (Join-Path $folder 'flow/app-data'))) {
            throw '卸载验收失败，登记、程序文件、旁路文件或标注数据状态不符合预期。'
        }
        $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
        @{ install = 'PASS_WINDOWS'; uninstall = 'PASS_WINDOWS'; sdkSha256 = $hash; admin = $isAdmin } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $folder 'installer.json') -Encoding utf8
    }
}
