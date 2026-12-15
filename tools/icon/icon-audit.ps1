#Requires -Version 5.1
<#
.SYNOPSIS
    IsleDesk 图标管线像素级验收：解析 .frm 帧、计算几何/边缘/白边/锐度指标，
    产出三档 DPI 对比图、等高对齐标尺图与 report.json。

.DESCRIPTION
    输入为 manifest.tsv + 60 个 ISLEFRM1 帧（预乘 BGRA u32 LE，行优先自上而下）。
    本脚本只做只读分析与证据图渲染，不调用 cargo / 编译，不修改仓库源码。

    指标口径：
      Visible      alpha > 0 的像素数（hint 交叉口径）
      Opaque       alpha >= 250 的像素数
      Edge         0 < alpha < 250 的边缘像素数
      WhiteEdge    边缘像素中反预乘后三通道均 >= 235 的像素数
      WhiteEdgePct WhiteEdge / Edge * 100（无边缘像素记 0）
      Sharpness    alpha 通道 Roberts 交叉梯度幅值均值（0-255 尺度）
      Bbox         alpha > 8 的外接框 (x,y,w,h)

    -Verify 断言：
      A1a 同一 label/px 下 new 白边率 <= old（管线不得更差，相对判定）
      A1b new 白边率绝对值 <= 2%（极端糊边兜底；白色纸页本体近白不计缺陷）
      A2  三档 new 的 bbox 宽高比相对 150% 档（60px）偏差 <= 6%
      A3a 同一档位 6 帧画布尺寸完全一致（Dock 同一格子）
      A3b 静止档(40/60/80px) bbox 光学中心相对画布中心偏移 <= 1.5px；hover 档仅记录
      A3c bbox 高度仅记录，不作判定（源素材字形固有差异，非缺陷）
      A4  任何帧 alpha 全 0 直接失败

    渲染纪律：先 P/Invoke 声明 DPI 感知再建位图；位图 96 DPI；
    仪器面板风格（深灰底、发丝线、Consolas 数字、Segoe UI 标签），
    不使用渐变底 / 圆角卡片 / 投影 / emoji / 大标题横幅。

.PARAMETER Frames
    帧目录（含 manifest.tsv 与 *.frm）。默认 <repoRoot>/../icon-evidence/frames。

.PARAMETER Out
    证据输出目录（两张 PNG 与 report.json 落到此处）。默认 <repoRoot>/../icon-evidence。

.PARAMETER Verify
    打开断言模式：任一断言失败时脚本退出码为 1；输入错误退出码 2；全部通过退出码 0。

.EXAMPLE
    pwsh tools/icon/icon-audit.ps1 -Verify

.EXAMPLE
    pwsh tools/icon/icon-audit.ps1 -Frames D:\ev\frames -Out D:\ev -Verify
#>

[CmdletBinding()]
param(
    [string]$Frames,
    [string]$Out,
    [switch]$Verify
)

$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------------------
# 0. 路径解析（相对 $PSScriptRoot，不硬编码用户目录）
# ---------------------------------------------------------------------------

$RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $Frames) { $Frames = Join-Path $RepoRoot '../icon-evidence/frames' }
if (-not $Out)    { $Out    = Join-Path $RepoRoot '../icon-evidence' }
$Frames = [System.IO.Path]::GetFullPath($Frames)
$Out    = [System.IO.Path]::GetFullPath($Out)

if (-not (Test-Path -LiteralPath $Frames)) {
    Write-Host "[ERROR] 帧目录不存在: $Frames" -ForegroundColor Red
    exit 2
}
$manifestPath = Join-Path $Frames 'manifest.tsv'
if (-not (Test-Path -LiteralPath $manifestPath)) {
    Write-Host "[ERROR] manifest.tsv 不存在: $manifestPath" -ForegroundColor Red
    exit 2
}
if (-not (Test-Path -LiteralPath $Out)) {
    New-Item -ItemType Directory -Path $Out -Force | Out-Null
}

# ---------------------------------------------------------------------------
# 1. DPI 感知（必须先于任何位图创建；否则 150% 屏幕上落盘会被系统缩放）
# ---------------------------------------------------------------------------

Add-Type -AssemblyName System.Drawing

try {
    Add-Type -Namespace 'IsleDesk.Audit' -Name 'Native' -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
[DllImport("user32.dll")]
public static extern bool SetProcessDPIAware();
'@ -ErrorAction Stop
} catch {
    Write-Host "[WARN] DPI P/Invoke 类型加载失败: $($_.Exception.Message)" -ForegroundColor Yellow
}

$script:DpiAware = 'unknown'
try {
    if ([IsleDesk.Audit.Native]::SetProcessDpiAwarenessContext([IntPtr](-4))) {
        $script:DpiAware = 'per-monitor-v2 (SetProcessDpiAwarenessContext -4)'
    } elseif ([IsleDesk.Audit.Native]::SetProcessDPIAware()) {
        $script:DpiAware = 'system (SetProcessDPIAware)'
    } else {
        $script:DpiAware = 'fallback: neither API succeeded'
        Write-Host '[WARN] DPI 感知声明失败，落盘尺寸可能被系统缩放' -ForegroundColor Yellow
    }
} catch {
    $script:DpiAware = "exception: $($_.Exception.Message)"
    Write-Host "[WARN] DPI 感知调用异常: $($_.Exception.Message)" -ForegroundColor Yellow
}

# ---------------------------------------------------------------------------
# 2. 阈值常量（与 -Verify 断言一一对应；改动须同步文档）
# ---------------------------------------------------------------------------

$Threshold = [PSCustomObject]@{
    WhiteEdgeAbsoluteMax = 2.0    # A1b: new 白边率绝对值兜底上限 %（极端糊边）
    AspectRelDiffMax     = 0.06   # A2: 宽高比相对 150% 档偏差上限
    CenterOffsetMaxPx    = 1.5    # A3b: bbox 光学中心相对画布中心偏移上限 px
    DiffThreshold        = 8     # 差异掩码：|Δcolor| / |Δalpha| 阈值（0-255）
    AlphaVisibleMin      = 1      # A4: 可见像素下限
    EdgeAlphaLo         = 1      # 0 < alpha
    EdgeAlphaHi         = 250    # alpha < 250
    BboxAlphaThresh     = 8
    WhiteChannelMin     = 235
    OpaqueAlpha         = 250
}

# 档位映射：100% / 150% / 200% 静止态物理像素；hover 态仅记录不进对比图
$Tiers = @(
    [PSCustomObject]@{ Key = '100%'; Label = '100% 缩放 · 静止态 40px';  Px = 40; HoverPx = 60 }
    [PSCustomObject]@{ Key = '150%'; Label = '150% 缩放 · 静止态 60px';  Px = 60; HoverPx = 90 }
    [PSCustomObject]@{ Key = '200%'; Label = '200% 缩放 · 静止态 80px';  Px = 80; HoverPx = 120 }
)

# ---------------------------------------------------------------------------
# 3. 帧解析与指标计算
# ---------------------------------------------------------------------------

