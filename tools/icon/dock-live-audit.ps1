<#
.SYNOPSIS
    IsleDesk 图标管线：真机 Dock 的「旧 vs 新」同背景 A/B 取证。

.DESCRIPTION
    为什么要这个脚本：玻璃底板是真透光的，两次运行桌面不一样，Dock 面板颜色就会跟着
    变（一次白底一次品红底），这种截图一放上去就没法比。所以取证流程是：

      1. 先把桌面壁纸换成脚本自绘的纯色 #202226（原壁纸路径记进 json，finally 里恢复）；
      2. 用 ISLEDESK_DOCK_DUMP 让每个版本把 ULW 源位图（32bpp 带 alpha）落盘；
      3. 合成对比图时把位图铺在同一块自绘深灰底 (#14161A + 24px 网格) 上；
      4. 顺带按 dock-smoke 的同一套口径量几何与边缘指标。

    纯色壁纸 + 固定合成底 = 两次运行的背景、DPI、图标组完全一致，差异只剩图标管线本身。

.PARAMETER OldExe
    旧版基线 exe（v0.0.3 release 包里的 isled.exe）。

.PARAMETER NewExe
    新版 exe（本分支构建出来的 isled.exe）。

.PARAMETER Out
    产物目录（PNG 与 json 落这里）。

.PARAMETER TimeoutSec
    每个版本等 Dock 出现的上限秒数。

.EXAMPLE
    pwsh tools/icon/dock-live-audit.ps1 `
        -OldExe C:\tmp\old\isled-v003.exe `
        -NewExe target\x86_64-pc-windows-gnu\release\isled.exe `
        -Out C:\tmp\icon-evidence
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OldExe,
    [Parameter(Mandatory = $true)][string]$NewExe,
    [string]$Out = '.',
    [int]$TimeoutSec = 20,
    [switch]$SkipCapture
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

# ---------- DPI 感知：不声明的话 150% 屏幕上拿到的是逻辑坐标，裁图会糊 ----------
if (-not ('IsleDpi' -as [type])) {
    Add-Type -Namespace '' -Name 'IsleDpi' -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("user32.dll")] public static extern IntPtr FindWindowW(string cls, string win);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
[DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr p);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, System.Text.StringBuilder s, int n);
public delegate bool EnumProc(IntPtr h, IntPtr p);
[DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true, EntryPoint = "SystemParametersInfoW")] public static extern bool SpiSetWallpaper(uint a, uint b, string c, uint d);
[StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
'@
}
try { [void][IsleDpi]::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch { [void][IsleDpi]::SetProcessDPIAware() }

$Inv = [Globalization.CultureInfo]::InvariantCulture
$Ui = New-Object System.Drawing.Font('Segoe UI', 9)
$UiB = New-Object System.Drawing.Font('Segoe UI', 10, [System.Drawing.FontStyle]::Bold)
$Mono = New-Object System.Drawing.Font('Consolas', 9)

$Bg = [System.Drawing.ColorTranslator]::FromHtml('#14161A')
$Grid = [System.Drawing.ColorTranslator]::FromHtml('#1E2229')
$Rule = [System.Drawing.ColorTranslator]::FromHtml('#2A2E36')
$Ink = [System.Drawing.ColorTranslator]::FromHtml('#E6E8EB')
$InkDim = [System.Drawing.ColorTranslator]::FromHtml('#8A9199')
$Accent = [System.Drawing.ColorTranslator]::FromHtml('#4EC9B0')

New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path $Out).Path

# ---------- 读 32bpp BMP（底向上）成 Bitmap，顺带量 alpha ----------
function Read-DockBmp {
    param([string]$Path)
    $bytes = [IO.File]::ReadAllBytes($Path)
    $w = [BitConverter]::ToInt32($bytes, 18)
    $hRaw = [BitConverter]::ToInt32($bytes, 22)
    $h = [Math]::Abs($hRaw)
    $off = [BitConverter]::ToInt32($bytes, 10)
    $raw = New-Object byte[] ($w * $h * 4)
    for ($y = 0; $y -lt $h; $y++) {
        # 正数高度 = 底向上：文件里第 0 行是图像最后一行
        $srcY = if ($hRaw -gt 0) { $h - 1 - $y } else { $y }
        [Array]::Copy($bytes, $off + $srcY * $w * 4, $raw, $y * $w * 4, $w * 4)
    }
    $bmp = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $rect = New-Object System.Drawing.Rectangle(0, 0, $w, $h)
    $data = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::WriteOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    [Runtime.InteropServices.Marshal]::Copy($raw, 0, $data.Scan0, $raw.Length)
    $bmp.UnlockBits($data)
    [pscustomobject]@{ Bitmap = $bmp; Width = $w; Height = $h; Raw = $raw }
}

function Get-AlphaAt($frame, $x, $y) { return [int]$frame.Raw[(($y * $frame.Width) + $x) * 4 + 3] }

# ---------- 换壁纸（纯色），并保证恢复 ----------
function Set-SolidWallpaper {
    param([string]$Color = '#202226')
    $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Control Panel\Desktop')
    $saved = [string]$k.GetValue('WallPaper')
    $savedStyle = [string]$k.GetValue('WallpaperStyle')
    $k.Close()
    $bmp = New-Object System.Drawing.Bitmap(2560, 1440)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear([System.Drawing.ColorTranslator]::FromHtml($Color))
    $g.Dispose()
    $path = Join-Path $env:TEMP 'isle-solid-backdrop.png'
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    # SPI_SETDESKWALLPAPER = 0x0014, SPIF_UPDATEINIFILE|SPIF_SENDCHANGE = 0x03
    [void][IsleDpi]::SpiSetWallpaper([uint32]0x0014, [uint32]0, [string]$path, [uint32]0x03)
    Start-Sleep -Milliseconds 900
    [pscustomobject]@{ Saved = $saved; SavedStyle = $savedStyle; Solid = $path }
}

function Restore-Wallpaper {
    param($State)
    if ($null -eq $State) { return }
    if ([string]::IsNullOrWhiteSpace($State.Saved)) { return }
    [void][IsleDpi]::SpiSetWallpaper([uint32]0x0014, [uint32]0, [string]$State.Saved, [uint32]0x03)
}

# ---------- 跑一个版本，拿 dump ----------
# 用 EnumWindows 找 Dock 窗口：本机 FindWindowW 按类名返回 0（类已注册、窗口也存在，
# 但 FindWindowW 抓不到），枚举一定抓得到。
function Find-DockWindow {
    $script:hwndHit = [IntPtr]::Zero
    $cb = [IsleDpi+EnumProc] {
        param($h, $lp)
        $sb = New-Object System.Text.StringBuilder 256
        [void][IsleDpi]::GetClassNameW($h, $sb, 256)
        if ($sb.ToString() -eq 'IsleDesk.Dock.Window') { $script:hwndHit = $h; return $false }
        return $true
    }
    [void][IsleDpi]::EnumWindows($cb, [IntPtr]::Zero)
    return $script:hwndHit
}

function Invoke-DockCapture {
    param([string]$Label, [string]$Exe, [string]$WorkDir)
    New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
    $cfg = Join-Path $WorkDir 'config.toml'
    $cfgText = @'
schema_version = 1

[theme]
apply_system = false
start = "auto"

[wallpaper]
enabled = false

[advanced]
autostart = false

[dock]
enabled = true
position = "bottom"
material = "liquid-glass"
scale = 1.0
auto_hide = false
magnify = false
show_indicators = true
items = []
toggle_hotkey = "Ctrl+Alt+D"
'@
    # 必须 UTF-8 无 BOM：toml 解析器不吃 BOM，带 BOM 会让进程直接退出、dump 永不落盘
    [IO.File]::WriteAllText($cfg, $cfgText, (New-Object Text.UTF8Encoding($false)))

    $dump = Join-Path $WorkDir 'dock-surface.bmp'
    $logOut = Join-Path $WorkDir 'stdout.txt'
    $logErr = Join-Path $WorkDir 'stderr.txt'
    Remove-Item $dump, $logOut, $logErr -ErrorAction SilentlyContinue
    $env:ISLEDESK_DOCK_DUMP = $dump
    $proc = Start-Process -FilePath $Exe -ArgumentList @('--config', $cfg, '--no-tray', '--verbose') -PassThru `
        -RedirectStandardOutput $logOut -RedirectStandardError $logErr
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $hwnd = [IntPtr]::Zero
    while ((Get-Date) -lt $deadline) {
        if ($proc.HasExited) { break }
        $hwnd = Find-DockWindow
        if ($hwnd -ne [IntPtr]::Zero -and (Test-Path $dump)) { break }
        Start-Sleep -Milliseconds 120
    }
    Start-Sleep -Milliseconds 1400   # 等首帧稳定（避免抓到过渡态）
    $rect = New-Object 'IsleDpi+RECT'
    $hasRect = $hwnd -ne [IntPtr]::Zero -and [IsleDpi]::GetWindowRect($hwnd, [ref]$rect)
    $shot = Join-Path $WorkDir 'onscreen.png'
    if ($hasRect) {
        $w = $rect.Right - $rect.Left; $h = $rect.Bottom - $rect.Top
        if ($w -gt 0 -and $h -gt 0) {
            $b = New-Object System.Drawing.Bitmap($w, $h)
            $g = [System.Drawing.Graphics]::FromImage($b)
            $g.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size($w, $h)))
            $g.Dispose()
            $b.Save($shot, [System.Drawing.Imaging.ImageFormat]::Png)
            $b.Dispose()
        }
    }
    & $Exe --config $cfg --quit 2>&1 | Out-Null
    if (-not $proc.WaitForExit(4000)) { try { $proc.Kill() } catch { } }
    Remove-Item Env:\ISLEDESK_DOCK_DUMP -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
    if (-not (Test-Path $dump)) {
        $tail = (Get-Content $logErr -ErrorAction SilentlyContinue | Select-Object -Last 6) -join ' | '
        throw "[$Label] 没有拿到 dump：$dump（进程 exited=$($proc.HasExited)）$tail"
    }
    [pscustomobject]@{
        Label = $Label; Exe = $Exe; Dump = $dump; Shot = $shot
        Rect = if ($hasRect) { $rect } else { $null }
        Size = (Get-Item $Exe).Length
        Version = ((& $Exe --version) -join ' ').Trim()
    }
}

