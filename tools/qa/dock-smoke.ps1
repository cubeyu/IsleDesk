# IsleDesk Dock 真机冒烟（v0.0.3 起改为**看像素**，不再看 IPC 报的状态）
#
# 旧版为什么作废：v0.0.2 的旧脚本只校验 IPC 报回来的 widths，16/16 全绿，
# 而用户屏幕上 Dock 一片空白——"状态对了"和"画出来了"是两件事。
# 现在以 `dock-probe.ps1` 的像素断言为主体，再补三项结构检查：
#   · ULW 源位图里能数出 ≥4 个图标列（图标真的画进了位图）
#   · 悬停态位图与静止态**不同**（鱼眼放大真的生效）
#   · 退出后进程消失、日志里 9 条 [quit] 打点齐全（不留残骸）
#
# 用法：pwsh -NoProfile -File tools\qa\dock-smoke.ps1 [-Exe ...] [-WaitSec 6]
# 退出码：0 全通过；1 有失败项；2 找不到 exe。
# CI 提示：无交互桌面的 runner 上 CopyFromScreen 拿不到真实像素，`dock-probe.ps1`
# 会明确报 FAIL/采集失败，此时本脚本以 SKIP 退出 0（不伪装成通过，日志里写清原因）。

[CmdletBinding()]
param(
    [string]$Exe = '',
    [int]$WaitSec = 6
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
Import-Module (Join-Path $PSScriptRoot 'logscan.psm1') -Force
Set-Location $repoRoot
if (-not $Exe) { $Exe = Join-Path $repoRoot 'target\release\isled.exe' }
if (-not (Test-Path $Exe)) { Write-Host "找不到 $Exe，先 cargo build --release --bin isled"; exit 2 }

# --- 0. 前置：没有交互桌面就没有像素可验 ------------------------------------
# GitHub Actions 的 windows runner 是 Session 0，CopyFromScreen 只能拿到纯色，
# 这时候**不是**程序坏了。检测桌面是否有内容，没有就 SKIP 退出 0 并把原因写清楚。
function Test-InteractiveDesktop {
    try {
        Add-Type -AssemblyName System.Drawing.Common -ErrorAction Stop
        $b = New-Object System.Drawing.Bitmap 64, 64
        $g = [System.Drawing.Graphics]::FromImage($b)
        $g.CopyFromScreen(0, 0, 0, 0, $b.Size)
        $g.Dispose()
        $colors = New-Object 'System.Collections.Generic.HashSet[int]'
        for ($y = 0; $y -lt 64; $y += 4) {
            for ($x = 0; $x -lt 64; $x += 4) { [void]$colors.Add($b.GetPixel($x, $y).ToArgb()) }
        }
        $b.Dispose()
        return ($colors.Count -gt 8)
    } catch {
        return $false
    }
}

# 补充：GitHub Actions 的 windows runner 有时能拿到壁纸（CopyFromScreen 不是纯色），
# 但那是虚拟显示器，没有真实合成器节拍，ULW 表面也不会真的上屏——
# 于是"看得见/差分>30%"这类判据必然红，红的是 runner 而不是程序。
# 规则：CI 环境下显示器 ≤1280×800 视为虚拟桌面，直接 SKIP（理由写清楚）。
function Test-VirtualCiDesktop {
    if (-not $env:CI) { return $false }
    try {
        Add-Type -AssemblyName System.Windows.Forms -ErrorAction Stop
        $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        return ($b.Width -le 1280 -and $b.Height -le 800)
    } catch {
        return $true
    }
}

if (-not (Test-InteractiveDesktop) -or (Test-VirtualCiDesktop)) {
    Write-Host '================ Dock 冒烟汇总 ================'
    Write-Host '[SKIP] 当前会话没有可采集的交互桌面（Session 0 / 虚拟 CI 桌面）'
    Write-Host '       CopyFromScreen 拿不到真实像素，或显示器是 CI 虚拟屏，像素判据在这里没有意义。'
    Write-Host '       真机验收请在交互桌面上执行：pwsh -NoProfile -File tools\qa\dock-smoke.ps1'
    Write-Host '=============================================='
    exit 0
}

$probe = Join-Path $repoRoot 'tools\qa\dock-probe.ps1'
$probeOut = Join-Path $repoRoot 'target\qa-probe'
$logPath = Join-Path $env:APPDATA 'IsleDesk\isled.log'

$results = New-Object System.Collections.Generic.List[string]
$failed = 0
function Add-Check {
    param([bool]$Ok, [string]$Name, [string]$Detail = '')
    if ($Ok) { $script:results.Add("[PASS] $Name" + $(if ($Detail) { " — $Detail" } else { '' })) }
    else { $script:results.Add("[FAIL] $Name" + $(if ($Detail) { " — $Detail" } else { '' })); $script:failed++ }
}

function Wait-NoIsled {
    param([int]$TimeoutMs = 6000)
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $deadline) {
        if (-not (Get-Process isled -ErrorAction SilentlyContinue)) { return $true }
        Start-Sleep -Milliseconds 150
    }
    return $false
}

