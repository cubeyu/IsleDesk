#!/usr/bin/env pwsh
# 「坐标框架」那一行在 Windows 侧的冒烟：核的是「不许说谎」，不是「一定打出来」。
#
# 与 Linux 侧（frame_line_smoke.sh）的分工不同，原因很实在：Windows 上坐标框架这一句
# 走的是报表（`drill` 跑完才 print），而 `drill` 一进桌面分支就先查 `--i-approve-desktop-takeover`。
# 没批准 → 退 3，一句报表都不产；越界 → 生成阶段就失败，退 2，也不产报表。
# 于是 Windows 上跑得动的样本只有「必须没有坐标框架行」这一类 —— 恰恰是更要紧的一类：
# 报表若为一次没真跑的演练写出「停车点按屏校验过」，读报表的人就会拿它当证据。
#
# 用法：pwsh -NoProfile -File tools/qa/frame_line_smoke.ps1 [-Exe <verify-rig.exe 路径>]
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

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("isled-frame-{0}" -f $PID)
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
$errFile = Join-Path $tmp 'err.txt'
$witness = Join-Path $tmp 'none.log'

function Run([string[]]$argv) {
  $script:o = @(& $Exe @argv 2>$script:errFile | ForEach-Object { "$_" })
  $script:r = $LASTEXITCODE
  $script:e = @(Get-Content -LiteralPath $script:errFile -ErrorAction SilentlyContinue | ForEach-Object { "$_" })
  $script:errText = ($script:e -join "`n")
  $script:outText = ($script:o -join "`n")
  return $script:r
}

function FrameLines {
  # stderr 与 stdout 都算：报表走 stdout，账走 stderr，两边都不许冒出这句。
  # `return ,@(...)` 里的逗号不能省：单元素数组一返回就被展开成字符串，后面 `$frames[0]`
  # 拿到的是「字」而不是「行」，`.Count` 也会变成 1 让「几句」永远对。
  $all = @($script:e) + @($script:o)
  return ,@($all | Where-Object { $_ -like '*坐标框架：*' })
}

function Scenario([string]$label, [string[]]$argv, [int[]]$wantRc) {
  $rc = Run $argv
  Write-Host ''
  Write-Host "[$label] 退出码 $rc"
  foreach ($l in $script:o) { Write-Host "  out| $l" }
  foreach ($l in $script:e) { Write-Host "  err| $l" }
  if ($wantRc -contains $rc) { Ok "$label 退 $rc（允许 $($wantRc -join '/')）" }
  else { Bad "$label 应退 $($wantRc -join ' 或 ')，实际 $rc" }
}

$e = @()
$o = @()
$errText = ''
$outText = ''

# ---- A 没批准：一句坐标框架都不许有 ----
# Windows 上桌面分支先查批准，退 3；Linux 上这一支不查批准、走「不是 Windows」退 2。
# 两边都跑得通，但只有 Windows 才有「3」这个码，所以按平台分开认。
$rcWant = if ($IsWindows) { @(3) } else { @(2) }
Scenario 'A 没批准就演练' @(
  'drill', '--hover-log', $witness, '--rect', '864,0,192,36',
  '--segs', 'expand', '--screen', '0,0,2560,1440',
  '--evidence-dir', (Join-Path $tmp 'evA')
) $rcWant | Out-Null
$frames = FrameLines
# Linux 上坐标框架是 CLI 在动桌面之前打的账（「没跑起来」也照样有），Windows 上它只属于
# 真跑完的报表。所以这一条按平台分开认 —— 两边都要紧，只是该看到的东西不同。
if ($IsWindows) {
  if ($frames.Count -eq 0) { Ok 'A 没跑起来就 0 句坐标框架' }
  else { Bad "A 不该有坐标框架行，实际 $($frames.Count) 句：「$($frames[0])」" }
}
else {
  if ($frames.Count -eq 1 -and $frames[0].Contains('已给屏幕 0,0,2560,1440')) {
    Ok 'A 非 Windows 上仍照实报一句「已给屏幕」'
  }
  else { Bad "A 应恰 1 句「已给屏幕」，实际 $($frames.Count) 句" }
}

# ---- B 手写脚本 + 显式给屏：互斥，退 9，也不许有 ----
Scenario 'B 两种来源同时给' @(
  'drill', '--hover-log', $witness, '--script', (Join-Path $tmp 'script.txt'),
  '--screen', '0,0,2560,1440', '--evidence-dir', (Join-Path $tmp 'evB')
) @(9) | Out-Null
$frames = FrameLines
if ($errText.Contains('--screen')) { Ok 'B 点名了不给的选项' } else { Bad 'B 该点名 --screen 不许同给' }
if ($frames.Count -eq 0) { Ok 'B 被拒时 0 句坐标框架' }
else { Bad "B 不该有坐标框架行，实际 $($frames.Count) 句" }

# ---- C 越界：生成阶段就失败，退 2，也不许有 ----
Scenario 'C 岛矩形越界' @(
  'drill', '--hover-log', $witness, '--rect', '2368,0,192,36',
  '--segs', 'expand', '--screen', '0,0,2400,1440',
  '--evidence-dir', (Join-Path $tmp 'evC')
) @(2) | Out-Null
if ($errText.Contains('现场生成脚本失败：')) { Ok 'C 用的是 drill 那句前缀' }
else { Bad 'C 缺「现场生成脚本失败：」前缀' }
if ($errText.Contains('右边超出 160 px')) { Ok 'C 点名右边与像素' } else { Bad 'C 缺「右边超出 160 px」' }
$frames = FrameLines
if ($frames.Count -eq 0) { Ok 'C 失败时 0 句坐标框架' }
else { Bad "C 不该有坐标框架行，实际 $($frames.Count) 句" }
if (Test-Path -LiteralPath (Join-Path $tmp 'evC')) { Bad 'C 越界时证据目录必须空（现在建了）' }
else { Ok 'C 越界时证据目录没建' }

# ---- D 贴右缘 + 显式给屏：合法，Windows 上仍卡在批准，一句都不许有 ----
# 这一条要害在「合法」二字：生成成功不等于报表有资格出现。Windows 没批准就没跑，
# 那时多一句「停车点按屏校验过」就是把没发生的演练写成证据。
Scenario 'D 贴右缘' @(
  'drill', '--hover-log', $witness, '--rect', '2368,0,192,36',
  '--segs', 'expand', '--park', 'left', '--screen', '0,0,2560,1440',
  '--evidence-dir', (Join-Path $tmp 'evD')
) $rcWant | Out-Null
$frames = FrameLines
if ($IsWindows) {
  if ($frames.Count -eq 0) { Ok 'D 没批准时 0 句坐标框架（报表只在真跑完时才有）' }
  else { Bad "D 不该有坐标框架行，实际 $($frames.Count) 句" }
}
else {
  if ($frames.Count -eq 1 -and $frames[0].Contains('已给屏幕 0,0,2560,1440')) {
    Ok 'D 非 Windows 上照实报一句（生成成功、屏是人给的）'
  }
  else { Bad "D 应恰 1 句，实际 $($frames.Count) 句" }
}

Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue

Write-Host ''
Write-Host "---- $pass pass / $fail fail ----"
if ($fail -gt 0) { exit 1 }
exit 0
