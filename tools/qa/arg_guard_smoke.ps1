#!/usr/bin/env pwsh
# 取值开关的坏输入在 Windows 侧的冒烟：核的是「解不开就得退对码、说对话，不许悄悄按默认值跑」。
#
# 与 Linux 侧（arg_guard_smoke.sh）的分工：那边多两条「登记表与 `arg_value` 调用点逐条比对」
# 的结构断言（要读源码，powershell 里做同一件事只是换种写法，价值不大），这里不重复做。
#
# 为什么这批判据在 Windows 上也要钉一遍：`drill` 的桌面分支只在 Windows 上存在，
# 而这批改的是「进桌面之前就该拒掉的输入」。若 Windows 那一支把缺值当成没给，
# 会带着错误的默认值一路跑到动桌面那一步 —— 恰恰是最不该发生的一类。
#
# 用法：pwsh -NoProfile -File tools/qa/arg_guard_smoke.ps1 [-Exe <verify-rig.exe 路径>]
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

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("isled-arg-{0}" -f $PID)
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
$errFile = Join-Path $tmp 'err.txt'
$hover = Join-Path $tmp 'hover.log'
Set-Content -LiteralPath $hover -Value 't=0 w=192 e=leave' -Encoding utf8

$o = @()
$e = @()
$outText = ''
$errText = ''
$r = 0

function Run([string[]]$argv) {
  $script:o = @(& $Exe @argv 2>$script:errFile | ForEach-Object { "$_" })
  $script:r = $LASTEXITCODE
  $script:e = @(Get-Content -LiteralPath $script:errFile -ErrorAction SilentlyContinue | ForEach-Object { "$_" })
  $script:outText = ($script:o -join "`n")
  $script:errText = ($script:e -join "`n")
  return $script:r
}

function RcIs([int]$want, [string]$why) {
  if ($script:r -eq $want) { Ok "$why（rc=$($script:r)）" }
  else { Bad "$why（rc=$($script:r)，应为 $want）" }
}

function RcIn([int[]]$want, [string]$why) {
  if ($want -contains $script:r) { Ok "$why（rc=$($script:r)）" }
  else { Bad "$why（rc=$($script:r)，应为 $($want -join ' 或 ')）" }
}

function HasErr([string]$needle, [string]$why) {
  if ($script:errText.Contains($needle)) { Ok $why }
  else { Bad "$why（stderr 里没有「$needle」）" }
}

function HasntErr([string]$needle, [string]$why) {
  if ($script:errText.Contains($needle)) { Bad "$why（stderr 里不该有「$needle」）" }
  else { Ok $why }
}

function HasOut([string]$needle, [string]$why) {
  if ($script:outText.Contains($needle)) { Ok $why }
  else { Bad "$why（stdout 里没有「$needle」）" }
}

function HasntOut([string]$needle, [string]$why) {
  if ($script:outText.Contains($needle)) { Bad "$why（stdout 里不该有「$needle」）" }
  else { Ok $why }
}

function OutEmpty([string]$why) {
  if ($script:outText.Trim().Length -eq 0) { Ok $why }
  else { Bad "$why（stdout 有内容：$($script:o | Select-Object -First 1)）" }
}

$rect = @('--rect', '864,0,192,36')
$screen = @('--screen', '0,0,2560,1440')

# Windows 与 Linux 上「这台机器跑不了」不是同一道闸，退出码也不同：
#   Linux  —— `collect` / `drill` 走 cfg(not(windows)) 那一支：解脚本、编时间表、打出来，
#              说「这一台不是 Windows：没有 SetCursorPos」，退 2；
#   Windows—— 没有 `--i-approve-desktop-takeover` 就退 3（这一条会在桌面上真挪光标）。
# 2026-12-23 这份脚本第一次在真 Windows runner 上跑（CI 51319878061），14 条把它当 Linux 的
# 断言全红：8 条钉 rc=2 的其实是「没批准」，另有 4 条 `script` 少了 `--screen`、被自动取屏
# 拿到的窄屏把停车点推出屏外。两边都按平台的真实行为钉，不把 Windows 的 3 当 2。
$desktopRc = if ($IsWindows) { 3 } else { 2 }
$desktopMsg = if ($IsWindows) { '缺 `--i-approve-desktop-takeover`' } else { '这一台不是 Windows' }
function DesktopGate([string]$why) {
  RcIs $script:desktopRc $why
  HasErr $script:desktopMsg "$why（说清是哪一道闸）"
}

# ---- A：`--segs` 写在末尾，后面没跟值 ----
Run (@('script') + $rect + @('--segs')) | Out-Null
RcIs 9 'A 只剩开关没跟值退 9'
HasErr '`--segs` 后面没跟值' 'A 点名是哪个开关'
OutEmpty 'A 不许吐脚本正文'
HasntErr 'seg=expand' 'A 不许悄悄跑满四段'

# ---- B：`--park` 同理 ----
Run (@('script') + $rect + @('--park')) | Out-Null
RcIs 9 'B 只剩开关没跟值退 9'
HasErr '`--park` 后面没跟值' 'B 点名是 `--park`'

# ---- C：`--screen` 同理，且不许悄悄退回自动取屏 ----
Run (@('script') + $rect + @('--screen')) | Out-Null
RcIs 9 'C 只剩开关没跟值退 9'
HasErr '`--screen` 后面没跟值' 'C 点名是 `--screen`'
HasntErr '屏从哪来' 'C 不许悄悄去自动取屏'

