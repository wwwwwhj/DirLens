param(
    [string]$Executable = 'src-tauri/target/release/folder-inspector.exe',
    [switch]$Fixture,
    [switch]$RunNativeSdkTest,
    [switch]$RunFullFlow
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
if (-not $IsWindows) { throw 'BLOCKED_ENV: V0.1 需要 Windows x64、MSVC、WebView2 以及默认实例 Everything。' }
Write-Host ('Windows {0} PowerShell {1}' -f [Environment]::OSVersion.Version, $PSVersionTable.PSVersion)
node -v
npm -v
rustc -Vv
npm run typecheck
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --all-targets --manifest-path src-tauri/Cargo.toml --locked -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
if ($RunNativeSdkTest) {
    $fixture = Join-Path (Get-Location) ('.work/windows-unicode-' + [guid]::NewGuid().ToString('N'))
    $fixtureRoot = $fixture
    $fixture = Join-Path $fixture ('中文 空格 ' + [char]::ConvertFromUtf32(0x1F4C1))
    while ($fixture.Length -le 280) { $fixture = Join-Path $fixture ('长路径-' + ('验' * 45)) }
    $previousPath = $env:FOLDER_INSPECTOR_TEST_PATH
    try {
        [IO.Directory]::CreateDirectory($fixture) | Out-Null
        $env:FOLDER_INSPECTOR_TEST_PATH = $fixture
        cargo test --manifest-path src-tauri/Cargo.toml --locked real_sdk_queries_scopes_and_replaces_pending_reply -- --ignored --nocapture
    } finally {
        $env:FOLDER_INSPECTOR_TEST_PATH = $previousPath
        if (Test-Path -LiteralPath $fixtureRoot) { Remove-Item -LiteralPath $fixtureRoot -Recurse -Force }
    }
}
if ($RunFullFlow) {
    $mode = if ($Fixture) { 'fixture' } else { 'real' }
    $output = '.work/verification-' + $mode + '-' + [guid]::NewGuid().ToString('N')
    node scripts/windows-flow.mjs $Executable $output $mode
    Write-Host "记录：$output"
}