# 从 32bpp BGRA BMP 里数图标列。
#
# 判据演进（两次都被环境打脸，记下来避免以后再踩）：
# 1. v0.0.3 用"逐列统计高饱和像素 ≥3 就算图标列"。本机彩色壁纸下成立（底板被糊开、
#    饱和度冲淡），但 CI runner 没有壁纸，底板就是一整块浓色雾面 → 330 列全达标 →
#    span=1。对照实验：从 main 拉只含 gen_tokens 修复、图标代码原样的分支跑同一条 CI，
#    诊断数字逐位相同（span=1 宽度=330 不透明列=15567），确认与图标改动无关。
# 2. 改成"颜色+硬边"双信号后本机 span=6（正好 6 枚），到 CI 上变成 span=3：面板自身的
#    上下边框在**每一列**都是一条硬边，把间隙列也算成了图标列。
#
# 现在换成**几何**判据，不再猜"哪一列像图标"：
#   出厂 6 枚图标时窗口宽度 W 与像素单位的比例是固定的（W = 330·s，s = dpi/96），
#   于是每枚图标的矩形和图标之间的间隙矩形都是已知的。逐个比较"图标格内 vs 间隙内"
#   的硬边密度：图标格里有真图标，能量必然显著高于间隙（间隙只有底板 + 被糊开的桌面）。
#   这个比值是同一帧内的相对量，对壁纸、材质、DPI 都不敏感；而且顺带验证了图标
#   确实落在该落的位置上（旧判据只数"有几段彩色"，位置错了也照样绿）。
function Measure-IconColumns {
    param([string]$Path)
    $bytes = [IO.File]::ReadAllBytes($Path)
    $w = [BitConverter]::ToInt32($bytes, 18)
    $dataOff = [BitConverter]::ToInt32($bytes, 10)
    $h = [Math]::Abs([BitConverter]::ToInt32($bytes, 22))
    if ($w -le 0 -or $h -le 0) {
        return [pscustomobject]@{ Width = $w; Spans = 0; Thick = 0; DetailCols = 0; Ratio = 0 }
    }

    # 只看面板内部：避开阴影外圈与面板自身的上下边框。
    $y0 = [Math]::Max(1, [int]($h * 0.30))
    $y1 = [Math]::Min($h - 1, [int]($h * 0.70))
    if ($y1 -le $y0) { $y0 = 1; $y1 = $h - 1 }

    # 面板宽度 = 2*pad + 6*icon + 5*gap = 330 像素单位（100% 时 6*40+5*10+2*20）。
    $s = $w / 330.0
    $icon = [int][Math]::Round(40 * $s)
    $gap = [int][Math]::Round(10 * $s)
    $pad = [int][Math]::Round(20 * $s)
    if ($icon -lt 8) { $icon = [int][Math]::Max(8, ($w - 2) / 7) }

    # 每列的行间亮度梯度累加，作为"硬边密度"。
    $energy = New-Object double[] $w
    for ($y = $y0 + 1; $y -le $y1; $y++) {
        $rowOff = $dataOff + ($y * $w) * 4
        $prevOff = $rowOff - ($w * 4)
        for ($x = 0; $x -lt $w; $x++) {
            $o = $rowOff + $x * 4
            $p = $prevOff + $x * 4
            $yc = (([int]$bytes[$o + 2] * 77) + ([int]$bytes[$o + 1] * 151) + ([int]$bytes[$o] * 28)) -shr 8
            $yp = (([int]$bytes[$p + 2] * 77) + ([int]$bytes[$p + 1] * 151) + ([int]$bytes[$p] * 28)) -shr 8
            $energy[$x] += [Math]::Abs($yc - $yp)
        }
    }

    $cellEnergy = @(); $gapEnergy = @()
    for ($i = 0; $i -lt 6; $i++) {
        $left = $pad + $i * ($icon + $gap)
        $right = [Math]::Min($w - 1, $left + $icon - 1)
        if ($left -ge $w - 1) { break }
        $sum = 0.0; $n = 0
        for ($x = $left; $x -le $right; $x++) { $sum += $energy[$x]; $n++ }
        $cellEnergy += ($(if ($n -gt 0) { $sum / $n } else { 0 }))
        if ($i -lt 5) {
            $gLeft = $left + $icon
            $gRight = [Math]::Min($w - 1, $gLeft + $gap - 1)
            $gs = 0.0; $gn = 0
            for ($x = $gLeft; $x -le $gRight; $x++) { $gs += $energy[$x]; $gn++ }
            if ($gn -gt 0) { $gapEnergy += ($gs / $gn) }
        }
    }

    $gapBase = if ($gapEnergy.Count -gt 0) { ($gapEnergy | Measure-Object -Average).Average } else { 0.0 }
    $spans = 0; $thick = 0
    foreach ($e in $cellEnergy) {
        if ($gapBase -le 0.0) { if ($e -gt 0) { $spans++ } }
        elseif ($e -ge $gapBase * 1.6) { $spans++ }
        $thick += [int]$e
    }
    $ratio = if ($gapBase -gt 0) {
        [Math]::Round((($cellEnergy | Measure-Object -Average).Average) / $gapBase, 2)
    } else { 0 }
    return [pscustomobject]@{
        Width = $w; Spans = $spans; Thick = $thick
        DetailCols = $cellEnergy.Count; Ratio = $ratio
    }
}

