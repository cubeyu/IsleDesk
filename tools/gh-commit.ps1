# gh-commit.ps1 — 绕过断掉的 git transport，用 GitHub Git Data API 提交
#
# 背景：本机 git fetch/push 走 github.com:443 不通（Failed to connect ...
# after 21s），但 gh 走 api.github.com 是通的。所以提交统一走：
#   blob -> tree(base_tree=基线树) -> commit(parents=基线) -> ref
#
# 用法（在仓库根执行）：
#   pwsh -File tools/gh-commit.ps1 -Branch pr/glass -Base main -Message "..." -Files crates/isle-win32/src/glass.rs,examples/glass_panel.rs
#   pwsh -File tools/gh-commit.ps1 -Branch pr/glass -Base main -Message "..." -Files @{path="a.rs";delete=$true}
#
# 参数：
#   -Branch   要写/覆盖的分支名（refs/heads/<Branch>），不存在则新建，存在则快进覆盖
#   -Base     基线（分支名或 sha），tree 以它的树为底，commit 的 parent 也是它
#   -Message  commit message（多行也行）
#   -Files    相对仓库根的文件路径列表；删除用 -Delete 列表
#
# 依赖：gh 已登录（gh auth status 绿）。

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Branch,
    [Parameter(Mandatory = $true)][string]$Base,
    [Parameter(Mandatory = $true)][string]$Message,
    [string[]]$Files = @(),
    [string[]]$Delete = @(),
    [string]$Remote = "origin"
)

$ErrorActionPreference = "Stop"

function Sh([string]$cmd) { (Invoke-Expression $cmd | Out-String).Trim() }

$slug = (Sh "git config --get remote.$Remote.url") -replace '^.*github\.com[:/]', '' -replace '\.git$', ''
if (-not $slug -or $slug -notmatch '/') { throw "无法从 remote.$Remote 解析 owner/repo" }
Write-Host "repo = $slug"

$baseSha = Sh "git rev-parse $Base"
$baseTree = Sh "git rev-parse $Base^{tree}"
Write-Host "base = $Base -> $baseSha (tree $baseTree)"

$entries = @()

foreach ($f in $Files) {
    $full = Join-Path (Get-Location) $f
    if (-not (Test-Path $full)) { throw "文件不存在: $f" }
    $b64 = [Convert]::ToBase64String([IO.File]::ReadAllBytes($full))
    $tmp = Join-Path $env:TEMP ("blob-" + [guid]::NewGuid().ToString("N") + ".json")
    @{ content = $b64; encoding = "base64" } | ConvertTo-Json -Compress | Set-Content $tmp -Encoding ascii
    $res = & gh api -X POST "repos/$slug/git/blobs" --input $tmp | ConvertFrom-Json
    Remove-Item $tmp -Force
    if (-not $res.sha) { throw "blob 创建失败: $f" }
    $entries += [pscustomobject]@{ path = ($f -replace '\\','/'); mode = "100644"; type = "blob"; sha = $res.sha }
    Write-Host ("  + {0} -> {1}" -f $f, $res.sha.Substring(0,8))
}

foreach ($f in $Delete) {
    $entries += [pscustomobject]@{ path = ($f -replace '\\','/'); mode = "100644"; type = "blob"; sha = $null }
    Write-Host "  - $f"
}

if ($entries.Count -eq 0) { throw "没有文件变更，拒绝空提交" }

$treeFile = Join-Path $env:TEMP ("tree-" + [guid]::NewGuid().ToString("N") + ".json")
@{ base_tree = $baseTree; tree = $entries } | ConvertTo-Json -Depth 8 -Compress | Set-Content $treeFile -Encoding ascii
$tree = & gh api -X POST "repos/$slug/git/trees" --input $treeFile | ConvertFrom-Json
Remove-Item $treeFile -Force
if (-not $tree.sha) { throw "tree 创建失败" }

$cFile = Join-Path $env:TEMP ("commit-" + [guid]::NewGuid().ToString("N") + ".json")
@{ message = [string]$Message; tree = $tree.sha; parents = @($baseSha) } | ConvertTo-Json -Depth 5 -Compress | Set-Content $cFile -Encoding ascii
$commit = & gh api -X POST "repos/$slug/git/commits" --input $cFile | ConvertFrom-Json
Remove-Item $cFile -Force
if (-not $commit.sha) { throw "commit 创建失败" }
Write-Host ("commit = {0}" -f $commit.sha)

# ref：存在则 PATCH 快进，不存在则 POST 新建
$exists = (& gh api "repos/$slug/git/ref/heads/$Branch" 2>$null | ConvertFrom-Json)
if ($exists -and $exists.object) {
    $rFile = Join-Path $env:TEMP ("ref-" + [guid]::NewGuid().ToString("N") + ".json")
    @{ sha = $commit.sha; force = $false } | ConvertTo-Json -Compress | Set-Content $rFile -Encoding ascii
    $ref = & gh api -X PATCH "repos/$slug/git/refs/heads/$Branch" --input $rFile | ConvertFrom-Json
    Remove-Item $rFile -Force
    Write-Host "ref 已更新（PATCH）"
} else {
    $rFile = Join-Path $env:TEMP ("ref-" + [guid]::NewGuid().ToString("N") + ".json")
    @{ ref = "refs/heads/$Branch"; sha = $commit.sha } | ConvertTo-Json -Compress | Set-Content $rFile -Encoding ascii
    $ref = & gh api -X POST "repos/$slug/git/refs" --input $rFile | ConvertFrom-Json
    Remove-Item $rFile -Force
    Write-Host "ref 已新建（POST）"
}

Write-Host ""
Write-Host "OK  branch=$Branch  commit=$($commit.sha)"
Write-Host "开 PR:  gh pr create --base main --head $Branch --title <...> --body <...>"