# ---- D：`--rect` 同理 ----
Run @('script', '--rect') | Out-Null
RcIs 9 'D 只剩开关没跟值退 9'
HasErr '`--rect` 后面没跟值' 'D 点名是 `--rect`'

# ---- E：drill 一侧也由同一处兜住，且不许先建证据目录 ----
$evE = Join-Path $tmp 'evE'
Run (@('drill', '--hover-log', $hover) + $rect + @('--evidence-dir', $evE, '--segs')) | Out-Null
RcIs 9 'E drill 上也算缺值'
HasErr '`--segs` 后面没跟值' 'E 走的是缺值那条，不是整页用法'
if (Test-Path -LiteralPath $evE) { Bad 'E 缺值没到动盘那一步，证据目录不该建' }
else { Ok 'E 证据目录没建' }

# ---- F：不认识的段名 ----
Run (@('script') + $rect + @('--segs', 'hover')) | Out-Null
RcIs 2 'F 坏段名退 2'
HasErr '不认识' 'F 说了段名不认识'
HasErr '只认 expand / collapse / sweep / blip' 'F 列了认哪些'
OutEmpty 'F 不许吐脚本正文'

# ---- G：同一段写两遍 ----
Run (@('script') + $rect + @('--segs', 'expand,expand')) | Out-Null
RcIs 2 'G 重复段名退 2'
HasErr '写了两遍' 'G 说了是重复'

# ---- H：只给逗号 ----
Run (@('script') + $rect + @('--segs', ',,')) | Out-Null
RcIs 2 'H 空列表退 2'
HasErr '段名列表是空的' 'H 说了列表是空的'

# ---- I：逗号两侧的空格照旧容忍，顺序保留 ----
Run (@('script') + $rect + $screen + @('--segs= expand , collapse ')) | Out-Null
RcIs 0 'I 带空格的段名列表照旧能用'
HasOut 'seg=expand' 'I 第一段还是 expand'
HasOut 'seg=collapse' 'I 第二段还是 collapse'
HasntOut 'seg=sweep' 'I 没给的两段不许自己长出来'

# ---- J：大写照收，但正文里一律写小写 ----
Run (@('script') + $rect + $screen + @('--segs=EXPAND, sweep')) | Out-Null
RcIs 0 'J 大写段名也收'
HasOut 'seg=expand' 'J 正文里写的是规范小写'
HasntOut 'seg=EXPAND' 'J 正文里不许留大写'

# ---- K：大小写不同也算同一段 ----
Run (@('script') + $rect + @('--segs', 'Expand,expand')) | Out-Null
RcIs 2 'K 换个大写写法仍是重复'
HasErr '写了两遍' 'K 说了是重复'

# ---- L：停车侧拼错 ----
Run (@('script') + $rect + @('--park', 'leftt')) | Out-Null
RcIs 2 'L 坏停车侧退 2（与坏段名同一档）'
HasErr '停车侧只认 left / right' 'L 说了只认哪两个'
HasntErr '生成失败' 'L 是输入解不开，不是生成失败'

# ---- M：停车侧大写照收 ----
Run (@('script') + $rect + $screen + @('--park', 'LEFT')) | Out-Null
RcIs 0 'M 大写停车侧也收'

# ---- N：停车侧给空串 ----
Run (@('script') + $rect + @('--park', '')) | Out-Null
RcIs 2 'N 空串退 2'
HasErr '停车侧只认 left / right' 'N 说了只认哪两个'

# ---- O：`--base` 不是数 ----
Run (@('script') + $rect + @('--base', 'abc')) | Out-Null
RcIs 9 'O --base 不是数退 9'
HasErr '不是非负整数' 'O 说了要非负整数'

# ---- Q / R / S / T：`--tol` 的区间 ----
$evQ = Join-Path $tmp 'evQ'
Run (@('drill', '--hover-log', $hover) + $rect + @('--evidence-dir', $evQ, '--tol', '0')) | Out-Null
RcIs 9 'Q --tol 0 退 9'
HasErr '出了区间' 'Q 说了出区间'

$evR = Join-Path $tmp 'evR'
Run (@('drill', '--hover-log', $hover) + $rect + @('--evidence-dir', $evR, '--tol', '1001')) | Out-Null
RcIs 9 'R --tol 1001 退 9'
HasErr '出了区间' 'R 说了出区间'

$evS = Join-Path $tmp 'evS'
Run (@('drill', '--hover-log', $hover) + $rect + @('--evidence-dir', $evS, '--tol', 'abc')) | Out-Null
RcIs 9 'S --tol 不是数退 9'

# 区间上界本身能收：Windows 上没批准 → 3（进桌面分支第一件事），Linux 上 → 2（不产报表）。
# 两个都不是 9，钉的是「别把上界判成出界」，不是某一个具体码。
$evT = Join-Path $tmp 'evT'
Run (@('drill', '--hover-log', $hover) + $rect + @('--evidence-dir', $evT, '--tol', '1000')) | Out-Null
RcIn @(2, 3) 'T --tol 1000 收下（不是参数错）'
HasntErr '出了区间' 'T 不许把区间上界判成出界'

