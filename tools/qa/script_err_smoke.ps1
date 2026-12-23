#!/usr/bin/env pwsh
# verify-rig script 的报错层 Windows 冒烟：与 Linux 侧同一批样本，这里可以钉死退出码。
#
# 为什么能钉死：这五个样本都显式给了 --rect / --screen，越界判断是纯矩形算术，
# 不碰 GetSystemMetrics、不开窗口、不动光标，所以 Windows runner 的服务会话
# （连桌面都没有）与真机跑出来的结果必须完全一样。screen 那条只能核结构，
# 这条不必退让 —— 退出码、前缀、边名、像素、退路全部照钉。
#
# 用法：pwsh -NoProfile -File tools/qa/script_err_smoke.ps1 [-Exe <verify-rig.exe 路径>]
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

# 跑一次，stdout / stderr 分开收，返回退出码。
function Run([string[]]$argv) {
  $script:o = @(& $Exe @argv 2>$script:errFile | ForEach-Object { "$_" })
  $script:r = $LASTEXITCODE
  $script:e = @(Get-Content -LiteralPath $script:errFile -ErrorAction SilentlyContinue | ForEach-Object { "$_" })
  return $script:r
}

$errFile = Join-Path ([System.IO.Path]::GetTempPath()) ("isled-err-{0}.txt" -f $PID)
$o = @()
$e = @()
$errText = ''

function Scenario([string]$label, [string[]]$argv, [int]$wantRc) {
  $rc = Run $argv
  Write-Host ''
  Write-Host "[$label] 退出码 $rc"
  foreach ($l in $script:o) { Write-Host "  out| $l" }
  foreach ($l in $script:e) { Write-Host "  err| $l" }
  if ($rc -eq $wantRc) { Ok "$label 退 $wantRc" } else { Bad "$label 应退 $wantRc，实际 $rc" }
  $script:errText = ($script:e -join "`n")
  $script:outText = ($script:o -join "`n")
  return $rc
}

$outText = ''
$errText = ''

# ---- A 越右缘：岛矩形出屏 ----
Scenario 'A 越右缘' @('script', '--rect', '2368,0,192,36', '--screen', '0,0,2400,1440', '--segs', 'expand') 2 | Out-Null
$bodyA = @($e | Where-Object { $_.Trim().Length -gt 0 })
if ($bodyA.Count -eq 1) { Ok 'A 越界说明恰 1 行' } else { Bad "A 越界说明应恰 1 行，实际 $($bodyA.Count)" }
if ($bodyA.Count -ge 1 -and $bodyA[0].StartsWith('生成失败：')) { Ok 'A 带「生成失败：」前缀' }
else { Bad "A 应以「生成失败：」开头，实际「$($bodyA | Select-Object -First 1)」" }
if ($errText.Contains('右边超出 160 px')) { Ok 'A 点名右边与像素（160 px）' } else { Bad 'A 缺「右边超出 160 px」' }
if ($errText.Contains('--rect')) { Ok 'A 给了退路 --rect' } else { Bad 'A 缺退路 --rect' }
if ($errText.Contains('--screen')) { Ok 'A 给了退路 --screen' } else { Bad 'A 缺退路 --screen' }
if (($o -join '').Trim().Length -eq 0) { Ok 'A 越界时 stdout 空' } else { Bad 'A 越界时 stdout 不该有脚本' }

# ---- B 左 + 上同时越界：两条边都点名，左前上后 ----
Scenario 'B 左上越界' @('script', '--rect=-20,-20,192,36', '--screen', '0,0,2560,1440', '--segs', 'expand') 2 | Out-Null
if ($errText.Contains('左边超出 20 px')) { Ok 'B 点名左边与像素' } else { Bad 'B 缺「左边超出 20 px」' }
if ($errText.Contains('上边超出 20 px')) { Ok 'B 点名上边与像素' } else { Bad 'B 缺「上边超出 20 px」' }
$li = $errText.IndexOf('左边超出')
$ui = $errText.IndexOf('上边超出')
if ($li -ge 0 -and $ui -gt $li) { Ok 'B 两条边顺序为左前上后' } else { Bad "B 顺序应左前上后（左@$li 上@$ui）" }

# ---- C 贴右缘：合法，摘要写明「已校验」 ----
Scenario 'C 贴右缘' @('script', '--rect', '2368,0,192,36', '--screen', '0,0,2560,1440', '--segs', 'expand', '--park', 'left') 0 | Out-Null
if ($outText.Trim().Length -gt 0) { Ok 'C 贴右缘时 stdout 有脚本' } else { Bad 'C 贴右缘时 stdout 应有脚本' }
if ($errText.Contains('已在屏 0,0,2560,1440 内校验')) { Ok 'C 摘要写明已在屏内校验' } else { Bad 'C 缺「已在屏 … 内校验」' }

# ---- D 停车点出屏：不许说成岛矩形出屏 ----
Scenario 'D 停车点出屏' @('script', '--rect', '2368,0,192,36', '--screen', '0,0,2560,1440', '--segs', 'expand', '--park', 'right') 2 | Out-Null
if ($errText.Contains('停车点')) { Ok 'D 点名是停车点' } else { Bad 'D 缺「停车点」' }
if ($errText.Contains('岛矩形')) { Bad 'D 不该出现「岛矩形」' } else { Ok 'D 没把停车点出屏说成岛矩形出屏' }

# ---- E 缺 --rect：仍走用法分支 ----
Scenario 'E 缺 --rect' @('script', '--screen', '0,0,2560,1440') 9 | Out-Null

# ---- F drill 那一层：另一句前缀、同一个退出码、且不许留半份证据 ----
# drill 错在生成阶段时不碰光标、不开窗口，所以这条在 runner 的服务会话上也成立。
# 贴边样本（G）只在 Linux 侧跑：Windows 上它会真的去动光标。
$evf = Join-Path ([System.IO.Path]::GetTempPath()) ("isled-evf-{0}" -f $PID)
New-Item -ItemType Directory -Path $evf -Force | Out-Null
Scenario 'F drill 越界' @('drill', '--hover-log', (Join-Path $evf 'none.log'), '--rect', '2368,0,192,36', '--screen', '0,0,2400,1440', '--segs', 'expand', '--evidence-dir', $evf, '--period', '25') 2 | Out-Null
if ($bodyA.Count -ge 1 -and $errText.StartsWith('现场生成脚本失败：')) { Ok 'F drill 用自己的前缀「现场生成脚本失败：」' }
else { Bad "F drill 首行前缀不对，实际「$(($errText -split "`n")[0])」" }
if ($errText.Contains('右边超出 160 px')) { Ok 'F drill 那层也点名右边与像素' } else { Bad 'F drill 那层缺「右边超出 160 px」' }
if (@(Get-ChildItem -LiteralPath $evf -Force).Count -eq 0) { Ok 'F drill 越界时证据目录空（不留半份产物）' }
else { Bad "F drill 越界却写了：$((Get-ChildItem -LiteralPath $evf -Force | ForEach-Object Name) -join ' ')" }
Remove-Item -LiteralPath $evf -Recurse -Force -ErrorAction SilentlyContinue

Remove-Item -LiteralPath $errFile -ErrorAction SilentlyContinue

Write-Host ''
Write-Host "---- $pass pass / $fail fail ----"
if ($fail -ne 0) { exit 1 }
exit 0