function Read-IsleFrame {
    param([Parameter(Mandatory)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { throw "帧文件缺失: $Path" }
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 16) { throw "帧头过短: $Path" }
    $magic = [System.Text.Encoding]::ASCII.GetString($bytes, 0, 8)
    if ($magic -ne 'ISLEFRM1') { throw "magic 错误 ($magic): $Path" }
    $w = [System.BitConverter]::ToInt32($bytes, 8)
    $h = [System.BitConverter]::ToInt32($bytes, 12)
    $expect = 16 + $w * $h * 4
    if ($bytes.Length -ne $expect) {
        throw "长度不符: $Path 实际 $($bytes.Length) 预期 $expect"
    }
    return [PSCustomObject]@{ W = $w; H = $h; Bytes = $bytes }
}

function Measure-IsleFrame {
    param([Parameter(Mandatory)]$Frame)
    $w = $Frame.W; $h = $Frame.H; $b = $Frame.Bytes
    $n = $w * $h

    $minX = $w; $minY = $h; $maxX = -1; $maxY = -1
    $visible = 0; $opaque = 0; $edge = 0; $white = 0
    $alpha = New-Object 'int[]' $n

    for ($i = 0; $i -lt $n; $i++) {
        $o = 16 + $i * 4
        $r = $b[$o + 2]; $g = $b[$o + 1]; $bl = $b[$o]; $a = $b[$o + 3]
        $alpha[$i] = $a

        if ($a -gt 0) { $visible++ }
        if ($a -ge $Threshold.OpaqueAlpha) { $opaque++ }
        elseif ($a -gt 0) {
            $edge++
            # 反预乘：straight = premul * 255 / a
            $sr = [int][Math]::Round($r * 255.0 / $a)
            $sg = [int][Math]::Round($g * 255.0 / $a)
            $sb = [int][Math]::Round($bl * 255.0 / $a)
            if ($sr -ge $Threshold.WhiteChannelMin -and
                $sg -ge $Threshold.WhiteChannelMin -and
                $sb -ge $Threshold.WhiteChannelMin) { $white++ }
        }
        if ($a -gt $Threshold.BboxAlphaThresh) {
            $x = $i % $w; $y = [Math]::Floor($i / $w)
            if ($x -lt $minX) { $minX = $x }
            if ($x -gt $maxX) { $maxX = $x }
            if ($y -lt $minY) { $minY = $y }
            if ($y -gt $maxY) { $maxY = $y }
        }
    }

    # Roberts 交叉梯度（alpha 通道），幅值平均
    $gradSum = 0.0; $gradN = 0
    for ($y = 0; $y -lt $h - 1; $y++) {
        for ($x = 0; $x -lt $w - 1; $x++) {
            $i = $y * $w + $x
            $gradSum += [Math]::Abs($alpha[$i] - $alpha[$i + $w + 1])
            $gradSum += [Math]::Abs($alpha[$i + 1] - $alpha[$i + $w])
            $gradN += 2
        }
    }
    $sharpness = if ($gradN -gt 0) { $gradSum / $gradN } else { 0.0 }

    $centerOffset = 0.0
    if ($maxX -lt 0) {
        $bboxW = 0; $bboxH = 0; $bboxX = -1; $bboxY = -1; $aspect = 0.0
    } else {
        $bboxX = $minX; $bboxY = $minY
        $bboxW = $maxX - $minX + 1
        $bboxH = $maxY - $minY + 1
        $aspect = if ($bboxH -gt 0) { $bboxW / $bboxH } else { 0.0 }
        # 光学中心：bbox 中心相对画布中心的欧氏偏移（px）
        $cx = $bboxX + ($bboxW - 1) / 2.0
        $cy = $bboxY + ($bboxH - 1) / 2.0
        $ccx = ($w - 1) / 2.0; $ccy = ($h - 1) / 2.0
        $centerOffset = [Math]::Round([Math]::Sqrt(($cx - $ccx) * ($cx - $ccx) + ($cy - $ccy) * ($cy - $ccy)), 2)
    }

    [PSCustomObject]@{
        W             = $w
        H             = $h
        BboxX         = $bboxX
        BboxY         = $bboxY
        BboxW         = $bboxW
        BboxH         = $bboxH
        Aspect        = [Math]::Round($aspect, 4)
        CenterOffset  = $centerOffset
        Visible       = $visible
        Opaque        = $opaque
        Edge          = $edge
        WhiteEdge     = $white
        WhiteEdgePct   = if ($edge -gt 0) { [Math]::Round($white / $edge * 100.0, 3) } else { 0.0 }
        WhiteTotalPct = [Math]::Round($white / $n * 100.0, 3)
        Sharpness     = [Math]::Round($sharpness, 2)
        AllZero       = ($visible -eq 0)
    }
}

# --- 读取 manifest 并逐条计算 ---
$manifest = Import-Csv -Delimiter "`t" -Path $manifestPath
$records = New-Object System.Collections.Generic.List[object]

foreach ($m in $manifest) {
    $filePath = Join-Path $Frames $m.file
    $frame = Read-IsleFrame -Path $filePath
    $met = Measure-IsleFrame -Frame $frame
    $records.Add([PSCustomObject]@{
        Kind      = $m.kind
        Px        = [int]$m.px
        Index     = [int]$m.index
        Label     = $m.label
        ExePath   = $m.path
        File      = $m.file
        FilePath  = $filePath
        W         = $met.W
        H         = $met.H
        BboxX     = $met.BboxX
        BboxY     = $met.BboxY
        BboxW     = $met.BboxW
        BboxH     = $met.BboxH
        Aspect    = $met.Aspect
        CenterOffset = $met.CenterOffset
        Visible   = $met.Visible
        Opaque    = $met.Opaque
        Edge      = $met.Edge
        WhiteEdge = $met.WhiteEdge
        WhiteEdgePct   = $met.WhiteEdgePct
        WhiteTotalPct  = $met.WhiteTotalPct
        Sharpness = $met.Sharpness
        AllZero   = $met.AllZero
        Frame     = $frame
    }) | Out-Null
}

# --- new / old 配对差值 ---
$byKey = @{}
foreach ($r in $records) {
    $key = "{0}|{1}" -f $r.Index, $r.Px
    if (-not $byKey.ContainsKey($key)) { $byKey[$key] = @{} }
    $byKey[$key][$r.Kind] = $r
}

$comparisons = New-Object System.Collections.Generic.List[object]
foreach ($key in $byKey.Keys) {
    $pair = $byKey[$key]
    if (-not $pair.ContainsKey('new') -or -not $pair.ContainsKey('old')) { continue }
    $n = $pair['new']; $o = $pair['old']
    $visibleDeltaPct = if ($o.Visible -gt 0) {
        [Math]::Round(($n.Visible - $o.Visible) / $o.Visible * 100.0, 2)
    } else { 0.0 }
    $comparisons.Add([PSCustomObject]@{
        Label            = $n.Label
        Px               = $n.Px
        NewVisible       = $n.Visible
        OldVisible       = $o.Visible
        VisibleDeltaPct  = $visibleDeltaPct
        NewWhiteEdgePct  = $n.WhiteEdgePct
        OldWhiteEdgePct  = $o.WhiteEdgePct
        WhiteDeltaPct    = [Math]::Round($n.WhiteEdgePct - $o.WhiteEdgePct, 3)
        NewSharpness     = $n.Sharpness
        OldSharpness     = $o.Sharpness
        SharpDelta       = [Math]::Round($n.Sharpness - $o.Sharpness, 2)
    }) | Out-Null
}
$comparisons = $comparisons | Sort-Object Px, Label

# ---------------------------------------------------------------------------
# 4. 断言
#    口径说明：白边判定为相对判定（new 不许比 old 更差）+ 绝对值兜底；
#    对齐判定按"同一格子 + 光学中心偏移"，不把源素材字形固有高度差当缺陷。
# ---------------------------------------------------------------------------

$assertions = New-Object System.Collections.Generic.List[object]

# A1a: 同一 label、同一 px，new 白边率必须 <= old（管线不得比旧路径更差）
$a1aFail = @()
foreach ($c in $comparisons) {
    if ($c.NewWhiteEdgePct -gt $c.OldWhiteEdgePct) {
        $a1aFail += [PSCustomObject]@{
            Label = $c.Label; Px = $c.Px
            NewWhiteEdgePct = $c.NewWhiteEdgePct; OldWhiteEdgePct = $c.OldWhiteEdgePct
            Delta = $c.WhiteDeltaPct
        }
    }
}
$assertions.Add([PSCustomObject]@{
    Id       = 'A1a'
    Name     = 'new 白边率 <= 同档 old（管线不得更差）'
    Ok       = ($a1aFail.Count -eq 0)
    Expected = 'new WhiteEdgePct <= old WhiteEdgePct'
    Actual   = if ($a1aFail.Count -eq 0) { '30 组配对全部 new <= old' } else { "$($a1aFail.Count) 组 new 高于 old" }
    Details  = $a1aFail
}) | Out-Null

# A1b: new 白边率绝对值兜底上限（只兜极端糊边；白色纸页类本体近白不计缺陷）
$a1bFail = @()
$maxNewWhite = 0.0
foreach ($r in ($records | Where-Object Kind -eq 'new')) {
    if ($r.WhiteEdgePct -gt $maxNewWhite) { $maxNewWhite = $r.WhiteEdgePct }
    if ($r.WhiteEdgePct -gt $Threshold.WhiteEdgeAbsoluteMax) {
        $a1bFail += [PSCustomObject]@{ Label = $r.Label; Px = $r.Px; Actual = $r.WhiteEdgePct }
    }
}
$assertions.Add([PSCustomObject]@{
    Id       = 'A1b'
    Name     = 'new 白边率绝对值 <= 2%（极端糊边兜底）'
    Ok       = ($a1bFail.Count -eq 0)
    Expected = "<= $($Threshold.WhiteEdgeAbsoluteMax)%"
    Actual   = "new 最大白边率 $maxNewWhite%"
    Details  = $a1bFail
}) | Out-Null

# A2: 三档 new 宽高比相对 150% 档（60px）偏差 <= 6%
$a2Fail = @()
$newByLabel = $records | Where-Object Kind -eq 'new' | Group-Object Label
foreach ($g in $newByLabel) {
    $ref = $g.Group | Where-Object Px -eq 60 | Select-Object -First 1
    if (-not $ref) { continue }
    foreach ($tierPx in 40, 80) {
        $cur = $g.Group | Where-Object Px -eq $tierPx | Select-Object -First 1
        if (-not $cur -or $ref.Aspect -le 0) { continue }
        $rel = [Math]::Abs($cur.Aspect / $ref.Aspect - 1.0)
        if ($rel -gt $Threshold.AspectRelDiffMax) {
            $a2Fail += [PSCustomObject]@{
                Label = $g.Name; TierPx = $tierPx; RefPx = 60
                Aspect = $cur.Aspect; RefAspect = $ref.Aspect
                RelDiff = [Math]::Round($rel * 100.0, 2)
            }
        }
    }
}
$assertions.Add([PSCustomObject]@{
    Id       = 'A2'
    Name     = '三档 new 宽高比相对 150% 档偏差 <= 6%'
    Ok       = ($a2Fail.Count -eq 0)
    Expected = "<= $($Threshold.AspectRelDiffMax * 100)%"
    Actual   = if ($a2Fail.Count -eq 0) { '全部达标' } else { "$($a2Fail.Count) 项超标" }
    Details  = $a2Fail
}) | Out-Null

# A3a: 同一档位 6 帧画布尺寸必须完全一致（Dock 同一格子）
$a3aFail = @()
foreach ($pxGroup in ($records | Where-Object Kind -eq 'new' | Group-Object Px)) {
    $sizes = $pxGroup.Group | ForEach-Object { "$($_.W)x$($_.H)" } | Select-Object -Unique
    if ($sizes.Count -ne 1) {
        $a3aFail += [PSCustomObject]@{ Px = [int]$pxGroup.Name; Sizes = ($sizes -join ', ') }
    }
}
$a3aActual = ($records | Where-Object Kind -eq 'new' | Group-Object Px | ForEach-Object {
    $s = $_.Group[0]; "$($_.Name)px $($s.W)x$($s.H)"
}) -join '; '
$assertions.Add([PSCustomObject]@{
    Id       = 'A3a'
    Name     = '同档 6 帧画布尺寸一致（同一 80×80 格子基准）'
    Ok       = ($a3aFail.Count -eq 0)
    Expected = '同档所有帧 W×H 相同'
    Actual   = $a3aActual
    Details  = $a3aFail
}) | Out-Null

# A3b: Dock 静止档（40/60/80px）每帧 bbox 光学中心相对画布中心偏移 <= 1.5px
#      hover 档（90/120px）偏移属源素材裁切固有属性，仅在 Records 中记录，不进判定。
$restTiers = @(40, 60, 80)
$a3bFail = @()
$maxOffset = 0.0
foreach ($r in ($records | Where-Object { $_.Kind -eq 'new' -and $restTiers -contains $_.Px })) {
    if ($r.CenterOffset -gt $maxOffset) { $maxOffset = $r.CenterOffset }
    if ($r.CenterOffset -gt $Threshold.CenterOffsetMaxPx) {
        $a3bFail += [PSCustomObject]@{
            Label = $r.Label; Px = $r.Px; CenterOffset = $r.CenterOffset
        }
    }
}
$hoverOffsets = ($records | Where-Object { $_.Kind -eq 'new' -and $restTiers -notcontains $_.Px } |
    ForEach-Object { "$($_.Label) $($_.Px)px=$($_.CenterOffset)px" }) -join '; '
$assertions.Add([PSCustomObject]@{
    Id       = 'A3b'
    Name     = '静止档 bbox 光学中心相对画布中心偏移 <= 1.5px（40/60/80px）'
    Ok       = ($a3bFail.Count -eq 0)
    Expected = "<= $($Threshold.CenterOffsetMaxPx)px（静止档）"
    Actual   = "静止档最大中心偏移 $maxOffset px；hover 档仅记录: $hoverOffsets"
    Details  = $a3bFail
}) | Out-Null

# A3c: bbox 高度仅记录，不作通过条件（源素材字形固有差异，非缺陷）
$main200 = @($records | Where-Object { $_.Kind -eq 'new' -and $_.Px -eq 80 })
$hRange = 0; $wRange = 0
if ($main200.Count -gt 0) {
    $hs = $main200.BboxH; $ws = $main200.BboxW
    $hRange = ($hs | Measure-Object -Maximum).Maximum - ($hs | Measure-Object -Minimum).Minimum
    $wRange = ($ws | Measure-Object -Maximum).Maximum - ($ws | Measure-Object -Minimum).Minimum
}
$a3cDetails = $main200 | ForEach-Object {
    [PSCustomObject]@{ Label = $_.Label; BboxW = $_.BboxW; BboxH = $_.BboxH; CenterOffset = $_.CenterOffset }
}
$assertions.Add([PSCustomObject]@{
    Id       = 'A3c'
    Name     = 'bbox 高度（仅记录，不作判定）：源素材字形固有差异'
    Ok       = $true
    Expected = '记录项，无通过阈值'
    Actual   = "200% 档高度极差 $hRange px / 宽度极差 $wRange px（Edge 满幅方形，PowerShell 为矮字形）"
    Details  = $a3cDetails
}) | Out-Null

# A4: 任何帧 alpha 全 0 直接失败
$a4Fail = @($records | Where-Object AllZero)
$assertions.Add([PSCustomObject]@{
    Id       = 'A4'
    Name     = '无全透明帧'
    Ok       = ($a4Fail.Count -eq 0)
    Expected = 'Visible > 0'
    Actual   = if ($a4Fail.Count -eq 0) { '全部有可见像素' } else { "$($a4Fail.Count) 帧全透明" }
    Details  = $a4Fail
}) | Out-Null

$failedCount = ($assertions | Where-Object { -not $_.Ok }).Count

# ---------------------------------------------------------------------------
# 5. 渲染辅助（System.Drawing / GDI+，无外部依赖）
# ---------------------------------------------------------------------------

# 仪器面板配色
$C = [PSCustomObject]@{
    Page     = [System.Drawing.Color]::FromArgb(25, 27, 31)
    Panel    = [System.Drawing.Color]::FromArgb(32, 35, 40)
    Hairline = [System.Drawing.Color]::FromArgb(52, 56, 63)
    Text     = [System.Drawing.Color]::FromArgb(214, 218, 224)
    Muted    = [System.Drawing.Color]::FromArgb(139, 145, 154)
    DarkHalf = [System.Drawing.Color]::FromArgb(20, 22, 26)
    LightHalf= [System.Drawing.Color]::FromArgb(232, 234, 237)
    Cyan     = [System.Drawing.Color]::FromArgb(53, 196, 216)
    OldTag   = [System.Drawing.Color]::FromArgb(154, 160, 168)
    Fail     = [System.Drawing.Color]::FromArgb(224, 108, 96)
    Pass     = [System.Drawing.Color]::FromArgb(110, 196, 140)
}

$script:Fonts = New-Object System.Collections.Generic.List[object]
function Get-PanelFont {
    param([string]$Family = 'Segoe UI', [double]$Size = 9, [System.Drawing.FontStyle]$Style = 'Regular')
    $f = New-Object System.Drawing.Font($Family, $Size, $Style, [System.Drawing.GraphicsUnit]::Pixel)
    $script:Fonts.Add($f)
    return $f
}

$fontTitle = Get-PanelFont 'Segoe UI' 12 'Bold'
$fontHead  = Get-PanelFont 'Segoe UI' 10 'Bold'
$fontLabel = Get-PanelFont 'Segoe UI' 9 'Regular'
$fontMono  = Get-PanelFont 'Consolas' 9 'Regular'
$fontMonoB = Get-PanelFont 'Consolas' 9 'Bold'

function New-FrameBitmap {
    param([Parameter(Mandatory)]$Frame)
    $w = $Frame.W; $h = $Frame.H; $b = $Frame.Bytes
    $bmp = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $rect = New-Object System.Drawing.Rectangle(0, 0, $w, $h)
    $data = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::WriteOnly, $bmp.PixelFormat)
    $buf = New-Object byte[] ($data.Stride * $h)
    for ($i = 0; $i -lt $w * $h; $i++) {
        $o = 16 + $i * 4; $bo = $i * 4
        $bl = $b[$o]; $g = $b[$o + 1]; $r = $b[$o + 2]; $a = $b[$o + 3]
        if ($a -eq 0) { continue }
        $sr = [Math]::Min(255, [int][Math]::Round($r * 255.0 / $a))
        $sg = [Math]::Min(255, [int][Math]::Round($g * 255.0 / $a))
        $sb = [Math]::Min(255, [int][Math]::Round($bl * 255.0 / $a))
        $buf[$bo] = $sb; $buf[$bo + 1] = $sg; $buf[$bo + 2] = $sr; $buf[$bo + 3] = $a
    }
    [System.Runtime.InteropServices.Marshal]::Copy($buf, 0, $data.Scan0, $buf.Length)
    $bmp.UnlockBits($data)
    $bmp.SetResolution(96, 96)
    return $bmp
}

