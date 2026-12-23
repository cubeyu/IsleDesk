# pixscan.psm1 —— 32bpp BGRA 位图的纯逻辑（无桌面、无 GDI，Linux 上也能单测）
#
# 为什么单独成模块：`dock-probe.ps1`（第 5 段 ULW 位图核对）、`dock-smoke.ps1`
# （`Measure-IconColumns` / `Measure-SurfaceStats` 与 64×64 判据自检位图）三处
# 各自手写了一遍 BMP 头解析，口径一旦分叉就会「同一个位图两个脚本两个结论」。
# 这里只保留读字节、数像素、算阈值三件事；抓屏、窗口、ULW 这些仍然留在各自的脚本里。
#
# 位图口径：32bpp BGRA，行从下往上（DIB 常规）或从上往下（高度为负）都吃。
# alpha > 8 才算「画上去的像素」，与 v0.0.3 起的口径一致。

Set-StrictMode -Version Latest

function Read-PixBytes {
    param([string]$Path, [byte[]]$Bytes)
    if ($null -ne $Bytes) { return , $Bytes }
    if ([string]::IsNullOrEmpty($Path)) { throw '必须给 -Path 或 -Bytes' }
    if (-not (Test-Path -LiteralPath $Path)) { throw "位图不存在：$Path" }
    return , ([IO.File]::ReadAllBytes($Path))
}

# 解析 BMP 头。只认 32bpp；别的位深直接抛错，不许像旧代码那样按 4 字节步长硬读
# （24bpp 的位图会被读成错位的像素，得出的「不透明像素数」纯属噪声）。
function Read-BmpHeader {
    param([string]$Path, [byte[]]$Bytes)
    $b = Read-PixBytes -Path $Path -Bytes $Bytes
    if ($b.Length -lt 54) { throw "位图太短（$($b.Length) B），连 54 字节头都不够" }
    if ($b[0] -ne 0x42 -or $b[1] -ne 0x4D) { throw '不是 BMP：头两个字节不是 "BM"' }
    $dataOff = [BitConverter]::ToInt32($b, 10)
    $bpp = [BitConverter]::ToInt16($b, 28)
    $w = [BitConverter]::ToInt32($b, 18)
    $rawH = [BitConverter]::ToInt32($b, 22)
    if ($bpp -ne 32) { throw "只吃 32bpp BGRA 位图，这张是 $bpp bpp" }
    if ($w -le 0 -or $rawH -eq 0) { throw "位图尺寸非法：${w}x${rawH}" }
    if ($dataOff -lt 54) { throw "数据偏移非法：$dataOff" }
    $h = [Math]::Abs($rawH)
    $need = $dataOff + $w * $h * 4
    if ($b.Length -lt $need) { throw "位图被截断：需要 $need B，实际 $($b.Length) B" }
    return [pscustomobject]@{
        Bytes      = $b
        Width      = $w
        Height     = $h
        TopDown    = ($rawH -lt 0)
        DataOffset = $dataOff
        Bpp        = 32
        RowStride  = $w * 4
    }
}

# 第 Y 行（逻辑行，0 = 图像最上面那行）在字节数组里的起点。
function Get-PixRowOffset {
    param($Header, [int]$Y)
    if ($Header.TopDown) { return $Header.DataOffset + $Y * $Header.RowStride }
    return $Header.DataOffset + ($Header.Height - 1 - $Y) * $Header.RowStride
}

# 不透明像素数、去重颜色数、不透明区包围盒。
# 没有不透明像素时包围盒保留 99999/-1 的哨兵值（旧输出口径，勿改）。
function Measure-BmpAlpha {
    param([string]$Path, [byte[]]$Bytes)
    $h = Read-BmpHeader -Path $Path -Bytes $Bytes
    $b = $h.Bytes
    $w = $h.Width
    $opaque = 0
    $colors = [Collections.Generic.HashSet[string]]::new()
    $minX = 99999; $maxX = -1; $minY = 99999; $maxY = -1
    for ($y = 0; $y -lt $h.Height; $y++) {
        $rowOff = Get-PixRowOffset $h $y
        for ($x = 0; $x -lt $w; $x++) {
            $p = $rowOff + $x * 4
            if ($b[$p + 3] -gt 8) {
                $opaque++
                if ($x -lt $minX) { $minX = $x }
                if ($x -gt $maxX) { $maxX = $x }
                if ($y -lt $minY) { $minY = $y }
                if ($y -gt $maxY) { $maxY = $y }
                [void]$colors.Add("$($b[$p]),$($b[$p+1]),$($b[$p+2])")
            }
        }
    }
    $n = $colors.Count
    return [pscustomobject]@{
        Width   = $w
        Height  = $h.Height
        Opaque  = $opaque
        Colors  = $n
        MinX    = $minX
        MinY    = $minY
        MaxX    = $maxX
        MaxY    = $maxY
        Summary = "$w x $($h.Height) / opaque=$opaque / colors=$n / alphaBBox=($minX,$minY)-($maxX,$maxY)"
    }
}

