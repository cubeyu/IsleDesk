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

# --- 差分：两张整屏快照在某个矩形里差多少 -----------------------------------
#
# 为什么不再用 `Bitmap.GetPixel()` 逐个比：`dock-probe.ps1` 第 1 段那条判据是
# 「启动 ≤2 s 内 dock rect 里出现像素」，而旧写法在同一段里对每像素调两次 GetPixel
# 再取 .R/.G/.B——尺子本身比被量的东西慢，量出来的 2 s 里有一大截是探针自己。
# 这里改成一次性 `LockBits` 取字节缓冲，比较落在编译好的 C# 里（纯托管、无 GDI，
# 所以 Linux 上拿两个字节数组就能测）。
#
# 口径与旧代码逐字节对齐：Sum 模式看 |ΔB|+|ΔG|+|ΔR| > Threshold（严格大于，默认 18），
# Channel 模式看三通道里任意一个 |Δ| > Threshold（`probe-hover.ps1` 的老口径就是逐通道 >6，
# 两种模式不能混用：一个 R 通道差 18 的像素在和式下刚好多出阈值、在逐通道下远超）。
# 不看 alpha（屏幕截图没有 alpha 通道），矩形按显示器像素算，行列直方图记「该行/列有几个差异像素」。
#
# 类型名带 2：第一百零八批给 Scan 加了比较模式，签名一变，长会话里已经 Add-Type 过的旧
# `PixDiff` 就装不下新调用。守门判据换成新名字，旧类型留着也不碍事，不会拿到少一个参数的版本。
if (-not ('PixDiff2' -as [type])) {
    Add-Type -TypeDefinition @'
using System;

public sealed class PixDiff2Result {
    public int Diff;
    public int Total;
    public int[] Rows;
    public int[] Cols;
}

public sealed class PixLumaResult {
    public double Sum;
    public int Count;
}

public static class PixDiff2 {
    public const int ModeSum = 0;
    public const int ModeChannel = 1;

    // 矩形按左闭右开裁到 [0,width] × [0,height]；空矩形返回空结果，不抛。
    public static PixDiff2Result Scan(byte[] a, byte[] b, int width, int height, int stride,
                                      int left, int top, int right, int bottom, int step, int threshold, int mode) {
        var res = new PixDiff2Result();
        if (left < 0) left = 0;
        if (top < 0) top = 0;
        if (right > width) right = width;
        if (bottom > height) bottom = height;
        if (right <= left || bottom <= top) {
            res.Rows = new int[0];
            res.Cols = new int[0];
            return res;
        }
        int rw = right - left;
        int rh = bottom - top;
        res.Rows = new int[rh];
        res.Cols = new int[rw];
        int total = 0;
        int diff = 0;
        for (int y = top; y < bottom; y += step) {
            int ro = y * stride;
            int ri = y - top;
            for (int x = left; x < right; x += step) {
                int o = ro + x * 4;
                int db = Math.Abs(a[o] - b[o]);
                int dg = Math.Abs(a[o + 1] - b[o + 1]);
                int dr = Math.Abs(a[o + 2] - b[o + 2]);
                total++;
                bool hit = (mode == ModeChannel)
                    ? (db > threshold || dg > threshold || dr > threshold)
                    : (db + dg + dr > threshold);
                if (hit) {
                    diff++;
                    res.Rows[ri]++;
                    res.Cols[x - left]++;
                }
            }
        }
        res.Diff = diff;
        res.Total = total;
        return res;
    }

    // 亮度：BT.709 权重 0.2126 R + 0.7152 G + 0.0722 B，按 step 隔点累加。
    // 与 `probe-hover.ps1` 老 Luma() 同一公式、同一采样栅格（从 0 起、两轴都隔 step）。
    public static PixLumaResult Luma(byte[] a, int width, int height, int stride, int step) {
        var res = new PixLumaResult();
        double sum = 0.0;
        int n = 0;
        for (int y = 0; y < height; y += step) {
            int ro = y * stride;
            for (int x = 0; x < width; x += step) {
                int o = ro + x * 4;
                sum += 0.2126 * a[o + 2] + 0.7152 * a[o + 1] + 0.0722 * a[o];
                n++;
            }
        }
        res.Sum = sum;
        res.Count = n;
        return res;
    }
}
'@
}