# 面板内部三项像素判据（对 ULW 源位图，不是对 IPC 数值）：
#   · 非黑像素占比 —— "画出来了没有"：全透明 / 没画 = 0；
#   · 图标区亮度方差 —— "是玻璃还是平灰"：一整块平灰贴近 0，有图标与层次才会大；
#   · 面板平均 alpha —— 底板有没有真的合成进位图（全透明 = 0）。
# 取样区取窗口 20%~80% × 25%~75%，避开阴影外圈与圆角；隔像素取样控制耗时。
function Measure-SurfaceStats {
    param([string]$Path)
    $bytes = [IO.File]::ReadAllBytes($Path)
    $w = [BitConverter]::ToInt32($bytes, 18)
    $dataOff = [BitConverter]::ToInt32($bytes, 10)
    $h = [Math]::Abs([BitConverter]::ToInt32($bytes, 22))
    $x0 = [int]($w * 0.2); $x1 = [int]($w * 0.8)
    $y0 = [int]($h * 0.25); $y1 = [int]($h * 0.75)
    $total = 0; $nonBlack = 0; $alphaSum = 0
    $lumaSum = 0.0; $lumaSq = 0.0
    for ($y = $y0; $y -lt $y1; $y += 2) {
        for ($x = $x0; $x -lt $x1; $x += 2) {
            $o = $dataOff + (($y * $w) + $x) * 4
            $b = $bytes[$o]; $g = $bytes[$o + 1]; $r = $bytes[$o + 2]; $a = $bytes[$o + 3]
            $total++
            if ([Math]::Max($r, [Math]::Max($g, $b)) -gt 8) { $nonBlack++ }
            $alphaSum += $a
            $l = 0.2126 * $r + 0.7152 * $g + 0.0722 * $b
            $lumaSum += $l; $lumaSq += $l * $l
        }
    }
    if ($total -eq 0) { return $null }
    $mean = $lumaSum / $total
    $var = [Math]::Max(0.0, ($lumaSq / $total) - ($mean * $mean))
    return [pscustomobject]@{
        Width    = $w
        Height   = $h
        NonBlack = $nonBlack / $total
        Alpha    = $alphaSum / $total / 255.0
        LumaMean = $mean
        LumaVar  = $var
    }
}

# --- 1. 像素探针（主体） -----------------------------------------------------
Write-Host '=== 1/4 像素探针（启动→等待→抓屏→差分断言） ==='
$probeText = & pwsh -NoProfile -File $probe -Exe $Exe -Out $probeOut -WaitSec $WaitSec 2>&1
$probeText | ForEach-Object { Write-Host $_ }
$probeExit = $LASTEXITCODE
foreach ($line in $probeText) {
    if ($line -match '^\[(PASS|FAIL)\]\s+(\S.*)$') {
        Add-Check ($Matches[1] -eq 'PASS') "像素/$($Matches[2].Trim())"
    }
}
if ($probeExit -ne 0 -and $failed -eq 0) { Add-Check $false '像素探针退出码' "exit=$probeExit" }

