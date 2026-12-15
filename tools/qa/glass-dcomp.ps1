# IsleDesk DComp 玻璃 spike 取证脚本
#
# 三条判据：
#   判据一 白色窗口拖到玻璃后面 → 玻璃是否立刻变白（ULW 预期必挂 = 死快照证据）
#   判据二 空闲 10 s / 悬停 5 s 的 CPU 与 WS
#   判据三 SetWindowPos 移动 / WindowFromPoint 命中 / WM_ISLEDESK_QUIT 关闭
#
# 截图规矩：SetProcessDPIAware() + Graphics.CopyFromScreen（不用 cu.screenshot，本机抓空桌面）

param(
    [string]$Exe = "$PSScriptRoot\..\spike\dcomp-glass\target\release\dcomp-glass.exe",
    [string]$OutDir = "$PSScriptRoot\..\..\target\qa-dcomp",
    [string[]]$Backends = @('dcomp', 'ulw'),
    [int]$IdleSeconds = 10,
    [int]$HoverSeconds = 5
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

Add-Type @'
using System;
using System.Runtime.InteropServices;
public class W {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int x; public int y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int left, top, right, bottom; }
}
'@
[void][W]::SetProcessDPIAware()

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Grab([string]$path, [int]$x, [int]$y, [int]$w, [int]$h) {
    $bmp = [System.Drawing.Bitmap]::new($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($x, $y, 0, 0, [System.Drawing.Size]::new($w, $h))
    $g.Dispose()
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Stats([string]$path) {
    # 中心区域平均亮度（避开圆角与边缘）
    $bmp = [System.Drawing.Bitmap]::FromFile($path)
    $x0 = [int]($bmp.Width * 0.25); $x1 = [int]($bmp.Width * 0.75)
    $y0 = [int]($bmp.Height * 0.3); $y1 = [int]($bmp.Height * 0.7)
    $sum = 0.0; $n = 0
    for ($y = $y0; $y -lt $y1; $y += 3) {
        for ($x = $x0; $x -lt $x1; $x += 3) {
            $c = $bmp.GetPixel($x, $y)
            $sum += ($c.R * 0.299 + $c.G * 0.587 + $c.B * 0.114)
            $n++
        }
    }
    $bmp.Dispose()
    if ($n -eq 0) { return 0 }
    return [math]::Round($sum / $n, 2)
}

function MakeWhiteWindow([int]$x, [int]$y, [int]$w, [int]$h) {
    $f = New-Object System.Windows.Forms.Form
    $f.FormBorderStyle = 'None'
    $f.StartPosition = 'Manual'
    $f.Location = [System.Drawing.Point]::new($x, $y)
    $f.Size = [System.Drawing.Size]::new($w, $h)
    $f.BackColor = [System.Drawing.Color]::White
    $f.TopMost = $false
    $f.Show()
    return $f
}

function Pump([int]$ms) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $ms) {
        [System.Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 15
    }
}

$report = [PSCustomObject]@{
    spike        = 'dcomp-glass'
    exe          = $Exe
    generated_at = (Get-Date).ToString('s')
    os_build     = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').CurrentBuild
    screen       = "$([System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Width)x$([System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Height)"
    backends     = @()
}

foreach ($be in $Backends) {
    Write-Host "=== backend: $be ==="
    $env:ISLEDESK_GLASS = $be
    $log = Join-Path $OutDir "bench-$be.log"
    Remove-Item $log -ErrorAction SilentlyContinue
    $p = Start-Process -FilePath $Exe -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    Pump 1200

    $text = Get-Content $log -Raw
    $rx = [regex]::Match($text, 'ready hwnd=0x([0-9A-Fa-f]+) pos=(-?\d+),(-?\d+) size=(\d+)x(\d+)')
    if (-not $rx.Success) {
        $err = (Get-Content "$log.err" -Raw) -replace "`r?`n", ' '
        Write-Host "  [FAIL] 窗口没起来：$($text.Trim()) | $err"
        $report.backends += [PSCustomObject]@{ backend = $be; started = $false; error = "$($text.Trim()) $err" }
        if (-not $p.HasExited) { $p.Kill() }
        continue
    }
    $hwnd = [IntPtr][Convert]::ToInt64($rx.Groups[1].Value, 16)
    $gx = [int]$rx.Groups[2].Value; $gy = [int]$rx.Groups[3].Value
    $gw = [int]$rx.Groups[4].Value; $gh = [int]$rx.Groups[5].Value
    $beStartLine = ($text -split "`n" | Where-Object { $_ -match '^glass:' } | Select-Object -First 1)
    Write-Host "  hwnd=0x$($hwnd.ToString('X')) rect=$gx,$gy ${gw}x${gh}"
    Write-Host "  $beStartLine"

    # ---- 判据一：白窗出现前后 ----
    $s1 = Join-Path $OutDir "c1-$be-before.png"
    Grab $s1 $gx $gy $gw $gh
    $b1 = Stats $s1

    $white = MakeWhiteWindow ($gx - 120) ($gy - 160) ($gw + 240) ($gh + 320)
    Pump 900
    $s2 = Join-Path $OutDir "c1-$be-after.png"
    Grab $s2 $gx $gy $gw $gh
    $b2 = Stats $s2
    $white.Close(); $white.Dispose()
    Pump 300

    $delta = [math]::Round($b2 - $b1, 2)
    # 白底 255：跟随到位应显著变亮；死快照几乎不动
    $c1 = if ($be -eq 'dcomp') { $delta -ge 40 } else { $delta -lt 40 }
    Write-Host ("  判据一 before={0} after={1} delta={2} -> {3}" -f $b1, $b2, $delta, $(if ($c1) { 'PASS' } else { 'FAIL' }))

    # ---- 判据二：空闲 10 s / 悬停 5 s ----
    [void][W]::SetCursorPos(20, 20)
    Pump 500
    $p.Refresh(); $c0 = $p.CPU; $t0 = Get-Date
    Pump ($IdleSeconds * 1000)
    $p.Refresh(); $cIdle = $p.CPU - $c0
    $idleCpu = [math]::Round(100.0 * $cIdle / $IdleSeconds, 2)
    $idleWs = [math]::Round($p.WorkingSet64 / 1MB, 1)

    [void][W]::SetCursorPos(($gx + [int]($gw / 2)), ($gy + [int]($gh / 2)))
    Pump 600
    $p.Refresh(); $c0 = $p.CPU
    Pump ($HoverSeconds * 1000)
    $p.Refresh(); $cHover = $p.CPU - $c0
    $hoverCpu = [math]::Round(100.0 * $cHover / $HoverSeconds, 2)
    $hoverWs = [math]::Round($p.WorkingSet64 / 1MB, 1)
    $hoverPng = Join-Path $OutDir "c2-$be-hover.png"
    Grab $hoverPng $gx $gy $gw $gh
    Write-Host ("  判据二 idle={0}% WS={1}MB  hover={2}% WS={3}MB" -f $idleCpu, $idleWs, $hoverCpu, $hoverWs)

    # ---- 判据三：移动 / 命中 / 退出 ----
    $nx = $gx + 160; $ny = $gy - 60
    [void][W]::SetWindowPos($hwnd, [IntPtr]::Zero, $nx, $ny, $gw, $gh, 0x0004 -bor 0x0010) # SWP_NOZORDER|SWP_NOACTIVATE
    Pump 500
    $r = New-Object W+RECT
    [void][W]::GetWindowRect($hwnd, [ref]$r)
    $moved = ($r.left -eq $nx -and $r.top -eq $ny)
    $movePng = Join-Path $OutDir "c3-$be-moved.png"
    Grab $movePng $nx $ny $gw $gh

    $pt = New-Object W+POINT
    $pt.x = $nx + [int]($gw / 2); $pt.y = $ny + [int]($gh / 2)
    $hit = [W]::WindowFromPoint($pt)
    $hitOk = ($hit -eq $hwnd)
    Write-Host ("  判据三 moved={0} (rect={1},{2}) hit={3} (0x{4:X})" -f $moved, $r.left, $r.top, $hitOk, $hit.ToInt64())

    [void][W]::PostMessageW($hwnd, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Pump 900
    $p.Refresh()
    $quitOk = $p.HasExited
    if (-not $quitOk) { $p.Kill() }
    Write-Host ("  判据三 quit={0}" -f $quitOk)

    $report.backends += [PSCustomObject]@{
        backend        = $be
        started        = $true
        start_line     = "$beStartLine".Trim()
        rect           = "$gx,$gy,${gw}x${gh}"
        c1_before      = $b1
        c1_after       = $b2
        c1_delta       = $delta
        c1_verdict     = if ($c1) { 'PASS' } else { 'FAIL' }
        c2_idle_cpu    = $idleCpu
        c2_idle_ws_mb  = $idleWs
        c2_hover_cpu   = $hoverCpu
        c2_hover_ws_mb = $hoverWs
        c3_moved       = $moved
        c3_hit         = $hitOk
        c3_quit        = $quitOk
        shots          = @($s1, $s2, $hoverPng, $movePng)
    }
}

$json = $report | ConvertTo-Json -Depth 6
$rp = Join-Path $OutDir 'dcomp-spike-report.json'
[IO.File]::WriteAllText($rp, $json, (New-Object Text.UTF8Encoding($false)))
Write-Host "报告: $rp"