# 表面统计另起一个类型名：`PixDiff2` 一旦在长会话里装过，`Add-Type` 的守卫就会跳过重编译，
# 往已有类上加方法等于没有（第一百零八批踩过，改方法是换名而不是加方法）。
if (-not ('PixSurface' -as [type])) {
    Add-Type -TypeDefinition @'
using System;

public sealed class PixSurfaceResult {
    public double LumaSum;
    public double LumaSq;
    public int AlphaSum;
    public int NonBlack;
    public int NonBlackLuma;
    public int Count;
}

public static class PixSurface {
    // 一趟扫完整张缓冲：亮度一阶/二阶矩、alpha 和、两种「非黑」计数。
    // 两种非黑口径并存，是因为两个老调用方本来就不同：Measure-BmpSurface 数
    // 「最大通道 > 阈值」，glass-ab.ps1 的 Measure-Image 数「亮度 > 阈值」。
    // 同一趟扫描各给一个数，谁也别被悄悄改了口径。
    public static PixSurfaceResult Scan(byte[] a, int width, int height, int stride, int step, int nonBlackGt) {
        var res = new PixSurfaceResult();
        double sum = 0.0, sq = 0.0;
        int alpha = 0, nb = 0, nbl = 0, n = 0;
        for (int y = 0; y < height; y += step) {
            int ro = y * stride;
            for (int x = 0; x < width; x += step) {
                int o = ro + x * 4;
                int b = a[o], g = a[o + 1], r = a[o + 2];
                double l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                sum += l;
                sq += l * l;
                alpha += a[o + 3];
                int mx = r > g ? (r > b ? r : b) : (g > b ? g : b);
                if (mx > nonBlackGt) nb++;
                if (l > nonBlackGt) nbl++;
                n++;
            }
        }
        res.LumaSum = sum;
        res.LumaSq = sq;
        res.AlphaSum = alpha;
        res.NonBlack = nb;
        res.NonBlackLuma = nbl;
        res.Count = n;
        return res;
    }
}
'@
}

