# dock-probe.ps1 —— Dock 真机像素探针（v0.0.3）
#
# 为什么不用 cu.screenshot()：在本机（VIBEBOOK）它抓到的是空桌面（只有壁纸和任务栏），
# 拿它验收像素会得出"Dock 不存在"的假结论，也会漏掉"其实画了"的假阳性。
# 这里一律走 GDI `Graphics.CopyFromScreen` 抓真实桌面，并且**跟 Dock 启动前的同一区域做差分**，
# 用"和基线不同的像素占比"代替"非透明像素"（屏幕截图没有 alpha 通道）。
#
# 判据（对应 P0 逐条）：
#   1. Dock 窗口存在、可见、未 cloaked；
#   2. dock rect 与显示器相交、且底边在任务栏让位后的底边之上（P0 ①）；
#   3. 启动 ≤2 s 内 dock rect 内已出现像素（P0 ④「启动 2 秒内必须可见」）；
#   4. dock rect 内与基线的差异像素占比 > 30%（P0 ④「非透明像素占比 > 30%」）；
#   5. 面板横带与图标列、指示点行都能在差分图上找到（P0 ④）。
#
# 用法：
#   pwsh -NoProfile -File tools\qa\dock-probe.ps1 [-Exe target\release\isled.exe] [-Out target\qa-probe] [-WaitSec 6]

[CmdletBinding()]
param(
    [string]$Exe = 'target\release\isled.exe',
    [string]$Out = 'target\qa-probe',
    [int]$WaitSec = 6,
    [switch]$KeepRunning
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing.Common

if (-not ('QaNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class QaNative {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rc);
    [DllImport("user32.dll")] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int idx);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hWnd, int attr, out int val, int size);
    [DllImport("user32.dll")] public static extern IntPtr MonitorFromWindow(IntPtr hWnd, int flags);

    [StructLayout(LayoutKind.Sequential)]
    public struct MONITORINFO { public int cbSize; public RECT rcMonitor; public RECT rcWork; public int dwFlags; }

    [DllImport("user32.dll")] public static extern bool GetMonitorInfoW(IntPtr mon, ref MONITORINFO mi);

    public static IntPtr FindWindowByClassAndPid(string cls, uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint wp; GetWindowThreadProcessId(h, out wp);
            if (wp != pid) return true;
            var sb = new StringBuilder(256);
            GetClassNameW(h, sb, 256);
            if (sb.ToString() == cls) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static bool IsCloaked(IntPtr h) {
        int v = 0;
        int hr = DwmGetWindowAttribute(h, 14 /* DWMWA_CLOAKED */, out v, 4);
        return hr == 0 && v != 0;
    }

    public static MONITORINFO MonitorOf(IntPtr h) {
        var mi = new MONITORINFO();
        mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
        IntPtr mon = MonitorFromWindow(h, 2 /* NEAREST */);
        if (mon == IntPtr.Zero || !GetMonitorInfoW(mon, ref mi)) { mi.cbSize = 0; }
        return mi;
    }
}
'@
}

# 探针自己也要 per-monitor v2，否则 CopyFromScreen 的坐标会被系统虚化
[void][QaNative]::SetProcessDpiAwarenessContext([IntPtr](-4))

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $repo
$exePath = (Resolve-Path $Exe).Path
if (-not (Test-Path $Out)) { New-Item -ItemType Directory -Path $Out -Force | Out-Null }
$Out = (Resolve-Path $Out).Path

function Capture-Screen {
    $b = New-Object System.Drawing.Bitmap([QaNative]::GetSystemMetrics(78), [QaNative]::GetSystemMetrics(79))
    $g = [System.Drawing.Graphics]::FromImage($b)
    $g.CopyFromScreen(0, 0, 0, 0, $b.Size)
    $g.Dispose()
    return $b
}

function Get-DockRow($procId, $cls) {
    return [QaNative]::FindWindowByClassAndPid($cls, [uint32]$procId)
}

# --- 1. 干净起步 -------------------------------------------------------------
$existing = Get-Process -Name 'isled' -ErrorAction SilentlyContinue
if ($existing) { $existing | Stop-Process -Force; Start-Sleep -Milliseconds 400 }

Write-Host '[1/6] 抓基线（Dock 未运行）'
$baseline = Capture-Screen
$baseline.Save((Join-Path $Out 'baseline.png'), [System.Drawing.Imaging.ImageFormat]::Png)

