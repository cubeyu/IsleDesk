#Requires -Version 7.0
# glass-real.ps1 —— "真实桌面窗口"背景下的玻璃取证（三套候选各一张）
#
# 为什么要这一版：
#   前六张实拍（glass-ab.ps1）的底色是验台自己画的，能证明管线跑得通，但证明不了
#   "玻璃采的是屏幕像素"——自绘底窗离屏幕只有一跳，怀疑论者可以说玻璃采的是验台
#   自己提交的那层位图。这一版把**一个真实的、别人写的应用窗口**铺在验台后面，
#   玻璃必须穿过它才能看到颜色；同时留一张同矩形的 control 图（只有那个真实窗口、
#   没有验台），肉眼一比就能看出玻璃是不是那扇窗的模糊版。
#
# 取证手段只有一个：Graphics.CopyFromScreen（先 SetProcessDPIAware）。
#
# 用法：
#   pwsh -NoProfile -File tools\qa\glass-real.ps1
#   pwsh -NoProfile -File tools\qa\glass-real.ps1 -Viewer mspaint -Y 0.5
#
# 产物（-OutDir 默认 target\qa-glass-real）：
#   glass-<候选>-real.png            真实窗口背景上的玻璃实拍
#   glass-real-backdrop-control.png  同矩形的真实窗口原样（无验台）
#   glass-real-report.json           几何、合成耗时、与 control 的网格相关度

[CmdletBinding()]
param(
    [string]$Exe = '',
    [string]$OutDir = '',
    [string[]]$Variants = @('frosted', 'refract', 'bloom'),
    [string]$ImagePath = '',
    [double]$Y = 0.5,
    [int]$WaitMs = 1500
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $Exe) { $Exe = Join-Path $repoRoot 'tools\qa\glass-bench\target\release\glass-bench.exe' }
if (-not $OutDir) { $OutDir = Join-Path $repoRoot 'target\qa-glass-real' }
if (-not $ImagePath) { $ImagePath = Join-Path $OutDir 'backdrop-real.png' }
if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Host "[SKIP] 找不到验台 $Exe"
    exit 2
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

if (-not ('GlassRealNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class GlassRealNative {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT rc);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
'@
}
$native = 'GlassRealNative' -as [type]
try { [void]$native::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch { }
try { [void]$native::SetProcessDPIAware() } catch { }

$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
Write-Host "[info] 主屏 $($screen.Width)x$($screen.Height)"

# --- 1. 准备一张有内容的图，交给真实的应用窗口显示 ---------------------------
function New-ColorfulImage {
    param([string]$Path, [int]$W, [int]$H)
    $bmp = New-Object System.Drawing.Bitmap $W, $H
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $rect = New-Object System.Drawing.Rectangle 0, 0, $W, $H
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect,
        ([System.Drawing.Color]::FromArgb(255, 12, 22, 74)),
        ([System.Drawing.Color]::FromArgb(255, 236, 148, 52)),
        ([System.Drawing.Drawing2D.LinearGradientMode]::ForwardDiagonal)
    $blend = New-Object System.Drawing.Drawing2D.ColorBlend 3
    $blend.Colors = @(
        [System.Drawing.Color]::FromArgb(255, 12, 22, 74),
        [System.Drawing.Color]::FromArgb(255, 158, 36, 148),
        [System.Drawing.Color]::FromArgb(255, 236, 148, 52)
    )
    $blend.Positions = @(0.0, 0.50, 1.0)
    $brush.InterpolationColors = $blend
    $g.FillRectangle($brush, $rect)
    $rng = New-Object System.Random 20261215
    for ($i = 0; $i -lt 22; $i++) {
        $c = [System.Drawing.Color]::FromArgb(210, $rng.Next(50, 255), $rng.Next(50, 255), $rng.Next(50, 255))
        $b = New-Object System.Drawing.SolidBrush $c
        $ex = $rng.Next(0, $W - 60); $ey = $rng.Next(0, $H - 60)
        $ew = $rng.Next(60, 260); $eh = $rng.Next(30, 160)
        $g.FillEllipse($b, $ex, $ey, $ew, $eh)
        $b.Dispose()
    }
    # 中段画几条粗黑竖直分隔条：玻璃折射会把它们推弯，肉眼极好认。
    $ink = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 16, 16, 20))
    for ($x = 0; $x -lt $W; $x += 180) { $g.FillRectangle($ink, $x, 0, 10, $H) }
    $ink.Dispose()
    # Dock 所在的那一条（屏幕竖直中线上下各 12%）铺三色竖条纹：
    # 条纹是"玻璃有没有真的把背景模糊/推弯"的最好标尺——糊了就是过渡，没糊就是硬边，
    # 边缘折射会让条纹在板子左右两端明显弯折。刻意**不用纯白/纯黑**：玻璃有一层
    # 白色 fill + saturate，压在白/黑上会直接炸成奶白平板，反而看不清透光。
    $bandTop = [int]($H * 0.36); $bandH = [int]($H * 0.28)
    $g.FillRectangle((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 20, 26, 46))), 0, $bandTop, $W, $bandH)
    $palette = @(
        [System.Drawing.Color]::FromArgb(255, 24, 118, 130),   # 深青
        [System.Drawing.Color]::FromArgb(255, 196, 122, 46),   # 暖琥珀
        [System.Drawing.Color]::FromArgb(255, 118, 46, 150)    # 紫
    )
    $stripe = 26
    $i = 0
    for ($x = 0; $x -lt $W; $x += $stripe) {
        $b = New-Object System.Drawing.SolidBrush $palette[$i % 3]
        $g.FillRectangle($b, $x, $bandTop, $stripe, $bandH)
        $b.Dispose()
        $i++
    }
    # 条纹带上下各留一条浅色细线：上缘高光与内阴影会在它们上面留下可辨的起伏。
    $thin = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 232, 232, 238))
    $g.FillRectangle($thin, 0, $bandTop - 3, $W, 3)
    $g.FillRectangle($thin, 0, $bandTop + $bandH, $W, 3)
    $thin.Dispose()
    $g.Dispose()
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

