# isle-abi 导出面门禁：默认产物只能暴露五个正式符号，不许带测试钩子
#
# 为什么用"按字节找名字"而不是 nm / dumpbin：
#   · gnu 工具链的 `nm` 对 PE 文件直接报 "no symbols"（PE 的导出表不是 ELF 的 dynsym）
#   · msvc 宿主上 dumpbin 要先进 VS 开发者环境，CI 里不稳
#   · 而导出名字一定以明文字符串躺在导出名表里，按字节找既跨平台又不需要外部工具
#
# 判据：
#   1) isledesk_version / start / query_state / shutdown / last_error 五个名字必须出现
#   2) isledesk_test_panic 必须出现 0 次（它挂在 #[cfg(feature = "test-hooks")] 下，
#      default = []，默认产物编不进去；出现就说明门禁漏了）
#
# 用法：pwsh -NoProfile -File tools\qa\abi-symbols.ps1 [-Artifact <path>]
# 退出码：0 通过；1 有违例；2 找不到产物。

[CmdletBinding()]
param(
    [string]$Artifact = ''
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
Set-Location $repoRoot

if (-not $Artifact) {
    $candidates = @(
        'target\release\isledesk.dll',
        'target/release/libisledesk.so',
        'target/release/libisledesk.dylib'
    )
    foreach ($c in $candidates) {
        $p = Join-Path $repoRoot $c
        if (Test-Path -LiteralPath $p) { $Artifact = $p; break }
    }
}

if (-not $Artifact -or -not (Test-Path -LiteralPath $Artifact)) {
    Write-Host "[FAIL] 找不到 isle-abi 产物；先跑 cargo build -p isle-abi --release"
    exit 2
}

$bytes = [System.IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Artifact))
# ASCII 解码对逐字节文本搜索够用：符号名是纯 ASCII，其它字节解成替换字符不影响匹配
$text = [System.Text.Encoding]::ASCII.GetString($bytes)

$required = @(
    'isledesk_version',
    'isledesk_start',
    'isledesk_query_state',
    'isledesk_shutdown',
    'isledesk_last_error'
)
$forbidden = @('isledesk_test_panic')

$failed = 0
Write-Host '================ C ABI 导出面门禁 ================'
Write-Host ("产物: {0}（{1:N0} 字节）" -f (Split-Path $Artifact -Leaf), $bytes.Length)

foreach ($name in $required) {
    $n = [regex]::Matches($text, [regex]::Escape($name)).Count
    if ($n -ge 1) {
        Write-Host ("[PASS] 导出 {0} — 出现 {1} 次" -f $name, $n)
    } else {
        Write-Host ("[FAIL] 缺少导出 {0}" -f $name)
        $failed++
    }
}

foreach ($name in $forbidden) {
    $n = [regex]::Matches($text, [regex]::Escape($name)).Count
    if ($n -eq 0) {
        Write-Host ("[PASS] 默认产物不含 {0}（test-hooks 未开启）" -f $name)
    } else {
        Write-Host ("[FAIL] 默认产物里出现了 {0}（{1} 次）——test-hooks 漏进发布面" -f $name, $n)
        $failed++
    }
}

Write-Host '=================================================='
if ($failed -gt 0) {
    Write-Host ("{0} 项违例" -f $failed)
    exit 1
}
Write-Host '全部通过'
exit 0