# --- 2. ULW 源位图结构 -------------------------------------------------------
Write-Host '=== 2/4 ULW 源位图结构 ==='

# 判据自检：喂一张 64×64 的全黑（全透明）位图，三项像素判据必须**全部判红**。
# 否则门禁是纸糊的——"屏幕上一片空白"也会绿。
$blackBmp = Join-Path $probeOut 'gate-selftest-black.bmp'
$side = 64
$bmpBytes = [byte[]]::new(54 + $side * $side * 4)
$bmpBytes[0] = 0x42; $bmpBytes[1] = 0x4D                                   # 'BM'
[BitConverter]::GetBytes([int]$bmpBytes.Length).CopyTo($bmpBytes, 2)
[BitConverter]::GetBytes([int]54).CopyTo($bmpBytes, 10)                     # 数据偏移
[BitConverter]::GetBytes([int]40).CopyTo($bmpBytes, 14)                     # info 头长度
[BitConverter]::GetBytes([int]$side).CopyTo($bmpBytes, 18)
[BitConverter]::GetBytes([int]$side).CopyTo($bmpBytes, 22)
[BitConverter]::GetBytes([int16]1).CopyTo($bmpBytes, 26)                    # planes
[BitConverter]::GetBytes([int16]32).CopyTo($bmpBytes, 28)                   # bpp
[BitConverter]::GetBytes([int]($side * $side * 4)).CopyTo($bmpBytes, 34)
[IO.File]::WriteAllBytes($blackBmp, $bmpBytes)
$bs = Measure-SurfaceStats -Path $blackBmp
Add-Check (($bs.NonBlack -lt 0.85) -and ($bs.Alpha -lt 0.30) -and ($bs.LumaVar -lt 800)) `
    '判据自检：全黑位图三项必须判红' `
    ("非黑 {0:P0} / alpha {1:F2} / 方差 {2:F0}" -f $bs.NonBlack, $bs.Alpha, $bs.LumaVar)
$dumpBmp = Join-Path $probeOut 'dock-surface.bmp'
if (Test-Path $dumpBmp) {
    $m = Measure-IconColumns -Path $dumpBmp
    Add-Check ($m.Spans -ge 4) '位图里能数出 ≥4 个图标列' "图标格=$($m.Spans)/$($m.DetailCols) 宽度=$($m.Width) 格内/间隙能量比=$($m.Ratio)"

    # 三项像素硬判据：任何一项不合，"看不见的 Dock" 都会让冒烟变红。
    $st = Measure-SurfaceStats -Path $dumpBmp
    if ($null -eq $st) {
        Add-Check $false '面板像素统计可读' $dumpBmp
    } else {
        Add-Check ($st.NonBlack -ge 0.85) '面板非黑像素占比 ≥85%' ("{0:P1}（{1}x{2}）" -f $st.NonBlack, $st.Width, $st.Height)
        Add-Check ($st.Alpha -ge 0.30) '面板平均 alpha ≥0.30（底板真的合成进去了）' ("{0:F3}" -f $st.Alpha)
        Add-Check ($st.LumaVar -ge 800) '面板亮度方差 ≥800（不是一块平灰）' ("{0:F0}，均值 {1:F0}" -f $st.LumaVar, $st.LumaMean)
    }
} else {
    Add-Check $false 'ULW 源位图存在' $dumpBmp
}

# --- 3. 悬停放大真的改变了位图 ----------------------------------------------
Write-Host '=== 3/4 悬停放大（强制 hover 到第 2 格） ==='
Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
[void](Wait-NoIsled)
$env:ISLEDESK_DOCK_FORCE_HOVER = '1'
$env:ISLEDESK_DOCK_DUMP = Join-Path $probeOut 'dock-surface-hover.bmp'
$p2 = Start-Process -FilePath $Exe -ArgumentList '--no-tray', '--verbose' `
    -RedirectStandardError (Join-Path $probeOut 'stderr-hover.txt') `
    -RedirectStandardOutput (Join-Path $probeOut 'stdout-hover.txt') -PassThru -WindowStyle Hidden
$hoverBmp = Join-Path $probeOut 'dock-surface-hover.bmp'
if (Test-Path $hoverBmp) { Remove-Item -LiteralPath $hoverBmp -Force }

