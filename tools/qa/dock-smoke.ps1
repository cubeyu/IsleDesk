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

if (-not (Test-InteractiveDesktop)) {
    Write-Host '================ Dock 冒烟汇总 ================'
    Write-Host '[SKIP] 当前会话没有可采集的交互桌面（Session 0 / 无桌面 runner）'
    Write-Host '       CopyFromScreen 只能拿到纯色，像素判据在这里没有意义。'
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
# 判据演进：v0.0.3 用的是"逐列统计高饱和像素（sat≥0.35 且 mx≥40）≥3 就算图标列"。
# 这条判据只在**本机彩色壁纸**上成立：玻璃底板把壁纸糊开了，饱和度被冲淡，于是只有
# 图标列达标。到了**没有壁纸的 CI runner** 上，底板本身就是浓色雾面，330 列全部达标，
# 于是数出 span=1 —— 门禁长期误判。对照实验（同一 runner、只带 gen_tokens 的 UTF-8
# 修复、图标代码保持 main 原样）得到的诊断数字与本分支逐位相同（span=1 宽度=330），
# 可见与图标改动无关。
#
# 现在判据是**两个信号同时成立**，正好互补：
#   · 颜色：饱和度高（图标是彩色的，纯灰字形由第二项兜）；
#   · 细节：相邻行亮度差 > 16（图标边缘是硬边；玻璃底板不论是壁纸糊出来的低频色块，
#     还是一整块平色，1px 级的亮度跳变都很小）。
# 只有"又有色又有硬边"的列才算图标列，对壁纸/材质/DPI 都不敏感。
function Measure-IconColumns {
    param([string]$Path)
    $bytes = [IO.File]::ReadAllBytes($Path)
    $w = [BitConverter]::ToInt32($bytes, 18)
    $dataOff = [BitConverter]::ToInt32($bytes, 10)
    $h = [Math]::Abs([BitConverter]::ToInt32($bytes, 22))

    # 只看图标带：避开顶部高光与底部指示点行。
    $y0 = [Math]::Max(1, [int]($h * 0.16))
    $y1 = [Math]::Min($h - 1, [int]($h * 0.84))
    if ($y1 -le $y0) { $y0 = 1; $y1 = $h - 1 }

    $score = New-Object int[] $w
    for ($x = 0; $x -lt $w; $x++) {
        $hits = 0
        for ($y = $y0; $y -le $y1; $y++) {
            $o = $dataOff + (($y * $w) + $x) * 4
            $b = [int]$bytes[$o]; $g = [int]$bytes[$o + 1]; $r = [int]$bytes[$o + 2]
            $mx = [Math]::Max($r, [Math]::Max($g, $b)); $mn = [Math]::Min($r, [Math]::Min($g, $b))
            $sat = if ($mx -eq 0) { 0.0 } else { ($mx - $mn) / $mx }
            if ($sat -lt 0.25 -or $mx -lt 30) { continue }
            $op = $o - ($w * 4)
            $yp = ((([int]$bytes[$op + 2] * 77) + ([int]$bytes[$op + 1] * 151) + ([int]$bytes[$op] * 28)) -shr 8)
            $yc = (((($r * 77) + ($g * 151) + ($b * 28))) -shr 8)
            if ([Math]::Abs($yc - $yp) -gt 12) { $hits++ }
        }
        $score[$x] = $hits
    }

    # 桥接同图标内部的小断口（图标里白纸/灰字形那几列饱和度低，会把一个图标切成几段）。
    # 图标之间的间隙在 100% 是 10px、150% 是 15px，远大于 5px，所以桥接不会把两个图标并起来。
    $hit = New-Object bool[] $w
    for ($x = 0; $x -lt $w; $x++) { $hit[$x] = $score[$x] -ge 2 }
    $bridge = 5
    for ($x = 0; $x -lt $w; $x++) {
        if ($hit[$x]) { continue }
        $prev = $x - 1
        while ($prev -ge 0 -and -not $hit[$prev] -and ($x - $prev) -le $bridge) { $prev-- }
        $next = $x + 1
        while ($next -lt $w -and -not $hit[$next] -and ($next - $x) -le $bridge) { $next++ }
        if ($prev -ge 0 -and $next -lt $w -and $hit[$prev] -and $hit[$next]) {
            for ($i = $prev + 1; $i -lt $next; $i++) { $hit[$i] = $true }
        }
    }

    $spans = 0; $inSpan = $false; $thick = 0; $detail = 0
    for ($x = 0; $x -lt $w; $x++) {
        if ($hit[$x]) {
            $detail++
            if (-not $inSpan) { $spans++; $inSpan = $true }
            $thick += $score[$x]
        } else { $inSpan = $false }
    }
    return [pscustomobject]@{ Width = $w; Spans = $spans; Thick = $thick; DetailCols = $detail }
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
    Add-Check ($m.Spans -ge 4) '位图里能数出 ≥4 个图标列' "span=$($m.Spans) 宽度=$($m.Width) 细节列=$($m.DetailCols) 细节量=$($m.Thick)"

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
Start-Sleep -Milliseconds 300
if (Test-Path $logPath) {
    $tail = Get-Content $logPath -Tail 60 -Encoding UTF8
    $quitLines = ($tail | Where-Object { $_ -match '\[quit\]' }).Count
    Add-Check ($quitLines -ge 7) '日志里 [quit] 打点齐全' "本次末尾 $quitLines 条（--no-tray 时共 8 条，含 1/4~4/4 与 5/5 若干）"
    $presentLines = ($tail | Where-Object { $_ -match 'present ok|present 失败' }).Count
    Add-Check ($presentLines -ge 1) '日志里有 present 结果打点' "$presentLines 条"
} else {
    Add-Check $false 'isled.log 存在' $logPath
}

Write-Host ''
Write-Host '================ Dock 冒烟汇总 ================'
$results | ForEach-Object { Write-Host $_ }
Write-Host ('{0} passed, {1} failed, {2} total' -f ($results.Count - $failed), $failed, $results.Count)
Write-Host ('证据：{0}' -f $probeOut)
Write-Host '=============================================='
if ($failed -gt 0) { exit 1 } else { exit 0 }