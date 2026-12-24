#!/usr/bin/env pwsh
# verify-rig 的输出被下游关掉时不许 panic —— Windows 侧那一份。
#
# 为什么要有这一份：`pipe_smoke.sh` 用 `| head` 造截断，PowerShell 里既没有 head，
# `| Select-Object -First 3` 也不保证真会把子进程的管道口关掉（它可能只是不再读）。
# 所以这里不靠管道语法：用 `ProcessStartInfo` 起子进程，自己拿着读端，想关就 Dispose ——
# 子进程下一次往 stdout 写就拿到「管道已关」（Windows 上 232 / ERROR_BROKEN_PIPE，Linux 上 EPIPE）。
#
# 关键问题是「什么时候关才真的能造出管道已关」。第一趟（决定性那趟）在子进程还没写之前
# 就把读端扔掉 —— 也就是 `program | head -1` 里 head 早就退出了那个形态。这一趟拿 148 批的
# 老二进制（`println!`，另建 worktree 编的）复现得出来：老二进制 rc=101 + stderr
# `failed printing to stdout: Broken pipe (os error 32)`；149 批换成 `say!` 之后 rc 是它自己的
# 结论码、stderr 一个字节都没有。**这一批真正有判别力的就是这一趟。**
#
# 后面几趟（读够几行再关）只防「一关就整段消失」，判别力弱：verify-rig 的输出装得进
# 64 KB 管道缓冲，读几行再关时它多半已经把该写的都写进缓冲了，压根没碰上 EPIPE。
# 这点写在明处，不拿它当「验过了」。
#
# 用法：pwsh -NoProfile -File tools/qa/pipe_smoke.ps1 [-Exe <verify-rig 路径>]
#   -Exe 缺省 target/debug/verify-rig.exe（Windows）/ verify-rig（其他平台）。给别的路径是为了负控。
# 退出码：0 全过；1 有断言不过。

[CmdletBinding()]
param(
  [string]$Exe = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Exe) {
  $leaf = if ($IsWindows) { 'verify-rig.exe' } else { 'verify-rig' }
  $Exe = Join-Path $root "target/debug/$leaf"
}

$pass = 0
$fail = 0
function Ok([string]$m) { $script:pass++; Write-Host "ok    $m" }
function Bad([string]$m) { $script:fail++; Write-Host "FAIL  $m" }

if (-not (Test-Path -LiteralPath $Exe)) {
  Write-Host "失败：找不到 verify-rig：$Exe"
  Write-Host '先跑 cargo build -p verify-rig（cargo test 不更新 bin）。'
  exit 1
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("isle-pipe-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null

# 一趟：读够 $KeepLines 行（可以是 0，那就是一起手就关）就把读端扔掉，等它自己收场。
# 判据：退出码是程序自己的结论码（不是 101）/ 关掉前读到的行数对得上 /
#       stderr 没有 panic 痕迹 / 读到行时第一行不许是空的。
function Run-Truncated {
  param([string]$Label, [int]$KeepLines, [string[]]$CmdArgs)

  $psi = [System.Diagnostics.ProcessStartInfo]::new()
  $psi.FileName = $Exe
  $psi.UseShellExecute = $false
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  foreach ($a in $CmdArgs) { $psi.ArgumentList.Add($a) }

  $p = [System.Diagnostics.Process]::Start($psi)
  $errTask = $p.StandardError.ReadToEndAsync()
  $got = [System.Collections.Generic.List[string]]::new()
  for ($i = 0; $i -lt $KeepLines; $i++) {
    $line = $p.StandardOutput.ReadLine()
    if ($null -eq $line) { break }
    $got.Add($line)
  }
  # 关读端：子进程下一次写 stdout 就拿到「管道已关」。
  $p.StandardOutput.Dispose()
  if (-not $p.WaitForExit(60000)) {
    try { $p.Kill() } catch { }
    Bad "$Label：60 s 内没退出（读完 $($got.Count) 行后关掉读端）"
    return
  }
  $rc = $p.ExitCode
  $err = $errTask.GetAwaiter().GetResult()

  if ($rc -eq 101) {
    Bad "$Label：退出码 101（写管道失败 panic）"
  }
  elseif ($rc -in 0, 2, 3, 4) {
    Ok "$Label：退出码 $rc 是结论码，不是 101"
  }
  else {
    Bad "$Label：退出码 $rc 不在结论码 {0,2,3,4} 里"
  }
  if ($got.Count -eq $KeepLines) {
    Ok "$Label：关掉前读到 $KeepLines 行"
  }
  else {
    Bad "$Label：只读到 $($got.Count) 行，期望 $KeepLines"
  }
  if ($got.Count -gt 0 -and $got[0].Trim().Length -eq 0) {
    Bad "$Label：第一行是空的"
  }
  if ($err -match 'panicked|Broken pipe|failed printing') {
    Bad "$Label：stderr 出现 panic 痕迹"
    ($err -split "`n" | Select-Object -First 3) | ForEach-Object { Write-Host "      $_" }
  }
  else {
    Ok "$Label：stderr 没有 panic 痕迹"
  }
}

try {
  # ── 两千拍样本：一份要先算几千拍才有输出的输入（约 8000 行采样） ────────────
  # 格式对齐 `timing.rs` 的真采样：`seg=` 起段、`t=…\tw=…` 宽度拍、`t=…\te=enter|leave` 事件拍。
  # 要它大而慢，是为了让「关读端」稳稳落在子进程第一次写之前。
  $sample = Join-Path $tmp 'big.txt'
  $sb = [System.Text.StringBuilder]::new()
  [void]$sb.Append("seg=expand`n")
  for ($i = 0; $i -le 2000; $i++) {
    $w = if ($i -gt 20) { 480 } else { 192 + $i * 14 }
    [void]$sb.Append(("t={0}`tw={1}`n" -f ($i * 25), $w))
  }
  [void]$sb.Append("seg=collapse`n")
  for ($i = 0; $i -le 2000; $i++) {
    $w = if ($i -lt 18) { 192 + (18 - $i) * 16 } else { 192 }
    [void]$sb.Append(("t={0}`tw={1}`n" -f ($i * 25), $w))
  }
  [void]$sb.Append("seg=sweep`n")
  [void]$sb.Append("t=0`te=enter`nt=80`te=leave`n")
  for ($i = 0; $i -le 2000; $i++) { [void]$sb.Append(("t={0}`tw=192`n" -f ($i * 25))) }
  [void]$sb.Append("seg=blip`n")
  [void]$sb.Append("t=0`te=leave`nt=60`te=enter`n")
  for ($i = 0; $i -le 2000; $i++) { [void]$sb.Append(("t={0}`tw=480`n" -f ($i * 25))) }
  [System.IO.File]::WriteAllText($sample, $sb.ToString(), [System.Text.UTF8Encoding]::new($false))

  # ── 决定性那一趟：还没写就把读端关掉（`| head -1` 里 head 早退的真实形态） ──
  Run-Truncated '一起手就关读端（check h --timing 两千拍 × 四段）' 0 @('check', 'h', '--timing', $sample)

  # ── 读几行再关：只防「一关就整段消失」，判别力弱（见文件头） ────────────────
  Run-Truncated '--help 读 1 行就关' 1 @('--help')
  Run-Truncated '--help 读 5 行就关' 5 @('--help')
  Run-Truncated '--list 读 2 行就关' 2 @('--list')
  Run-Truncated 'check h --timing 读 3 行就关' 3 @('check', 'h', '--timing', $sample)
}
finally {
  Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ''
Write-Host "---- $pass pass / $fail fail ----"
if ($fail -ne 0) { exit 1 }
exit 0