# ---- V：布尔开关与不吃参数的子命令不许被这两道闸误伤 ----
# 原先这一条断言 `script … --i-approve-desktop-takeover` 退 0（布尔开关不许触发缺值闸）。
# 第一百二十批起 `script` 不认这个开关（它本来就不碰桌面，给了也是空话），改钉新口径：
# 退 9、而且是「不认识的开关」，不是「后面没跟值」——两道闸各管各的，不许互相顶替。
Run (@('script') + $rect + $screen + @('--i-approve-desktop-takeover')) | Out-Null
RcIs 9 'V1 script 不吃批准开关，退 9'
HasErr '不认识的开关' 'V1 说是认不出的开关'
HasntErr '后面没跟值' 'V1 缺值闸不许替它背锅'
# 认得的子命令照样认这个开关：drill 缺 --hover-log 时退 9 打用法，而不是说开关不认识。
Run @('drill', '--i-approve-desktop-takeover') | Out-Null
RcIs 9 'V1b drill 认批准开关（退 9 是缺 --hover-log）'
HasErr '用法：verify-rig drill' 'V1b 走的是缺参数那条路'
HasntErr '不认识的开关' 'V1b 把批准开关放在最前面也不误伤'
Run @('--list') | Out-Null
RcIs 0 'V2 --list 照旧能用'
HasOut 'A 启窗' 'V2 清单打出来了'
Run @('screen') | Out-Null
RcIn @(0, 2) 'V3 不吃参数的 screen 照旧按取到 / 取不到区分'

# ---- W：拼错的开关名不许被当成「这个开关没给」----
# 缺值闸只管「开关在、值没了」；开关名拼错（`--seg`）在 `arg_value` 那里仍是 `None`，
# 于是照样悄悄按默认值跑。这一批把每个子命令认哪些开关做成白名单，不认识的当场退 9。
Run (@('script') + $rect + @('--seg', 'expand')) | Out-Null
RcIs 9 'W1 拼错的开关退 9'
HasErr '不认识的开关 `--seg`' 'W1 点名是哪个开关'
HasErr '最接近的是 `--segs`' 'W1 指出最可能是想写哪个'
OutEmpty 'W1 不许照着跑出一份四段脚本'

Run (@('script') + $rect + @('--timing', (Join-Path $tmp 'x.txt'))) | Out-Null
RcIs 9 'W2 别的子命令的开关也退 9'
HasErr '是 `check` 的开关' 'W2 说清它属于谁'
HasntErr '最接近' 'W2 知道归属就不再猜'

Run @('screen', '--rect', '1,2,3,4') | Out-Null
RcIs 9 'W3 screen 不吃任何开关'
HasErr '什么都不吃' 'W3 说清它什么都不吃'

Run @('compose', '--beats', 'a', '--hover-log', 'b', '--windows', 'c', '--out', 'd', '--tol', '5') | Out-Null
RcIs 9 'W4 compose 不吃 --tol'
HasErr '`--tol` 是 `cursor` / `drill` 的开关' 'W4 列全了谁吃这个开关'

Run (@('script') + $rect + @('--out', '--weird')) | Out-Null
RcIs 9 'W5 值以双横线开头也拦（不然它会被当成路径）'
HasErr '在等一个值' 'W5 说清是上一个开关在等值'
HasErr '`--out=…`' 'W5 给出等号写法这条退路'

$eq = Join-Path $tmp 'eq.txt'
Run (@('script') + $rect + $screen + @("--out=$eq")) | Out-Null
RcIs 0 'W6 等号写法照旧能用'
if ((Test-Path -LiteralPath $eq) -and ((Get-Item -LiteralPath $eq).Length -gt 0)) { Ok 'W6 等号写法真把脚本写出去了' }
else { Bad 'W6 等号写法退 0 却没写出文件' }

# ---- Y：同一个开关给两遍，只有第一份会被读 ----
$y1 = Join-Path $tmp 'y1.txt'
Run (@('script') + $rect + @('--rect', '1000,0,192,36', '--out', $y1)) | Out-Null
RcIs 9 'Y1 同一个开关给两遍退 9'
HasErr '`--rect` 给了两遍（第 2 个、第 4 个参数）' 'Y1 点名开关与两处位置'
HasErr '只有第一份会被读（864,0,192,36）' 'Y1 说清被用的是哪份'
HasErr '第二份（1000,0,192,36）会被静默丢掉' 'Y1 说清被丢的是哪份'
if (Test-Path -LiteralPath $y1) { Bad 'Y1 退 9 却仍写出了一份脚本' } else { Ok 'Y1 一份脚本都没生成' }

$y2 = Join-Path $tmp 'y2.txt'
Run @('script', '--rect=864,0,192,36', '--out', $y2, '--rect', '1000,0,192,36') | Out-Null
RcIs 9 'Y2 等号与空格混写也算两遍'
HasErr '（第 2 个、第 5 个参数）' 'Y2 位置按真下标数，不按开关序号'

Run @('check', 'd', '--readout', 'r1', '--readout', 'r2') | Out-Null
RcIs 9 'Y3 check 的取值开关也拦'
HasErr '`--readout` 给了两遍' 'Y3 点名是 --readout'

$y5 = Join-Path $tmp 'y5.txt'
Run (@('script') + $rect + $screen + @('--park', 'left', '--out', $y5)) | Out-Null
RcIs 0 'Y5 各给一遍照旧能用'
if ((Test-Path -LiteralPath $y5) -and ((Get-Item -LiteralPath $y5).Length -gt 0)) { Ok 'Y5 正常写出脚本' }
else { Bad 'Y5 退 0 却没写出文件' }

