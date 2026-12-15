param(
  [int]$Seconds = 90,
  [string]$OutDir = "",
  [string]$Exe = ""
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(int x, int y);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint flags);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
"@
[void][W]::SetProcessDPIAware()

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = "$root\target\release\muelle_glass.exe" }
if ([string]::IsNullOrWhiteSpace($OutDir)) { $OutDir = "$root\..\..\..\target\muelle-glass" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$win = [pscustomobject]@{ X = 908; Y = 1147; W = 743; H = 233 }
$inner = [System.Drawing.Rectangle]::new($win.X + 40, $win.Y + 40, $win.W - 80, $win.H - 80)

function Sample([System.Drawing.Rectangle]$r, [string]$path) {
  $bmp = [System.Drawing.Bitmap]::new($r.Width, $r.Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($r.X, $r.Y, 0, 0, $bmp.Size)
  $g.Dispose()
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $sum = 0.0; $n = 0; $mx = 0.0
  for ($y = 0; $y -lt $bmp.Height; $y += 3) {
    for ($x = 0; $x -lt $bmp.Width; $x += 3) {
      $c = $bmp.GetPixel($x, $y)
      $l = 0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B
      $sum += $l; $n++
      if ($l -gt $mx) { $mx = $l }
    }
  }
  $bmp.Dispose()
  [pscustomobject]@{ mean = [math]::Round($sum / $n, 2); max = [math]::Round($mx, 2); path = $path }
}

$proc = Start-Process $Exe -ArgumentList "$Seconds", "60" -PassThru -RedirectStandardOutput "$OutDir\muelle.log" -RedirectStandardError "$OutDir\muelle.err"
Start-Sleep -Milliseconds 2000
if ($proc.HasExited) { "EXITED early: $((Get-Content "$OutDir\muelle.err" -Raw))"; exit 1 }
$hwnd = $proc.MainWindowHandle
"hwnd=0x{0:X8}" -f $hwnd

$before = Sample $inner "$OutDir\c1-plain.png"
"before mean=$($before.mean) max=$($before.max)"

Remove-Item "$env:TEMP\white-host.hwnd" -ErrorAction SilentlyContinue
$writer = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-File', "$root\white-host.ps1", '-X', '700', '-Y', '1000', '-W', '1150', '-H', '440'
Start-Sleep -Milliseconds 2500
$whiteHwnd = if (Test-Path "$env:TEMP\white-host.hwnd") { (Get-Content "$env:TEMP\white-host.hwnd").Trim() } else { "0x0" }
$r = [W+RECT]::new()
[void][W]::GetWindowRect([IntPtr]::new([Convert]::ToInt64($whiteHwnd, 16)), [ref]$r)
"white-host hwnd=$whiteHwnd rect=$($r.L),$($r.T),$($r.R),$($r.B)  covers_inner=$(($r.L -le $inner.X) -and ($r.R -ge ($inner.X + $inner.W)) -and ($r.T -le $inner.Y) -and ($r.B -ge ($inner.Y + $inner.H)))"

$after = Sample $inner "$OutDir\c1-white.png"
"after  mean=$($after.mean) max=$($after.max)"
$delta = [math]::Round($after.mean - $before.mean, 2)
"CRITERION1 delta=$delta  ($($before.mean) -> $($after.mean))"

$proc.Refresh(); $c0 = $proc.CPU
Start-Sleep -Seconds 10
$proc.Refresh(); $d = $proc.CPU - $c0
$idleWithWhite = [math]::Round(100.0 * $d / 10.0, 2)
$ws = [math]::Round($proc.WorkingSet64 / 1MB, 2)
"CRITERION2 idle10s-with-white cpu=$idleWithWhite% ws=$ws MB"

$writer.Kill()
Start-Sleep -Milliseconds 1000
$proc.Refresh(); $c0 = $proc.CPU
Start-Sleep -Seconds 10
$proc.Refresh(); $d = $proc.CPU - $c0
$idle = [math]::Round(100.0 * $d / 10.0, 2)
"CRITERION2 idle10s-plain cpu=$idle% ws=$ws MB"

$ok = [W]::SetWindowPos($hwnd, [IntPtr]::Zero, 1068, 1087, $win.W, $win.H, 0x0004)
[void][W]::GetWindowRect($hwnd, [ref]$r)
"CRITERION3 setwindowpos=$ok rect=$($r.L),$($r.T),$($r.R),$($r.B)"

$cx = [int](($r.L + $r.R) / 2); $cy = [int](($r.T + $r.B) / 2)
$hit = [W]::WindowFromPoint($cx, $cy)
$hitRoot = [W]::GetAncestor($hit, 2)
$sb = [System.Text.StringBuilder]::new(256)
[void][W]::GetClassName($hit, $sb, 256)
$cls = $sb.ToString()
$sb2 = [System.Text.StringBuilder]::new(256)
[void][W]::GetWindowText($hit, $sb2, 256)
"CRITERION3 windowfrompoint at $cx,$cy -> 0x{0:X8} class='{1}' title='{2}' root=0x{3:X8} match={4}" -f [int64]$hit, $cls, $sb2.ToString(), [int64]$hitRoot, ($hit -eq $hwnd)

$posted = [W]::PostMessage($hwnd, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
$exited = $proc.WaitForExit(5000)
"CRITERION3 quit posted=$posted exited=$exited"
if (-not $exited) { $proc.Kill(); "killed" }

"JSON {`"before`":$($before.mean),`"after`":$($after.mean),`"delta`":$delta,`"idle_plain`":$idle,`"idle_with_white`":$idleWithWhite,`"ws_mb`":$ws,`"quit`":$exited}"