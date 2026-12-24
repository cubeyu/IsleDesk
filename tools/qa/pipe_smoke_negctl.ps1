#!/usr/bin/env pwsh
# pipe_smoke.ps1 的负控：拿假 verify-rig 把各种坏的「被关管道」形态喂进去，看它是不是都判红。
#
# 为什么要有这一份：pipe_smoke.ps1 正常只看到一种输出（关掉之后 rc 是结论码、stderr 干净）。
# 只有这一种样本，断言删掉也照样绿。这里逐条造出「写失败就退 101」「rc=0 但往 stderr 吐
# panic」「只吐一行」「第一行是空的」这四种坏法，外加一个「本来就该绿」的对照和缺 exe。
#
# 假 exe 是 bash 脚本（`trap "" PIPE` 让 printf 报错而不是被信号杀掉），所以本脚本只在
# 非 Windows 上真跑；Windows 上直接 SKIP —— 那边没有 bash，也造不出「写失败就退 101」的假程序。
# **这不算白白跳过**：Windows 侧真正的判据是 windows-build job 上跑的那趟 pipe_smoke.ps1 本身，
# 这里负控保的是「断言本身有没有判别力」，与平台无关。
#
# 用法：pwsh -NoProfile -File tools/qa/pipe_smoke_negctl.ps1
# 退出码：0 全过（含 Windows 上 SKIP）；1 有断言不过。

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$smoke = Join-Path $root 'tools/qa/pipe_smoke.ps1'

if ($IsWindows) {
  Write-Host 'SKIP  负控要在非 Windows 上跑（假 exe 是 bash 脚本）'
  exit 0
}

$pass = 0
$fail = 0
function Ok([string]$m) { $script:pass++; Write-Host "ok    $m" }
function Bad([string]$m) { $script:fail++; Write-Host "FAIL  $m" }

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("isle-pipe-neg-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null

# 造一个假 verify-rig：$1 名字，$2 正文（`#!/usr/bin/env bash` 之后的部分）
function New-Fake([string]$name, [string]$body) {
  $dir = Join-Path $tmp $name
  New-Item -ItemType Directory -Path $dir -Force | Out-Null
  $p = Join-Path $dir 'verify-rig'
  [System.IO.File]::WriteAllText($p, "#!/usr/bin/env bash`n$body`n", [System.Text.UTF8Encoding]::new($false))
  & chmod +x $p
  return $p
}

# 跑一次 .ps1，$1 期望（red / green），$2 假 exe，$3 说明，$4 可选：必须出现的报错关键词
function Expect([string]$want, [string]$exe, [string]$label, [string]$wantWord = '') {
  $log = Join-Path $tmp 'run.txt'
  $null = & (Get-Process -Id $PID).Path -NoProfile -File $smoke -Exe $exe 2>&1 | Tee-Object -FilePath $log
  $rc = $LASTEXITCODE
  if ($want -eq 'red') {
    if ($rc -ne 0) { Ok "$label 判红" } else { Bad "$label 应判红，实际 RC=0" }
    if ($wantWord) {
      $text = Get-Content -LiteralPath $log -Raw
      if ($text.Contains($wantWord)) { Ok "$label 报出了「$wantWord」" }
      else {
        Bad "$label 没报出「$wantWord」（断言指错了地方）"
        ($text -split "`n" | Select-Object -First 6) | ForEach-Object { Write-Host "      $_" }
      }
    }
  }
  else {
    if ($rc -eq 0) { Ok "$label 判绿" } else { Bad "$label 应判绿，实际 RC=$rc" }
  }
}

try {
  # 干净对照：只吐六行就正常收场，退出码 0 —— 管道关不关都写不坏，必须判绿。
  # 六行是因为 .ps1 最宽的一趟要读五行。
  # 假程序的 stderr 得吞掉：bash 的 printf 在管道关掉时会往 stderr 写一句
  # `printf: write error: Broken pipe`，那是 shell 自己的抱怨，不是被验的那个程序的。
  # 真程序（Rust）不会这么说 —— 所以这一句要挡在假 exe 里，别让它冒充「stderr 有 panic」。
  Expect green (New-Fake 'good' 'trap "" PIPE
for i in 1 2 3 4 5 6; do printf "line %s\n" "$i" 2>/dev/null; done
exit 0') '只吐六行便收场'

  # 坏法一：写失败就退 101（老 `println!` 的行为）。
  Expect red (New-Fake 'panic101' 'trap "" PIPE
i=0
while :; do
  i=$((i + 1))
  printf "line %s\n" "$i" || exit 101
done') '写失败退 101' '退出码 101'

  # 坏法二：rc 是 0，但往 stderr 吐了 panic 那句话 —— 退出码看着对，人看着以为崩了。
  Expect red (New-Fake 'noisypanic' 'trap "" PIPE
for i in 1 2 3 4 5 6; do printf "line %s\n" "$i"; done
printf "thread main panicked at stdio.rs: failed printing to stdout: Broken pipe (os error 32)\n" >&2
exit 0') 'rc=0 但 stderr 有 panic' 'stderr 出现 panic 痕迹'

  # 坏法三：总共只吐一行 —— 该打的那几行也没了。
  Expect red (New-Fake 'oneline' 'trap "" PIPE
printf "only one line\n"
exit 0') '总共只吐一行' '只读到 1 行，期望 5'

  # 坏法四：第一行是空的 —— 行数对得上，内容却是空白，读的人看不到东西。
  Expect red (New-Fake 'blankfirst' 'trap "" PIPE
printf "\nline 2\nline 3\nline 4\nline 5\nline 6\n"
exit 0') '第一行是空的' '第一行是空的'

  # 缺 exe：脚本自己要报「找不到」并退 1，不许当成「全过」。
  Expect red (Join-Path $tmp 'no-such-exe') 'exe 不存在' '找不到 verify-rig'
}
finally {
  Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ''
Write-Host "---- $pass pass / $fail fail ----"
if ($fail -ne 0) { exit 1 }
exit 0