Write-Host "[2/6] 启动 $exePath"
$errFile = Join-Path $Out 'stderr.txt'
$outFile = Join-Path $Out 'stdout.txt'
$dumpFile = Join-Path $Out 'dock-surface.bmp'
$env:ISLEDESK_DOCK_DUMP = $dumpFile
$env:ISLEDESK_DOCK_TRACE = '1'
$p = Start-Process -FilePath $exePath -ArgumentList '--no-tray', '--verbose' `
    -RedirectStandardError $errFile -RedirectStandardOutput $outFile -PassThru -WindowStyle Hidden
$started = Get-Date

# --- 2. 等 Dock 第一批像素（2 s 判据） ---------------------------------------
$cls = 'IsleDesk.Dock.Window'
$hwnd = [IntPtr]::Zero
$firstPixelMs = -1
$shot = $null
while (((Get-Date) - $started).TotalSeconds -lt $WaitSec) {
    if ($hwnd -eq [IntPtr]::Zero) { $hwnd = Get-DockRow $p.Id $cls }
    if ($hwnd -ne [IntPtr]::Zero) {
        Start-Sleep -Milliseconds 120
        $shot = Capture-Screen
        $rc = New-Object QaNative+RECT
        [void][QaNative]::GetWindowRect($hwnd, [ref]$rc)
        $diff = 0; $total = 0
        if ($rc.Right -gt $rc.Left -and $rc.Bottom -gt $rc.Top) {
            for ($y = $rc.Top; $y -lt $rc.Bottom; $y += 2) {
                for ($x = $rc.Left; $x -lt $rc.Right; $x += 2) {
                    if ($x -lt 0 -or $y -lt 0 -or $x -ge $shot.Width -or $y -ge $shot.Height) { continue }
                    $total++
                    $a = $baseline.GetPixel($x, $y); $b = $shot.GetPixel($x, $y)
                    if ([math]::Abs($a.R - $b.R) + [math]::Abs($a.G - $b.G) + [math]::Abs($a.B - $b.B) -gt 18) { $diff++ }
                }
            }
        }
        if ($total -gt 0 -and ($diff / $total) -gt 0.02) {
            $firstPixelMs = [int]((Get-Date) - $started).TotalMilliseconds
            break
        }
        $shot.Dispose(); $shot = $null
    } else {
        Start-Sleep -Milliseconds 100
    }
}
if ($null -eq $shot) { $shot = Capture-Screen }
$shot.Save((Join-Path $Out 'live-full.png'), [System.Drawing.Imaging.ImageFormat]::Png)

# --- 3. 读回窗口/几何 --------------------------------------------------------
$rc = New-Object QaNative+RECT
$hasRect = $false
if ($hwnd -ne [IntPtr]::Zero) { $hasRect = [QaNative]::GetWindowRect($hwnd, [ref]$rc) }
$visible = $hwnd -ne [IntPtr]::Zero -and [QaNative]::IsWindowVisible($hwnd)
$cloaked = $hwnd -ne [IntPtr]::Zero -and [QaNative]::IsCloaked($hwnd)
$mon = [QaNative]::MonitorOf($hwnd)
$monRect = if ($mon.cbSize -ne 0) { $mon.rcMonitor } else { New-Object QaNative+RECT }
$workRect = if ($mon.cbSize -ne 0) { $mon.rcWork } else { New-Object QaNative+RECT }

$tray = [QaNative]::FindWindowW('Shell_TrayWnd', $null)
$trayRect = New-Object QaNative+RECT
$hasTray = $tray -ne [IntPtr]::Zero -and [QaNative]::GetWindowRect($tray, [ref]$trayRect)
$dpi = 96
try {
    $dc = [System.Drawing.Graphics]::FromHwnd([IntPtr]::Zero)
    $dpi = [int][math]::Round($dc.DpiX); $dc.Dispose()
} catch { }

# --- 4. dock 矩形内差分统计 ---------------------------------------------------
$dockW = [math]::Max(0, $rc.Right - $rc.Left)
$dockH = [math]::Max(0, $rc.Bottom - $rc.Top)
$diffRatio = 0.0
$rowDiff = @{}
$colDiff = @{}
if ($dockW -gt 0 -and $dockH -gt 0) {
    $diff = 0; $total = 0
    for ($y = $rc.Top; $y -lt $rc.Bottom; $y++) {
        for ($x = $rc.Left; $x -lt $rc.Right; $x++) {
            if ($x -lt 0 -or $y -lt 0 -or $x -ge $shot.Width -or $y -ge $shot.Height) { continue }
            $total++
            $a = $baseline.GetPixel($x, $y); $b = $shot.GetPixel($x, $y)
            if ([math]::Abs($a.R - $b.R) + [math]::Abs($a.G - $b.G) + [math]::Abs($a.B - $b.B) -gt 18) {
                $diff++
                $ry = $y - $rc.Top; $rx = $x - $rc.Left
                $rowDiff[$ry] = 1 + [int]$rowDiff[$ry]
                $colDiff[$rx] = 1 + [int]$colDiff[$rx]
            }
        }
    }
    if ($total -gt 0) { $diffRatio = $diff / $total }
}

# 逐行/逐列覆盖：面板横带（差异行数 ≥ 40% 行高）与图标列（差异列数 ≥ 30% 宽度）
$rowsHit = $rowDiff.Keys.Count
$colsHit = $colDiff.Keys.Count
$panelBandOk = $dockH -gt 0 -and ($rowsHit / $dockH) -ge 0.40
$iconColsOk = $dockW -gt 0 -and ($colsHit / $dockW) -ge 0.30

# 指示点行：面板底部附近应有一行差异像素（点比图标小，覆盖率不高但必须存在）
$dotRowOk = $false
for ($band = 0.55; $band -le 0.95; $band += 0.05) {
    $ry = [int]($dockH * $band)
    if ($rowDiff.ContainsKey($ry) -and $rowDiff[$ry] -ge 3) { $dotRowOk = $true; break }
}

# --- 5. 结构核对：ULW 源位图 -------------------------------------------------
$bmpInfo = 'no dump'
$bmpPath = $dumpFile
if (Test-Path $bmpPath) {
    $bytes = [IO.File]::ReadAllBytes($bmpPath)
    $w = [BitConverter]::ToInt32($bytes, 18); $h = [BitConverter]::ToInt32($bytes, 22)
    $dataOff = [BitConverter]::ToInt32($bytes, 10)
    $opaque = 0; $colors = @{}; $minX = 99999; $maxX = -1; $minY = 99999; $maxY = -1
    for ($y = 0; $y -lt [math]::Abs($h); $y++) {
        for ($x = 0; $x -lt $w; $x++) {
            $o = $dataOff + (($y * $w) + $x) * 4
            $a = $bytes[$o + 3]
            if ($a -gt 8) {
                $opaque++
                if ($x -lt $minX) { $minX = $x }; if ($x -gt $maxX) { $maxX = $x }
                if ($y -lt $minY) { $minY = $y }; if ($y -gt $maxY) { $maxY = $y }
                $colors["$($bytes[$o]),$($bytes[$o+1]),$($bytes[$o+2])"] = 1
            }
        }
    }
    $bmpInfo = "$w x $([math]::Abs($h)) / opaque=$opaque / colors=$($colors.Keys.Count) / alphaBBox=($minX,$minY)-($maxX,$maxY)"
}

$checks = [ordered]@{}
$checks['window_exists'] = ($hwnd -ne [IntPtr]::Zero)
$checks['window_visible'] = $visible
$checks['not_cloaked'] = -not $cloaked
$checks['rect_inside_monitor'] = $hasRect -and $rc.Left -ge $monRect.Left -and $rc.Top -ge $monRect.Top -and $rc.Right -le $monRect.Right -and $rc.Bottom -le $monRect.Bottom
$checks['above_taskbar'] = (-not $hasTray) -or ($rc.Bottom -le $trayRect.Top) -or ($rc.Bottom -le $monRect.Bottom - 48 * $dpi / 96)
$checks['visible_within_2s'] = ($firstPixelMs -ge 0 -and $firstPixelMs -le 2000)
$checks['diff_ratio_gt_30pct'] = ($diffRatio -gt 0.30)
$checks['panel_band_present'] = $panelBandOk
$checks['icon_cols_present'] = $iconColsOk
$checks['indicator_row_present'] = $dotRowOk

Write-Host ''
Write-Host '================ Dock 像素探针 ================'
Write-Host ("hwnd=0x{0:X}  pid={1}  visible={2}  cloaked={3}" -f [int64]$hwnd, $p.Id, $visible, $cloaked)
Write-Host ("dock rect = ({0},{1})-({2},{3})  {4}x{5}" -f $rc.Left, $rc.Top, $rc.Right, $rc.Bottom, $dockW, $dockH)
Write-Host ("monitor   = ({0},{1})-({2},{3})  work=({4},{5})-({6},{7})  dpi={8}" -f $monRect.Left, $monRect.Top, $monRect.Right, $monRect.Bottom, $workRect.Left, $workRect.Top, $workRect.Right, $workRect.Bottom, $dpi)
if ($hasTray) { Write-Host ("taskbar   = ({0},{1})-({2},{3})" -f $trayRect.Left, $trayRect.Top, $trayRect.Right, $trayRect.Bottom) }
Write-Host ("首帧像素延迟 = {0} ms" -f $firstPixelMs)
Write-Host ("差异像素占比 = {1:P1}  命中行 {2}/{3}  命中列 {4}/{5}" -f 0, $diffRatio, $rowsHit, $dockH, $colsHit, $dockW)
Write-Host ("ULW 源位图: {0}" -f $bmpInfo)
Write-Host '----------------------------------------------'
$fail = 0
foreach ($k in $checks.Keys) {
    $v = $checks[$k]
    if (-not $v) { $fail++ }
    Write-Host ("[{0}] {1}" -f $(if ($v) { 'PASS' } else { 'FAIL' }), $k)
}
Write-Host ("{0} passed, {1} failed, {2} total" -f ($checks.Count - $fail), $fail, $checks.Count)
Write-Host '=============================================='
Write-Host ("证据目录: {0}" -f $Out)

if (-not $KeepRunning) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
Remove-Item Env:\ISLEDESK_DOCK_DUMP -ErrorAction SilentlyContinue
if ($fail -gt 0) { exit 1 } else { exit 0 }