# ---------- 度量（与 tools/qa/dock-smoke.ps1 同一套口径） ----------
function Measure-DockFrame {
    param($Frame, [string]$Label)
    $w = $Frame.Width; $h = $Frame.Height
    $y0 = [Math]::Max(1, [int]($h * 0.30)); $y1 = [Math]::Min($h - 1, [int]($h * 0.70))
    $energy = New-Object double[] $w
    for ($y = $y0 + 1; $y -le $y1; $y++) {
        for ($x = 0; $x -lt $w; $x++) {
            $o = (($y * $w) + $x) * 4; $p = $o - $w * 4
            $yc = (([int]$Frame.Raw[$o + 2] * 77) + ([int]$Frame.Raw[$o + 1] * 151) + ([int]$Frame.Raw[$o] * 28)) -shr 8
            $yp = (([int]$Frame.Raw[$p + 2] * 77) + ([int]$Frame.Raw[$p + 1] * 151) + ([int]$Frame.Raw[$p] * 28)) -shr 8
            $energy[$x] += [Math]::Abs($yc - $yp)
        }
    }
    $s = $w / 330.0
    $icon = [int][Math]::Round(40 * $s); $gap = [int][Math]::Round(10 * $s); $pad = [int][Math]::Round(20 * $s)
    $cells = @(); $gaps = @(); $icons = @()
    for ($i = 0; $i -lt 6; $i++) {
        $left = $pad + $i * ($icon + $gap); $right = [Math]::Min($w - 1, $left + $icon - 1)
        if ($left -ge $w - 1) { break }
        $sum = 0.0; $n = 0
        for ($x = $left; $x -le $right; $x++) { $sum += $energy[$x]; $n++ }
        $cells += $(if ($n -gt 0) { $sum / $n } else { 0 })
        if ($i -lt 5) {
            $gl = $left + $icon; $gr = [Math]::Min($w - 1, $gl + $gap - 1)
            $gs = 0.0; $gn = 0
            for ($x = $gl; $x -le $gr; $x++) { $gs += $energy[$x]; $gn++ }
            if ($gn -gt 0) { $gaps += ($gs / $gn) }
        }
        # 该格内的 alpha bbox（>8 才算有内容）
        $minX = 1e9; $minY = 1e9; $maxX = -1; $maxY = -1
        for ($y = 0; $y -lt $h; $y++) {
            for ($x = $left; $x -le $right; $x++) {
                if ((Get-AlphaAt $Frame $x $y) -gt 8) {
                    if ($x -lt $minX) { $minX = $x }; if ($x -gt $maxX) { $maxX = $x }
                    if ($y -lt $minY) { $minY = $y }; if ($y -gt $maxY) { $maxY = $y }
                }
            }
        }
        $icons += [pscustomobject]@{
            index = $i; cellLeft = $left; cellWidth = $icon
            bboxX = if ($maxX -ge 0) { [int]$minX } else { 0 }
            bboxY = if ($maxY -ge 0) { [int]$minY } else { 0 }
            bboxW = if ($maxX -ge 0) { [int]($maxX - $minX + 1) } else { 0 }
            bboxH = if ($maxY -ge 0) { [int]($maxY - $minY + 1) } else { 0 }
            energy = [Math]::Round($cells[-1], 2)
        }
    }
    $gapBase = if ($gaps.Count) { ($gaps | Measure-Object -Average).Average } else { 0 }
    [pscustomobject]@{
        label = $Label; width = $w; height = $h
        unit = [Math]::Round($s, 3); icon = $icon; gap = $gap; pad = $pad
        cellEnergy = @($cells | ForEach-Object { [Math]::Round($_, 2) })
        gapEnergy = @($gaps | ForEach-Object { [Math]::Round($_, 2) })
        gapBase = [Math]::Round($gapBase, 2)
        ratio = if ($gapBase -gt 0) { [Math]::Round((($cells | Measure-Object -Average).Average) / $gapBase, 2) } else { 0 }
        icons = $icons
    }
}

