# probe-hover.ps1 —— 真鼠标悬停验收（DPI 感知！不用 cu.screenshot）
# 本脚本自己先设 PER_MONITOR_AWARE_V2，再 SetCursorPos + GetCursorPos 复核 + CopyFromScreen 像素比对。
# 为什么必须感知：DPI 不感知的进程调用 SetCursorPos，坐标会被系统按缩放虚拟化，
# 150% 下 1242 实际落到 1863——"鼠标移上去了"是假的，Dock 当然不放大。
[CmdletBinding()]
param(
    [string]$Exe = 'target\release\isled.exe',
    [string]$Out = 'target\qa-hover',
    [int]$Index = 2,
    [int]$WaitMs = 900
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing.Common
# 差分与亮度都走 pixscan.psm1（第一百零八批收口）：这里只负责抓屏、挪指针、写证据。
# 老写法用 Bitmap.GetPixel() 逐点取两次再比，rect 是 1020×136 时一帧要几十万次托管调用；
# 现在一次 LockBits 拷成 BGRA 缓冲，比较与亮度都落在编译过的 C# 里。
Import-Module (Join-Path $PSScriptRoot 'pixscan.psm1') -Force

if (-not ('HoverNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class HoverNative {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT rc);
    public static IntPtr Find(string cls) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            var sb = new StringBuilder(256);
            GetClassNameW(h, sb, 256);
            if (sb.ToString() == cls) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@
}
[void][HoverNative]::SetProcessDpiAwarenessContext([IntPtr](-4))   # PER_MONITOR_AWARE_V2

function Get-BgraBuffer {
    param([System.Drawing.Bitmap]$Bitmap)
    $bits = [System.Drawing.Image]::GetPixelFormatSize($Bitmap.PixelFormat)
    if ($bits -ne 32) { throw "抓到的位图不是 32bpp（$($Bitmap.PixelFormat)），逐像素比会错位" }
    $rect = New-Object System.Drawing.Rectangle(0, 0, $Bitmap.Width, $Bitmap.Height)
    $data = $Bitmap.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, $Bitmap.PixelFormat)
    try {
        $len = $data.Stride * $Bitmap.Height
        $buf = [byte[]]::new($len)
        [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $buf, 0, $len)
        return [pscustomobject]@{ Bytes = $buf; Stride = $data.Stride; Width = $Bitmap.Width; Height = $Bitmap.Height }
    } finally {
        $Bitmap.UnlockBits($data)
    }
}

# 抓一帧存 PNG（留证），同时把像素拷成 BGRA 缓冲交给判据。
function Shot([string]$path, $rect) {
    $w = $rect.Right - $rect.Left; $h = $rect.Bottom - $rect.Top
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size $w, $h))
    $g.Dispose()
    $buf = Get-BgraBuffer -Bitmap $bmp
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    return $buf
}

New-Item -ItemType Directory -Force -Path $Out | Out-Null
Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force
for ($i = 0; $i -lt 40; $i++) { if (-not (Get-Process isled -ErrorAction SilentlyContinue)) { break }; Start-Sleep -Milliseconds 150 }

# 先把指针挪到远处，保证基线是"未悬停"
[void][HoverNative]::SetCursorPos(40, 40)
Start-Sleep -Milliseconds 300

$p = Start-Process -FilePath $Exe -ArgumentList '--no-tray', '--verbose' -PassThru -WindowStyle Hidden
Start-Sleep -Seconds 4

$hwnd = [HoverNative]::Find('IsleDesk.Dock.Window')
if ($hwnd -eq [IntPtr]::Zero) { Write-Host '找不到 Dock 窗口'; exit 1 }
$rc = New-Object HoverNative+RECT
[void][HoverNative]::GetWindowRect($hwnd, [ref]$rc)
Write-Host ("dock rect = ({0},{1})-({2},{3})" -f $rc.Left, $rc.Top, $rc.Right, $rc.Bottom)

