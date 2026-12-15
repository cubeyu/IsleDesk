# IsleDesk 玻璃 A/B 取证：三套候选 × 两种背景 = 六张实拍图。
#
# 为什么不是"跑 Dock 截图"：Dock 的绘制代码（bins/isled/src/dock.rs）本轮不由本
# 工作流改动，玻璃合成还没接进去。这个脚本跑的是 tools/qa/glass-bench（同一个
# isle_core::glass 管线 + 真实桌面采集），把玻璃铺到真桌面上再逐像素截下来，
# 证明的是"这套合成算法在真机上长什么样"，不掺任何离线渲染。
#
# 用法（仓库根目录，必须 pwsh 7）：
#   pwsh -NoProfile -File tools\qa\glass-ab.ps1
#   pwsh -NoProfile -File tools\qa\glass-ab.ps1 -Variants frosted,refract,bloom -WaitMs 1500
#   pwsh -NoProfile -File tools\qa\glass-ab.ps1 -KeepWallpaper   # 不还原壁纸（默认还原）
#
# 产物：<仓库>\target\qa-glass\
#   wallpaper-colorful.png            生成并临时设为壁纸的彩色图（"彩色壁纸背景"）
#   glass-<候选>-color.png            彩色壁纸上的实拍
#   glass-<候选>-dark.png             深色窗口背景上的实拍（验台自己垫的深色窗口）
#   glass-ab-report.json              每张图的区域、合成耗时、像素统计
#
# 关键：截图只能用 Graphics.CopyFromScreen（先 SetProcessDPIAware）。cu.screenshot()
# 在本机抓到的是空桌面；而玻璃验台自己用 WDA_EXCLUDEFROMCAPTURE 排除了捕获，
# 所以取证时必须让验台走 ISLEDESK_BENCH_STATIC=1（先采后显，不排除捕获）。

[CmdletBinding()]
param(
    [string]$Exe = '',
    [string]$OutDir = '',
    [string[]]$Variants = @('frosted', 'refract', 'bloom'),
    [int]$WaitMs = 1200,
    [switch]$KeepWallpaper
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $Exe) { $Exe = Join-Path $repoRoot 'target\release\glass-bench.exe' }
if (-not $OutDir) { $OutDir = Join-Path $repoRoot 'target\qa-glass' }
if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Host "[SKIP] 找不到验台 $Exe（先 build：cargo build -p glass-bench --release）"
    exit 2
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

