param(
    [string]$Installer = '',
    [string]$Portable = '',
    [string]$Output = ('.work/installed-' + [guid]::NewGuid().ToString('N'))
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
$version = (Get-Content -Raw -Encoding utf8 src-tauri/tauri.conf.json | ConvertFrom-Json).version
$name = "dir-lens-$version-windows-x64"
if (-not $Installer) {
    $Installer = "artifacts/dir-lens-$version-windows-x64-setup.exe"
}
$exe = (Resolve-Path -LiteralPath $Installer).Path
if (-not $Portable) { $Portable = Join-Path (Split-Path -Parent $exe) "$name.zip" }
$zipPath = (Resolve-Path -LiteralPath $Portable).Path
$shared = @('dir-lens.exe', 'dir-lens-cli.exe', 'llms.txt', 'skills/dir-lens/SKILL.md',
    'skills/dir-lens/references/windows.md', 'vendor/everything/Everything64.dll',
    'vendor/everything/LICENSE.txt', 'vendor/everything/NOTICE.md')
$folder = [IO.Path]::GetFullPath($Output, (Get-Location).Path)
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DirLensDesktop'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'DirLens 目录镜.lnk'
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $shortcut)) {
    throw '请选择新的验收输出目录，当前用户应没有已安装版本或同名快捷方式。'
}
[IO.Directory]::CreateDirectory($folder) | Out-Null
$install = Join-Path $folder 'program'
$uninstall = Join-Path $install 'uninstall.exe'
$desktopExe = Join-Path $install 'dir-lens.exe'
$flowPassed = $false
$cleanupFailed = $false
try {
    $process = Start-Process -FilePath $exe -ArgumentList '/S', "/D=$install" -Wait -PassThru -WindowStyle Hidden
    if ($process.ExitCode -ne 0 -or !(Test-Path -LiteralPath $desktopExe)) { throw "Windows 安装失败，退出码 $($process.ExitCode)" }
    $registration = Get-ItemProperty -LiteralPath $key
    if ($registration.InstallLocation -ne $install -or $registration.UninstallString -ne ('"' + $uninstall + '"') -or !(Test-Path -LiteralPath $shortcut)) { throw '安装登记或当前用户快捷方式不正确。' }
    $hash = (Get-FileHash -LiteralPath (Join-Path $install 'vendor/everything/Everything64.dll')).Hash
    if ($hash -ne '81B5BE18126ACD2C2B913F8F4A821E476B18393CDD3DEBD03387C50AFD8DB88F') { throw '安装后的 SDK DLL SHA-256 不符。' }
    $zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        foreach ($file in $shared) {
            $entry = $zip.GetEntry("$name/$file")
            if (!$entry -or !$entry.Length) { throw "便携包缺少或包含空文件 $file" }
            $stream = $entry.Open()
            try { $expected = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ((Get-FileHash -LiteralPath (Join-Path $install $file)).Hash -ne $expected) {
                throw "两种包的文件不一致 $file"
            }
        }
    } finally { $zip.Dispose() }
    if ((& (Join-Path $install 'dir-lens-cli.exe') --version) -cne "dir-lens-cli $version") {
        throw '安装后的 CLI 版本不符。'
    }
    node scripts/windows-flow.mjs $desktopExe (Join-Path $folder 'flow') real
    $flowPassed = $true
} finally {
    if (Test-Path -LiteralPath $uninstall) {
        $marker = Join-Path $install 'unrelated-sentinel.txt'
        'uninstaller must preserve this file' | Set-Content -LiteralPath $marker -Encoding utf8
        $process = Start-Process -FilePath $uninstall -ArgumentList '/S' -Wait -PassThru -WindowStyle Hidden
        $due = (Get-Date).AddSeconds(10)
        while (((Test-Path -LiteralPath $desktopExe) -or (Test-Path -LiteralPath $uninstall) -or (Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $shortcut)) -and (Get-Date) -lt $due) {
            Start-Sleep -Milliseconds 120
        }
        $remaining = @($shared | Where-Object { Test-Path -LiteralPath (Join-Path $install $_) })
        $uninstallOk = ($process.ExitCode -eq 0) -and
            $remaining.Count -eq 0 -and
            !(Test-Path -LiteralPath $uninstall) -and
            !(Test-Path -LiteralPath $key) -and
            !(Test-Path -LiteralPath $shortcut) -and
            (Test-Path -LiteralPath $marker) -and
            (!$flowPassed -or (Test-Path -LiteralPath (Join-Path $folder 'flow/app-data')))
        if (!$uninstallOk) {
            $cleanupFailed = $true
            if ($flowPassed) {
                throw '卸载验收失败，登记、程序文件、旁路文件或标注数据状态不符合预期。'
            }
            Write-Warning '卸载清理未完全通过（原始流程已失败，保留原始异常）。'
        } elseif ($flowPassed) {
            $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
            @{ install = 'PASS_WINDOWS'; uninstall = 'PASS_WINDOWS'; sdkSha256 = $hash; admin = $isAdmin } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $folder 'installer.json') -Encoding utf8
        }
    }
}
if ($cleanupFailed) { exit 1 }