if (-not (Test-Path -LiteralPath $ImagePath)) {
    New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($ImagePath)) | Out-Null
    New-ColorfulImage -Path $ImagePath -W $screen.Width -H $screen.Height
    Write-Host "[info] 生成背景图 $ImagePath"
}

# --- 2. 用另一个真实进程的顶层窗口把它铺开（不是验台自己的窗口） ------------
function Start-BackdropViewer {
    param([string]$Path, [int]$W, [int]$H, [int]$TimeoutMs = 15000)
    $hwndFile = Join-Path $env:TEMP 'glass-real-viewer.hwnd'
    Remove-Item -LiteralPath $hwndFile -ErrorAction SilentlyContinue
    $viewerScript = Join-Path $PSScriptRoot 'glass-real-viewer.ps1'
    $proc = Start-Process -FilePath 'pwsh' -PassThru -WindowStyle Hidden -ArgumentList @(
        '-NoProfile', '-File', $viewerScript, '-Path', $Path
    )
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        if (Test-Path -LiteralPath $hwndFile) {
            $txt = (Get-Content -LiteralPath $hwndFile -Raw).Trim()
            if ($txt -match '^0x[0-9A-Fa-f]+$') {
                $hwnd = [IntPtr]([Convert]::ToInt64($txt.Substring(2), 16))
                Start-Sleep -Milliseconds 700   # 等一帧画上去
                return [PSCustomObject]@{ Process = $proc; Hwnd = $hwnd }
            }
        }
        if ($proc.HasExited) { break }
        Start-Sleep -Milliseconds 200
    }
    return $null
}

Write-Host "[info] 启动背景宿主进程（独立 pwsh + WinForms 顶层窗口）"
$bg = Start-BackdropViewer -Path $ImagePath -W $screen.Width -H $screen.Height
if (-not $bg) {
    Write-Host '[FAIL] 背景宿主窗口没起来，无法构造真实背景'
    exit 1
}
$win = [PSCustomObject]@{ MainWindowHandle = $bg.Hwnd }
[void]$native::SetWindowPos($bg.Hwnd, [IntPtr]::Zero, 0, 0, $screen.Width, $screen.Height, 0x0040)  # SWP_SHOWWINDOW
[void]$native::ShowWindow($bg.Hwnd, 9)   # SW_RESTORE（不要 SW_MAXIMIZE，否则会带上边框）
Start-Sleep -Milliseconds 800
$vrc = New-Object GlassRealNative+RECT
[void]$native::GetWindowRect($bg.Hwnd, [ref]$vrc)
Write-Host "[info] 背景窗口 0x$('{0:X}' -f [int64]$bg.Hwnd) rect=$($vrc.Right-$vrc.Left)x$($vrc.Bottom-$vrc.Top)@($($vrc.Left),$($vrc.Top)) pid=$($bg.Process.Id)"
if (($vrc.Right - $vrc.Left) -lt 640) {
    Write-Host '[FAIL] 背景窗口尺寸异常'
    exit 1
}

