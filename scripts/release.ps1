param(
    [Parameter(Mandatory)][ValidatePattern('\S')][string]$Notes,
    [string]$Key = (Join-Path $HOME '.dirlens-signing/update.pem'),
    [string]$Compiler,
    [string]$Output = 'artifacts',
    [switch]$Offline,
    [switch]$Publish
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path -Parent $PSScriptRoot)
$version = & "$PSScriptRoot/release-version.ps1"
$preview = $version.Contains('-preview.')

function Get-ReleaseCommit {
    if (git status --porcelain --untracked-files=normal) {
        throw '工作区有未提交的改动，请先提交本次发布的代码。'
    }
    git rev-parse --verify HEAD
}

if ($Publish) {
    $commit = Get-ReleaseCommit
    $repo = 'wwwwwhj/DirLens'
    $tag = "v$version"
    $owner, $name = $repo.Split('/')
    # GitHub 已有同名标签时会忽略 --target，必须核对标签实际指向的提交。
    $query = @'
query($owner:String!, $name:String!, $sha:String!, $tag:String!, $ref:String!) {
  repository(owner:$owner, name:$name) {
    object(expression:$sha) { oid }
    release(tagName:$tag) { url }
    ref(qualifiedName:$ref) { target { oid ... on Tag { target { oid } } } }
  }
}
'@
    $result = gh api graphql --hostname github.com -f query=$query -f owner=$owner -f name=$name `
        -f sha=$commit -f tag=$tag -f ref=refs/tags/$tag | ConvertFrom-Json
    $remote = $result.data.repository
    if ($remote.release) { throw "版本 $tag 已存在，请检查 $($remote.release.url)" }
    if (!$commit -or $remote.object.oid -ne $commit) {
        throw "GitHub 仓库 $repo 中找不到当前提交 $commit，请先同步代码。"
    }
    $target = $remote.ref.target
    if ($target -and ($target.target.oid ?? $target.oid) -ne $commit) {
        throw "远端标签 $tag 指向其他提交，请核对版本号。"
    }
}

$Key = (Resolve-Path -LiteralPath $Key).Path
$publicKey = (Get-Content -Encoding utf8 -Raw -LiteralPath 'packaging/update-public.hex').Trim()
$der = (& openssl pkey -in $Key -pubout | Where-Object { $_ -notlike '-----*' }) -join ''
if ([Convert]::ToHexString([Convert]::FromBase64String($der)) -ne "302A300506032B6570032100$publicKey") {
    throw '私钥与程序内置的 Ed25519 公钥不匹配。'
}
& ./build.ps1 -Offline:$Offline
$portable = & "$PSScriptRoot/package-portable.ps1" -Output $Output
$setup = & "$PSScriptRoot/package-installer.ps1" -Output $Output -Compiler $Compiler
function Get-ReleasePackage($Digest) {
    $item = Get-Item -LiteralPath $Digest.Path
    if ($item.Length -gt 128MB) { throw '更新包超过 128 MiB。' }
    @{file=$item.Name; size=$item.Length; sha256=$Digest.Hash.ToLowerInvariant()}
}
$packages = @{portable=(Get-ReleasePackage $portable); setup=(Get-ReleasePackage $setup)}
$manifest = Join-Path $Output 'update.json'
@{
    version = $version
    channel = if ($preview) { 'preview' } else { 'stable' }
    publishedAt = [datetime]::UtcNow.ToString('o')
    notes = $Notes
    packages = @{'windows-x64'=$packages}
} | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM -LiteralPath $manifest
if ((Get-Item -LiteralPath $manifest).Length -gt 64KB) { throw '更新说明过长。' }
& openssl pkeyutl -sign -rawin -inkey $Key -in $manifest -out "$manifest.sig"
& openssl pkeyutl -verify -rawin -inkey $Key -in $manifest -sigfile "$manifest.sig" | Out-Host
$packages.Values | ForEach-Object { "$($_.sha256)  $($_.file)" } |
    Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $Output 'SHA256SUMS')
$assets = Get-Item -LiteralPath $portable.Path, $setup.Path, "$($portable.Path).sha256", `
    $manifest, "$manifest.sig", (Join-Path $Output 'SHA256SUMS')
$assets

if ($Publish) {
    if ((Get-ReleaseCommit) -ne $commit) { throw '构建期间提交发生变化，请重新发布。' }
    foreach ($package in $packages.Values) {
        $file = Join-Path $Output $package.file
        if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $package.sha256) {
            throw "$file 与签名清单不匹配。"
        }
    }
    $flags = if ($preview) { @('--prerelease', '--latest=false') } else { @() }
    # 只上传本次构建的六个文件，避免夹带旧版本或其他本地文件。
    $paths = $assets.FullName
    gh release create $tag --repo "github.com/$repo" --target $commit --title "DirLens $tag" `
        "--notes=$Notes" @flags @paths
}