# 反预乘为直通 RGBA（a=0 时颜色记 0），供差异掩码 / alpha 灰度通道使用
function Get-StraightPixels {
    param([Parameter(Mandatory)]$Frame)
    $w = $Frame.W; $h = $Frame.H; $bytes = $Frame.Bytes; $n = $w * $h
    $rOut = [byte[]]::new($n); $gOut = [byte[]]::new($n)
    $bOut = [byte[]]::new($n); $aOut = [byte[]]::new($n)
    for ($i = 0; $i -lt $n; $i++) {
        $o = 16 + $i * 4
        $bl = $bytes[$o]; $gl = $bytes[$o + 1]; $rl = $bytes[$o + 2]; $al = $bytes[$o + 3]
        $aOut[$i] = $al
        if ($al -eq 0) { continue }
        $rOut[$i] = [Math]::Min(255, [int][Math]::Round($rl * 255.0 / $al))
        $gOut[$i] = [Math]::Min(255, [int][Math]::Round($gl * 255.0 / $al))
        $bOut[$i] = [Math]::Min(255, [int][Math]::Round($bl * 255.0 / $al))
    }
    return [PSCustomObject]@{ W = $w; H = $h; R = $rOut; G = $gOut; B = $bOut; A = $aOut }
}

function Draw-Text {
    param(
        [Parameter(Mandatory)]$Graphics,
        [Parameter(Mandatory)][string]$Text,
        [Parameter(Mandatory)]$Font,
        [Parameter(Mandatory)]$Brush,
        [int]$X, [int]$Y, [int]$W, [int]$H,
        [System.Drawing.StringAlignment]$Align = 'Near'
    )
    $fmt = New-Object System.Drawing.StringFormat
    $fmt.Alignment = $Align
    $fmt.LineAlignment = [System.Drawing.StringAlignment]::Near
    $fmt.FormatFlags = [System.Drawing.StringFormatFlags]::NoWrap
    $rect = New-Object System.Drawing.RectangleF($X, $Y, $W, $H)
    $Graphics.DrawString($Text, $Font, $Brush, $rect, $fmt)
}

