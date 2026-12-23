$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../Cargo.toml') -Raw -Encoding utf8
if ($manifest -notmatch '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$') {
    throw '仅支持正式版，请将 Cargo.toml 中的版本号设为主版本.次版本.修订号，例如 1.0.2。'
}
$Matches[1]
