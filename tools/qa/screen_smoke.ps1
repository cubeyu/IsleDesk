#!/usr/bin/env pwsh
# verify-rig screen 的 Windows 结构冒烟：CI runner 的会话未必有交互式桌面，
# 所以这里不钉死退出码，只核「退出码与措辞自洽」和「三行结构」。
#
# 为什么不能钉 rc=0：GitHub 的 windows runner 起的是服务会话，GetSystemMetrics
# 取虚拟桌面可能拿到 0 宽 0 高；那时 probe() 会返回「多半是没有交互式桌面会话」，
# screen 退 2 —— 这是正确行为，不是缺陷。钉死 0 会让这一步常红，然后被当成噪声忽略。
#
# 为什么仍要这一步：rc=0 与 rc=2 的措辞不许互换。若取到了屏却写「没取到屏矩形」，
# 或没取到却写一行「屏 …」，报表读者会被骗。这一步只拦这个，开销小到可以每跑必跑。
#
# 用法：pwsh -NoProfile -File tools/qa/screen_smoke.ps1 [-Exe <verify-rig.exe 路径>]
#   -Exe 缺省 target/debug/verify-rig.exe（相对仓库根）。给别的路径是为了负控。
# 退出码：0 全过；1 有断言不过。

[CmdletBinding()]
param(
  [string]$Exe = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Exe) { $Exe = Join-Path $root 'target/debug/verify-rig.exe' }

$pass = 0
$fail = 0
function Ok([string]$m) { $script:pass++; Write-Host "ok    $m" }
function Bad([string]$m) { $script:fail++; Write-Host "FAIL  $m" }

if (-not (Test-Path -LiteralPath $Exe)) {
  Write-Host "失败：找不到 verify-rig：$Exe"
  Write-Host '先跑 cargo build -p verify-rig（cargo test 不更新 bin）。'
  exit 1
}

$out = @(& $Exe screen 2>&1 | ForEach-Object { "$_" })
$rc = $LASTEXITCODE
Write-Host "退出码 $rc，输出："
$out | ForEach-Object { Write-Host $_ }

if ($rc -in 0, 2) { Ok "退出码在 {0,2} 内（$rc）" } else { Bad "退出码应 0 或 2，实际 $rc" }

# 末尾空行不算内容行，否则「三行 + 一个换行」会被数成四行。
$body = @($out | Where-Object { $_.Trim().Length -gt 0 })
if ($body.Count -eq 3) { Ok '输出恰 3 行' } else { Bad "输出应恰 3 行，实际 $($body.Count) 行" }
for ($i = 0; $i -lt 3; $i++) {
  if ($i -lt $body.Count -and $body[$i].Trim().Length -gt 0) { Ok "第 $($i + 1) 行非空" }
  else { Bad "第 $($i + 1) 行缺失或全空白" }
}
if ($body.Count -lt 3) { Write-Host "---- $pass pass / $fail fail ----"; exit 1 }

$l1 = $body[0].Trim()
$l2 = $body[1].Trim()
$l3 = $body[2].Trim()

if ($rc -eq 2) {
  if ($l1 -eq '没取到屏矩形') { Ok 'rc=2 时第一行是「没取到屏矩形」' }
  else { Bad "rc=2 时第一行应为「没取到屏矩形」，实际「$l1」" }
  if ($l2.StartsWith('原因：')) { Ok 'rc=2 时第二行给的是原因' }
  else { Bad "rc=2 时第二行应以「原因：」开头，实际「$l2」" }
}

if ($rc -eq 0) {
  if ($l1 -match '^屏 \d+,-?\d+,\d+,\d+$') { Ok 'rc=0 时第一行给的是矩形' }
  else { Bad "rc=0 时第一行应是「屏 x,y,w,h」，实际「$l1」" }
  if ($l2.StartsWith('来源：')) { Ok 'rc=0 时第二行给的是来源' }
  else { Bad "rc=0 时第二行应以「来源：」开头，实际「$l2」" }
}

# 两种措辞不许互换：取到不该说「没取到」，没取到不该出现「来源：」。
if ($l1 -eq '没取到屏矩形' -and $l2.StartsWith('来源：')) { Bad '第一行说没取到，第二行却写「来源：」' }
else { Ok '第一行与第二行不矛盾' }

Write-Host ''
Write-Host "---- $pass pass / $fail fail ----"
if ($fail -ne 0) { exit 1 }
exit 0