# ---- Z：多出来的位置参数，没人认领就得当场退 ----
# `arg_value` 只往开关后面找值，裸写的 `864,0,192,36` 没人认领、被丢掉、还退 0。
$z1 = Join-Path $tmp 'z1.txt'
Run @('script', '864,0,192,36', '--rect', '1000,0,192,36', '--out', $z1) | Out-Null
RcIs 9 'Z1 多出来的位置参数退 9'
HasErr '不吃位置参数：第 2 个参数 `864,0,192,36` 没有归属' 'Z1 点名第几个、并原样回显'
HasErr '大概漏写了开关名：`--rect 864,0,192,36`' 'Z1 说清它大概漏写了开关名'
HasErr '它认：--base --out --park --rect --screen --segs' 'Z1 列出它认的开关'
if (Test-Path -LiteralPath $z1) { Bad 'Z1 退 9 却仍写出了一份脚本' } else { Ok 'Z1 一份脚本都没生成' }
OutEmpty 'Z1 不许往管道里吐正文'

Run @('script', '--rect', '1000,0,192,36', '864,0,192,36') | Out-Null
RcIs 9 'Z2 裸词写在后面也拦'
HasErr '第 4 个参数 `864,0,192,36`' 'Z2 位置按真下标数，不按开关序号'

Run @('script', '--rect=864,0,192,36', (Join-Path $tmp 'z3.txt')) | Out-Null
RcIs 9 'Z3 等号写法自带值，后面的裸词没人认领'
HasErr '第 3 个参数' 'Z3 等号写法不占下一个词'

Run @('compose', '--beats', 'b', '--hover-log', 'h', '--windows', 'w', (Join-Path $tmp 'out.txt')) | Out-Null
RcIs 9 'Z4 非矩形的裸词也拦'
HasErr '第 8 个参数' 'Z4 点名是第几个'
HasntErr '大概漏写了开关名' 'Z4 不像矩形就不乱猜'

Run @('check', 'q') | Out-Null
RcIs 9 'Z5 check 的项名照旧走自己那道'
HasntErr '不吃位置参数' 'Z5 位置闸不替 check 背锅'

# ---- AA：值的位置上站着另一个开关，先把错的说清 ----
# `arg_value` 只认位置、不问下一个词是什么：`--rect --segs expand` 里 `--segs` 成了 `--rect`
# 的值，`--segs` 等于没给，而真正的裸词 `expand` 反倒成了被点名的那个。
Run @('script', '--rect', '--segs', 'expand') | Out-Null
RcIs 9 'AA1 值的位置上站着开关退 9'
HasErr '`--rect`（第 2 个参数）在等一个值' 'AA1 点名是哪个开关、第几个参数'
HasErr '`--segs`（第 3 个参数）' 'AA1 点名站错位置的那个开关'
HasErr '`--segs` 这一趟等于没给' 'AA1 说清它这趟等于没给'
HasErr '`--rect=<值>` 这种带等号的形式' 'AA1 给等号退路'
HasntErr '不吃位置参数' 'AA1 不许再拿裸词顶罪'
OutEmpty 'AA1 不许往管道里吐正文'

Run (@('script') + $rect + @('--out', '--park', 'left')) | Out-Null
RcIs 9 'AA2 路径位被开关占了也拦'
HasErr '`--out`（第 4 个参数）' 'AA2 点名 --out'
HasErr '`--park` 被当成了 `--out` 的值' 'AA2 说清谁被当成了谁的值'

Run (@('script') + $rect + @('--base', '--park', 'left')) | Out-Null
RcIs 9 'AA3 数值位被开关占了也拦'
HasErr '`--base`（第 4 个参数）' 'AA3 点名 --base'

Run @('script', '--rect=--segs', '--out', (Join-Path $tmp 'aa4.txt')) | Out-Null
RcIs 2 'AA4 等号写法过这道闸，交给值解析退 2'
HasErr '矩形要四个数' 'AA4 骂的是值本身解不开'
HasntErr '开关不能当值' 'AA4 等号写法不算「值被占」'

$aa5 = Join-Path $tmp 'aa5.txt'
Run (@('script') + $rect + $screen + @('--out', $aa5, '--park', 'left')) | Out-Null
RcIs 0 'AA5 各给一遍照旧能用'
if ((Test-Path -LiteralPath $aa5) -and ((Get-Item -LiteralPath $aa5).Length -gt 0)) { Ok 'AA5 正常写出脚本' }
else { Bad 'AA5 退 0 却没写出文件' }

# 布尔开关不吞值：批准开关后面跟一个开关是正常的，不许被这道闸误伤。
Run @('drill', '--i-approve-desktop-takeover', '--rect', '864,0,192,36', '--segs', 'expand', '--screen', '0,0,2560,1440', '--hover-log', (Join-Path $tmp 'hover.log'), '--evidence-dir', (Join-Path $tmp 'aa6ev'), '--tol', '50') | Out-Null
RcIs 2 'AA6 Linux 上 drill 先撞平台闸退 2'
HasntErr '开关不能当值' 'AA6 批准开关后跟开关不算值被占'

