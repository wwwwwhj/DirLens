$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../Cargo.toml') -Raw -Encoding utf8
if ($manifest -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+(?:-preview\.[1-9]\d*)?)"\s*$') {
    throw '无法读取 Cargo.toml 中的版本号。'
}
$Matches[1]