# --- DPI 感知：必须在第一次抓屏之前 -----------------------------------------
if (-not ('QaDpi' -as [type])) {
    Add-Type -Namespace '' -Name 'QaDpi' -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(System.IntPtr v);
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)] public static extern bool SystemParametersInfo(uint a, uint b, string c, uint d);
'@
}
try { [void][QaDpi]::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch { }
try { [void][QaDpi]::SetProcessDPIAware() } catch { }

$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
Write-Host "[info] 主屏 $($screen.Width)x$($screen.Height)"

# --- 彩色壁纸（还原用） ------------------------------------------------------
$deskKey = 'HKCU:\Control Panel\Desktop'
$oldWallpaper = (Get-ItemProperty -Path $deskKey -Name Wallpaper -ErrorAction SilentlyContinue).Wallpaper
$wallpaperPath = Join-Path $OutDir 'wallpaper-colorful.png'

function New-ColorfulWallpaper {
    param([string]$Path, [int]$W, [int]$H)
    $bmp = New-Object System.Drawing.Bitmap $W, $H
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    # 三段线性渐变底：深蓝 → 洋红 → 琥珀，保证模糊后仍能看出色相流动。
    $rect = New-Object System.Drawing.Rectangle 0, 0, $W, $H
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect,
        ([System.Drawing.Color]::FromArgb(255, 18, 26, 78)),
        ([System.Drawing.Color]::FromArgb(255, 226, 120, 70)),
        ([System.Drawing.Drawing2D.LinearGradientMode]::ForwardDiagonal)
    $blend = New-Object System.Drawing.Drawing2D.ColorBlend 3
    $blend.Colors = @(
        [System.Drawing.Color]::FromArgb(255, 18, 26, 78),
        [System.Drawing.Color]::FromArgb(255, 170, 40, 150),
        [System.Drawing.Color]::FromArgb(255, 240, 160, 60)
    )
    $blend.Positions = @(0.0, 0.52, 1.0)
    $brush.InterpolationColors = $blend
    $g.FillRectangle($brush, $rect)
    # 叠几块高对比色块与细线，用来肉眼判断"折射有没有把背景推开"。
    $rng = New-Object System.Random 20261215
    for ($i = 0; $i -lt 26; $i++) {
        $c = [System.Drawing.Color]::FromArgb(200, $rng.Next(60, 255), $rng.Next(60, 255), $rng.Next(60, 255))
        $b = New-Object System.Drawing.SolidBrush $c
        # 注意：PowerShell 变量名大小写不敏感，循环里绝对不能用 $w / $h，
        # 否则会把参数 $W / $H 覆盖掉（第 2 轮就 $rng.Next(0, $H - 40) 负区间炸）。
        $ex = $rng.Next(0, $W - 40); $ey = $rng.Next(0, $H - 40)
        $ew = $rng.Next(40, 220); $eh = $rng.Next(20, 120)
        $g.FillEllipse($b, $ex, $ey, $ew, $eh)
        $b.Dispose()
    }
    # 底部一条细密条纹带：模糊与折射会在它上面留下可辨的痕迹。
    for ($x = 0; $x -lt $W; $x += 14) {
        $b = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(220, 250, 250, 250))
        $g.FillRectangle($b, $x, $H - 120, 6, 120)
        $b.Dispose()
    }
    $g.Dispose()
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Set-Wallpaper {
    param([string]$Path)
    [void][QaDpi]::SystemParametersInfo(0x0014, 0, $Path, 0x01 -bor 0x02)
}

function Restore-Wallpaper {
    if ($KeepWallpaper) { Write-Host '[info] -KeepWallpaper：不还原壁纸'; return }
    if ($oldWallpaper -and (Test-Path -LiteralPath $oldWallpaper)) {
        Set-Wallpaper $oldWallpaper
        Write-Host "[info] 壁纸已还原：$oldWallpaper"
    } else {
        Write-Host '[info] 未记录到原壁纸，跳过还原'
    }
}

New-ColorfulWallpaper -Path $wallpaperPath -W $screen.Width -H $screen.Height
Set-Wallpaper $wallpaperPath
Start-Sleep -Milliseconds 600

# 把桌面亮出来：桌面上常年盖着最大化窗口，"彩色壁纸背景"那条实拍就会变成"白底上的
# 白玻璃"，什么也验不出来。这里逐个最小化其它进程的主窗口（Shell 的 ToggleDesktop
# 在这些常驻美化工具上无效），收工时按原样还原。
if (-not ('QaWin' -as [type])) {
    Add-Type -Namespace '' -Name 'QaWin' -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int cmd);
'@
}
$hidden = New-Object System.Collections.Generic.List[object]
function Hide-DesktopWindows {
    $self = $PID
    foreach ($p in Get-Process) {
        if ($p.Id -eq $self) { continue }
        if (-not $p.MainWindowHandle -or $p.MainWindowHandle -eq 0) { continue }
        try {
            [void][QaWin]::ShowWindow($p.MainWindowHandle, 6)  # SW_MINIMIZE
            $hidden.Add([PSCustomObject]@{ Id = $p.Id; Handle = $p.MainWindowHandle })
        } catch { }
    }
    Start-Sleep -Milliseconds 600
    Write-Host "[info] 已最小化 $($hidden.Count) 个窗口以露出壁纸"
}
function Restore-DesktopWindows {
    foreach ($h in $hidden) {
        try { [void][QaWin]::ShowWindow($h.Handle, 9) } catch { }  # SW_RESTORE
    }
    Start-Sleep -Milliseconds 300
}
Hide-DesktopWindows

# --- 抓屏 --------------------------------------------------------------------
function Capture-Region {
    param([int]$X, [int]$Y, [int]$W, [int]$H, [string]$Path)
    $bmp = New-Object System.Drawing.Bitmap $W, $H, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen($X, $Y, 0, 0, (New-Object System.Drawing.Size $W, $H))
    } finally {
        $g.Dispose()
    }
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Measure-Image {
    param([string]$Path)
    $bmp = [System.Drawing.Bitmap]::new($Path)
    try {
        $w = $bmp.Width; $h = $bmp.Height
        $sum = 0.0; $sum2 = 0.0; $nonBlack = 0; $n = 0
        # 抽样（每 4 像素取 1），只为报告里给个可比的统计量。
        for ($y = 0; $y -lt $h; $y += 4) {
            for ($x = 0; $x -lt $w; $x += 4) {
                $p = $bmp.GetPixel($x, $y)
                $l = 0.2126 * $p.R + 0.7152 * $p.G + 0.0722 * $p.B
                $sum += $l; $sum2 += $l * $l
                if ($l -gt 8) { $nonBlack++ }
                $n++
            }
        }
        $mean = if ($n -gt 0) { $sum / $n } else { 0 }
        $var = if ($n -gt 0) { [Math]::Max(0, ($sum2 / $n) - ($mean * $mean)) } else { 0 }
        return [PSCustomObject]@{
            width         = $w
            height        = $h
            meanLuma      = [Math]::Round($mean, 2)
            lumaVariance  = [Math]::Round($var, 2)
            nonBlackRatio = if ($n -gt 0) { [Math]::Round($nonBlack / $n, 4) } else { 0 }
        }
    } finally {
        $bmp.Dispose()
    }
}

# --- 跑一遍验台并截图 --------------------------------------------------------
$records = New-Object System.Collections.Generic.List[object]

