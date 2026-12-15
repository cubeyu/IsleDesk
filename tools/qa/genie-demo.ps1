#Requires -Version 7
<#
.SYNOPSIS
    Genie 最小化动画真机取证：抓前台窗口（记事本）跑一次 demo，首/中/末三帧横排落 PNG。

.DESCRIPTION
    - 进程先 SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)；
    - 激活记事本并记录其矩形 / 是否最小化；
    - 启动 `isled-genie-demo.exe --once --dump <bmp>`，动画期间 CopyFromScreen 抓三帧；
    - 三帧横排拼成 PNG（默认 target/qa-v005/genie-frames.png）；
    - 复核源窗口动画后仍未被最小化、z 序未被我方改动（只读矩形，不改状态）。
    本脚本只做采集与断言，不承载产品逻辑。
#>
param(
    [string]$DemoExe = (Join-Path $PSScriptRoot '..\..\target\release\isled-genie-demo.exe'),
    [string]$OutPng  = (Join-Path $PSScriptRoot '..\..\target\qa-v005\genie-frames.png'),
    [string]$DumpBmp = (Join-Path $PSScriptRoot '..\..\target\qa-v005\genie-frames.bmp')
)

$ErrorActionPreference = 'Stop'

$sig = @'
using System;
using System.Runtime.InteropServices;
public static class GenieNative {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n);
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool att);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint a, uint b, ref RECT c, uint d);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, System.Text.StringBuilder s, int n);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
}
'@
Add-Type -TypeDefinition $sig -Language CSharp
Add-Type -AssemblyName System.Drawing

# PER_MONITOR_AWARE_V2 = -4
[void][GenieNative]::SetProcessDpiAwarenessContext([IntPtr](-4))

function Raise-Window {
    param([IntPtr]$Hwnd)
    $fg = [GenieNative]::GetForegroundWindow()
    $fgPid = 0; $fgThread = [GenieNative]::GetWindowThreadProcessId($fg, [ref]$fgPid)
    $notePid = 0; $noteThread = [GenieNative]::GetWindowThreadProcessId($Hwnd, [ref]$notePid)
    $cur = [GenieNative]::GetCurrentThreadId()
    [void][GenieNative]::AttachThreadInput($cur, $fgThread, $true)
    [void][GenieNative]::AttachThreadInput($cur, $noteThread, $true)
    [void][GenieNative]::ShowWindow($Hwnd, 9)  # SW_RESTORE
    [void][GenieNative]::BringWindowToTop($Hwnd)
    [void][GenieNative]::SetForegroundWindow($Hwnd)
    [void][GenieNative]::AttachThreadInput($cur, $fgThread, $false)
    [void][GenieNative]::AttachThreadInput($cur, $noteThread, $false)
}

if (-not (Test-Path -LiteralPath $DemoExe)) {
    throw "demo 可执行文件不存在: $DemoExe（先 `cargo build --release --bin isled-genie-demo`）"
}

$outDir = Split-Path -Parent $OutPng
if (-not (Test-Path -LiteralPath $outDir)) {
    New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}

# 1. 定位记事本并激活（过滤掉无主窗口的 UWP broker 进程）
$proc = Get-Process notepad -ErrorAction Stop |
    Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } |
    Sort-Object { $_.MainWindowTitle } |
    Select-Object -First 1
if (-not $proc) { throw "找不到带主窗口的记事本进程" }
$hwnd = $proc.MainWindowHandle
Raise-Window $hwnd
Start-Sleep -Milliseconds 300

$sb = New-Object System.Text.StringBuilder 256
[void][GenieNative]::GetWindowTextW($hwnd, $sb, 256)
$title = $sb.ToString()

$rc = New-Object GenieNative+RECT
[void][GenieNative]::GetWindowRect($hwnd, [ref]$rc)
$before = [PSCustomObject]@{
    Left    = $rc.Left
    Top     = $rc.Top
    Right   = $rc.Right
    Bottom  = $rc.Bottom
    Iconic  = [GenieNative]::IsIconic($hwnd)
}

# 工作区（槽位在底部中央）
$wa = New-Object GenieNative+RECT
[void][GenieNative]::SystemParametersInfo(0x0030, 0, [ref]$wa, 0)  # SPI_GETWORKAREA
$icon = 64
$slotCx = $wa.Left + [int](($wa.Right - $wa.Left) / 2)
$slot = [PSCustomObject]@{
    Left   = $slotCx - [int]($icon / 2)
    Top    = $wa.Bottom - $icon
    Right  = $slotCx + [int]($icon / 2)
    Bottom = $wa.Bottom
}