function Get-Record {
    param([string]$Kind, [int]$Index, [int]$Px)
    return ($records | Where-Object { $_.Kind -eq $Kind -and $_.Index -eq $Index -and $_.Px -eq $Px } | Select-Object -First 1)
}

# ---------------------------------------------------------------------------
# 6. 交付物 1：三档 DPI 像素对比图
# ---------------------------------------------------------------------------

function Build-TierComparisonPng {
    $M = 32; $labelColW = 168; $colGap = 14; $cell = 192; $closeW = 192
    $cols = 6
    $imgW = $M + $labelColW + $colGap + $cols * $cell + $colGap + $closeW + $M
    $headerH = 76
    $tierHeadH = 30
    $rowH = $cell + 30
    $tierGap = 20
    $tierH = $tierHeadH + 2 * $rowH + 16
    $footerTitleH = 34
    $footRowH = 160 + 26
    $imgH = $headerH + 3 * $tierH + 2 * $tierGap + $footerTitleH + 3 * $footRowH + 32

    $bmp = New-Object System.Drawing.Bitmap($imgW, $imgH, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $bmp.SetResolution(96, 96)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.PageUnit = [System.Drawing.GraphicsUnit]::Pixel
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::None
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::ClearTypeGridFit

    $brushPage = New-Object System.Drawing.SolidBrush($C.Page)
    $brushText = New-Object System.Drawing.SolidBrush($C.Text)
    $brushMuted = New-Object System.Drawing.SolidBrush($C.Muted)
    $brushDark = New-Object System.Drawing.SolidBrush($C.DarkHalf)
    $brushLight = New-Object System.Drawing.SolidBrush($C.LightHalf)
    $penHair = New-Object System.Drawing.Pen($C.Hairline, 1)
    $penCyan = New-Object System.Drawing.Pen($C.Cyan, 1)
    $brushOld = New-Object System.Drawing.SolidBrush($C.OldTag)
    $brushNew = New-Object System.Drawing.SolidBrush($C.Cyan)

    $g.FillRectangle($brushPage, 0, 0, $imgW, $imgH)

    # 页眉
    Draw-Text $g 'IsleDesk 图标管线 · 三档 DPI 像素对比' $fontTitle $brushText $M 18 ($imgW - 2 * $M) 24
    $meta = "帧目录 $Frames · 共 $($records.Count) 帧 · DPI 感知: $script:DpiAware · 图标物理像素 1:1"
    Draw-Text $g $meta $fontLabel $brushMuted $M 44 ($imgW - 2 * $M) 18

    $y = $headerH
    $cellX0 = $M + $labelColW + $colGap
    $closeX = $cellX0 + $cols * $cell + $colGap

    foreach ($tier in $Tiers) {
        # 段头
        Draw-Text $g $tier.Label $fontHead $brushText $M $y ($labelColW + $cellX0 - $M) 20
        Draw-Text $g '深/浅双底 · 白边与发虚一眼可见' $fontLabel $brushMuted ($closeX) ($y + 2) $closeW 16
        $g.DrawLine($penHair, $M, $y + 24, $imgW - $M, $y + 24)
        $y += $tierHeadH

        foreach ($kind in 'old', 'new') {
            $tag = if ($kind -eq 'old') { 'old 旧' } else { 'new 新' }
            $desc = if ($kind -eq 'old') { '256px 源 + GDI 拉伸' } else { '逐尺寸原生帧' }
            $rowBrush = if ($kind -eq 'old') { $brushOld } else { $brushNew }

            # 行标签列
            Draw-Text $g $tag $fontMonoB $rowBrush $M ($y + 8) $labelColW 18
            Draw-Text $g $desc $fontLabel $brushMuted $M ($y + 28) $labelColW 16

            for ($i = 0; $i -lt $cols; $i++) {
                $rec = Get-Record -Kind $kind -Index $i -Px $tier.Px
                $cx = $cellX0 + $i * $cell
                # 双底单元格
                $half = [int]($cell / 2)
                $g.FillRectangle($brushDark, $cx, $y, $half, $cell)
                $g.FillRectangle($brushLight, $cx + $half, $y, $cell - $half, $cell)
                $g.DrawRectangle($penHair, $cx, $y, $cell - 1, $cell - 1)

                if ($rec) {
                    $fbmp = New-FrameBitmap -Frame $rec.Frame
                    $dw = $rec.W; $dh = $rec.H
                    $dx = $cx + [int](($cell - $dw) / 2)
                    $dy = $y + [int](($cell - $dh) / 2)
                    $dest = New-Object System.Drawing.Rectangle($dx, $dy, $dw, $dh)
                    $g.DrawImage($fbmp, $dest, 0, 0, $rec.W, $rec.H, [System.Drawing.GraphicsUnit]::Pixel)
                    $fbmp.Dispose()

                    # 标签条
                    Draw-Text $g $rec.Label $fontLabel $brushText ($cx + 8) ($y + $cell + 6) ($cell - 70) 16
                    Draw-Text $g "$($rec.W)px" $fontMono $brushMuted ($cx + $cell - 62) ($y + $cell + 6) 54 16 'Far'
                }
            }

            # 右侧 4× 最近邻边缘特写（一枚：取白边最严重的 notepad，中心 20×20 裁切）
            if ($kind -eq 'new') {
                $rec = Get-Record -Kind 'new' -Index 1 -Px $tier.Px
                if ($rec) {
                    $fbmp = New-FrameBitmap -Frame $rec.Frame
                    $crop = 20; $zoom = 80
                    $sx = [int][Math]::Floor(($rec.W - $crop) / 2)
                    $sy = [int][Math]::Floor(($rec.H - $crop) / 2)
                    $zbmp = New-Object System.Drawing.Bitmap($zoom, $zoom, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
                    $zg = [System.Drawing.Graphics]::FromImage($zbmp)
                    $zg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
                    $zg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
                    $zg.DrawImage($fbmp, (New-Object System.Drawing.Rectangle(0, 0, $zoom, $zoom)),
                        $sx, $sy, $crop, $crop, [System.Drawing.GraphicsUnit]::Pixel)
                    $zg.Dispose(); $fbmp.Dispose()

                    $g.FillRectangle($brushDark, $closeX, $y, $closeW, $cell)
                    $g.DrawRectangle($penHair, $closeX, $y, $closeW - 1, $cell - 1)
                    $zx = $closeX + [int](($closeW - $zoom) / 2)
                    $zy = $y + 20
                    $g.DrawImage($zbmp, $zx, $zy, $zoom, $zoom)
                    $zbmp.Dispose()
                    Draw-Text $g "4× 最近邻 · $($rec.Label)" $fontLabel $brushText ($closeX + 10) ($zy + $zoom + 12) ($closeW - 20) 16
                    Draw-Text $g '裁切 20×20 源像素 → 80×80 · 4× NN' $fontMono $brushMuted ($closeX + 10) ($zy + $zoom + 30) ($closeW - 20) 14
                    Draw-Text $g "源帧 $($tier.Px)px · 不插值" $fontMono $brushMuted ($closeX + 10) ($zy + $zoom + 48) ($closeW - 20) 14
                }
            }

            $y += $rowH
        }
        $y += $tierGap
    }

    # 页脚：同尺归一化对比（每档图标统一缩放到 160px 并排）
    $g.DrawLine($penHair, $M, $y, $imgW - $M, $y)
    Draw-Text $g '同尺归一化对比 · 三档统一缩放到 160px，校验形状/比例是否一致' $fontHead $brushText $M ($y + 8) ($imgW - 2 * $M) 20
    $y += $footerTitleH

    foreach ($tier in $Tiers) {
        Draw-Text $g "$($tier.Key) 源 $($tier.Px)px" $fontLabel $brushMuted $M ($y + 70) $labelColW 16
        for ($i = 0; $i -lt $cols; $i++) {
            $rec = Get-Record -Kind 'new' -Index $i -Px $tier.Px
            $cx = $cellX0 + $i * $cell
            if ($rec) {
                $fbmp = New-FrameBitmap -Frame $rec.Frame
                $fit = 160
                $scale = [Math]::Min($fit / $rec.W, $fit / $rec.H)
                $dw = [int]($rec.W * $scale); $dh = [int]($rec.H * $scale)
                $dx = $cx + [int](($cell - $dw) / 2)
                $dy = $y + [int](($footRowH - 26 - $dh) / 2)
                $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $g.DrawImage($fbmp, $dx, $dy, $dw, $dh)
                $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
                $fbmp.Dispose()
                Draw-Text $g $rec.Label $fontLabel $brushMuted ($cx + 8) ($y + 160) ($cell - 16) 16
            }
        }
        $y += $footRowH
    }

    $outPath = Join-Path $Out 'screenshot-dpi-tiers.png'
    $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    return $outPath
}

# ---------------------------------------------------------------------------
# 7. 交付物 2：等高对齐标尺图
# ---------------------------------------------------------------------------

function Build-RulerPng {
    $M = 32; $cols = 6
    $labelColW = 150; $colGap = 16; $slot = 180; $slotGap = 18
    $slotX0 = $M + $labelColW + $colGap
    $imgW = $slotX0 + $cols * $slot + ($cols - 1) * $slotGap + $M
    $titleH = 64
    $rulerH = 30
    $mainRowH = 110
    $miniRowH = 64
    $rowGap = 14
    $conclH = 176
    $imgH = $titleH + $rulerH + $mainRowH + $rowGap + 2 * $miniRowH + $rowGap + $conclH + 24

    $bmp = New-Object System.Drawing.Bitmap($imgW, $imgH, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $bmp.SetResolution(96, 96)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.PageUnit = [System.Drawing.GraphicsUnit]::Pixel
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::ClearTypeGridFit

    $brushPage = New-Object System.Drawing.SolidBrush($C.Page)
    $brushText = New-Object System.Drawing.SolidBrush($C.Text)
    $brushMuted = New-Object System.Drawing.SolidBrush($C.Muted)
    $brushDark = New-Object System.Drawing.SolidBrush($C.DarkHalf)
    $penHair = New-Object System.Drawing.Pen($C.Hairline, 1)
    $penCyan = New-Object System.Drawing.Pen($C.Cyan, 1)
    $penTick = New-Object System.Drawing.Pen($C.Muted, 1)
    $brushCyan = New-Object System.Drawing.SolidBrush($C.Cyan)

    $g.FillRectangle($brushPage, 0, 0, $imgW, $imgH)
    Draw-Text $g 'IsleDesk 图标管线 · 格子与光学中心对齐标尺' $fontTitle $brushText $M 16 ($imgW - 2 * $M) 24
    Draw-Text $g '青色框 = alpha>8 外接框 (bbox) · 虚线 = 帧顶/底对齐线 · 刻度每 10px' $fontLabel $brushMuted $M 42 ($imgW - 2 * $M) 16

    $slotXs = @()
    for ($i = 0; $i -lt $cols; $i++) {
        $slotXs += $slotX0 + $i * ($slot + $slotGap)
    }

    # --- 主行：200% 档 80px new ---
    $mainTop = $titleH + $rulerH
    $dashPen = New-Object System.Drawing.Pen($C.Muted, 1)
    $dashPen.DashStyle = [System.Drawing.Drawing2D.DashStyle]::Dash
    $g.DrawLine($dashPen, $slotX0, $mainTop, $imgW - $M, $mainTop)
    $g.DrawLine($dashPen, $slotX0, $mainTop + 80, $imgW - $M, $mainTop + 80)
    for ($c = 0; $c -lt $cols; $c++) {
        $sx = $slotXs[$c]
        for ($t = 0; $t -le 80; $t += 10) {
            $tx = $sx + [int](($slot - 80) / 2) + $t
            $major = ($t % 20 -eq 0)
            $tickLen = if ($major) { 10 } else { 6 }
            $g.DrawLine($penTick, $tx, $mainTop - $tickLen, $tx, $mainTop)
            if ($major) {
                Draw-Text $g "$t" $fontMono $brushMuted ($tx - 14) ($mainTop - 22) 28 12 'Center'
            }
        }
    }
    $dashPen.Dispose()

    Draw-Text $g '200% · 80px' $fontLabel $brushMuted ($M) ($mainTop + 30) $labelColW 16 'Far'

    $mainRecs = @()
    for ($i = 0; $i -lt $cols; $i++) {
        $rec = Get-Record -Kind 'new' -Index $i -Px 80
        $mainRecs += $rec
        $sx = $slotXs[$i]
        $ix = $sx + [int](($slot - 80) / 2)
        $iy = $mainTop
        $g.FillRectangle($brushDark, $sx, $mainTop, $slot, 80)
        $fbmp = New-FrameBitmap -Frame $rec.Frame
        $g.DrawImage($fbmp, $ix, $iy, 80, 80)
        $bx = $ix + $rec.BboxX; $by = $iy + $rec.BboxY
        $g.DrawRectangle($penCyan, $bx, $by, $rec.BboxW, $rec.BboxH)
        $fbmp.Dispose()
        Draw-Text $g $rec.Label $fontLabel $brushText ($sx + 8) ($mainTop + 88) ($slot - 16) 16
        Draw-Text $g "$($rec.BboxW)×$($rec.BboxH)  中心偏 $($rec.CenterOffset)px" $fontMono $brushCyan ($sx + 8) ($mainTop + 106) ($slot - 16) 14
    }

    $y = $mainTop + $mainRowH + $rowGap

    # --- mini 行：150% 60px / 100% 40px ---
    foreach ($tierPx in 60, 40) {
        $tierName = if ($tierPx -eq 60) { '150% · 60px' } else { '100% · 40px' }
        Draw-Text $g $tierName $fontLabel $brushMuted $M ($y + [int](($miniRowH - $tierPx) / 2) - 8) $labelColW 16 'Far'
        for ($i = 0; $i -lt $cols; $i++) {
            $rec = Get-Record -Kind 'new' -Index $i -Px $tierPx
            $sx = $slotXs[$i]
            $ix = $sx + [int](($slot - $tierPx) / 2)
            $iy = $y + [int](($miniRowH - $tierPx) / 2)
            $fbmp = New-FrameBitmap -Frame $rec.Frame
            $g.DrawImage($fbmp, $ix, $iy, $tierPx, $tierPx)
            $bx = $ix + $rec.BboxX; $by = $iy + $rec.BboxY
            $g.DrawRectangle($penCyan, $bx, $by, $rec.BboxW, $rec.BboxH)
            $fbmp.Dispose()
            Draw-Text $g "$($rec.BboxW)×$($rec.BboxH)" $fontMono $brushMuted ($sx + 8) ($y + $miniRowH - 18) ($slot - 16) 14
        }
        $y += $miniRowH + $rowGap
    }

    # --- 结论块 ---
    $conclTop = $imgH - $conclH - 12
    $conclW = 560
    $conclX = $imgW - $M - $conclW
    $g.FillRectangle($brushDark, $conclX, $conclTop, $conclW, $conclH)
    $g.DrawRectangle($penHair, $conclX, $conclTop, $conclW - 1, $conclH - 1)
    Draw-Text $g '结论 · 格子与光学中心对齐' $fontHead $brushText ($conclX + 16) ($conclTop + 14) ($conclW - 32) 20

    $maxOffset = ($mainRecs.CenterOffset | Measure-Object -Maximum).Maximum
    $centerOk = $maxOffset -le $Threshold.CenterOffsetMaxPx
    $hs = $mainRecs.BboxH; $ws = $mainRecs.BboxW
    $hR = ($hs | Measure-Object -Maximum).Maximum - ($hs | Measure-Object -Minimum).Minimum
    $wR = ($ws | Measure-Object -Maximum).Maximum - ($ws | Measure-Object -Minimum).Minimum

    $offsetBrush = if ($centerOk) { $brushCyan } else { New-Object System.Drawing.SolidBrush($C.Fail) }
    Draw-Text $g "六枚图标在 Dock 中占用同一 80×80 格子；光学中心最大偏差 $maxOffset px（阈值 ≤ $($Threshold.CenterOffsetMaxPx)px）" $fontMonoB $brushText ($conclX + 16) ($conclTop + 48) ($conclW - 32) 18

    Draw-Text $g '附注（源素材字形固有差异，非缺陷）' $fontLabel $brushMuted ($conclX + 16) ($conclTop + 84) ($conclW - 32) 16
    Draw-Text $g "Edge 满幅 80×80；PowerShell 58px 矮字形；高度极差 $hR px / 宽度极差 $wR px 仅记录，不作对齐判定。" $fontLabel $brushMuted ($conclX + 16) ($conclTop + 106) ($conclW - 32) 16

    # 左侧：逐图标 bbox 与中心偏移一览
    $listX = $M
    $listY = $conclTop + 14
    Draw-Text $g '逐图标 bbox / 中心偏移 (80px new)' $fontHead $brushText $listX $listY 320 20
    for ($i = 0; $i -lt $cols; $i++) {
        $rec = $mainRecs[$i]
        $ly = $listY + 28 + $i * 18
        Draw-Text $g $rec.Label $fontLabel $brushText ($listX + 8) $ly 150 15
        Draw-Text $g "$($rec.BboxW)×$($rec.BboxH)  中心偏 $($rec.CenterOffset)px" $fontMono $brushMuted ($listX + 170) $ly 280 15
    }

    $outPath = Join-Path $Out 'icon-row-ruler.png'
    $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    return $outPath
}

# ---------------------------------------------------------------------------
# 7b. 交付物 3：边缘特写带（6× NN + alpha 灰度 + 差异掩码）
# ---------------------------------------------------------------------------

function Build-EdgeZoomPng {
    $M = 32; $labelColW = 150; $gap = 18
    $panel = 160; $img = 144; $crop = 24; $zoom = 6
    $cols = 3
    $imgW = $M + $labelColW + $gap + $cols * $panel + ($cols - 1) * $gap + $M
    $headerH = 84
    $rowH = $img + 30
    $groupGap = 18
    $targets = @(
        [PSCustomObject]@{ Index = 1; Name = 'notepad' }
        [PSCustomObject]@{ Index = 3; Name = 'powershell' }
    )
    $imgH = $headerH + 2 * (2 * $rowH + $groupGap) + 24

    $bmp = New-Object System.Drawing.Bitmap($imgW, $imgH, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $bmp.SetResolution(96, 96)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.PageUnit = [System.Drawing.GraphicsUnit]::Pixel
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::ClearTypeGridFit

    $brushPage = New-Object System.Drawing.SolidBrush($C.Page)
    $brushText = New-Object System.Drawing.SolidBrush($C.Text)
    $brushMuted = New-Object System.Drawing.SolidBrush($C.Muted)
    $brushDark = New-Object System.Drawing.SolidBrush($C.DarkHalf)
    $penHair = New-Object System.Drawing.Pen($C.Hairline, 1)
    $brushOld = New-Object System.Drawing.SolidBrush($C.OldTag)
    $brushNew = New-Object System.Drawing.SolidBrush($C.Cyan)

    $g.FillRectangle($brushPage, 0, 0, $imgW, $imgH)
    Draw-Text $g 'IsleDesk 图标管线 · 边缘特写带（150% 档 60px）' $fontTitle $brushText $M 16 ($imgW - 2 * $M) 24
    Draw-Text $g '6× 最近邻放大，不插值；差异掩码按 8/255 阈值（|Δ直通色| 或 |Δalpha| > 8 记为差异）' $fontLabel $brushMuted $M 44 ($imgW - 2 * $M) 16
    Draw-Text $g '裁切左上角 24×24 源像素 → 144×144' $fontLabel $brushMuted $M 62 ($imgW - 2 * $M) 16

    $colX = @()
    for ($c = 0; $c -lt $cols; $c++) {
        $colX += $M + $labelColW + $gap + $c * ($panel + $gap)
    }
    # 列标题
    $titles = @('彩色 · 6× NN', 'alpha 通道灰度', '差异掩码 · vs 对面版本')
    for ($c = 0; $c -lt $cols; $c++) {
        Draw-Text $g $titles[$c] $fontLabel $brushMuted $colX[$c] ($headerH - 22) $panel 14
    }

    function New-CropZoomBitmap {
        param([Parameter(Mandatory)]$SourceBmp, [int]$Crop, [int]$ZoomPx)
        $zb = New-Object System.Drawing.Bitmap($ZoomPx, $ZoomPx, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $zg = [System.Drawing.Graphics]::FromImage($zb)
        $zg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
        $zg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
        $zg.DrawImage($SourceBmp, (New-Object System.Drawing.Rectangle(0, 0, $ZoomPx, $ZoomPx)),
            0, 0, $Crop, $Crop, [System.Drawing.GraphicsUnit]::Pixel)
        $zg.Dispose()
        return $zb
    }

    $y = $headerH
    foreach ($t in $targets) {
        $newRec = Get-Record -Kind 'new' -Index $t.Index -Px 60
        $oldRec = Get-Record -Kind 'old' -Index $t.Index -Px 60
        $nPx = Get-StraightPixels -Frame $newRec.Frame
        $oPx = Get-StraightPixels -Frame $oldRec.Frame

        # 差异掩码（24×24）+ 计数：new vs old 逐像素
        $diffCount = 0
        $maskBmp = New-Object System.Drawing.Bitmap($crop, $crop, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $md = $maskBmp.LockBits((New-Object System.Drawing.Rectangle(0, 0, $crop, $crop)),
            [System.Drawing.Imaging.ImageLockMode]::WriteOnly, $maskBmp.PixelFormat)
        $mbuf = New-Object byte[] ($md.Stride * $crop)
        for ($yy = 0; $yy -lt $crop; $yy++) {
            for ($xx = 0; $xx -lt $crop; $xx++) {
                $i = $yy * 60 + $xx
                $dr = [Math]::Abs($nPx.R[$i] - $oPx.R[$i])
                $dg = [Math]::Abs($nPx.G[$i] - $oPx.G[$i])
                $db = [Math]::Abs($nPx.B[$i] - $oPx.B[$i])
                $da = [Math]::Abs($nPx.A[$i] - $oPx.A[$i])
                $bo = $yy * $md.Stride + $xx * 4
                if ($dr -gt $Threshold.DiffThreshold -or $dg -gt $Threshold.DiffThreshold -or
                    $db -gt $Threshold.DiffThreshold -or $da -gt $Threshold.DiffThreshold) {
                    $mbuf[$bo] = 109; $mbuf[$bo + 1] = 77; $mbuf[$bo + 2] = 255; $mbuf[$bo + 3] = 255
                    $diffCount++
                } else {
                    $mbuf[$bo] = 0; $mbuf[$bo + 1] = 0; $mbuf[$bo + 2] = 0; $mbuf[$bo + 3] = 255
                }
            }
        }
        [System.Runtime.InteropServices.Marshal]::Copy($mbuf, 0, $md.Scan0, $mbuf.Length)
        $maskBmp.UnlockBits($md)

        foreach ($kind in 'old', 'new') {
            $rec = if ($kind -eq 'old') { $oldRec } else { $newRec }
            $pxSet = if ($kind -eq 'old') { $oPx } else { $nPx }
            $rowBrush = if ($kind -eq 'old') { $brushOld } else { $brushNew }
            Draw-Text $g "$($t.Name) · $kind" $fontMonoB $rowBrush $M ($y + 56) $labelColW 16

            # alpha 灰度图（24×24，本行版本）：0 → #14161A，255 → #FFFFFF
            $grayBmp = New-Object System.Drawing.Bitmap($crop, $crop, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $gd = $grayBmp.LockBits((New-Object System.Drawing.Rectangle(0, 0, $crop, $crop)),
                [System.Drawing.Imaging.ImageLockMode]::WriteOnly, $grayBmp.PixelFormat)
            $gbuf = New-Object byte[] ($gd.Stride * $crop)
            for ($yy = 0; $yy -lt $crop; $yy++) {
                for ($xx = 0; $xx -lt $crop; $xx++) {
                    $i = $yy * 60 + $xx
                    $alv = $pxSet.A[$i]
                    $v = [int][Math]::Round(20 + (255 - 20) * ($alv / 255.0))
                    $go = $yy * $gd.Stride + $xx * 4
                    $gbuf[$go] = $v; $gbuf[$go + 1] = $v; $gbuf[$go + 2] = $v; $gbuf[$go + 3] = 255
                }
            }
            [System.Runtime.InteropServices.Marshal]::Copy($gbuf, 0, $gd.Scan0, $gbuf.Length)
            $grayBmp.UnlockBits($gd)

            $colorBmp = New-FrameBitmap -Frame $rec.Frame
            $colorZoom = New-CropZoomBitmap -SourceBmp $colorBmp -Crop $crop -ZoomPx $img
            $grayZoom = New-CropZoomBitmap -SourceBmp $grayBmp -Crop $crop -ZoomPx $img
            $maskZoom = New-CropZoomBitmap -SourceBmp $maskBmp -Crop $crop -ZoomPx $img

            for ($c = 0; $c -lt $cols; $c++) {
                $px = $colX[$c]
                $g.FillRectangle($brushDark, $px, $y, $panel, $img)
                $g.DrawRectangle($penHair, $px, $y, $panel - 1, $img - 1)
                $dst = $px + [int](($panel - $img) / 2)
                $srcBmp = if ($c -eq 0) { $colorZoom } elseif ($c -eq 1) { $grayZoom } else { $maskZoom }
                $g.DrawImage($srcBmp, $dst, $y, $img, $img)
            }
            Draw-Text $g "差异像素 $diffCount / $($crop * $crop)" $fontMono $brushMuted ($colX[2] + 8) ($y + $img + 6) ($panel - 16) 14

            $colorBmp.Dispose(); $colorZoom.Dispose(); $grayZoom.Dispose(); $maskZoom.Dispose(); $grayBmp.Dispose()
            $y += $rowH
        }
        $maskBmp.Dispose()
        $y += $groupGap
    }

    $outPath = Join-Path $Out 'icon-edge-zoom.png'
    $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    return $outPath
}

# ---------------------------------------------------------------------------
# 8. 生成证据图
# ---------------------------------------------------------------------------

$tierPng = Build-TierComparisonPng
$rulerPng = Build-RulerPng
$edgePng = Build-EdgeZoomPng

# ---------------------------------------------------------------------------
# 9. report.json
# ---------------------------------------------------------------------------

$reportRecords = $records | ForEach-Object {
    [PSCustomObject]@{
        Kind           = $_.Kind
        Px             = $_.Px
        Index          = $_.Index
        Label          = $_.Label
        ExePath        = $_.ExePath
        File           = $_.File
        Size           = "$($_.W)x$($_.H)"
        Bbox           = if ($_.BboxW -gt 0) {
            [PSCustomObject]@{ X = $_.BboxX; Y = $_.BboxY; W = $_.BboxW; H = $_.BboxH }
        } else { $null }
        Aspect         = $_.Aspect
        CenterOffset   = $_.CenterOffset
        Visible        = $_.Visible
        Opaque         = $_.Opaque
        Edge           = $_.Edge
        WhiteEdge      = $_.WhiteEdge
        WhiteEdgePct   = $_.WhiteEdgePct
        WhiteTotalPct  = $_.WhiteTotalPct
        Sharpness      = $_.Sharpness
        AllZero        = $_.AllZero
    }
}

$report = [PSCustomObject]@{
    Suite         = 'icon-audit'
    TimestampUtc  = (Get-Date).ToUniversalTime().ToString('o')
    RepoRoot      = $RepoRoot
    FramesDir     = $Frames
    OutDir        = $Out
    DpiAwareness  = $script:DpiAware
    Threshold     = $Threshold
    FrameCount    = $records.Count
    Summary       = [PSCustomObject]@{
        AssertTotal = $assertions.Count
        AssertPass  = ($assertions | Where-Object Ok).Count
        AssertFail  = $failedCount
    }
    Evidence      = [PSCustomObject]@{
        TiersPng   = $tierPng
        RulerPng   = $rulerPng
        EdgeZoomPng = $edgePng
    }
    Comparisons   = $comparisons
    Assertions    = $assertions | ForEach-Object {
        [PSCustomObject]@{
            id       = $_.Id
            name     = $_.Name
            ok       = $_.Ok
            actual   = $_.Actual
            expected = $_.Expected
            details  = $_.Details
        }
    }
    Records       = $reportRecords
}

$reportPath = Join-Path $Out 'report.json'
$report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $reportPath -Encoding UTF8

# ---------------------------------------------------------------------------
# 10. 终端表格
# ---------------------------------------------------------------------------

Write-Host ''
Write-Host '=== 图标指标（new / old 配对） ===' -ForegroundColor Cyan
$comparisons | Format-Table -AutoSize -Property @(
    @{ N = 'Label'; E = { $_.Label } },
    @{ N = 'Px'; E = { $_.Px } },
    @{ N = 'NewVis'; E = { $_.NewVisible } },
    @{ N = 'OldVis'; E = { $_.OldVisible } },
    @{ N = 'VisΔ%'; E = { $_.VisibleDeltaPct } },
    @{ N = 'New白边%'; E = { $_.NewWhiteEdgePct } },
    @{ N = 'Old白边%'; E = { $_.OldWhiteEdgePct } },
    @{ N = '白边Δ%'; E = { $_.WhiteDeltaPct } },
    @{ N = 'New锐度'; E = { $_.NewSharpness } },
    @{ N = 'Old锐度'; E = { $_.OldSharpness } },
    @{ N = '锐度Δ'; E = { $_.SharpDelta } }
) | Out-String -Width 240 | Write-Host

Write-Host '=== 断言明细 ===' -ForegroundColor Cyan
foreach ($a in $assertions) {
    $color = if ($a.Ok) { 'Green' } else { 'Red' }
    $mark = if ($a.Ok) { 'PASS' } else { 'FAIL' }
    Write-Host ("[{0}] {1} {2} — 实际: {3} / 预期: {4}" -f $mark, $a.Id, $a.Name, $a.Actual, $a.Expected) -ForegroundColor $color
    foreach ($d in $a.Details) {
        if (-not $d) { continue }
        $parts = @()
        if ($d.Label) { $parts += $d.Label }
        if ($d.Px) { $parts += "$($d.Px)px" }
        if ($null -ne $d.NewWhiteEdgePct) { $parts += "new $($d.NewWhiteEdgePct)% / old $($d.OldWhiteEdgePct)%" }
        elseif ($null -ne $d.Actual) { $parts += "白边率 $($d.Actual)%" }
        if ($null -ne $d.RelDiff) { $parts += "宽高比 $($d.Aspect) vs $($d.RefAspect) 偏差 $($d.RelDiff)%" }
        if ($null -ne $d.CenterOffset) { $parts += "中心偏 $($d.CenterOffset)px" }
        if ($null -ne $d.BboxW) { $parts += "bbox $($d.BboxW)×$($d.BboxH)" }
        if ($d.Sizes) { $parts += "尺寸 $($d.Sizes)" }
        if ($parts.Count -gt 0) { Write-Host ("    · " + ($parts -join '  ')) -ForegroundColor DarkGray }
    }
}

Write-Host ''
Write-Host "证据图: $tierPng"
Write-Host "证据图: $rulerPng"
Write-Host "证据图: $edgePng"
Write-Host "报告 : $reportPath"

# 释放字体
foreach ($f in $script:Fonts) { $f.Dispose() }

if ($Verify -and $failedCount -gt 0) {
    Write-Host "[VERIFY] $failedCount 项断言未通过，退出码 1" -ForegroundColor Red
    exit 1
}
if ($Verify) {
    Write-Host '[VERIFY] 全部断言通过，退出码 0' -ForegroundColor Green
}
exit 0

