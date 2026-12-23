# `tools/qa/pixscan.psm1` 的自检（纯逻辑，Linux 上就能跑）。
#
# 为什么要有它：位图判据真正跑起来要交互桌面 + 真 Dock 位图，但「BMP 头读得对不对、
# 阈值卡在 0.40 还是 0.39、图标格与间隙的能量比怎么算」是**没有桌面也完全能测的纯逻辑**。
# 抽进 psm1 后在这里拿造出来的位图逐条钉住，每次 CI 都跑，秒级。
#
# 用法：pwsh -NoProfile -File tools/qa/pixscan_test.ps1
# 退出码：0 全过；1 有断言失败。

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'pixscan.psm1') -Force

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('pixscan-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null

$pass = 0
$fail = 0
function Assert-True {
    param([bool]$Ok, [string]$Name, [string]$Detail = '')
    if ($Ok) {
        $script:pass++
        Write-Host ("[PASS] {0}{1}" -f $Name, $(if ($Detail) { " — $Detail" } else { '' }))
    } else {
        $script:fail++
        Write-Host ("[FAIL] {0}{1}" -f $Name, $(if ($Detail) { " — $Detail" } else { '' }))
    }
}

function Assert-Throws {
    param([scriptblock]$Body, [string]$Name, [string]$Expect = '')
    $msg = ''
    try { & $Body | Out-Null } catch { $msg = $_.Exception.Message }
    $ok = ($msg -ne '') -and ($Expect -eq '' -or $msg.Contains($Expect))
    Assert-True $ok $Name ("抛错原文：$msg")
}

# 造 fixture：$Paint 收到逻辑坐标 (x,y)，返回 @(r,g,b,a) 或 $null（保持默认全透明）。
# 逻辑坐标 (0,0) 恒为图像左上角，-TopDown 时写进自顶向下排布的行，方便对拍两种朝向。
function New-PixFixture {
    param([int]$W, [int]$H, [scriptblock]$Paint = $null, [switch]$TopDown)
    $b = New-Bmp32 -Width $W -Height $H
    if ($TopDown) { [BitConverter]::GetBytes([int](-$H)).CopyTo($b, 22) }
    if ($null -ne $Paint) {
        for ($y = 0; $y -lt $H; $y++) {
            $row = if ($TopDown) { $y } else { $H - 1 - $y }
            for ($x = 0; $x -lt $W; $x++) {
                $c = & $Paint $x $y
                if ($null -eq $c) { continue }
                $o = 54 + ($row * $W + $x) * 4
                $b[$o] = [byte]$c[2]; $b[$o + 1] = [byte]$c[1]; $b[$o + 2] = [byte]$c[0]; $b[$o + 3] = [byte]$c[3]
            }
        }
    }
    return , $b
}

function Get-LogicalPixel {
    param([byte[]]$Bmp, [int]$W, [int]$H, [int]$X, [int]$Y)
    $o = 54 + ((($H - 1 - $Y) * $W) + $X) * 4
    return @($Bmp[$o + 2], $Bmp[$o + 1], $Bmp[$o], $Bmp[$o + 3])
}

# 造一张整屏快照那样的 BGRA 缓冲（不带 BMP 头，就是 LockBits 拷出来的那坨字节）。
# $Stride 默认 width*4；想验填充行就在这上面加。$Paint 收到 (x,y) 返回 @(b,g,r,a)。
function New-BgraBuf {
    param([int]$W, [int]$H, [int]$Stride = 0, [scriptblock]$Paint = $null)
    if ($Stride -le 0) { $Stride = $W * 4 }
    $buf = [byte[]]::new($Stride * $H)
    if ($null -ne $Paint) {
        for ($y = 0; $y -lt $H; $y++) {
            for ($x = 0; $x -lt $W; $x++) {
                $c = & $Paint $x $y
                if ($null -eq $c) { continue }
                $o = $y * $Stride + $x * 4
                $buf[$o] = [byte]$c[0]; $buf[$o + 1] = [byte]$c[1]; $buf[$o + 2] = [byte]$c[2]; $buf[$o + 3] = [byte]$c[3]
            }
        }
    }
    return , $buf
}

try {
    # --- 1. 头解析 -----------------------------------------------------------
    $plain = New-PixFixture -W 64 -H 64
    $hdr = Read-BmpHeader -Bytes $plain
    Assert-True ($hdr.Width -eq 64 -and $hdr.Height -eq 64 -and $hdr.Bpp -eq 32 -and $hdr.DataOffset -eq 54 -and -not $hdr.TopDown) `
        '常规 64×64 头解析' ("{0}x{1} bpp={2} off={3} topDown={4}" -f $hdr.Width, $hdr.Height, $hdr.Bpp, $hdr.DataOffset, $hdr.TopDown)

    $f64 = Join-Path $tmp 'plain.bmp'
    [IO.File]::WriteAllBytes($f64, $plain)
    $hdrFile = Read-BmpHeader -Path $f64
    Assert-True ($hdrFile.Width -eq 64 -and $hdrFile.Height -eq 64) '-Path 与 -Bytes 两条入口同口径' ("{0}x{1}" -f $hdrFile.Width, $hdrFile.Height)

    $flipped = New-PixFixture -W 64 -H 64 -TopDown
    $hdrTd = Read-BmpHeader -Bytes $flipped
    Assert-True ($hdrTd.TopDown -and $hdrTd.Height -eq 64) '高度为负按自顶向下解，高度取绝对值' ("topDown={0} h={1}" -f $hdrTd.TopDown, $hdrTd.Height)

    $b24 = [byte[]]$plain.Clone()
    [BitConverter]::GetBytes([int16]24).CopyTo($b24, 28)
    Assert-Throws { Read-BmpHeader -Bytes $b24 } '24bpp 直接拒绝，不按 4 字节步长硬读' '32bpp'

    Assert-Throws { Read-BmpHeader -Bytes ([byte[]]$plain[0..1999]) } '被截断的位图报「截断」，不静默少读' '截断'

    $bSig = [byte[]]$plain.Clone()
    $bSig[0] = 0x00
    Assert-Throws { Read-BmpHeader -Bytes $bSig } '签名不对直接拒' 'BMP'

    # --- 2. 不透明像素 / 颜色数 / 包围盒 -------------------------------------
    $square = New-PixFixture -W 4 -H 4 -Paint {
        param($x, $y)
        if ($x -ge 1 -and $x -le 2 -and $y -ge 1 -and $y -le 2) { return @(255, 0, 0, 255) }
        return $null
    }
    $a1 = Measure-BmpAlpha -Bytes $square
    Assert-True ($a1.Opaque -eq 4 -and $a1.Colors -eq 1) '2×2 实心块：不透明 4 像素、1 种颜色' ("opaque={0} colors={1}" -f $a1.Opaque, $a1.Colors)
    Assert-True ($a1.MinX -eq 1 -and $a1.MinY -eq 1 -and $a1.MaxX -eq 2 -and $a1.MaxY -eq 2) '包围盒跟着块走' ("({0},{1})-({2},{3})" -f $a1.MinX, $a1.MinY, $a1.MaxX, $a1.MaxY)

    # 前 8 个不透明像素一律含 alpha=8 的那个（$square 里 4 个），再单独验证边界。
    $edge = New-PixFixture -W 2 -H 1 -Paint {
        param($x, $y)
        if ($x -eq 0) { return @(10, 20, 30, 8) }
        return @(10, 20, 30, 9)
    }
    $a2 = Measure-BmpAlpha -Bytes $edge
    Assert-True ($a2.Opaque -eq 1) 'alpha=8 不算画上去，alpha=9 才算' ("opaque={0}" -f $a2.Opaque)

    Assert-True ($a1.Summary.Contains('opaque=') -and $a1.Summary.Contains('alphaBBox')) '汇总行保留旧输出口径' $a1.Summary

    $squareTd = New-PixFixture -W 4 -H 4 -TopDown -Paint {
        param($x, $y)
        if ($x -ge 1 -and $x -le 2 -and $y -ge 1 -and $y -le 2) { return @(255, 0, 0, 255) }
        return $null
    }
    $a3 = Measure-BmpAlpha -Bytes $squareTd
    Assert-True ($a3.Opaque -eq 4 -and $a3.MinY -eq 1 -and $a3.MaxY -eq 2) '自顶向下的位图包围盒一样对' ("({0},{1})-({2},{3})" -f $a3.MinX, $a3.MinY, $a3.MaxX, $a3.MaxY)

    # --- 3. 面板内部取样 -----------------------------------------------------
    $black = New-PixFixture -W 64 -H 64
    $s1 = Measure-BmpSurface -Bytes $black
    Assert-True ($s1.Total -gt 0 -and $s1.NonBlack -eq 0 -and $s1.Alpha -eq 0 -and $s1.LumaVar -eq 0) `
        '全黑位图三项全 0（判据自检的负控）' ("nonBlack={0} alpha={1} var={2}" -f $s1.NonBlack, $s1.Alpha, $s1.LumaVar)

    $flat = New-PixFixture -W 64 -H 64 -Paint { param($x, $y) return @(128, 128, 128, 255) }
    $s2 = Measure-BmpSurface -Bytes $flat
    Assert-True ($s2.NonBlack -eq 1 -and $s2.Alpha -eq 1 -and $s2.LumaVar -lt 1) `
        '平灰满 alpha：非黑/alpha 满、方差近 0（「一块平灰」必须被方差判红）' ("nonBlack={0} alpha={1} var={2:F3}" -f $s2.NonBlack, $s2.Alpha, $s2.LumaVar)

    # 8 像素块的明暗交替。别用 1 像素棋盘格：`-Step 2` 的采样栅格会与 1 像素交替同频，
    # 整批取样落在同一种颜色上，方差读成 0（这是隔点取样的固有别名，不是判据坏了）。
    $blocks = New-PixFixture -W 64 -H 64 -Paint {
        param($x, $y)
        if ((([Math]::Floor($x / 8) + [Math]::Floor($y / 8)) % 2) -eq 0) { return @(255, 255, 255, 255) }
        return @(0, 0, 0, 255)
    }
    $s3 = Measure-BmpSurface -Bytes $blocks
    Assert-True ($s3.NonBlack -gt 0.4 -and $s3.LumaVar -gt 800) '明暗块：非黑过半且方差过 800' ("nonBlack={0:F2} var={1:F0}" -f $s3.NonBlack, $s3.LumaVar)

    $fine = New-PixFixture -W 64 -H 64 -Paint {
        param($x, $y)
        if ((($x + $y) % 2) -eq 0) { return @(255, 255, 255, 255) }
        return @(0, 0, 0, 255)
    }
    $s4 = Measure-BmpSurface -Bytes $fine
    Assert-True ($s4.LumaVar -eq 0) '1 像素棋盘格被隔点取样套住，方差读 0（固有别名，记在模块注释里）' ("var={0:F0}" -f $s4.LumaVar)

    Assert-Throws { Measure-BmpSurface -Bytes $black -Step 0 } '采样步长 0 直接抛' '步长'

    # --- 4. 图标格 vs 间隙的能量比 -------------------------------------------
    # 出厂几何：2*20 + 6*40 + 5*10 = 330 像素单位。格内按行交替黑白造竖向硬边，间隙留平灰。
    $cells = {
        param($x, $y, [int[]]$which)
        $i = [int][Math]::Floor(($x - 20) / 50.0)
        $left = 20 + $i * 50
        if ($i -lt 0 -or $i -gt 5 -or $x -lt $left -or $x -gt ($left + 39)) { return @(40, 40, 40, 255) }
        if ($which -notcontains $i) { return @(40, 40, 40, 255) }
        if (($y % 2) -eq 0) { return @(255, 255, 255, 255) }
        return @(0, 0, 0, 255)
    }
    $six = New-PixFixture -W 330 -H 100 -Paint { param($x, $y) return (& $cells $x $y @(0, 1, 2, 3, 4, 5)) }
    $i6 = Measure-IconCells -Bytes $six
    Assert-True ($i6.Spans -eq 6 -and $i6.DetailCols -eq 6) '六格都有硬边 → 数出 6 个图标列' ("spans={0} detail={1} ratio={2}" -f $i6.Spans, $i6.DetailCols, $i6.Ratio)

    $three = New-PixFixture -W 330 -H 100 -Paint { param($x, $y) return (& $cells $x $y @(0, 1, 2)) }
    $i3 = Measure-IconCells -Bytes $three
    Assert-True ($i3.Spans -eq 3) '只画三格 → 数出 3，没有把空格算成图标' ("spans={0}" -f $i3.Spans)

    $flatDock = New-PixFixture -W 330 -H 100 -Paint { param($x, $y) return @(40, 40, 40, 255) }
    $i0 = Measure-IconCells -Bytes $flatDock
    Assert-True ($i0.Spans -eq 0) '整块平灰（没画图标）→ 0 个图标列' ("spans={0}" -f $i0.Spans)

    $cellsTd = New-PixFixture -W 330 -H 100 -TopDown -Paint { param($x, $y) return (& $cells $x $y @(0, 1, 2, 3, 4, 5)) }
    $i6t = Measure-IconCells -Bytes $cellsTd
    Assert-True ($i6t.Spans -eq 6) '自顶向下的位图同样数出 6' ("spans={0}" -f $i6t.Spans)

    # --- 5. 差分比较（两张整屏快照） -----------------------------------------
    # 缓冲区一律按 BGRA 平铺（与 LockBits 拿到的字节序一致），$Paint 收到 (x,y) 返回 @(b,g,r,a)。
    $zero = New-BgraBuf -W 10 -H 10
    $same = Compare-Bgra -Base $zero -Shot ([byte[]]$zero.Clone()) -Width 10 -Height 10
    Assert-True ($same.Diff -eq 0 -and $same.Total -eq 100 -and $same.Ratio -eq 0) `
        '两张一样的缓冲：0 差异、100 个采样点' ("diff={0} total={1}" -f $same.Diff, $same.Total)

    $oneDot = New-BgraBuf -W 10 -H 10 -Paint {
        param($x, $y)
        if ($x -eq 3 -and $y -eq 4) { return @(255, 0, 0, 255) }
        return $null
    }
    $c1 = Compare-Bgra -Base $zero -Shot $oneDot -Width 10 -Height 10
    Assert-True ($c1.Diff -eq 1 -and $c1.RowDiff[4] -eq 1 -and $c1.ColDiff[3] -eq 1) `
        '差一个像素：直方图落到对应行列' ("diff={0} rows={1} cols={2}" -f $c1.Diff, $c1.RowDiff.Count, $c1.ColDiff.Count)

    $dotAlpha = New-BgraBuf -W 10 -H 10 -Paint {
        param($x, $y)
        if ($x -eq 3 -and $y -eq 4) { return @(0, 0, 0, 255) }
        return $null
    }
    $cA = Compare-Bgra -Base $zero -Shot $dotAlpha -Width 10 -Height 10
    Assert-True ($cA.Diff -eq 0) '只变 alpha 不算差异（屏幕截图没有 alpha 通道）' ("diff={0}" -f $cA.Diff)

    # 阈值严格大于：|ΔB|+|ΔG|+|ΔR| = 18 不算，19 才算
    $d18 = New-BgraBuf -W 4 -H 4 -Paint { param($x, $y) if ($x -eq 0 -and $y -eq 0) { return @(18, 0, 0, 255) } return $null }
    $d19 = New-BgraBuf -W 4 -H 4 -Paint { param($x, $y) if ($x -eq 0 -and $y -eq 0) { return @(19, 0, 0, 255) } return $null }
    $z4 = New-BgraBuf -W 4 -H 4
    Assert-True ((Compare-Bgra -Base $z4 -Shot $d18 -Width 4 -Height 4).Diff -eq 0) '合计差 18 不算差异（阈值是严格大于）'
    Assert-True ((Compare-Bgra -Base $z4 -Shot $d19 -Width 4 -Height 4).Diff -eq 1) '合计差 19 才算差异'

    $step2 = Compare-Bgra -Base $zero -Shot ([byte[]]$zero.Clone()) -Width 10 -Height 10 -Step 2
    Assert-True ($step2.Total -eq 25) '隔点取样：10×10 只数 25 个点（与旧循环同一口径）' ("total={0}" -f $step2.Total)

    # 行跨度带填充（真实 LockBits 的 Stride 常常大于 width*4）：第 2 行第 4 列那个像素必须被找到，
    # 按 width*4 硬算会读错位、把差异算丢。
    $padded = New-BgraBuf -W 4 -H 2 -Stride 24 -Paint { param($x, $y) if ($x -eq 3 -and $y -eq 1) { return @(200, 0, 0, 255) } return $null }
    $cp = Compare-Bgra -Base (New-BgraBuf -W 4 -H 2 -Stride 24) -Shot $padded -Width 4 -Height 2 -Stride 24
    Assert-True ($cp.Diff -eq 1 -and $cp.RowDiff[1] -eq 1 -and $cp.ColDiff[3] -eq 1 -and $cp.Total -eq 8) `
        '带填充的行跨度按 Stride 走，不按 width*4 硬算' ("diff={0} total={1}" -f $cp.Diff, $cp.Total)

    $clipped = Compare-Bgra -Base $zero -Shot $oneDot -Width 10 -Height 10 -Left -5 -Top -5 -Right 5 -Bottom 5
    Assert-True ($clipped.Total -eq 25) '矩形越界先裁再数（-5..5 只剩 0..4）' ("total={0}" -f $clipped.Total)
    $outside = Compare-Bgra -Base $zero -Shot $oneDot -Width 10 -Height 10 -Left 20 -Top 20 -Right 30 -Bottom 30
    Assert-True ($outside.Total -eq 0 -and $outside.Ratio -eq 0 -and $outside.RowDiff.Count -eq 0) `
        '矩形全在画面外：0 个采样点、不判绿、直方图为空'

    # 与 Test-IndicatorRow 串起来：同一行 3 个差异像素才算指示点行，2 个不算
    $threeRow = New-BgraBuf -W 10 -H 10 -Paint {
        param($x, $y)
        if ($y -eq 6 -and ($x -eq 2 -or $x -eq 4 -or $x -eq 6)) { return @(255, 255, 255, 255) }
        return $null
    }
    $c3 = Compare-Bgra -Base $zero -Shot $threeRow -Width 10 -Height 10
    Assert-True (Test-IndicatorRow -RowDiff $c3.RowDiff -Height 10) '差分直方图直接喂指示点行判据：3 个像素 → 过'
    $twoRow = New-BgraBuf -W 10 -H 10 -Paint {
        param($x, $y)
        if ($y -eq 6 -and ($x -eq 2 -or $x -eq 4)) { return @(255, 255, 255, 255) }
        return $null
    }
    $c2 = Compare-Bgra -Base $zero -Shot $twoRow -Width 10 -Height 10
    Assert-True (-not (Test-IndicatorRow -RowDiff $c2.RowDiff -Height 10)) '同一行只 2 个差异像素 → 不算指示点行'

    Assert-Throws { Compare-Bgra -Base $zero -Shot ([byte[]]::new(401)) -Width 10 -Height 10 } '两张缓冲长度不一致直接抛' '长度不一致'
    Assert-Throws { Compare-Bgra -Base $zero -Shot $zero -Width 10 -Height 10 -Stride 39 } '行跨度装不下整行直接抛' '行跨度'
    Assert-Throws { Compare-Bgra -Base $zero -Shot $zero -Width 10 -Height 10 -Step 0 } '采样步长 0 直接抛' '步长'
    Assert-Throws { Compare-Bgra -Base $zero -Shot $zero -Width 0 -Height 10 } '宽度 0 直接抛' '尺寸'

    # --- 6. 三条差分阈值：边界值按「≥」算 ------------------------------------
    Assert-True ((Test-PanelBand -RowsHit 40 -Height 100) -and -not (Test-PanelBand -RowsHit 39 -Height 100)) `
        '面板横带阈值 0.40：40/100 过、39/100 不过'
    Assert-True ((Test-PanelBand -RowsHit 1 -Height 0) -eq $false) '高度 0 不判绿'

    Assert-True ((Test-IconColumns -ColsHit 30 -Width 100) -and -not (Test-IconColumns -ColsHit 29 -Width 100)) `
        '图标列阈值 0.30：30/100 过、29/100 不过'

    $rowsHit = @{ 60 = 3 }
    Assert-True (Test-IndicatorRow -RowDiff $rowsHit -Height 100) '指示点行：60% 高度有 3 个差异像素 → 过'
    $rowsThin = @{ 60 = 2 }
    Assert-True (-not (Test-IndicatorRow -RowDiff $rowsThin -Height 100)) '只 2 个像素不算一行指示点'
    $rowsTop = @{ 50 = 9 }
    Assert-True (-not (Test-IndicatorRow -RowDiff $rowsTop -Height 100)) '50% 高度的差异不算底部指示点行'
    Assert-True (Test-IndicatorRow -RowDiff @{ 95 = 3 } -Height 100) '窗口右端 95% 仍算在内'

    # --- 7. fixture 构造器自洽 -------------------------------------------------
    $f = New-Bmp32 -Width 8 -Height 4
    $fh = Read-BmpHeader -Bytes $f
    Assert-True ($f.Length -eq 54 + 8 * 4 * 4 -and $fh.Width -eq 8 -and $fh.Height -eq 4) 'New-Bmp32 的字节数与头字段自洽' ("len={0}" -f $f.Length)
    Assert-True (((Get-LogicalPixel -Bmp $f -W 8 -H 4 -X 0 -Y 0) -join ',') -eq '0,0,0,0') '默认全透明（判据自检要的就是「什么都没画」）'
    Assert-Throws { New-Bmp32 -Width 0 -Height 4 } '尺寸 0 直接抛' '尺寸'

    # --- 8. 两个消费者的字段契约 ---------------------------------------------
    # dock-probe.ps1 只读 .Summary；dock-smoke.ps1 的 Measure-IconColumns /
    # Measure-SurfaceStats 把下面这些字段原样翻给调用点（打印格式依赖它们）。
    $needAlpha = @('Width', 'Height', 'Opaque', 'Colors', 'MinX', 'MinY', 'MaxX', 'MaxY', 'Summary')
    $missAlpha = @($needAlpha | Where-Object { -not $a1.PSObject.Properties.Name.Contains($_) })
    Assert-True ($missAlpha.Count -eq 0) 'Measure-BmpAlpha 的字段契约齐全' ("缺：$($missAlpha -join ',')")

    $needCells = @('Width', 'Spans', 'Thick', 'DetailCols', 'Ratio')
    $missCells = @($needCells | Where-Object { -not $i6.PSObject.Properties.Name.Contains($_) })
    Assert-True ($missCells.Count -eq 0) 'Measure-IconCells 的字段契约齐全' ("缺：$($missCells -join ',')")

    $needSurf = @('Width', 'Height', 'Total', 'NonBlack', 'Alpha', 'LumaMean', 'LumaVar')
    $missSurf = @($needSurf | Where-Object { -not $s2.PSObject.Properties.Name.Contains($_) })
    Assert-True ($missSurf.Count -eq 0) 'Measure-BmpSurface 的字段契约齐全' ("缺：$($missSurf -join ',')")
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ('{0} passed, {1} failed, {2} total' -f $pass, $fail, ($pass + $fail))
if ($fail -gt 0) { exit 1 } else { exit 0 }