# ---- AB：带了等号、等号后面空着，不算给了值 ----
# `arg_value` 对 `--rect=` 返回空串，与「给了个空值」同形：`--rect=` 要走到解矩形那一刻才炸
# 「实得 ""」，`--out=` 要走到落盘才炸「写不了 ``」。闸排在缺值之后、未知开关之前。
$ab1 = Join-Path $tmp 'ab1.txt'
Run @('script', '--rect=', '--out', $ab1) | Out-Null
RcIs 9 'AB1 等号后面空着当场拦下'
HasErr '`--rect`（第 2 个参数）带了等号' 'AB1 点名是哪个开关、第几个参数'
HasErr '等号后面一个字符都没有' 'AB1 说清是等号后面空着'
HasErr '等号后面空着不算给了值' 'AB1 说清这不等于给了值'
HasErr '直到解值或落盘那一刻才炸' 'AB1 说清原先是走到哪一步才炸'
HasErr '把值补在等号后面（`--rect=<值>`）' 'AB1 给补值那条路'
HasErr '把值放在下一个词（`--rect <值>`）' 'AB1 给去掉等号那条路'
HasntErr '矩形要四个数' 'AB1 不许再让空串去撞解矩形'
HasntErr '写不了' 'AB1 不许等到落盘才报'
OutEmpty 'AB1 不许往管道里吐正文'
if (Test-Path -LiteralPath $ab1) { Bad 'AB1 退 9 却还写出了文件' } else { Ok 'AB1 退 9 一个文件都没落' }

Run (@('script', '--out=') + $rect) | Out-Null
RcIs 9 'AB2 落盘那一处也提前拦'
HasErr '`--out`（第 2 个参数）带了等号' 'AB2 点名 --out'
HasntErr '写不了' 'AB2 不许等到落盘才炸'
HasErr '把值补在等号后面（`--out=<值>`）' 'AB2 退路按 --out 给'

$ab3 = Join-Path $tmp 'ab3.txt'
Run (@('script', '--segs=') + $rect + @('--out', $ab3)) | Out-Null
RcIs 9 'AB3 段名等号空着也归这道闸'
HasErr '`--segs`（第 2 个参数）带了等号' 'AB3 点名 --segs'
HasntErr '段名列表是空的' 'AB3 不再走到段名解析那一层'
if (Test-Path -LiteralPath $ab3) { Bad 'AB3 退 9 却还写出了文件' } else { Ok 'AB3 退 9 一个文件都没落' }

$ab4 = Join-Path $tmp 'ab4.txt'
Run (@('script', '--rect=864,0,192,36', '--out', $ab4) + $screen) | Out-Null
RcIs 0 'AB4 等号后写了值照旧能用'
HasntErr '带了等号' 'AB4 不许误报'
if ((Test-Path -LiteralPath $ab4) -and ((Get-Item -LiteralPath $ab4).Length -gt 0)) { Ok 'AB4 正常写出脚本' }
else { Bad 'AB4 退 0 却没写出文件' }

Run @('script', '--shape', '--rect=') | Out-Null
RcIs 9 'AB5 两个毛病都在也退 9'
HasErr '`--rect`（第 3 个参数）带了等号' 'AB5 先报空值那一条'
HasntErr '不认识的开关' 'AB5 空值闸排在未知开关之前'

# 布尔开关没有值可缺：带等号不许被缺值闸冒名，也不许一路滑到批准闸 / 平台闸上 ——
# 那两个说法（「拒绝执行：缺 …」「这一台不是 Windows」）都指不到「你写了等号」。
# 第一百三十二批起它自己有一道前置闸：退 9，点名那截等号，并回显人敲的一整词。
Run @('drill', '--i-approve-desktop-takeover=', '--rect', '864,0,192,36', '--segs', 'expand', '--screen', '0,0,2560,1440', '--hover-log', (Join-Path $tmp 'ab6.log'), '--evidence-dir', (Join-Path $tmp 'ab6ev'), '--tol', '50') | Out-Null
RcIs 9 'AB6 批准开关带等号当场退 9'
HasErr '只认原样那一个词' 'AB6 说清它没有值'
HasntErr '带了等号，等号后面一个字符都没有' 'AB6 不许被缺值闸冒名'
HasntErr '拒绝执行' 'AB6 不许落到批准闸那句「拒绝执行」上'
Run @('drill', '--i-approve-desktop-takeover=1', '--rect', '864,0,192,36', '--segs', 'expand', '--screen', '0,0,2560,1440', '--hover-log', (Join-Path $tmp 'ab6b.log'), '--evidence-dir', (Join-Path $tmp 'ab6bev'), '--tol', '50') | Out-Null
RcIs 9 'AB6b 带值的写法也退 9'
HasErr '`--i-approve-desktop-takeover=1` 等于没批准' 'AB6b 回显人敲的那一整词'
Run @('drill', '--i-approve-desktop-takeover', '1', '--rect', '864,0,192,36', '--segs', 'expand', '--screen', '0,0,2560,1440', '--hover-log', (Join-Path $tmp 'ab6c.log'), '--evidence-dir', (Join-Path $tmp 'ab6cev'), '--tol', '50') | Out-Null
RcIs 9 'AB6c 空格写法留下一个没人认领的词，退 9'
HasErr '也不吃值' 'AB6c 说清批准开关不吃值'
HasntErr '大概漏写了开关名' 'AB6c 别把人往「漏写 --rect」上带'

$ab7 = Join-Path $tmp 'ab7.txt'
Run (@('script') + $rect + @('--out', $ab7, '--park=')) | Out-Null
RcIs 9 'AB7 --park= 也拦'
HasErr '`--park`（第 6 个参数）带了等号' 'AB7 点名 --park 与位置'
HasntErr '停车侧只认 left / right' 'AB7 不再走到停车侧解析'