# 面板内部取样：非黑占比 / 平均 alpha / 亮度均值与方差。
# 取样区默认 x∈[20%,80%)、y∈[25%,75%)，隔 1 像素（-Step 2 是隔一个），避开阴影外圈与圆角。
# 已知别名：隔点取样与 1 像素棋盘格同频时，整批样本落在同一种颜色上，方差会读成 0。
# 真实面板没有这种纹理（图标与玻璃层次都是几十像素级），所以不改步长，只记在这里。
function Measure-BmpSurface {
    param(
        [string]$Path,
        [byte[]]$Bytes,
        [double]$XFrom = 0.20,
        [double]$XTo = 0.80,
        [double]$YFrom = 0.25,
        [double]$YTo = 0.75,
        [int]$Step = 2,
        [int]$NonBlackGt = 8
    )
    $h = Read-BmpHeader -Path $Path -Bytes $Bytes
    $b = $h.Bytes
    $w = $h.Width
    $x0 = [int]($w * $XFrom); $x1 = [int]($w * $XTo)
    $y0 = [int]($h.Height * $YFrom); $y1 = [int]($h.Height * $YTo)
    if ($Step -lt 1) { throw "采样步长必须 ≥1，收到 $Step" }
    $total = 0; $nonBlack = 0; $alphaSum = 0
    $lumaSum = 0.0; $lumaSq = 0.0
    for ($y = $y0; $y -lt $y1; $y += $Step) {
        $rowOff = Get-PixRowOffset $h $y
        for ($x = $x0; $x -lt $x1; $x += $Step) {
            $p = $rowOff + $x * 4
            $bl = $b[$p]; $g = $b[$p + 1]; $r = $b[$p + 2]; $a = $b[$p + 3]
            $total++
            if ([Math]::Max($r, [Math]::Max($g, $bl)) -gt $NonBlackGt) { $nonBlack++ }
            $alphaSum += $a
            $l = 0.2126 * $r + 0.7152 * $g + 0.0722 * $bl
            $lumaSum += $l; $lumaSq += $l * $l
        }
    }
    if ($total -eq 0) {
        return [pscustomobject]@{ Width = $w; Height = $h.Height; Total = 0; NonBlack = 0.0; Alpha = 0.0; LumaMean = 0.0; LumaVar = 0.0 }
    }
    $mean = $lumaSum / $total
    $var = [Math]::Max(0.0, ($lumaSq / $total) - ($mean * $mean))
    return [pscustomobject]@{
        Width    = $w
        Height   = $h.Height
        Total    = $total
        NonBlack = $nonBlack / $total
        Alpha    = $alphaSum / $total / 255.0
        LumaMean = $mean
        LumaVar  = $var
    }
}

# 图标格 vs 间隙的硬边能量比（几何判据，见 dock-smoke.ps1 里那两段判据演进）。
# 面板出厂几何：W = 2*pad + 6*icon + 5*gap = 330 像素单位（icon 40 / gap 10 / pad 20）。
function Measure-IconCells {
    param(
        [string]$Path,
        [byte[]]$Bytes,
        [int]$Count = 6,
        [double]$UnitWidth = 330.0,
        [double]$IconUnit = 40.0,
        [double]$GapUnit = 10.0,
        [double]$PadUnit = 20.0,
        [double]$MinRatio = 1.6,
        [double]$YFrom = 0.30,
        [double]$YTo = 0.70
    )
    $h = Read-BmpHeader -Path $Path -Bytes $Bytes
    $b = $h.Bytes
    $w = $h.Width
    $zero = [pscustomobject]@{ Width = $w; Spans = 0; Thick = 0; DetailCols = 0; Ratio = 0.0 }

    $y0 = [Math]::Max(1, [int]($h.Height * $YFrom))
    $y1 = [Math]::Min($h.Height - 1, [int]($h.Height * $YTo))
    if ($y1 -le $y0) { $y0 = 1; $y1 = $h.Height - 1 }

    $s = $w / $UnitWidth
    $icon = [int][Math]::Round($IconUnit * $s)
    $gap = [int][Math]::Round($GapUnit * $s)
    $pad = [int][Math]::Round($PadUnit * $s)
    if ($icon -lt 8) { $icon = [int][Math]::Max(8, ($w - 2) / 7) }

    $energy = New-Object double[] $w
    for ($y = $y0 + 1; $y -le $y1; $y++) {
        $rowOff = Get-PixRowOffset $h $y
        $prevOff = Get-PixRowOffset $h ($y - 1)
        for ($x = 0; $x -lt $w; $x++) {
            $o = $rowOff + $x * 4
            $p = $prevOff + $x * 4
            $yc = (([int]$b[$o + 2] * 77) + ([int]$b[$o + 1] * 151) + ([int]$b[$o] * 28)) -shr 8
            $yp = (([int]$b[$p + 2] * 77) + ([int]$b[$p + 1] * 151) + ([int]$b[$p] * 28)) -shr 8
            $energy[$x] += [Math]::Abs($yc - $yp)
        }
    }

    $cellEnergy = @(); $gapEnergy = @()
    for ($i = 0; $i -lt $Count; $i++) {
        $left = $pad + $i * ($icon + $gap)
        if ($left -ge $w - 1) { break }
        $right = [Math]::Min($w - 1, $left + $icon - 1)
        $sum = 0.0; $n = 0
        for ($x = $left; $x -le $right; $x++) { $sum += $energy[$x]; $n++ }
        $cellEnergy += $(if ($n -gt 0) { $sum / $n } else { 0.0 })
        if ($i -lt $Count - 1) {
            $gLeft = $left + $icon
            $gRight = [Math]::Min($w - 1, $gLeft + $gap - 1)
            $gs = 0.0; $gn = 0
            for ($x = $gLeft; $x -le $gRight; $x++) { $gs += $energy[$x]; $gn++ }
            if ($gn -gt 0) { $gapEnergy += ($gs / $gn) }
        }
    }
    if ($cellEnergy.Count -eq 0) { return $zero }

    $gapBase = if ($gapEnergy.Count -gt 0) { ($gapEnergy | Measure-Object -Average).Average } else { 0.0 }
    $spans = 0; $thick = 0
    foreach ($e in $cellEnergy) {
        if ($gapBase -le 0.0) { if ($e -gt 0) { $spans++ } }
        elseif ($e -ge $gapBase * $MinRatio) { $spans++ }
        $thick += [int]$e
    }
    $ratio = 0.0
    if ($gapBase -gt 0) { $ratio = [Math]::Round((($cellEnergy | Measure-Object -Average).Average) / $gapBase, 2) }
    return [pscustomobject]@{ Width = $w; Spans = $spans; Thick = $thick; DetailCols = $cellEnergy.Count; Ratio = $ratio }
}