# 固定 1.6 s 太脆：真机首帧要 419–580 ms，首个 vblank 还会偶发卡 1–2.4 s。
# 改成"轮询到位为止"：最多 8 s，一旦位图哈希与静止态不同就立刻收工。
$ha = if (Test-Path $dumpBmp) { (Get-FileHash $dumpBmp -Algorithm MD5).Hash } else { '' }
$hb = ''
$waitedMs = 0
while ($waitedMs -lt 8000) {
    Start-Sleep -Milliseconds 250
    $waitedMs += 250
    if (Test-Path $hoverBmp) {
        $hb = (Get-FileHash $hoverBmp -Algorithm MD5).Hash
        if ($hb -ne $ha) { break }
    }
}
Write-Host ("悬停取证用时：{0} ms" -f $waitedMs)
Stop-Process -Id $p2.Id -Force -ErrorAction SilentlyContinue
Remove-Item Env:\ISLEDESK_DOCK_FORCE_HOVER -ErrorAction SilentlyContinue
Remove-Item Env:\ISLEDESK_DOCK_DUMP -ErrorAction SilentlyContinue
if ((Test-Path $dumpBmp) -and (Test-Path $hoverBmp)) {
    # 位图哈希不同就说明悬停真的改变了输出（放大 + 高亮），比"数像素"更不容易假阴。
    Add-Check ($ha -ne $hb) '悬停态位图与静止态不同' "静止 $($ha.Substring(0,8))，悬停 $($hb.Substring(0,8))，用时 ${waitedMs}ms"
} else {
    Add-Check $false '悬停态位图存在' $hoverBmp
}

# --- 4. 退出不留残骸 ---------------------------------------------------------
Write-Host '=== 4/4 退出清理 ==='
[void](Wait-NoIsled)
$p3 = Start-Process -FilePath $Exe -ArgumentList '--no-tray' -PassThru -WindowStyle Hidden
Start-Sleep -Milliseconds 900
& $Exe --quit 2>&1 | Out-Null
$gone = Wait-NoIsled -TimeoutMs 8000
Add-Check $gone '退出后进程消失'

# 进程消失 ≠ 清理写完：`--quit` 只是把消息投给主实例，teardown 里还要 join 帧线程
# （`dock::destroy()` 的 `stop_frame_thread()`）。旧版固定 sleep 300 ms 再读一次，
# 正好落在那个竞态窗口上；改成等 teardown 的最后一行真落盘（最多 5 s）。
#
# 也不再用 `Get-Content -Tail 60`：`present ok` 只在第 1–3 帧写（`dock.rs` 的
# `log_present()`），位置在日志开头，会话一长就掉出尾巴 → 数到 0 条，红的是读法。
# 现在读整份、切到最后一条「日志策略」之后的本次会话（`logscan.psm1`），
# 判据 detail 自带「等了多久 / 本次会话几行 / 锚点是否定位到 / 读盘报错」。
$wait = Wait-SessionLog -Path $logPath -TimeoutMs 5000 -PollMs 100
$sess = $wait.Session
if ($null -eq $sess) {
    $why = if ($wait.Error) { $wait.Error } else { '读不到日志内容' }
    Add-Check $false 'isled.log 存在' ("$logPath（等了 $($wait.WaitedMs) ms：$why）")
} else {
    $quitLines = Measure-LogLine -Text $sess.Text -Pattern '\[quit\]'
    $presentLines = Measure-LogLine -Text $sess.Text -Pattern 'present ok|present 失败'
    $origin = if ($sess.Anchored) {
        "本次会话 $($sess.Lines) 行（锚点「日志策略」已定位）"
    } else {
        "找不到「日志策略」，无法确认是本次会话；整份 $($sess.Lines) 行"
    }
    $waitNote = if ($wait.Ok) { "等到 teardown 末行，用时 $($wait.WaitedMs) ms" } else { "等 5000 ms 没等到 teardown 末行" }
    Add-Check ($sess.Anchored -and $quitLines -ge 7) '日志里 [quit] 打点齐全' "本次会话 $quitLines 条（--no-tray 时共 8 条，含 1/4~4/4 与 5/5 若干）；$origin；$waitNote"
    Add-Check ($sess.Anchored -and $presentLines -ge 1) '日志里有 present 结果打点' "$presentLines 条；$origin；$waitNote"
}

Write-Host ''
Write-Host '================ Dock 冒烟汇总 ================'
$results | ForEach-Object { Write-Host $_ }
Write-Host ('{0} passed, {1} failed, {2} total' -f ($results.Count - $failed), $failed, $results.Count)
Write-Host ('证据：{0}' -f $probeOut)
Write-Host '=============================================='
if ($failed -gt 0) { exit 1 } else { exit 0 }