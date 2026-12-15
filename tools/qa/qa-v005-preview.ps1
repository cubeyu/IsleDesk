# qa-v005-preview.ps1 —— Dock 悬停预览真机取证
#
# 流程：恢复记事本 → 起本次 release 构建（FORCE_HOVER=1）→ 等预览弹出 →
# DPI 感知 CopyFromScreen 全屏落盘 preview-on.png，并裁出预览窗存 preview-on-crop.png。
# 判据：裁剪区内不是平滑渐变底板，而是源窗口的真实画面（多色/边缘/文字亮度分布）。
[CmdletBinding()]
param(
    [string]$Repo = 'C:\Users\cubeyu\DoubaoWork\chats\2026-12-15\new-chat\IsleDesk',
    [int]$Hover = 4,
    [int]$WaitMs = 3000
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

if (-not ('QaV005' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class QaV005 {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT rc);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
}
'@
}
[void][QaV005]::SetProcessDpiAwarenessContext([IntPtr](-4))   # PER_MONITOR_AWARE_V2

$out = Join-Path $Repo 'target\qa-v005'
New-Item -ItemType Directory -Force -Path $out | Out-Null

function Find-Window([string]$Class) {
    $found = @()
    [QaV005]::EnumWindows({
        param($h, $l)
        $sb = New-Object System.Text.StringBuilder 256
        [QaV005]::GetClassNameW($h, $sb, 256) | Out-Null
        if ($sb.ToString() -eq $Class) { $found += $h }
        return $true
    }, [IntPtr]::Zero) | Out-Null
    if ($found.Count -gt 0) { return $found[0] }
    return [IntPtr]::Zero
}

# 1. 找已开的 Edge 主窗口作源窗口（Dock 第 4 格 = msedge.exe）。
#    Store Notepad / powershell 消息框 / Explorer 文件夹在本会话里都立不住；
#    Edge 是标准 Win32 顶层窗口（Chrome_WidgetWin_1），映像名 msedge.exe，精确匹配。
function Find-EdgeWindow {
    $col = New-Object System.Collections.ArrayList
    [QaV005]::EnumWindows({
        param($h, $l)
        $wpid = 0
        [QaV005]::GetWindowThreadProcessId($h, [ref]$wpid) | Out-Null
        $p = Get-Process -Id $wpid -ErrorAction SilentlyContinue
        $tb = New-Object System.Text.StringBuilder 256
        [QaV005]::GetWindowTextW($h, $tb, 256) | Out-Null
        $cb = New-Object System.Text.StringBuilder 64
        [QaV005]::GetClassNameW($h, $cb, 64) | Out-Null
        if ($p -and $p.ProcessName -eq 'msedge' -and $cb.ToString() -eq 'Chrome_WidgetWin_1' -and $tb.Length -gt 0) {
            [void]$col.Add($h)
        }
        return $true
    }, [IntPtr]::Zero) | Out-Null
    if ($col.Count -gt 0) { $col[0] } else { [IntPtr]::Zero }
}

$src = Find-EdgeWindow
if ($src -ne [IntPtr]::Zero) {
    [void][QaV005]::ShowWindow($src, 9)   # SW_RESTORE
    [void][QaV005]::SetForegroundWindow($src)
    Start-Sleep -Milliseconds 600
    $rc = New-Object QaV005+RECT
    [void][QaV005]::GetWindowRect($src, [ref]$rc)
    Write-Host ("source rect = ({0},{1})-({2},{3}) iconic={4} visible={5}" -f $rc.Left, $rc.Top, $rc.Right, $rc.Bottom, [QaV005]::IsIconic($src), [QaV005]::IsWindowVisible($src))
} else {
    Write-Warning '未找到 Edge 主窗口源窗口'
}

# 2. 停掉旧实例，起本次构建。
Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

$env:ISLEDESK_DOCK_FORCE_HOVER = "$Hover"
$env:ISLEDESK_DOCK_PREVIEW_DUMP = Join-Path $out 'preview-backdrop.bmp'
Remove-Item Env:\ISLEDESK_DOCK_PREVIEW -ErrorAction SilentlyContinue

$exe = Join-Path $Repo 'target\release\isled.exe'
$proc = Start-Process -FilePath $exe -ArgumentList '--no-tray', '--verbose' -PassThru -WindowStyle Hidden
Start-Sleep -Milliseconds $WaitMs

# 3. 找预览窗。
$pv = Find-Window 'IsleDesk.DockPreview.Window'
$pvRect = $null
if ($pv -ne [IntPtr]::Zero) {
    $pvRect = New-Object QaV005+RECT
    [void][QaV005]::GetWindowRect($pv, [ref]$pvRect)
    Write-Host ("preview hwnd={0} rect=({1},{2})-({3},{4})" -f $pv, $pvRect.Left, $pvRect.Top, $pvRect.Right, $pvRect.Bottom)
} else {
    Write-Warning '未找到预览窗（IsleDesk.DockPreview.Window）'
}

# 4. 全屏落盘。
$bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$full = Join-Path $out 'preview-on.png'
$bmp.Save($full, [System.Drawing.Imaging.ImageFormat]::Png)

# 5. 裁出预览窗区域并做像素统计。
if ($pvRect -ne $null -and ($pvRect.Right - $pvRect.Left) -gt 8) {
    $cx = $pvRect.Left - $bounds.X
    $cy = $pvRect.Top - $bounds.Y
    $cw = $pvRect.Right - $pvRect.Left
    $ch = $pvRect.Bottom - $pvRect.Top
    $crop = $bmp.Clone((New-Object System.Drawing.Rectangle($cx, $cy, $cw, $ch)), $bmp.PixelFormat)
    $cropPath = Join-Path $out 'preview-on-crop.png'
    $crop.Save($cropPath, [System.Drawing.Imaging.ImageFormat]::Png)

    $sum = 0.0; $n = 0; $min = 255.0; $max = 0.0; $distinct = @{}
    for ($y = 0; $y -lt $crop.Height; $y += 2) {
        for ($x = 0; $x -lt $crop.Width; $x += 2) {
            $c = $crop.GetPixel($x, $y)
            $lum = 0.2126 * $c.R + 0.7152 * $c.G + 0.0722 * $c.B
            $sum += $lum; $n++
            $min = [Math]::Min($min, $lum); $max = [Math]::Max($max, $lum)
            $distinct["$($c.R),$($c.G),$($c.B)"] = $true
        }
    }
    $avg = [Math]::Round($sum / $n, 2)
    Write-Host ("crop stats: avg_luma={0} min={1} max={2} range={3} distinct_colors={4}" -f $avg, $min, $max, ([Math]::Round($max - $min,1)), $distinct.Count)
    $crop.Dispose()
}
$g.Dispose(); $bmp.Dispose()

Write-Host ("isled alive={0} pid={1}" -f (-not $proc.HasExited), $proc.Id)
Write-Host ("shot={0}" -f $full)