# 造一张 32bpp BGRA 位图（判据自检与单测的 fixture 用）。
function New-Bmp32 {
    param([int]$Width, [int]$Height, [int[]]$Rgb = @(0, 0, 0), [int]$Alpha = 0)
    if ($Width -le 0 -or $Height -le 0) { throw "尺寸非法：${Width}x${Height}" }
    $bytes = [byte[]]::new(54 + $Width * $Height * 4)
    $bytes[0] = 0x42; $bytes[1] = 0x4D
    [BitConverter]::GetBytes([int]$bytes.Length).CopyTo($bytes, 2)
    [BitConverter]::GetBytes([int]54).CopyTo($bytes, 10)
    [BitConverter]::GetBytes([int]40).CopyTo($bytes, 14)
    [BitConverter]::GetBytes([int]$Width).CopyTo($bytes, 18)
    [BitConverter]::GetBytes([int]$Height).CopyTo($bytes, 22)
    [BitConverter]::GetBytes([int16]1).CopyTo($bytes, 26)
    [BitConverter]::GetBytes([int16]32).CopyTo($bytes, 28)
    [BitConverter]::GetBytes([int]($Width * $Height * 4)).CopyTo($bytes, 34)
    for ($i = 0; $i -lt $Width * $Height; $i++) {
        $o = 54 + $i * 4
        $bytes[$o] = [byte]$Rgb[2]; $bytes[$o + 1] = [byte]$Rgb[1]; $bytes[$o + 2] = [byte]$Rgb[0]
        $bytes[$o + 3] = [byte]$Alpha
    }
    return , $bytes
}

# 面板横带：差异命中行数占比 ≥ Min（默认 0.40）判定面板真的画了一条横带。
function Test-PanelBand {
    param([int]$RowsHit, [int]$Height, [double]$Min = 0.40)
    if ($Height -le 0) { return $false }
    return (($RowsHit / $Height) -ge $Min)
}

# 图标列：差异命中列数占比 ≥ Min（默认 0.30）。
function Test-IconColumns {
    param([int]$ColsHit, [int]$Width, [double]$Min = 0.30)
    if ($Width -le 0) { return $false }
    return (($ColsHit / $Width) -ge $Min)
}

# 指示点行：窗口 55%~95% 高度之间，应有某一行差异像素 ≥ MinCount（默认 3）。
function Test-IndicatorRow {
    param($RowDiff, [int]$Height, [double]$From = 0.55, [double]$To = 0.95, [double]$BandStep = 0.05, [int]$MinCount = 3)
    if ($Height -le 0 -or $null -eq $RowDiff) { return $false }
    for ($band = $From; $band -le $To + 1e-9; $band += $BandStep) {
        $ry = [int]($Height * $band)
        if ($RowDiff.ContainsKey($ry) -and [int]$RowDiff[$ry] -ge $MinCount) { return $true }
    }
    return $false
}

Export-ModuleMember -Function Read-BmpHeader, Measure-BmpAlpha, Measure-BmpSurface, Measure-IconCells, New-Bmp32, Test-PanelBand, Test-IconColumns, Test-IndicatorRow