function New-Canvas {
    param([int]$W, [int]$H)
    $bmp = New-Object System.Drawing.Bitmap($W, $H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear($Bg)
    $g.SmoothingMode = 'None'
    $g.TextRenderingHint = 'ClearTypeGridFit'
    $pen = New-Object System.Drawing.Pen($Grid, 1)
    for ($x = 0; $x -lt $W; $x += 24) { $g.DrawLine($pen, $x, 0, $x, $H) }
    for ($y = 0; $y -lt $H; $y += 24) { $g.DrawLine($pen, 0, $y, $W, $y) }
    $pen.Dispose()
    [pscustomobject]@{ Bitmap = $bmp; G = $g }
}

function Draw-Text {
    param($G, [string]$Text, $Font, $Color, [int]$X, [int]$Y, [int]$W = 0)
    $b = New-Object System.Drawing.SolidBrush($Color)
    if ($W -gt 0) {
        $sf = New-Object System.Drawing.StringFormat
        $sf.Alignment = 'Far'
        $G.DrawString($Text, $Font, $b, (New-Object System.Drawing.RectangleF($X, $Y, $W, 20)), $sf)
        $sf.Dispose()
    }
    else { $G.DrawString($Text, $Font, $b, $X, $Y) }
    $b.Dispose()
}

# =========================== 主流程 ===========================
$old = (Resolve-Path $OldExe).Path
$new = (Resolve-Path $NewExe).Path

Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

$captures = @()
$wall = $null
try {
    $wall = Set-SolidWallpaper
    if ($SkipCapture) {
        # 复用上一次采到的两份 dump（只重排图/重量指标时用，不再跑两个版本）
        foreach ($pair in @(@('old', $old), @('new', $new))) {
            $d = Join-Path $Out "run\$($pair[0])\surface.bmp"
            if (-not (Test-Path $d)) { $d = Join-Path $Out "run\$($pair[0])\dock-surface.bmp" }
            if (Test-Path $d) {
                $captures += [pscustomobject]@{
                    Label = $pair[0]; Exe = $pair[1]; Dump = $d
                    Shot = (Join-Path $Out "run\$($pair[0])\onscreen.png")
                    Rect = $null; Size = (Get-Item $pair[1]).Length
                    Version = ((& $pair[1] --version) -join ' ').Trim()
                }
            }
        }
        if ($captures.Count -eq 0) { throw "−SkipCapture 但 $Out\run 下没有可复用的 dump" }
    }
    else {
        $captures += Invoke-DockCapture -Label 'old' -Exe $old -WorkDir (Join-Path $Out 'run\old')
        Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force
        Start-Sleep -Milliseconds 500
        $captures += Invoke-DockCapture -Label 'new' -Exe $new -WorkDir (Join-Path $Out 'run\new')
        Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force
    }
}
finally {
    Restore-Wallpaper $wall
}

$frames = @{}
$metrics = @{}
foreach ($c in $captures) {
    $frames[$c.Label] = Read-DockBmp -Path $c.Dump
    $metrics[$c.Label] = Measure-DockFrame -Frame $frames[$c.Label] -Label $c.Label
}

# ---- 图 1：同一固定底上的 A/B ----
$rowH = ($frames.Values | ForEach-Object { $_.Height } | Measure-Object -Maximum).Maximum + 78
$W = [Math]::Max(1280, (($frames.Values | ForEach-Object { $_.Width } | Measure-Object -Maximum).Maximum) + 80)
$H = 96 + $rowH * 2 + 58
$cv = New-Canvas -W $W -H $H
$g = $cv.G
Draw-Text $g 'IsleDesk Dock · 同一背景下的图标管线 A/B（150% · 6 枚出厂图标）' $UiB $Ink 24 16
Draw-Text $g "桌面壁纸已固定为纯色 #202226；两张都是 ISLEDESK_DOCK_DUMP 的 ULW 源位图铺在同底 #14161A 上，未经桌面合成。" $Ui $InkDim 24 38
$rulePen = New-Object System.Drawing.Pen($Rule, 1)
$g.DrawLine($rulePen, 24, 62, $W - 24, 62)

$order = @('old', 'new')
$labels = @{
    old = 'v0.0.3 · 旧：只取 256px 源帧 → DrawIconEx 硬拉 + 白/黑双底解 alpha'
    new = 'feat/icon-pipeline · 新：按目标边长取原生帧 + 真 alpha + 预乘重采样'
}
$y = 96
foreach ($k in $order) {
    if (-not $frames.ContainsKey($k)) { continue }
    $f = $frames[$k]; $m = $metrics[$k]; $cap = $captures | Where-Object { $_.Label -eq $k }
    Draw-Text $g $labels[$k] $UiB $(if ($k -eq 'new') { $Accent } else { $Ink }) 24 ($y + 2)
    Draw-Text $g ("{0}×{1}  ·  s={2}  icon={3}px gap={4}px  ·  {5:N0} B  ·  格内/间隙能量比 {6}" -f $m.width, $m.height, $m.unit, $m.icon, $m.gap, $cap.Size, $m.ratio) $Mono $InkDim 24 ($y + 30)
    $g.DrawImage($f.Bitmap, 40, $y + 54, $f.Width, $f.Height)
    $y += $rowH + 10
    $g.DrawLine($rulePen, 24, $y - 6, $W - 24, $y - 6)
}
Draw-Text $g "左：旧路径的图标边缘被 GDI 硬拉出阶梯；右：新路径按原生帧 1:1 落位。" $Ui $InkDim 24 ($H - 34)
$g.Dispose()
$p1 = Join-Path $Out 'dock-live-150.png'
$cv.Bitmap.Save($p1, [System.Drawing.Imaging.ImageFormat]::Png)
$cv.Bitmap.Dispose()

# ---- 图 2：真机屏幕旁证（同一纯色壁纸） ----
$shots = $captures | Where-Object { Test-Path $_.Shot }
if ($shots.Count -ge 2) {
    $imgs = $shots | ForEach-Object { [System.Drawing.Image]::FromFile($_.Shot) }
    $sw = [Math]::Max(980, ($imgs | ForEach-Object { $_.Width } | Measure-Object -Maximum).Maximum + 48)
    $sh = ($imgs | ForEach-Object { $_.Height } | Measure-Object -Maximum).Maximum * 2 + 116
    $cv2 = New-Canvas -W $sw -H $sh
    $g2 = $cv2.G
    Draw-Text $g2 '真机屏幕旁证（同一纯色壁纸、150%、同组图标；上=旧 下=新）' $UiB $Ink 24 14
    $yy = 56
    $i = 0
    foreach ($s in $shots) {
        Draw-Text $g2 $(if ($s.Label -eq 'old') { 'v0.0.3' } else { 'feat/icon-pipeline' }) $Mono $InkDim 24 ($yy - 18)
        $g2.DrawImage($imgs[$i], 24, $yy, $imgs[$i].Width, $imgs[$i].Height)
        $yy += $imgs[$i].Height + 40
        $i++
    }
    $g2.Dispose()
    $cv2.Bitmap.Save((Join-Path $Out 'dock-live-onscreen.png'), [System.Drawing.Imaging.ImageFormat]::Png)
    $cv2.Bitmap.Dispose()
    $imgs | ForEach-Object { $_.Dispose() }
}

# ---- 图 3：BMP 源 4× NN 特写 + alpha 灰度 ----
$pick = @(1, 3, 5)
$zoom = 4; $cell = 60
$pz = [int]($cell * $zoom)
$zw = $pick.Count * ($pz * 2 + 34) + 48
$zh = 132 + $pz * 2 + 46
$cv3 = New-Canvas -W $zw -H $zh
$g3 = $cv3.G
Draw-Text $g3 '图标特写 · 单枚图标 60px 窗口（150% 静止态）→ 4× 最近邻；每组左为合成色，右为 alpha 灰度' $UiB $Ink 24 14
Draw-Text $g3 '窗口取面板首行 +12px 起的 60px 带，取自同一张 ULW 位图，不插值。右列为 alpha 灰度：底板不透明故呈白，边缘差异看左列。' $Ui $InkDim 24 38
$col = 0
foreach ($idx in $pick) {
    $xBase = 24 + $col * ($pz * 2 + 34)
    $rowIdx = 0
    foreach ($k in $order) {
        if (-not $frames.ContainsKey($k)) { continue }
        $f = $frames[$k]; $m = $metrics[$k]
        $ic = $m.icons | Where-Object { $_.index -eq $idx }
        # 图标格是"面板不透明后才开始"的一条带：先找面板首行，再下移 12px 取 60px 高窗口
        $panelTop = 0
        for ($yy2 = 0; $yy2 -lt $f.Height; $yy2++) {
            $op = 0
            for ($xx2 = 0; $xx2 -lt $f.Width; $xx2 += 3) { if ($f.Raw[(($yy2 * $f.Width) + $xx2) * 4 + 3] -gt 200) { $op++ } }
            if ($op -gt ($f.Width / 3) * 0.5) { $panelTop = $yy2; break }
        }
        $srcX = [int][Math]::Max(0, [Math]::Min($f.Width - $cell, $ic.cellLeft + ($m.icon - $cell) / 2))
        $srcY = [int][Math]::Max(0, [Math]::Min($f.Height - $cell, $panelTop + 12))
        $yBase = 88 + $rowIdx * ($pz + 30)
        $g3.InterpolationMode = 'NearestNeighbor'
        $g3.PixelOffsetMode = 'Half'
        $dst = [System.Drawing.Rectangle]::new([int]$xBase, [int]$yBase, $pz, $pz)
        $src = [System.Drawing.Rectangle]::new($srcX, $srcY, [int]$cell, [int]$cell)
        $g3.DrawImage($f.Bitmap, $dst, $src, [System.Drawing.GraphicsUnit]::Pixel)
        # alpha 灰度：按字节拼 32bpp 位图（逐像素 SetPixel 在 34 万次时慢到不可用）
        $ab = [System.Drawing.Bitmap]::new($pz, $pz, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $buf = New-Object byte[] ($pz * $pz * 4)
        for ($ay = 0; $ay -lt $pz; $ay++) {
            $sy = $srcY + [int][Math]::Floor($ay / $zoom)
            for ($ax = 0; $ax -lt $pz; $ax++) {
                $sx = $srcX + [int][Math]::Floor($ax / $zoom)
                $a = if ($sx -lt $f.Width -and $sy -lt $f.Height) { Get-AlphaAt $f $sx $sy } else { 0 }
                $o = (($ay * $pz) + $ax) * 4
                $buf[$o] = $a; $buf[$o + 1] = $a; $buf[$o + 2] = $a; $buf[$o + 3] = 255
            }
        }
        $r = [System.Drawing.Rectangle]::new(0, 0, $pz, $pz)
        $ad = $ab.LockBits($r, [System.Drawing.Imaging.ImageLockMode]::WriteOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        [Runtime.InteropServices.Marshal]::Copy($buf, 0, $ad.Scan0, $buf.Length)
        $ab.UnlockBits($ad)
        $g3.DrawImage($ab, $xBase + $pz + 10, $yBase, $pz, $pz)
        $ab.Dispose()
        Draw-Text $g3 $(if ($k -eq 'old') { 'old' } else { 'new' }) $Mono $(if ($k -eq 'new') { $Accent } else { $InkDim }) $xBase ($yBase - 17)
        $rowIdx++
    }
    $names = @('', 'notepad', '', 'powershell', '', 'SystemSettings')
    Draw-Text $g3 $names[$idx] $Ui $Ink $xBase ($zh - 26)
    $col++
}
$g3.Dispose()
$cv3.Bitmap.Save((Join-Path $Out 'dock-live-zoom.png'), [System.Drawing.Imaging.ImageFormat]::Png)
$cv3.Bitmap.Dispose()

# ---- json ----
$json = [pscustomobject]@{
    generatedAt = (Get-Date).ToString('o')
    displayDpi = 144
    wallpaperDuringCapture = '#202226 (solid, restored after)'
    wallpaperRestoredTo = $wall.Saved
    versions = @($captures | ForEach-Object {
            [pscustomobject]@{ label = $_.Label; exe = $_.Exe; sizeBytes = $_.Size; version = $_.Version; dump = $_.Dump; onscreen = $_.Shot }
        })
    metrics = @($metrics.Values)
    artifacts = @{
        comparison = $p1
        onscreen = (Join-Path $Out 'dock-live-onscreen.png')
        zoom = (Join-Path $Out 'dock-live-zoom.png')
    }
}
$json | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $Out 'dock-live.json') -Encoding utf8

foreach ($f in $frames.Values) { $f.Bitmap.Dispose() }
$Ui.Dispose(); $UiB.Dispose(); $Mono.Dispose(); $rulePen.Dispose()

"OK: $p1"
"OK: " + (Join-Path $Out 'dock-live-zoom.png')
if ($shots.Count -ge 2) { "OK: " + (Join-Path $Out 'dock-live-onscreen.png') }