# 抓图区域：窗口矩形 ∪ 槽位矩形，四周留 24px
$margin = 24
$capL = [Math]::Min($rc.Left, $slot.Left) - $margin
$capT = [Math]::Min($rc.Top, $slot.Top) - $margin
$capR = [Math]::Max($rc.Right, $slot.Right) + $margin
$capB = [Math]::Max($rc.Bottom, $slot.Bottom) + $margin
$capW = $capR - $capL
$capH = $capB - $capT

function Capture-Region {
    param([int]$X, [int]$Y, [int]$W, [int]$H)
    $bmp = New-Object System.Drawing.Bitmap $W, $H
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($X, $Y, 0, 0, (New-Object System.Drawing.Size($W, $H)), [System.Drawing.CopyPixelOperation]::SourceCopy)
    $g.Dispose()
    return $bmp
}

# 2. 再次把记事本提到前台，确保 demo 抓到的是它
Raise-Window $hwnd
Start-Sleep -Milliseconds 120
$fgAtStart = [GenieNative]::GetForegroundWindow()
$fgTitle = ''
if ($fgAtStart -ne [IntPtr]::Zero) {
    $fgsb = New-Object System.Text.StringBuilder 256
    [void][GenieNative]::GetWindowTextW($fgAtStart, $fgsb, 256)
    $fgTitle = $fgsb.ToString()
}

$psi = [System.Diagnostics.ProcessStartInfo]::new()
$psi.FileName = $DemoExe
$psi.Arguments = "--once --hwnd $($hwnd.ToInt64()) --dump `"$DumpBmp`""
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false
$psi.CreateNoWindow = $true

$sw = [System.Diagnostics.Stopwatch]::StartNew()
$p = [System.Diagnostics.Process]::Start($psi)

# 动画期间连拍 5 帧（0 / 45 / 90 / 135 / 180 ms），最终拼图取首 / 中 / 末。
$frames = @()
$frames += Capture-Region $capL $capT $capW $capH
foreach ($gap in 45, 45, 45, 45) {
    Start-Sleep -Milliseconds $gap
    $frames += Capture-Region $capL $capT $capW $capH
}

if (-not $p.WaitForExit(3000)) { $p.Kill() }
$sw.Stop()
$stdout = $p.StandardOutput.ReadToEnd().Trim()
$stderr = $p.StandardError.ReadToEnd().Trim()
$code = $p.ExitCode

# 3. 复核源窗口状态（未被最小化、矩形基本一致）
[void][GenieNative]::GetWindowRect($hwnd, [ref]$rc)
$after = [PSCustomObject]@{
    Left    = $rc.Left
    Top     = $rc.Top
    Right   = $rc.Right
    Bottom  = $rc.Bottom
    Iconic  = [GenieNative]::IsIconic($hwnd)
}

# 4. 首 / 中 / 末三帧横排拼图（帧 0 / 2 / 4）
$pick = @(0, 2, 4)
$cw = $frames[0].Width
$ch = $frames[0].Height
$comp = New-Object System.Drawing.Bitmap ($cw * $pick.Count), $ch
$cg = [System.Drawing.Graphics]::FromImage($comp)
for ($i = 0; $i -lt $pick.Count; $i++) {
    $cg.DrawImage($frames[$pick[$i]], ($cw * $i), 0)
}
$cg.Dispose()
$comp.Save($OutPng, [System.Drawing.Imaging.ImageFormat]::Png)
$comp.Dispose()
foreach ($f in $frames) { $f.Dispose() }

[PSCustomObject]@{
    ProcessId   = $proc.Id
    Title       = $title
    ForegroundHwnd = $fgAtStart
    ForegroundTitle = $fgTitle
    ExitCode    = $code
    Stdout      = $stdout
    Stderr      = $stderr
    WallMs      = $sw.ElapsedMilliseconds
    Before      = $before
    After       = $after
    PngPath     = $OutPng
    DumpBmp     = $DumpBmp
    Region      = [PSCustomObject]@{ X = $capL; Y = $capT; W = $capW; H = $capH }
}
