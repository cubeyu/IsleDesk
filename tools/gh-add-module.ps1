# gh-add-module.ps1 — 从"当下远端 main"起一条分支，加文件（可附带往某个文件追加一行）
#
# 为什么不用本地 git：本机 git fetch/push 到 github.com:443 不通；本地也常常没有
# 最新 main 的 commit 对象（上一轮是用 API 推的）。所以基线一律取**远端** main 的
# sha + tree，blob 从本地文件算，最后 POST 一个只有一个 parent 的 commit。
#
# 用法：
#   pwsh -File tools/gh-add-module.ps1 -Branch pr/appicons `
#     -Message "feat(win32): appicons ..." `
#     -Files crates/isle-win32/src/appicons.rs `
#     -AppendTo crates/isle-win32/src/lib.rs -AppendLine "pub mod appicons;"
#
#   -Files / -AppendTo 都可省略；-Delete 传要删的路径，**必须**再加 -AllowDelete 才会真的删。
#
#   ！！不要用 `pwsh -NoProfile -File tools/gh-add-module.ps1 -Files @('a','b')`：`-File` 的 argv
#   解析会把数组拆开错绑，第二个路径可能落进 -Delete 直接把文件删掉（PR #21 就这么删了 docs/进度.md）。
#   一律在当前会话里 `& tools/gh-add-module.ps1 -Files @('a','b')`。

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Branch,
    [Parameter(Mandatory = $true)][string]$Message,
    [string[]]$Files = @(),
    [string[]]$Delete = @(),
    [switch]$AllowDelete,
    [string]$AppendTo = "",
    [string]$AppendLine = "",
    [string]$Repo = "cubeyu/IsleDesk"
)

$ErrorActionPreference = "Stop"

function B64([byte[]]$bytes) { [Convert]::ToBase64String($bytes) }
function New-Blob([string]$b64) {
    $tmp = Join-Path $env:TEMP ("blob-" + [guid]::NewGuid().ToString("N") + ".json")
    @{ content = $b64; encoding = "base64" } | ConvertTo-Json -Compress | Set-Content $tmp -Encoding utf8
    $r = & gh api -X POST "repos/$Repo/git/blobs" --input $tmp | ConvertFrom-Json
    Remove-Item $tmp -Force
    if (-not $r.sha) { throw "blob 创建失败" }
    $r.sha
}

$mainSha = (& gh api "repos/$Repo/git/ref/heads/main" --jq '.object.sha') | Out-String
$mainSha = $mainSha.Trim()
$mainCommit = (& gh api "repos/$Repo/git/commits/$mainSha" | ConvertFrom-Json)
$baseTree = $mainCommit.tree.sha
Write-Host "base main = $mainSha (tree $baseTree)"

$entries = @()

foreach ($f in $Files) {
    if (-not (Test-Path $f)) { throw "文件不存在: $f" }
    $sha = New-Blob (B64 ([IO.File]::ReadAllBytes((Resolve-Path $f))))
    $entries += [pscustomobject]@{ path = ($f -replace '\\','/'); mode = "100644"; type = "blob"; sha = $sha }
    Write-Host ("  + {0}" -f $f)
}

if ($AppendTo -ne "" -and $AppendLine -ne "") {
    $raw = & gh api "repos/$Repo/contents/$AppendTo`?ref=$mainSha" -H "Accept: application/vnd.github.raw" | Out-String
    if ($raw -notmatch [regex]::Escape($AppendLine.Trim())) {
        $raw = $raw.TrimEnd("`r", "`n") + "`n" + $AppendLine + "`n"
        $sha = New-Blob (B64 ([Text.Encoding]::UTF8.GetBytes($raw)))
        $entries += [pscustomobject]@{ path = ($AppendTo -replace '\\','/'); mode = "100644"; type = "blob"; sha = $sha }
        Write-Host ("  ~ {0}  (append: {1})" -f $AppendTo, $AppendLine)
    } else {
        Write-Host ("  = {0} 已有该行，跳过" -f $AppendTo)
    }
}

foreach ($d in $Delete) {
    # 闸门：删除必须显式带 -AllowDelete。
    # 血案：`pwsh -File ... -Files @('a.rs','docs/进度.md')` 会把第二个值错绑到 -Delete，
    # 打印成一堆 "  - path"，合并后 docs/进度.md 从 main 上消失（PR #21 干过这事）。
    if (-not $AllowDelete) {
        throw ("拒绝删除 {0}：没有 -AllowDelete。若是想改文件，请直接在当前会话里用 & tools/gh-add-module.ps1 -Files @('a','b')，不要用 pwsh -File 传数组。" -f $d)
    }
    $entries += [pscustomobject]@{ path = ($d -replace '\\','/'); mode = "100644"; type = "blob"; sha = $null }
    Write-Host "  - $d"
}

if ($entries.Count -eq 0) { throw "没有变更，拒绝空提交" }

$tf = Join-Path $env:TEMP ("tree-" + [guid]::NewGuid().ToString("N") + ".json")
@{ base_tree = $baseTree; tree = $entries } | ConvertTo-Json -Depth 8 -Compress | Set-Content $tf -Encoding utf8
$tree = & gh api -X POST "repos/$Repo/git/trees" --input $tf | ConvertFrom-Json
Remove-Item $tf -Force
if (-not $tree.sha) { throw "tree 创建失败" }
Write-Host "tree = $($tree.sha)"

$cf = Join-Path $env:TEMP ("commit-" + [guid]::NewGuid().ToString("N") + ".json")
@{ message = [string]$Message; tree = $tree.sha; parents = @($mainSha) } | ConvertTo-Json -Depth 5 -Compress | Set-Content $cf -Encoding utf8
$commit = & gh api -X POST "repos/$Repo/git/commits" --input $cf | ConvertFrom-Json
Remove-Item $cf -Force
if (-not $commit.sha) { throw "commit 创建失败" }
Write-Host "commit = $($commit.sha)"

$rf = Join-Path $env:TEMP ("ref-" + [guid]::NewGuid().ToString("N") + ".json")
@{ ref = "refs/heads/$Branch"; sha = $commit.sha } | ConvertTo-Json -Compress | Set-Content $rf -Encoding utf8
$out = (& gh api -X POST "repos/$Repo/git/refs" --input $rf 2>&1) -join "`n"
Remove-Item $rf -Force
if ($out -notmatch '"ref"') { throw "ref 创建失败: $out" }
Write-Host ""
Write-Host "OK branch=$Branch commit=$($commit.sha)"
Write-Host "gh pr create --base main --head $Branch --title <...> --body <...>"