# ---- AC：闭集开关的空值文案要把可取值还回去 ----
# 第一百二十四批的代价：`--segs=` / `--park=` 被两道「值压根没给」的闸接走之后，
# 原先那句「（expand / collapse / sweep / blip）」「只认 left / right」一个不剩。
$ac1 = Join-Path $tmp 'ac1.txt'
Run (@('script', '--segs=') + $rect + @('--out', $ac1)) | Out-Null
RcIs 9 'AC1 等号空着的段名照旧退 9'
HasErr '`--segs` 认的值' 'AC1 补回「认哪些值」那一行'
HasErr 'expand / collapse / sweep / blip' 'AC1 四个段名一个不少'
HasErr '逗号' 'AC1 说清多段怎么写'
HasntErr '段名列表是空的' 'AC1 不走到段名解析，改由闸给清单'
OutEmpty 'AC1 不许往管道里吐正文'
if (Test-Path -LiteralPath $ac1) { Bad 'AC1 退 9 却还写出了脚本' } else { Ok 'AC1 退 9 一份脚本都没生成' }
if ($script:e.Count -eq 4) { Ok 'AC1 正好四行：病因 / 后果 / 可取值 / 退路' }
else { Bad "AC1 行数是 $($script:e.Count)，应为 4" }

$ac2 = Join-Path $tmp 'ac2.txt'
Run (@('script', '--park=') + $rect + @('--out', $ac2)) | Out-Null
RcIs 9 'AC2 等号空着的停车侧退 9'
HasErr 'left / right' 'AC2 补回两个停车侧'
HasErr '停车侧只认这两个词' 'AC2 这句只在此处出现，不顶替真正的解析文案'

Run (@('script') + $rect + @('--segs')) | Out-Null
RcIs 9 'AC3 只剩 --segs 没跟值退 9'
HasErr '`--segs` 后面没跟值' 'AC3 缺值那句话照旧'
HasErr 'expand / collapse / sweep / blip' 'AC3 缺值时也给段名清单'
if ($script:e.Count -eq 2) { Ok 'AC3 两行：缺值 + 可取值' } else { Bad "AC3 行数不是 2（$($script:e.Count)）" }

Run (@('script') + $rect + @('--park')) | Out-Null
RcIs 9 'AC4 只剩 --park 没跟值退 9'
HasErr 'left / right' 'AC4 缺值时也给停车侧的两个值'

$ac5 = Join-Path $tmp 'ac5.txt'
Run @('script', '--rect=', '--out', $ac5) | Out-Null
RcIs 9 'AC5 非闭集开关照旧退 9'
HasntErr '认的值' 'AC5 --rect 不许编「认哪些值」'
$ac6 = Join-Path $tmp 'ac6.txt'
Run (@('script') + $rect + @('--screen=', '--out', $ac6)) | Out-Null
RcIs 9 'AC6 --screen= 也归等号空值闸'
HasntErr '认的值' 'AC6 --screen 也不许编「认哪些值」'

# ---- AD：采样周期越界在命令行就拦，且不许被文件错遮住 ----
# 第一百二十五批实测：`--period 3` 要走到 `collect::plan` 才报、退 2；`collect` 又是先读脚本，
# `--period 0` 配不存在的脚本只报「读不了 …」。同一件事 `--tol` 在命令行解完就退 9。
$path126 = Join-Path $tmp 'path126.txt'
Set-Content -LiteralPath $path126 -Value @(
  "seg=expand`tbase=1000`tt=0`tx=624`ty=18",
  "seg=expand`tbase=1000`tt=800`tx=864`ty=18"
) -Encoding utf8
Run @('collect', '--script', (Join-Path $tmp 'nope126.txt'), '--beats-out', (Join-Path $tmp 'ad1b.txt'), '--windows-out', (Join-Path $tmp 'ad1w.txt'), '--period', '0') | Out-Null
RcIs 9 'AD1 --period 0 退 9'
HasErr '出了区间' 'AD1 说了出区间'
HasErr '5…1000' 'AD1 点名区间 5…1000'
HasntErr '读不了' 'AD1 参数错不许被文件错遮住'

Run @('collect', '--script', $path126, '--beats-out', (Join-Path $tmp 'ad2b.txt'), '--windows-out', (Join-Path $tmp 'ad2w.txt'), '--period', '3') | Out-Null
RcIs 9 'AD2 --period 3 退 9'
HasntErr '编不出时间表' 'AD2 不许等到编时间表才说'

Run @('collect', '--script', $path126, '--beats-out', (Join-Path $tmp 'ad3b.txt'), '--windows-out', (Join-Path $tmp 'ad3w.txt'), '--period', '1001') | Out-Null
RcIs 9 'AD3 --period 1001 退 9'
HasErr '5…1000' 'AD3 上界外面也点名区间'

$ad4ev = Join-Path $tmp 'ad4ev'
Run @('drill', '--hover-log', (Join-Path $tmp 'ad4.log'), '--rect', '864,0,192,36', '--evidence-dir', $ad4ev, '--period', '3') | Out-Null
RcIs 9 'AD4 drill --period 3 退 9'
if (Test-Path -LiteralPath $ad4ev) { Bad 'AD4 参数错却先把证据目录建起来了' } else { Ok 'AD4 参数错时证据目录一项没建' }
HasntErr '坐标框架' 'AD4 不许先取屏、生成脚本再报参数错'

Run @('collect', '--script', $path126, '--beats-out', (Join-Path $tmp 'ad5b.txt'), '--windows-out', (Join-Path $tmp 'ad5w.txt'), '--period', '5') | Out-Null
DesktopGate 'AD5 下界 5 ms 本身能收（退的是没批准那道闸）'
HasntErr '出了区间' 'AD5 不许把下界判成出界'

