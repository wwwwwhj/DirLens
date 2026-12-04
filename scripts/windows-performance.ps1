param([Parameter(Mandatory)][int]$AppId, [Parameter(Mandatory)][string]$OutputFile)
$ErrorActionPreference = 'Stop'
while (Get-Process -Id $AppId -ErrorAction SilentlyContinue) {
    $all = Get-CimInstance Win32_Process -Filter "ProcessId=$AppId OR Name='msedgewebview2.exe' OR Name='Everything.exe'"
    $pids = @($AppId)
    do {
        $prior = $pids.Count
        $pids += @($all | Where-Object { $_.ParentProcessId -in $pids -and $_.ProcessId -notin $pids } | ForEach-Object ProcessId)
    } while ($prior -ne $pids.Count)
    $processes = @($all | Where-Object { $_.ProcessId -in $pids -or ($_.Name -eq 'Everything.exe' -and $_.SessionId -eq (Get-Process -Id $PID).SessionId) } | ForEach-Object {
        $stats = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
        if ($stats) { @{ id=$_.ProcessId; process=$_.Name; cpuSeconds=$stats.CPU; workingSet=$stats.WorkingSet64; peakWorkingSet=$stats.PeakWorkingSet64; readBytes=$_.ReadTransferCount; writeBytes=$_.WriteTransferCount } }
    })
    @{ timestamp=[DateTimeOffset]::Now.ToUnixTimeMilliseconds(); processes=$processes } | ConvertTo-Json -Depth 4 -Compress | Add-Content -LiteralPath $OutputFile -Encoding utf8
    Start-Sleep -Milliseconds 800
}
