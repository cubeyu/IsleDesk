param([int]$X = 700, [int]$Y = 980, [int]$W = 1160, [int]$H = 460, [string]$Color = "#0D0D0D", [string]$Color2 = "#FFFFFF")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System.Runtime.InteropServices;
public class Dpi5 { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }
"@
[void][Dpi5]::SetProcessDPIAware()
$script:cA = [System.Drawing.ColorTranslator]::FromHtml($Color)
$script:cB = [System.Drawing.ColorTranslator]::FromHtml($Color2)
$f = New-Object System.Windows.Forms.Form
$f.StartPosition = 'Manual'
$f.Location = [System.Drawing.Point]::new($X, $Y)
$f.Size = [System.Drawing.Size]::new($W, $H)
$f.FormBorderStyle = 'None'
$f.TopMost = $false
$f.Text = 'host-under-glass'
$f.DoubleBuffered = $true
$f.Add_Paint({
  param($sender, $e)
  $g = $e.Graphics
  $half = [int]($sender.ClientSize.Width / 2)
  $ra = New-Object System.Drawing.Rectangle 0,0,$half,$sender.ClientSize.Height
  $rb = New-Object System.Drawing.Rectangle $half,0,($sender.ClientSize.Width - $half),$sender.ClientSize.Height
  $ba = New-Object System.Drawing.SolidBrush $script:cA
  $bb = New-Object System.Drawing.SolidBrush $script:cB
  $g.FillRectangle($ba, $ra)
  $g.FillRectangle($bb, $rb)
  $ba.Dispose(); $bb.Dispose()
})
$f.Add_Shown({
  Set-Content -LiteralPath "$env:TEMP\white-host.hwnd" -Value ("0x{0:X8}" -f $f.Handle) -NoNewline
})
[System.Windows.Forms.Application]::Run($f)