Run @('collect', '--script', $path126, '--beats-out', (Join-Path $tmp 'ad6b.txt'), '--windows-out', (Join-Path $tmp 'ad6w.txt'), '--period', '1000') | Out-Null
DesktopGate 'AD6 上界 1000 ms 本身能收（退的是没批准那道闸）'
HasntErr '出了区间' 'AD6 不许把上界判成出界'

# ---- AE：--lead 越界在命令行就拦，顶到 u64 上沿不许 panic ----
# 第一百二十七批：改之前 `drill --lead 18446744073709551615` 是 rc=101
# （`attempt to add with overflow`），`--lead 0` 与 `--lead 99999999999` 都不拦。
# 区间 = 一个采样周期 + 100 … 60000 ms。
$ae1ev = Join-Path $tmp 'ae1ev'
Run @('drill', '--rect', '864,0,192,36', '--hover-log', $hover, '--evidence-dir', $ae1ev, '--lead', '18446744073709551615') | Out-Null
RcIs 9 'AE1 --lead u64::MAX 退 9 而不是 panic 101'
HasErr '出了区间' 'AE1 说了出区间'
HasErr '125…60000' 'AE1 点名区间 125…60000（周期 25 时）'
HasntErr 'panicked' 'AE1 不许 panic'
if (Test-Path -LiteralPath $ae1ev) { Bad 'AE1 参数错却先把证据目录建起来了' } else { Ok 'AE1 参数错时证据目录一项没建' }

Run @('drill', '--rect', '864,0,192,36', '--hover-log', $hover, '--evidence-dir', (Join-Path $tmp 'ae2ev'), '--lead', '0') | Out-Null
RcIs 9 'AE2 --lead 0 退 9'
HasErr '迟到超过两拍' 'AE2 说清下限的症状不是「值不认识」'
HasErr '一个采样周期（25 ms）' 'AE2 下限要带上当前周期'

Run @('drill', '--rect', '864,0,192,36', '--hover-log', $hover, '--evidence-dir', (Join-Path $tmp 'ae3ev'), '--lead', '60001') | Out-Null
RcIs 9 'AE3 --lead 60001 退 9'
HasErr '真要卡某个时刻' 'AE3 上限要说清「这不是另一件事」'

Run (@('drill') + $rect + @('--hover-log', $hover, '--evidence-dir', (Join-Path $tmp 'ae4ev'), '--lead', '125') + $screen) | Out-Null
DesktopGate 'AE4 下界 125 ms 本身能收（退的是没批准那道闸）'
HasntErr '出了区间' 'AE4 不许把下界判成出界'

Run (@('drill') + $rect + @('--hover-log', $hover, '--evidence-dir', (Join-Path $tmp 'ae5ev'), '--lead', '60000') + $screen) | Out-Null
DesktopGate 'AE5 上界 60000 ms 本身能收（退的是没批准那道闸）'
HasntErr '出了区间' 'AE5 不许把上界判成出界'

Run @('drill', '--rect', '864,0,192,36', '--hover-log', $hover, '--evidence-dir', (Join-Path $tmp 'ae6ev'), '--lead', '124') | Out-Null
RcIs 9 'AE6 差 1 ms 也要拦'
HasErr '出了区间' 'AE6 下界外面点名出区间'

Run (@('script', '--rect', '864,0,192,36', '--segs', 'expand', '--base', '18446744073709551600') + $screen) | Out-Null
RcIs 2 'AE7 --base 顶沿退 2'
HasErr '超出 64 位刻度' 'AE7 说清是刻度加不动'
HasntErr 'panicked' 'AE7 不许 panic'

$huge = Join-Path $tmp 'huge127.txt'
Set-Content -LiteralPath $huge -Value @(
  "seg=expand`tbase=18446744073709551615`tt=0`tx=960`ty=10",
  "seg=expand`tt=520`tx=960`ty=18"
) -Encoding utf8
Run @('cursor', '--script', $huge, '--rect', '864,0,192,36') | Out-Null
RcIs 0 'AE8 手写脚本把 base 写到顶沿也能算几何'
HasOut '几何见证' 'AE8 照样给出几何见证'

