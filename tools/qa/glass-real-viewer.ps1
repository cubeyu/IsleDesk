#Requires -Version 7.0
# glass-real-viewer.ps1 —— 真实背景窗口的宿主（独立进程，WinForms 顶层窗口）
#
# 为什么单独一个进程：glass-real.ps1 要证明"玻璃采的是屏幕像素"，背景就必须来自
# 验台进程之外的另一个真实顶层窗口。这里把一张图铺满屏幕，然后把自身窗口句柄写进
# %TEMP%\glass-real-viewer.hwnd，供取证脚本精确定位（不靠进程名猜句柄）。
#
# 用法：pwsh -NoProfile -File tools\qa\glass-real-viewer.ps1 -Path <png> [-Seconds 0]
#   -Seconds 0 表示一直显示，由取证脚本负责关掉（父进程退出时也会自动关）。

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Path,
    [int]$Seconds = 0
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$img = [System.Drawing.Image]::FromFile($Path)
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds

$form = New-Object System.Windows.Forms.Form
$form.Text = 'IsleDesk Glass Backdrop Viewer'
$form.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::None
$form.StartPosition = [System.Windows.Forms.FormStartPosition]::Manual
$form.Bounds = New-Object System.Drawing.Rectangle 0, 0, $screen.Width, $screen.Height
$form.BackColor = [System.Drawing.Color]::Black
$form.TopMost = $true
$form.ShowInTaskbar = $false

$form.Add_Paint({
        param($s, $e)
        $e.Graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $e.Graphics.DrawImage($img, (New-Object System.Drawing.Rectangle 0, 0, $form.Width, $form.Height))
    })

$form.Add_Shown({
        $hwndFile = Join-Path $env:TEMP 'glass-real-viewer.hwnd'
        Set-Content -LiteralPath $hwndFile -Value ('0x{0:X}' -f $form.Handle.ToInt64()) -Encoding ascii
        if ($Seconds -gt 0) {
            $timer = New-Object System.Windows.Forms.Timer
            $timer.Interval = $Seconds * 1000
            $timer.Add_Tick({ $form.Close() })
            $timer.Start()
        }
    })

[void]$form.ShowDialog()
$img.Dispose()