# 图标格中心：面板 18px 边距 + 12px 内边距 + 第 i 格（槽宽=图标+间距）
$dpi = 144.0
$px = { param($dip) [int][Math]::Round($dip * $dpi / 96.0) }
$shadow = & $px 12
$pad = & $px 8
$icon = & $px 40
$gap = & $px 10
$slot = $icon + $gap
$thickness = & $px 64
$indicator = & $px 8
$dotGap = & $px 3
$panelBottom = $rc.Top + $shadow + $thickness
$cy = $panelBottom - $pad - $indicator - $dotGap - [int]($icon / 2)
$cx = $rc.Left + $shadow + $pad + ($Index * $slot) + ($icon / 2)
# 窗口右侧可能还有 overflow 余量，命中区以面板为准

$before = Join-Path $Out 'hover-before.png'
$beforeBuf = Shot $before $rc

Write-Host "SetCursorPos($cx,$cy)"
[void][HoverNative]::SetCursorPos($cx, $cy)
Start-Sleep -Milliseconds 120
$pt = New-Object HoverNative+POINT
[void][HoverNative]::GetCursorPos([ref]$pt)
Write-Host ("GetCursorPos 复核 = ({0},{1})  期望 ({2},{3})" -f $pt.X, $pt.Y, $cx, $cy)
Start-Sleep -Milliseconds $WaitMs
$after = Join-Path $Out 'hover-after.png'
$afterBuf = Shot $after $rc

# 逐像素差异（逐通道 >6，与老口径一致；-Mode Channel 才是这一条，和式 18 是 dock-probe 的）
if ($beforeBuf.Width -ne $afterBuf.Width -or $beforeBuf.Height -ne $afterBuf.Height -or $beforeBuf.Stride -ne $afterBuf.Stride) {
    Write-Host ("两帧几何不一致：{0}x{1}/{2} vs {3}x{4}/{5}" -f $beforeBuf.Width, $beforeBuf.Height, $beforeBuf.Stride, $afterBuf.Width, $afterBuf.Height, $afterBuf.Stride)
    exit 1
}
$diff = Compare-Bgra -Base $beforeBuf.Bytes -Shot $afterBuf.Bytes -Width $beforeBuf.Width -Height $beforeBuf.Height `
    -Stride $beforeBuf.Stride -Mode Channel -Threshold 6
$ratio = 0.0
if ($diff.Total -gt 0) { $ratio = [Math]::Round(100.0 * $diff.Diff / $diff.Total, 2) }
$lumaBefore = (Measure-BgraLuma -Bytes $beforeBuf.Bytes -Width $beforeBuf.Width -Height $beforeBuf.Height -Stride $beforeBuf.Stride -Step 2).Mean
$lumaAfter = (Measure-BgraLuma -Bytes $afterBuf.Bytes -Width $afterBuf.Width -Height $afterBuf.Height -Stride $afterBuf.Stride -Step 2).Mean
Write-Host ("差异像素 {0}/{1} = {2}%  亮度 前 {3} / 后 {4}" -f $diff.Diff, $diff.Total, $ratio, $lumaBefore, $lumaAfter)

$log = Join-Path $env:APPDATA 'IsleDesk\isled.log'
$tail = Get-Content $log -Tail 40 | Select-String -Pattern '指针|开始放大|放大到位' | ForEach-Object { $_.Line }
Write-Host '--- 日志 ---'; $tail | ForEach-Object { Write-Host $_ }

& $Exe --quit | Out-Null
Start-Sleep -Milliseconds 900
if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
[void][HoverNative]::SetCursorPos(40, 40)

if ($ratio -ge 3.0) { Write-Host "[PASS] 真鼠标悬停改变像素 $ratio%"; exit 0 }
Write-Host "[FAIL] 真鼠标悬停几乎没改变像素（$ratio%）"; exit 1