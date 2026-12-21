param(
    [Parameter(Mandatory)] [string] $PortableExecutable,
    [string] $Output = ('.work/sdk-edge-' + [guid]::NewGuid().ToString('N'))
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
if (!$IsWindows) { throw 'BLOCKED_ENV: 需要 Windows x64。' }

Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class EverythingEdgeDesktop {
    [DllImport("user32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern IntPtr FindWindow(string name, string title);
    [DllImport("user32.dll", SetLastError=true)]
    static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern IntPtr OpenThread(uint access, bool inherit, uint id);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern uint SuspendThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool CloseHandle(IntPtr handle);

    public static uint Owner() {
        IntPtr window = FindWindow("EVERYTHING_TASKBAR_NOTIFICATION", null);
        if (window == IntPtr.Zero) return 0;
        uint pid;
        GetWindowThreadProcessId(window, out pid);
        return pid;
    }
    public static IntPtr PauseOwnIpcThread(uint expectedPid) {
        IntPtr window = FindWindow("EVERYTHING_TASKBAR_NOTIFICATION", null);
        if (window == IntPtr.Zero) throw new InvalidOperationException("No default IPC window");
        uint pid;
        uint threadId = GetWindowThreadProcessId(window, out pid);
        if (threadId == 0 || pid != expectedPid) throw new InvalidOperationException("IPC window belongs to another process");
        var thread = OpenThread(0x0002, false, threadId);
        if (thread == IntPtr.Zero) throw new Win32Exception();
        if (SuspendThread(thread) != uint.MaxValue) return thread;
        var error = new Win32Exception();
        CloseHandle(thread);
        throw error;
    }
    public static void ResumeOwnIpcThread(IntPtr thread) {
        try {
            if (ResumeThread(thread) == uint.MaxValue) throw new Win32Exception();
        } finally { CloseHandle(thread); }
    }
}
"@

if ([EverythingEdgeDesktop]::Owner() -ne 0) {
    throw 'BLOCKED_ENV: 当前桌面已有 Everything 默认实例。请在独立的 Windows 测试桌面使用此脚本。'
}
$source = (Resolve-Path -LiteralPath $PortableExecutable).Path
$root = [IO.Path]::GetFullPath($Output, (Get-Location).Path)
if ((Test-Path -LiteralPath $root) -or $root -match '[,"\r\n]') {
    throw '请使用新的输出目录，路径不要包含逗号、引号或换行。'
}
$client = Join-Path $root 'client'
$index = Join-Path $root 'index'
[IO.Directory]::CreateDirectory($client) | Out-Null
$known = [IO.Directory]::CreateDirectory((Join-Path $index 'known-size')).FullName
[IO.File]::WriteAllBytes((Join-Path $known 'fixture.bin'), [byte[]]::new(4096))
$exe = Join-Path $client 'Everything.exe'
Copy-Item -LiteralPath $source -Destination $exe
$config = Join-Path $client 'Everything.ini'
$database = Join-Path $client 'Everything.db'
@"
[Everything]
app_data=0
run_as_admin=0
index_as_admin=0
service=0
show_tray_icon=0
check_for_updates_on_startup=0
auto_include_fixed_volumes=0
auto_include_removable_volumes=0
auto_include_fixed_refs_volumes=0
folders=$index
folder_monitor_changes=0
folder_update_types=0
index_folder_size=1
"@ | Set-Content -LiteralPath $config -Encoding utf8BOM

$build = cargo test --manifest-path src-tauri/Cargo.toml --locked --no-run --message-format json
$native = $build | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
    $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'dir-lens' -and $_.profile.test -and $_.executable
} | Select-Object -Last 1 -ExpandProperty executable
if (!$native) { throw '找不到 Windows SDK 测试程序。' }

$prevSizedRoot = $env:DIR_LENS_SDK_SIZED_ROOT
$prevExpectState = $env:DIR_LENS_EXPECT_SDK_STATE
$env:DIR_LENS_SDK_SIZED_ROOT = $index
$results = [ordered]@{
    clientSha256 = (Get-FileHash -LiteralPath $source).Hash
    clientVersion = (Get-Item -LiteralPath $source).VersionInfo.ProductVersion
    loading = 'BLOCKED_ENV'
    indexedSize = 'BLOCKED_ENV'
    unresponsive = 'BLOCKED_ENV'
}
function Invoke-NativeProbe([string] $State, [string] $ResultKey) {
    $env:DIR_LENS_EXPECT_SDK_STATE = $State
    try {
        & $native --exact everything::tests::real_sdk_reports_controlled_state --ignored --nocapture
        $results[$ResultKey] = 'PASS_WINDOWS'
    } catch {
        $results[$ResultKey] = 'FAIL'
        Write-Warning "状态 $State 验证失败。"
    }
}

if ([EverythingEdgeDesktop]::Owner() -ne 0) { throw 'BLOCKED_ENV: 另一进程已注册默认 IPC。' }
$process = Start-Process -FilePath $exe -WorkingDirectory $client -WindowStyle Hidden -PassThru -ArgumentList (
    '-startup -config "' + $config + '" -db "' + $database + '" -load-delay 7000'
)
try {
    $deadline = (Get-Date).AddSeconds(10)
    do {
        $owner = [EverythingEdgeDesktop]::Owner()
        if ($owner -ne 0 -or $process.HasExited) { break }
        Start-Sleep -Milliseconds 20
    } while ((Get-Date) -lt $deadline)
    if ($owner -ne $process.Id) { throw 'BLOCKED_ENV: 测试副本未拥有默认 IPC 窗口。' }
    Invoke-NativeProbe 'loading' 'loading'
    Invoke-NativeProbe 'ready' 'indexedSize'
    $ipcThread = [EverythingEdgeDesktop]::PauseOwnIpcThread($process.Id)
    try { Invoke-NativeProbe 'unavailable' 'unresponsive' }
    finally { [EverythingEdgeDesktop]::ResumeOwnIpcThread($ipcThread) }
} finally {
    if ($null -eq $prevSizedRoot) { Remove-Item Env:\DIR_LENS_SDK_SIZED_ROOT -ErrorAction SilentlyContinue } else { $env:DIR_LENS_SDK_SIZED_ROOT = $prevSizedRoot }
    if ($null -eq $prevExpectState) { Remove-Item Env:\DIR_LENS_EXPECT_SDK_STATE -ErrorAction SilentlyContinue } else { $env:DIR_LENS_EXPECT_SDK_STATE = $prevExpectState }
    if (!$process.HasExited) { Stop-Process -InputObject $process }
    $results | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $root 'sdk-edge.json') -Encoding utf8
}
if ($results.Values -contains 'FAIL') { exit 1 }