function Invoke-Shot {
    param([string]$Variant, [string]$Background, [string]$Matte, [string]$FileName)

    $env:ISLEDESK_GLASS_VARIANT = $Variant
    $env:ISLEDESK_BENCH_STATIC = '1'
    if ($Matte) { $env:ISLEDESK_BENCH_MATTE = $Matte } else { Remove-Item Env:\ISLEDESK_BENCH_MATTE -ErrorAction SilentlyContinue }
    # 深色背景用深色实例（`.mat--ink`），白玻璃叠白底没有意义。
    if ($Matte -eq 'dark') { $env:ISLEDESK_BENCH_INK = '1' } else { Remove-Item Env:\ISLEDESK_BENCH_INK -ErrorAction SilentlyContinue }

    $log = Join-Path $OutDir "bench-$Variant-$Background.log"
    $p = Start-Process -FilePath $Exe -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err" -WindowStyle Hidden
    try {
        Start-Sleep -Milliseconds $WaitMs
        $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw } else { '' }
        $m = [regex]::Match($text, '面板\s+(\d+)x(\d+)\s+@\s+\((-?\d+),(-?\d+)\)')
        if (-not $m.Success) {
            Write-Host "[FAIL] $FileName — 没拿到验台面板几何，日志：$log"
            $records.Add([PSCustomObject]@{ file = $FileName; status = 'FAIL'; reason = 'no geometry'; log = $log })
            return
        }
        $pw = [int]$m.Groups[1].Value; $ph = [int]$m.Groups[2].Value
        $px = [int]$m.Groups[3].Value; $py = [int]$m.Groups[4].Value
        $pad = 28  # 留一圈桌面做参照，方便肉眼确认"玻璃是不是真的透光"
        $cx = [Math]::Max(0, $px - $pad); $cy = [Math]::Max(0, $py - $pad)
        $cw = [Math]::Min($screen.Width - $cx, $pw + 2 * $pad)
        $ch = [Math]::Min($screen.Height - $cy, $ph + 2 * $pad)
        $path = Join-Path $OutDir $FileName
        Capture-Region -X $cx -Y $cy -W $cw -H $ch -Path $path
        $stat = Measure-Image -Path $path
        $costLine = [regex]::Match($text, '合成\s+([\d.]+)\s+ms')
        $cost = if ($costLine.Success) { [double]$costLine.Groups[1].Value } else { $null }
        Write-Host ("[PASS] {0} — {1}x{2} @ ({3},{4})，合成 {5} ms，均亮 {6}，方差 {7}" -f `
                $FileName, $cw, $ch, $px, $py, $cost, $stat.meanLuma, $stat.lumaVariance)
        $records.Add([PSCustomObject]@{
                file         = $FileName
                status       = 'PASS'
                variant      = $Variant
                background   = $Background
                panel        = @{ x = $px; y = $py; w = $pw; h = $ph }
                capture      = @{ x = $cx; y = $cy; w = $cw; h = $ch }
                renderMs     = $cost
                meanLuma     = $stat.meanLuma
                lumaVariance = $stat.lumaVariance
                nonBlackRatio = $stat.nonBlackRatio
            })
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 200
    }
}

try {
    foreach ($v in $Variants) {
        Invoke-Shot -Variant $v -Background 'color' -Matte 'color' -FileName "glass-$v-color.png"
        Invoke-Shot -Variant $v -Background 'dark' -Matte 'dark' -FileName "glass-$v-dark.png"
    }
} finally {
    Remove-Item Env:\ISLEDESK_GLASS_VARIANT -ErrorAction SilentlyContinue
    Remove-Item Env:\ISLEDESK_BENCH_STATIC -ErrorAction SilentlyContinue
    Remove-Item Env:\ISLEDESK_BENCH_MATTE -ErrorAction SilentlyContinue
    Remove-Item Env:\ISLEDESK_BENCH_INK -ErrorAction SilentlyContinue
    Restore-DesktopWindows
    Restore-Wallpaper
}

$report = [PSCustomObject]@{
    tool         = 'tools/qa/glass-ab.ps1'
    timestampUtc = (Get-Date).ToUniversalTime().ToString('o')
    screen       = @{ w = $screen.Width; h = $screen.Height }
    variants     = $Variants
    exe          = $Exe
    shots        = $records
}
$reportPath = Join-Path $OutDir 'glass-ab-report.json'
$json = $report | ConvertTo-Json -Depth 6
[IO.File]::WriteAllText($reportPath, $json, (New-Object Text.UTF8Encoding($false)))
Write-Host "[info] 报告：$reportPath"

$failed = @($records | Where-Object { $_.status -ne 'PASS' }).Count
Write-Host ("VERDICT: {0}（{1} 张成功 / {2} 张）" -f ($(if ($failed -eq 0) { 'PASS' } else { 'FAIL' })), ($records.Count - $failed), $records.Count)
if ($failed -gt 0) { exit 1 }