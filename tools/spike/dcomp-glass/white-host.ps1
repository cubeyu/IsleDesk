param([int]$X = 700, [int]$Y = 980, [int]$W = 1160, [int]$H = 460, [string]$Color = "#0D0D0D", [string]$Color2 = "")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System.Runtime.InteropServices;
public class Dpi6 { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }
"@
[void][Dpi6]::SetProcessDPIAware()
$f = New-Object System.Windows.Forms.Form
$f.StartPosition = 'Manual'
$f.Location = [System.Drawing.Point]::new($X, $Y)
$f.Size = [System.Drawing.Size]::new($W, $H)
$f.BackColor = [System.Drawing.ColorTranslator]::FromHtml($Color)
$f.FormBorderStyle = 'None'
$f.TopMost = $false
$f.Text = 'host-under-glass'
$f.Add_Shown({
  Set-Content -LiteralPath "$env:TEMP\white-host.hwnd" -Value ("0x{0:X8}" -f $f.Handle) -NoNewline
})
[System.Windows.Forms.Application]::Run($f)