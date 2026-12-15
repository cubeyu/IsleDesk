param([int]$Seconds = 120, [string]$Color = "dark")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class W2 {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtr(IntPtr h, int index);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
}
"@
[void][W2]::SetProcessDPIAware()
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$OutDir = "$root\..\..\..\target\muelle-glass"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$Exe = "$root\target\release\muelle_glass.exe"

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
  [pscustomobject]@{ mean = [math]::Round($sum / $n, 2); max = [math]::Round($mx, 2) }
}

$proc = Start-Process $Exe -ArgumentList "$Seconds", "60" -PassThru -RedirectStandardOutput "$OutDir\m2.log" -RedirectStandardError "$OutDir\m2.err"
Start-Sleep -Milliseconds 2000
if ($proc.HasExited) { "EXITED early: $((Get-Content "$OutDir\m2.err" -Raw))"; exit 1 }
$hwnd = $proc.MainWindowHandle
$r = [W2+RECT]::new(); [void][W2]::GetWindowRect($hwnd, [ref]$r)
$ex = [int64][W2]::GetWindowLongPtr($hwnd, -20)
"hwnd=0x{0:X8} visible={1} exstyle=0x{2:X} topmost={3} rect={4},{5},{6},{7}" -f $hwnd, [W2]::IsWindowVisible($hwnd), $ex, (($ex -band 0x8) -ne 0), $r.L, $r.T, $r.R, $r.B
$sb = [System.Text.StringBuilder]::new(256); [void][W2]::GetClassName($hwnd, $sb, 256)
"class='$($sb.ToString())'"

function HostStart([string]$hexColor) {
  Remove-Item "$env:TEMP\white-host.hwnd" -ErrorAction SilentlyContinue
  $p = Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-File', "$root\white-host.ps1", '-X', '700', '-Y', '980', '-W', '1160', '-H', '460', '-Color', $hexColor
  Start-Sleep -Milliseconds 2500
  return $p
}

$darkP = HostStart '#0D0D0D'
$darkSample = Sample $inner "$OutDir\c1-dark.png"
"dark   mean=$($darkSample.mean) max=$($darkSample.max)"
# idle CPU with a static dark backdrop behind (10 s)
$proc.Refresh(); $c0 = $proc.CPU
Start-Sleep -Seconds 10
$proc.Refresh(); $d = $proc.CPU - $c0
$idleDark = [math]::Round(100.0 * $d / 10.0, 2)
$ws = [math]::Round($proc.WorkingSet64 / 1MB, 2)
"CRITERION2 idle10s cpu=$idleDark% ws=$ws MB"
$darkP.Kill()

$whiteP = HostStart '#FFFFFF'
$whiteSample = Sample $inner "$OutDir\c1-white.png"
"white  mean=$($whiteSample.mean) max=$($whiteSample.max)"
$delta = [math]::Round($whiteSample.mean - $darkSample.mean, 2)
"CRITERION1 delta=$delta  ($($darkSample.mean) -> $($whiteSample.mean))"
$whiteP.Kill()

Start-Sleep -Milliseconds 400
$cx = [int](($r.L + $r.R) / 2); $cy = [int](($r.T + $r.B) / 2)
$hit = [W2]::WindowFromPoint($cx, $cy)
$sbh = [System.Text.StringBuilder]::new(256); [void][W2]::GetClassName($hit, $sbh, 256)
"hit at $cx,$cy -> 0x{0:X8} class='{1}' match={2}" -f [int64]$hit, $sbh.ToString(), ($hit -eq $hwnd)

$ok = [W2]::SetWindowPos($hwnd, [IntPtr]::new(-1), 1068, 1087, $win.W, $win.H, 0x0000)
[void][W2]::GetWindowRect($hwnd, [ref]$r)
$hit2 = [W2]::WindowFromPoint([int](($r.L + $r.R) / 2), [int](($r.T + $r.B) / 2))
$sbh2 = [System.Text.StringBuilder]::new(256); [void][W2]::GetClassName($hit2, $sbh2, 256)
"CRITERION3 setwindowpos=$ok rect=$($r.L),$($r.T),$($r.R),$($r.B) hit=0x{0:X8} class='{1}' match={2}" -f [int64]$hit2, $sbh2.ToString(), ($hit2 -eq $hwnd)
$after = Sample ([System.Drawing.Rectangle]::new($r.L + 40, $r.T + 40, $win.W - 80, $win.H - 80)) "$OutDir\c3-moved.png"
"moved capture mean=$($after.mean)"

$posted = [W2]::PostMessage($hwnd, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
$exited = $proc.WaitForExit(5000)
"CRITERION3 quit posted=$posted exited=$exited"
if (-not $exited) { $proc.Kill(); "killed" }
"JSON {`"dark`":$($darkSample.mean),`"white`":$($whiteSample.mean),`"delta`":$delta,`"idle`":$idleDark,`"ws_mb`":$ws,`"quit`":$exited}"