# ---- AF：一张计划的规模有上限 ----
# 第一百二十八批：段长 ÷ 周期 就是步数，脚本里 `t=` 写多长就排多少。改之前
# `t=10000000` 配 `--period 5` 排出 400 万步（2425 ms），`t=20000000` 是 800 万步
# （4776 ms）。上限 2,000,000 步，超了退 2 并点名哪一段。
$long128 = Join-Path $tmp 'long128.txt'
Set-Content -LiteralPath $long128 -Value @(
  "seg=expand`tbase=1000`tt=0`tx=624`ty=18",
  "seg=expand`tt=10000000`tx=864`ty=18"
) -Encoding utf8
$long128c = Join-Path $tmp 'long128c.txt'
Set-Content -LiteralPath $long128c -Value @(
  "seg=expand`tbase=1000`tt=0`tx=624`ty=18",
  "seg=expand`tt=25000000`tx=864`ty=18"
) -Encoding utf8
$mid128 = Join-Path $tmp 'mid128.txt'
Set-Content -LiteralPath $mid128 -Value @(
  "seg=expand`tbase=1000`tt=0`tx=624`ty=18",
  "seg=expand`tt=100000`tx=864`ty=18"
) -Encoding utf8
$sw = [Diagnostics.Stopwatch]::StartNew()
Run @('collect', '--script', $long128, '--beats-out', (Join-Path $tmp 'af1b.txt'), '--windows-out', (Join-Path $tmp 'af1w.txt'), '--period', '5') | Out-Null
$sw.Stop()
RcIs 2 'AF1 段长 1000 万毫秒配 5 ms 周期被拒（退 2）'
HasErr '超过上限' 'AF1 说了超上限'
HasErr '2000000' 'AF1 把上限数写出来'
HasErr '段 `expand`' 'AF1 点名是哪一段'
HasErr '2000001 拍' 'AF1 说清这一段一个人要多少拍'
HasErr '47 B 一步折合约 179 MB' 'AF1 把步数折成内存量级（只说步数等于没量感）'
HasErr '上限 2000000 步（同样折合约 90 MB）' 'AF1 上限也折成 MB，与实测 92,160 kB 对得上'
HasErr '`--period` 放疏或缩短段长' 'AF1 给退路'
HasntErr 'panicked' 'AF1 不许 panic'
if ($sw.ElapsedMilliseconds -lt 1500) {
  Ok "AF1 拒在铺网格之前（$($sw.ElapsedMilliseconds) ms）"
} else {
  Bad "AF1 拒得太晚（$($sw.ElapsedMilliseconds) ms）：像是先铺了 400 万步再拒"
}

Run @('collect', '--script', $long128c, '--beats-out', (Join-Path $tmp 'af2b.txt'), '--windows-out', (Join-Path $tmp 'af2w.txt'), '--period', '5') | Out-Null
RcIs 2 'AF2 更长的段同样被拒'
HasErr '5000001 拍' 'AF2 拍数按段长 ÷ 周期现算'
HasErr '10000004 步' 'AF2 把整张计划的步数写出来'
HasErr '约 448 MB' 'AF2 更长的段折算的内存也跟着长'

Run @('collect', '--script', $long128, '--beats-out', (Join-Path $tmp 'af3b.txt'), '--windows-out', (Join-Path $tmp 'af3w.txt'), '--period', '25') | Out-Null
DesktopGate 'AF3 同一份脚本换到 25 ms 周期就在限内'
HasntErr '超过上限' 'AF3 不许把限内的踩成超限'
if ($IsWindows) { HasOut '计划：' 'AF3 照常解出时间表（Windows 上计划走 stdout）' }
else { HasErr '800001 步' 'AF3 照常解出时间表' }

Run @('collect', '--script', $mid128, '--beats-out', (Join-Path $tmp 'af4b.txt'), '--windows-out', (Join-Path $tmp 'af4w.txt'), '--period', '5') | Out-Null
DesktopGate 'AF4 10 万毫秒配 5 ms 周期也在限内'
HasntErr '超过上限' 'AF4 小脚本不许被上限误伤'
if ($IsWindows) { HasOut '计划：' 'AF4 照常解出时间表（Windows 上计划走 stdout）' }
else { HasErr '40001 步' 'AF4 照常解出时间表' }

# 累计超限：第一段自己没超（1,899,998 步），第二段把合计推过线（2,100,002 步）。
$cumA = Join-Path $tmp 'cum129a.txt'
Set-Content -LiteralPath $cumA -Value @(
  "seg=expand`tbase=1000`tt=0`tx=624`ty=18",
  "seg=expand`tt=4749985`tx=864`ty=18"
) -Encoding utf8
$cumB = Join-Path $tmp 'cum129b.txt'
Set-Content -LiteralPath $cumB -Value @(
  "seg=sweep`tbase=4751000`tt=0`tx=624`ty=18",
  "seg=sweep`tt=500000`tx=864`ty=18"
) -Encoding utf8
$cum = Join-Path $tmp 'cum129.txt'
Get-Content -LiteralPath $cumA, $cumB | Set-Content -LiteralPath $cum -Encoding utf8
$sw = [Diagnostics.Stopwatch]::StartNew()
Run @('collect', '--script', $cum, '--beats-out', (Join-Path $tmp 'af5b.txt'), '--windows-out', (Join-Path $tmp 'af5w.txt'), '--period', '5') | Out-Null
$sw.Stop()
RcIs 2 'AF5 两段各自在限内、合计超了也拒（退 2）'
HasErr '段 `sweep`' 'AF5 点名把它推过去的那一段'
HasErr '2100002 步' 'AF5 报的是累计步数，不是单段'
HasntErr 'panicked' 'AF5 不许 panic'
if ($sw.ElapsedMilliseconds -lt 800) {
  Ok "AF5 拒之前一步都没排（$($sw.ElapsedMilliseconds) ms）"
} else {
  Bad "AF5 拒得太晚（$($sw.ElapsedMilliseconds) ms）：像是先把第一段的 190 万步排进内存再拒"
}

Run @('collect') | Out-Null
RcIs 9 'AF6 collect 不带参数退 9 并打用法'
HasErr '排满 2,000,000 步要 1.14 s、峰值 90 MB' 'AF6 用法里写明上限是量出来的'

Run @('drill') | Out-Null
RcIs 9 'AF7 drill 不带参数退 9 并打用法'
HasErr '25 ms 周期 359 步、5 ms 周期 1,756 步' 'AF7 用法里写明现场生成到底排多少步'

Write-Host ''
Write-Host "---- $pass pass / $fail fail ----"
if ($fail -ne 0) { exit 1 }
exit 0