# 颜色去重也另起类型名（同一条规矩：给装过的类型加方法等于没加）。
if (-not ('PixColors' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;

public sealed class PixColorResult {
    public int Colors;
    public int Samples;
}

public static class PixColors {
    // 隔点采样后数「有多少种不同的 32 位 BGRA」。哨兵用 `dock-smoke.ps1` 判
    // 「这张 64×64 抓屏是不是一整块纯色」（CI 的 Session 0 桌面就是纯色）。
    // 打包进 uint 时把 alpha 也带上，与老的 `GetPixel().ToArgb()` 完全同口径。
    public static PixColorResult Count(byte[] a, int width, int height, int stride, int step) {
        var res = new PixColorResult();
        var seen = new HashSet<uint>();
        int n = 0;
        for (int y = 0; y < height; y += step) {
            int ro = y * stride;
            for (int x = 0; x < width; x += step) {
                int o = ro + x * 4;
                uint argb = ((uint)a[o + 3] << 24) | ((uint)a[o + 2] << 16) | ((uint)a[o + 1] << 8) | a[o];
                seen.Add(argb);
                n++;
            }
        }
        res.Colors = seen.Count;
        res.Samples = n;
        return res;
    }
}
'@
}

# 比较两张同尺寸 BGRA 缓冲在矩形里的差异。返回 Diff/Total/Ratio 与行列直方图
# （RowDiff/ColDiff 是「相对矩形左上角的下标 → 差异像素数」的哈希表，只留非零，
# 形状与 Test-IndicatorRow 吃的那个一致）。
# -Mode 默认 Sum（通道和式，与 `dock-probe.ps1` 一直在用的口径一致）；
# Channel 是逐通道比较，给 `probe-hover.ps1` 那条悬停判据用。
function Compare-Bgra {
    param(
        [byte[]]$Base,
        [byte[]]$Shot,
        [int]$Width,
        [int]$Height,
        [int]$Stride = 0,
        [int]$Left = 0,
        [int]$Top = 0,
        [int]$Right = -1,
        [int]$Bottom = -1,
        [int]$Step = 1,
        [int]$Threshold = 18,
        [ValidateSet('Sum', 'Channel')]
        [string]$Mode = 'Sum'
    )
    if ($null -eq $Base -or $null -eq $Shot) { throw '必须给两张 BGRA 缓冲' }
    if ($Width -le 0 -or $Height -le 0) { throw "尺寸非法：${Width}x${Height}" }
    if ($Stride -le 0) { $Stride = $Width * 4 }
    if ($Stride -lt $Width * 4) { throw "行跨度 $Stride 装不下 $Width 像素（至少 $($Width * 4) B）" }
    $need = $Stride * ($Height - 1) + $Width * 4
    if ($Base.Length -lt $need -or $Shot.Length -lt $need) {
        throw "缓冲区太短：需要 $need B，实际 $($Base.Length)/$($Shot.Length) B"
    }
    if ($Base.Length -ne $Shot.Length) { throw "两张缓冲长度不一致：$($Base.Length) vs $($Shot.Length)" }
    if ($Step -lt 1) { throw "采样步长必须 ≥1，收到 $Step" }
    if ($Threshold -lt 0) { throw "差异阈值必须 ≥0，收到 $Threshold" }
    $r = if ($Right -lt 0) { $Width } else { $Right }
    $bt = if ($Bottom -lt 0) { $Height } else { $Bottom }

    # 注意别写成 $mode：PowerShell 变量名不分大小写，会和 -Mode 参数撞成同一个变量，
    # 赋值 0 立刻被 ValidateSet 拦下来。
    $modeCode = if ($Mode -eq 'Channel') { [PixDiff2]::ModeChannel } else { [PixDiff2]::ModeSum }
    $res = [PixDiff2]::Scan($Base, $Shot, $Width, $Height, $Stride, $Left, $Top, $r, $bt, $Step, $Threshold, $modeCode)
    $rowDiff = @{}
    for ($i = 0; $i -lt $res.Rows.Length; $i++) {
        if ($res.Rows[$i] -gt 0) { $rowDiff[$i] = $res.Rows[$i] }
    }
    $colDiff = @{}
    for ($i = 0; $i -lt $res.Cols.Length; $i++) {
        if ($res.Cols[$i] -gt 0) { $colDiff[$i] = $res.Cols[$i] }
    }
    $ratio = 0.0
    if ($res.Total -gt 0) { $ratio = $res.Diff / $res.Total }
    return [pscustomobject]@{
        Diff    = $res.Diff
        Total   = $res.Total
        Ratio   = $ratio
        RowDiff = $rowDiff
        ColDiff = $colDiff
    }
}

# 一张 BGRA 缓冲的平均亮度：BT.709 权重（0.2126 R + 0.7152 G + 0.0722 B）。
# 与 `probe-hover.ps1` 老 `Luma()` 完全同口径：从 0 起、两轴都隔 Step（默认 2），Mean 取 2 位小数
# （老代码打印的就是这个值）。Step 必须在 PS 侧先校验，否则 C# 里的 `y += step` 会原地打转。
function Measure-BgraLuma {
    param(
        [byte[]]$Bytes,
        [int]$Width,
        [int]$Height,
        [int]$Stride = 0,
        [int]$Step = 2
    )
    if ($null -eq $Bytes) { throw '必须给 BGRA 缓冲' }
    if ($Width -le 0 -or $Height -le 0) { throw "尺寸非法：${Width}x${Height}" }
    if ($Stride -le 0) { $Stride = $Width * 4 }
    if ($Stride -lt $Width * 4) { throw "行跨度 $Stride 装不下 $Width 像素（至少 $($Width * 4) B）" }
    $need = $Stride * ($Height - 1) + $Width * 4
    if ($Bytes.Length -lt $need) { throw "缓冲区太短：需要 $need B，实际 $($Bytes.Length) B" }
    if ($Step -lt 1) { throw "采样步长必须 ≥1，收到 $Step" }

    $res = [PixDiff2]::Luma($Bytes, $Width, $Height, $Stride, $Step)
    $mean = 0.0
    if ($res.Count -gt 0) { $mean = [Math]::Round($res.Sum / $res.Count, 2) }
    return [pscustomobject]@{
        Width   = $Width
        Height  = $Height
        Stride  = $Stride
        Step    = $Step
        Samples = $res.Count
        Sum     = $res.Sum
        Mean    = $mean
    }
}

# 一整张 BGRA 缓冲的表面统计：亮度均值/方差、alpha 均值、两种非黑占比。
# 与 `Measure-BmpSurface`（吃 BMP 文件头）同一组字段语义，但这里吃的是抓屏直出的内存缓冲，
# 跳过存 PNG / 再打开 / 逐像素取点那一路。Step 从 0 起、两轴都隔，与老 Measure-Image 的
# 「每 4 像素取 1」完全同栅格。
# NonBlack 走「最大通道 > NonBlackGt」（Measure-BmpSurface 口径）；
# NonBlackLuma 走「BT.709 亮度 > NonBlackGt」（glass-ab.ps1 老 Measure-Image 口径）。
function Measure-BgraSurface {
    param(
        [byte[]]$Bytes,
        [int]$Width,
        [int]$Height,
        [int]$Stride = 0,
        [int]$Step = 2,
        [int]$NonBlackGt = 8
    )
    if ($null -eq $Bytes) { throw '必须给 BGRA 缓冲' }
    if ($Width -le 0 -or $Height -le 0) { throw "尺寸非法：${Width}x${Height}" }
    if ($Stride -le 0) { $Stride = $Width * 4 }
    if ($Stride -lt $Width * 4) { throw "行跨度 $Stride 装不下 $Width 像素（至少 $($Width * 4) B）" }
    $need = $Stride * ($Height - 1) + $Width * 4
    if ($Bytes.Length -lt $need) { throw "缓冲区太短：需要 $need B，实际 $($Bytes.Length) B" }
    if ($Step -lt 1) { throw "采样步长必须 ≥1，收到 $Step" }
    if ($NonBlackGt -lt 0) { throw "非黑阈值必须 ≥0，收到 $NonBlackGt" }

    $res = [PixSurface]::Scan($Bytes, $Width, $Height, $Stride, $Step, $NonBlackGt)
    if ($res.Count -eq 0) {
        return [pscustomobject]@{
            Width = $Width; Height = $Height; Stride = $Stride; Step = $Step; Total = 0
            NonBlack = 0.0; NonBlackLuma = 0.0; Alpha = 0.0; LumaMean = 0.0; LumaVar = 0.0
        }
    }
    $mean = $res.LumaSum / $res.Count
    $var = [Math]::Max(0.0, ($res.LumaSq / $res.Count) - ($mean * $mean))
    return [pscustomobject]@{
        Width       = $Width
        Height      = $Height
        Stride      = $Stride
        Step        = $Step
        Total       = $res.Count
        NonBlack    = $res.NonBlack / $res.Count
        NonBlackLuma = $res.NonBlackLuma / $res.Count
        Alpha       = $res.AlphaSum / $res.Count / 255.0
        LumaMean    = $mean
        LumaVar     = $var
    }
}

# 隔点采样后数「这张缓冲里有几种不同的颜色」。给 `dock-smoke.ps1` 的
# 「当前会话是不是纯色桌面」用：老写法对新 `Bitmap` 每点一次 `GetPixel()` 再 `ToArgb()`，
# 16×16 = 256 次托管调用；这里先把抓屏拷成缓冲（`screenbuf.psm1`），一趟 C# 数完。
# 口径与老写法一致：alpha 参与比较、采样从 0 起两轴隔 Step（老写法 Step 4）。
function Measure-BgraColors {
    param(
        [byte[]]$Bytes,
        [int]$Width,
        [int]$Height,
        [int]$Stride = 0,
        [int]$Step = 4
    )
    if ($null -eq $Bytes) { throw '必须给 BGRA 缓冲' }
    if ($Width -le 0 -or $Height -le 0) { throw "尺寸非法：${Width}x${Height}" }
    if ($Stride -le 0) { $Stride = $Width * 4 }
    if ($Stride -lt $Width * 4) { throw "行跨度 $Stride 装不下 $Width 像素（至少 $($Width * 4) B）" }
    $need = $Stride * ($Height - 1) + $Width * 4
    if ($Bytes.Length -lt $need) { throw "缓冲区太短：需要 $need B，实际 $($Bytes.Length) B" }
    if ($Step -lt 1) { throw "采样步长必须 ≥1，收到 $Step" }

    $res = [PixColors]::Count($Bytes, $Width, $Height, $Stride, $Step)
    return [pscustomobject]@{
        Width   = $Width
        Height  = $Height
        Stride  = $Stride
        Step    = $Step
        Samples = $res.Samples
        Colors  = $res.Colors
    }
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

Export-ModuleMember -Function Read-BmpHeader, Measure-BmpAlpha, Measure-BmpSurface, Measure-IconCells, New-Bmp32, Compare-Bgra, Measure-BgraLuma, Measure-BgraSurface, Measure-BgraColors, Test-PanelBand, Test-IconColumns, Test-IndicatorRow