# --- 3. 抓屏 / 统计 ----------------------------------------------------------
function Capture-Region {
    param([int]$X, [int]$Y, [int]$W, [int]$H, [string]$Path)
    $bmp = [System.Drawing.Bitmap]::new($W, $H, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try { $g.CopyFromScreen($X, $Y, 0, 0, (New-Object System.Drawing.Size $W, $H)) } finally { $g.Dispose() }
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Get-GridMeans {
    <#
    .SYNOPSIS
        把图切成 Cols×Rows 网格，每格取亮度均值。Cols 取 64 是为了让一格≈一条条纹
        （条纹 26px、抓图宽 1526 → 一格 23.8px）：格子太粗会把条纹平均成常数，
        相关度随即失去意义（8×8 时三张图都只有 0.19，什么都说明不了）。
    #>
    param([string]$Path, [int]$Cols = 64, [int]$Rows = 8)
    $bmp = [System.Drawing.Bitmap]::new($Path)
    try {
        $w = $bmp.Width; $h = $bmp.Height
        $grid = New-Object 'double[,]' $Rows, $Cols
        for ($r = 0; $r -lt $Rows; $r++) {
            for ($c = 0; $c -lt $Cols; $c++) {
                $x0 = [int]($c * $w / $Cols); $x1 = [int](($c + 1) * $w / $Cols)
                $y0 = [int]($r * $h / $Rows); $y1 = [int](($r + 1) * $h / $Rows)
                $sum = 0.0; $n = 0
                for ($y = $y0; $y -lt $y1; $y += 2) {
                    for ($x = $x0; $x -lt $x1; $x += 2) {
                        $px = $bmp.GetPixel($x, $y)
                        $sum += (0.2126 * $px.R + 0.7152 * $px.G + 0.0722 * $px.B)
                        $n++
                    }
                }
                $grid[$r, $c] = if ($n -gt 0) { $sum / $n } else { 0 }
            }
        }
        # 2D 数组从函数返回会被 PowerShell 展平成 Object[]，包一层对象保住形状。
        return [PSCustomObject]@{ Cols = $Cols; Rows = $Rows; Data = $grid }
    } finally { $bmp.Dispose() }
}
function Get-GridCorrelation {
    param($A, $B)
    if ($A.Cols -ne $B.Cols -or $A.Rows -ne $B.Rows) { return $null }
    $rows = $A.Rows; $cols = $A.Cols
    $n = [double]($rows * $cols)
    $ma = 0.0; $mb = 0.0
    for ($r = 0; $r -lt $rows; $r++) { for ($c = 0; $c -lt $cols; $c++) { $ma += $A.Data[$r, $c]; $mb += $B.Data[$r, $c] } }
    $ma /= $n; $mb /= $n
    $sab = 0.0; $saa = 0.0; $sbb = 0.0
    for ($r = 0; $r -lt $rows; $r++) {
        for ($c = 0; $c -lt $cols; $c++) {
            $da = $A.Data[$r, $c] - $ma; $db = $B.Data[$r, $c] - $mb
            $sab += $da * $db; $saa += $da * $da; $sbb += $db * $db
        }
    }
    if ($saa -le 0 -or $sbb -le 0) { return $null }
    return [Math]::Round($sab / [Math]::Sqrt($saa * $sbb), 4)
}
# --- 4. 逐候选取证 -----------------------------------------------------------
$records = New-Object System.Collections.Generic.List[object]
$controlShot = $null
$controlGrid = $null
$controlRect = $null

try {
    foreach ($v in $Variants) {
        $env:ISLEDESK_GLASS_VARIANT = $v
        $env:ISLEDESK_BENCH_STATIC = '1'
        $env:ISLEDESK_BENCH_Y = "$Y"
        Remove-Item Env:\ISLEDESK_BENCH_MATTE -ErrorAction SilentlyContinue
        Remove-Item Env:\ISLEDESK_BENCH_INK -ErrorAction SilentlyContinue

        $log = Join-Path $OutDir "bench-$v-real.log"
        $p = Start-Process -FilePath $Exe -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err" -WindowStyle Hidden
        try {
            Start-Sleep -Milliseconds $WaitMs
            $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw } else { '' }
            $m = [regex]::Match($text, '面板\s+(\d+)x(\d+)\s+@\s+\((-?\d+),(-?\d+)\)')
            if (-not $m.Success) {
                Write-Host "[FAIL] $v — 没拿到面板几何，见 $log"
                $records.Add([PSCustomObject]@{ variant = $v; status = 'FAIL'; reason = 'no geometry' })
                continue
            }
            $pw = [int]$m.Groups[1].Value; $ph = [int]$m.Groups[2].Value
            $px = [int]$m.Groups[3].Value; $py = [int]$m.Groups[4].Value
            $pad = 28
            $cx = [Math]::Max(0, $px - $pad); $cy = [Math]::Max(0, $py - $pad)
            $cw = [Math]::Min($screen.Width - $cx, $pw + 2 * $pad)
            $ch = [Math]::Min($screen.Height - $cy, $ph + 2 * $pad)
            $file = "glass-$v-real.png"
            $path = Join-Path $OutDir $file
            Capture-Region -X $cx -Y $cy -W $cw -H $ch -Path $path
            $grid = Get-GridMeans -Path $path
            $cost = [regex]::Match($text, '合成\s+([\d.]+)\s+ms')
            $records.Add([PSCustomObject]@{
                    variant   = $v
                    status    = 'PASS'
                    file      = $file
                    path      = $path
                    panel     = @{ x = $px; y = $py; w = $pw; h = $ph }
                    capture   = @{ x = $cx; y = $cy; w = $cw; h = $ch }
                    renderMs  = if ($cost.Success) { [double]$cost.Groups[1].Value } else { $null }
                    grid      = $grid
                })
            Write-Host ("[PASS] {0} — {1}x{2} @ ({3},{4})，合成 {5} ms" -f $file, $cw, $ch, $cx, $cy, $records[$records.Count - 1].renderMs)

            if (-not $controlShot) {
                $controlShot = $path -replace 'real\.png$', 'real.png'
                $controlRect = @{ x = $cx; y = $cy; w = $cw; h = $ch }
            }
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
            Start-Sleep -Milliseconds 350
        }

        # 第一张拍完，验台已退出、真实窗口重新露出来 —— 同矩形拍 control。
        if (-not $controlGrid -and $controlRect) {
            $controlPath = Join-Path $OutDir 'glass-real-backdrop-control.png'
            Capture-Region -X $controlRect.x -Y $controlRect.y -W $controlRect.w -H $controlRect.h -Path $controlPath
            $controlGrid = Get-GridMeans -Path $controlPath
            Write-Host "[PASS] glass-real-backdrop-control.png（同矩形、只有真实窗口）"
        }
    }
} finally {
    Remove-Item Env:\ISLEDESK_GLASS_VARIANT -ErrorAction SilentlyContinue
    Remove-Item Env:\ISLEDESK_BENCH_STATIC -ErrorAction SilentlyContinue
    Remove-Item Env:\ISLEDESK_BENCH_Y -ErrorAction SilentlyContinue
    Remove-Item Env:\ISLEDESK_BENCH_MATTE -ErrorAction SilentlyContinue
    if ($bg) { try { Stop-Process -Id $bg.Process.Id -Force -ErrorAction SilentlyContinue } catch { } }
}

# --- 5. 相关性：玻璃板网格 vs 真实背景网格 -----------------------------------
foreach ($r in $records) {
    if ($r.status -ne 'PASS' -or -not $controlGrid) { continue }
    $r | Add-Member -NotePropertyName gridCorrelationToBackdrop -NotePropertyValue (Get-GridCorrelation -A $r.grid -B $controlGrid) -Force
    $r.PSObject.Properties.Remove('grid')
}
if ($null -eq $controlGrid) {
    Write-Host '[warn] 没有 control 图，相关度缺席'
}

$report = [PSCustomObject]@{
    tool         = 'tools/qa/glass-real.ps1'
    timestampUtc = (Get-Date).ToUniversalTime().ToString('o')
    screen       = @{ w = $screen.Width; h = $screen.Height }
    backdrop     = @{ host = 'glass-real-viewer.ps1（独立进程 WinForms 全屏窗口）'; image = $ImagePath; hwnd = ('0x{0:X}' -f [int64]$bg.Hwnd); viewerPid = $bg.Process.Id }
    control      = @{ file = 'glass-real-backdrop-control.png'; capture = $controlRect }
    exe          = $Exe
    shots        = $records.ToArray()
}
$reportPath = Join-Path $OutDir 'glass-real-report.json'
[IO.File]::WriteAllText($reportPath, ($report | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding($false)))
Write-Host "[info] 报告：$reportPath"

$failed = @($records | Where-Object { $_.status -ne 'PASS' }).Count
Write-Host ("VERDICT: {0}（{1} 张成功 / {2} 张 + control）" -f ($(if ($failed -eq 0) { 'PASS' } else { 'FAIL' })), ($records.Count - $failed), $records.Count)
if ($failed -gt 0) { exit 1 }
exit 0