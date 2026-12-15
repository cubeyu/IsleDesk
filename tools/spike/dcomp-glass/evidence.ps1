param([int]$Seconds = 150)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class W3 {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
"@
[void][W3]::SetProcessDPIAware()
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$OutDir = "$root\..\..\..\target\muelle-glass"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$Exe = "$root\target\release\muelle_glass.exe"

$win = [System.Drawing.Rectangle]::new(908, 1147, 743, 233)

function Grab([System.Drawing.Rectangle]$r, [string]$path) {
  $bmp = [System.Drawing.Bitmap]::new($r.Width, $r.Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($r.X, $r.Y, 0, 0, $bmp.Size)
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  return $path
}
function Mean([System.Drawing.Rectangle]$r) {
  $bmp = [System.Drawing.Bitmap]::new($r.Width, $r.Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($r.X, $r.Y, 0, 0, $bmp.Size)
  $g.Dispose()
  $sum = 0.0; $n = 0
  for ($y = 0; $y -lt $bmp.Height; $y += 2) { for ($x = 0; $x -lt $bmp.Width; $x += 2) {
      $c = $bmp.GetPixel($x, $y); $sum += 0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B; $n++ } }
  $bmp.Dispose()
  return [math]::Round($sum / $n, 2)
}

$proc = Start-Process $Exe -ArgumentList "$Seconds", "60" -PassThru -RedirectStandardOutput "$OutDir\ev.log" -RedirectStandardError "$OutDir\ev.err"
Start-Sleep -Milliseconds 2000
if ($proc.HasExited) { "EXITED early: $((Get-Content "$OutDir\ev.err" -Raw))"; exit 1 }
$hwnd = $proc.MainWindowHandle
"hwnd=0x{0:X8}" -f $hwnd

# full-screen WGC frame (DWM-composited, includes the DComp window)
$wg = "$root\..\..\wgcap\target\release\wgcap.exe"
if (Test-Path $wg) {
  & $wg --monitor --out "$OutDir\wgc-full.png" --json "$OutDir\wgc-full.json" | Out-String
} else { "wgcap missing at $wg" }

$desktopShot = Grab $win "$OutDir\glass-desktop.png"
"desktop capture mean=$((Mean $win)) file=$desktopShot"

# two-tone host: dark left / white right, split at x=1280 (inside the plate)
Remove-Item "$env:TEMP\white-host.hwnd" -ErrorAction SilentlyContinue
$hostP = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-File', "$root\white-host.ps1", '-X', '700', '-Y', '980', '-W', '1160', '-H', '460', '-Color', '#0D0D0D', '-Color2', '#FFFFFF'
Start-Sleep -Milliseconds 2500
$liveShot = Grab $win "$OutDir\glass-live.png"
$leftRect = [System.Drawing.Rectangle]::new(948, 1187, 300, 153)
$rightRect = [System.Drawing.Rectangle]::new(1311, 1187, 300, 153)
$lm = Mean $leftRect; $rm = Mean $rightRect
"live: left(dark host)=$lm right(white host)=$rm delta=$([math]::Round($rm - $lm, 2)) file=$liveShot"

# blur check: the brightest column should sit right at the split and fade over ~tens of px
$bmp = [System.Drawing.Bitmap]::new($win.Width, $win.Height)
$g = [System.Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($win.X, $win.Y, 0, 0, $bmp.Size); $g.Dispose()
$row = 116
$cols = @()
foreach ($x in 330, 350, 360, 365, 370, 372, 375, 380, 390, 410, 430) {
  $c = $bmp.GetPixel($x, $row)
  $cols += "$x=$([math]::Round(0.299*$c.R+0.587*$c.G+0.114*$c.B,1))"
}
$bmp.Dispose()
"blur ramp across split (x=372 is the boundary): $($cols -join '  ')"
$rowsSpan = 0

$hostP.Kill()
Start-Sleep -Milliseconds 600

# idle CPU 10 s with a static backdrop
$proc.Refresh(); $c0 = $proc.CPU
Start-Sleep -Seconds 10
$proc.Refresh(); $d = $proc.CPU - $c0
$idle = [math]::Round(100.0 * $d / 10.0, 2)
$ws = [math]::Round($proc.WorkingSet64 / 1MB, 2)
"CRITERION2 idle10s cpu=$idle% ws=$ws MB"

$r = [W3+RECT]::new()
$ok = [W3]::SetWindowPos($hwnd, [IntPtr]::new(-1), 1068, 1087, $win.Width, $win.Height, 0x0000)
[void][W3]::GetWindowRect($hwnd, [ref]$r)
$hit = [W3]::WindowFromPoint([int](($r.L + $r.R) / 2), [int](($r.T + $r.B) / 2))
$sb = [System.Text.StringBuilder]::new(256); [void][W3]::GetClassName($hit, $sb, 256)
"CRITERION3 setwindowpos=$ok rect=$($r.L),$($r.T),$($r.R),$($r.B) windowfrompoint=0x{0:X8} class='{1}' match={2}" -f [int64]$hit, $sb.ToString(), ($hit -eq $hwnd)
Grab ([System.Drawing.Rectangle]::new($r.L, $r.T, $win.Width, $win.Height)) "$OutDir\glass-moved.png" | Out-Null

$posted = [W3]::PostMessage($hwnd, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
$exited = $proc.WaitForExit(5000)
"CRITERION3 quit posted=$posted exited=$exited"
if (-not $exited) { $proc.Kill() }
"JSON {`"left_dark`":$lm,`"right_white`":$rm,`"delta`":$([math]::Round($rm - $lm, 2)),`"idle`":$idle,`"ws_mb`":$ws,`"quit`":$exited}"