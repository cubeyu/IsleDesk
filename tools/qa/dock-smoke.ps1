# IsleDesk Dock 真机冒烟：启动 → 等窗口 → DPI 感知截屏留证 → 断言退出无残留。
#
# 用法（在仓库根目录或任意位置均可；**必须 pwsh 7**，Windows PowerShell 5.1 读本文件
# 的 UTF-8 中文注释会解析失败）：
#   pwsh -NoProfile -File tools\qa\dock-smoke.ps1
#   pwsh -NoProfile -File tools\qa\dock-smoke.ps1 -WaitSeconds 8
#
# 产物：<仓库>\target\qa-dock\dock-full.png（整屏）、dock-crop.png（Dock 区域）、
#       dock-crop-hover.png（强制悬停态）、frame-idle.bmp / frame-hover.bmp（逐像素帧）
# 退出码：0 全通过；1 有失败项；2 找不到 exe。
#
# 为什么需要它：Dock 是分层窗口（UpdateLayeredWindow），只有真机跑起来才能证明
# "画出来了、在屏幕底部中间、退出不残留"。CI 上没有交互式桌面，这个脚本只在
# 本机跑，属验收证据而不是门禁。

[CmdletBinding()]
param(
    [string]$Exe = '',
    [int]$WaitSeconds = 8,
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $Exe) { $Exe = Join-Path $repoRoot 'target\release\isled.exe' }
if (-not $OutDir) { $OutDir = Join-Path $repoRoot 'target\qa-dock' }

$results = New-Object System.Collections.Generic.List[string]
$failed = 0

function Add-Check {
    param([bool]$Ok, [string]$Name, [string]$Detail = '')
    if ($Ok) {
        $script:results.Add("[PASS] $Name" + $(if ($Detail) { " — $Detail" } else { '' }))
    } else {
        $script:results.Add("[FAIL] $Name" + $(if ($Detail) { " — $Detail" } else { '' }))
        $script:failed++
    }
}

# 等上一个实例彻底消失。单实例锁是"先到先得"：前一个进程还没退干净就起下一个，
# 新进程会以为已有实例在跑、发个"显示"消息后自己退出——表现成"Dock 没起来"的假故障。
function Wait-NoIsled {
    param([int]$TimeoutMs = 6000)
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $deadline) {
        if (-not (Get-Process isled -ErrorAction SilentlyContinue)) { return $true }
        Start-Sleep -Milliseconds 150
    }
    return $false
}

# 从 ISLEDESK_DOCK_DUMP 写出的 32bpp BGRA BMP 里量每个图标的横向宽度。
# 判定"这是图标像素"靠 alpha：面板底板是半透明的（预乘 alpha 约 0.4），
# 图标来自 DrawIconEx，不透明部分 alpha = 255，两者在三通道上都不会混淆。
function Measure-IconColumns {
    param([string]$Path)
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    $offset = [BitConverter]::ToInt32($bytes, 10)
    $width = [BitConverter]::ToInt32($bytes, 18)
    $height = [Math]::Abs([BitConverter]::ToInt32($bytes, 22))
    $rowBytes = $width * 4
    $cols = New-Object 'int[]' $width

    # 只扫图标带（上边距之后、指示点之前），避开阴影与指示点
    $top = [int]($height * 0.12)
    $bottom = [int]($height * 0.72)
    for ($y = $top; $y -lt $bottom; $y++) {
        # BMP 行自下而上存
        $rowBase = $offset + ($height - 1 - $y) * $rowBytes
        for ($x = 0; $x -lt $width; $x++) {
            $alpha = [int]$bytes[$rowBase + $x * 4 + 3]
            if ($alpha -ge 240) { $cols[$x] = $cols[$x] + 1 }
        }
    }

    $widths = New-Object System.Collections.Generic.List[int]
    $runStart = -1
    for ($x = 0; $x -lt $width; $x++) {
        $hit = $cols[$x] -ge ([int]($height * 0.06))
        if ($hit -and $runStart -lt 0) { $runStart = $x }
        elseif (-not $hit -and $runStart -ge 0) {
            $widths.Add($x - $runStart)
            $runStart = -1
        }
    }
    if ($runStart -ge 0) { $widths.Add($width - $runStart) }
    return $widths
}

if (-not (Test-Path -LiteralPath $Exe)) {
    Write-Output "找不到 exe：$Exe（先跑 tools\..\build.ps1 或 cargo build --release）"
    exit 2
}

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
if (-not ('IsleQaUser32' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public class IsleQaUser32 {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
}
'@
}

# 必须 DPI 感知，否则 150% 缩放下截到的是左上角一块，会误判"Dock 没画出来"。
[void][IsleQaUser32]::SetProcessDpiAwarenessContext([IntPtr](-4))
Start-Sleep -Milliseconds 150

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$fullPng = Join-Path $OutDir 'dock-full.png'
$cropPng = Join-Path $OutDir 'dock-crop.png'
$stdout = Join-Path $OutDir 'run.out'
$stderr = Join-Path $OutDir 'run.err'

# 清场：上一轮残留
Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

$proc = Start-Process -FilePath $Exe -ArgumentList '--no-tray', '--verbose' `
    -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
Add-Check ($null -ne $proc) '进程启动' ("pid=" + $proc.Id)

$hwnd = [IntPtr]::Zero
$deadline = (Get-Date).AddSeconds($WaitSeconds)
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
    $hwnd = [IsleQaUser32]::FindWindowW('IsleDesk.Dock.Window', 'IsleDesk Dock')
    if ($hwnd -ne [IntPtr]::Zero) { break }
}

Add-Check ($hwnd -ne [IntPtr]::Zero) 'Dock 窗口存在' ("hwnd=" + $hwnd)
if ($hwnd -eq [IntPtr]::Zero) {
    if (-not $proc.HasExited) { $proc | Stop-Process -Force }
    $results | ForEach-Object { Write-Output $_ }
    Write-Output '--- stderr ---'
    Get-Content $stderr -ErrorAction SilentlyContinue | Select-Object -Last 20
    exit 1
}

Start-Sleep -Milliseconds 700
Add-Check ([IsleQaUser32]::IsWindowVisible($hwnd)) 'Dock 可见'

# 顶到最上层：某些常驻应用（例如一直置顶的 Tauri/Electron 壳）会压住同层窗口。
[void][IsleQaUser32]::SetWindowPos($hwnd, [IntPtr](-1), 0, 0, 0, 0, 0x0001 -bor 0x0002 -bor 0x0010)
Start-Sleep -Milliseconds 600

$rect = New-Object IsleQaUser32+RECT
[void][IsleQaUser32]::GetWindowRect($hwnd, [ref]$rect)
$w = $rect.R - $rect.L
$h = $rect.B - $rect.T
Add-Check (($w -gt 100) -and ($h -gt 40)) 'Dock 几何合理' ("${w}x${h} @ $($rect.L),$($rect.T)")

$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$full = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
$g = [System.Drawing.Graphics]::FromImage($full)
$g.CopyFromScreen($screen.X, $screen.Y, 0, 0, $full.Size)
$g.Dispose()
$full.Save($fullPng, [System.Drawing.Imaging.ImageFormat]::Png)

# Dock 区域裁切（窗口矩形，做点外扩避免切掉阴影）
$padL = [Math]::Max(0, $rect.L - 8)
$padT = [Math]::Max(0, $rect.T - 8)
$padR = [Math]::Min($screen.Width, $rect.R + 8)
$padB = [Math]::Min($screen.Height, $rect.B + 8)
$cropRect = New-Object System.Drawing.Rectangle $padL, $padT, ($padR - $padL), ($padB - $padT)
$crop = $full.Clone($cropRect, $full.PixelFormat)
$crop.Save($cropPng, [System.Drawing.Imaging.ImageFormat]::Png)

# 像素断言：指示点是极光青 #6FE3D2，桌面上没有这种颜色，用它证明"真的画在屏上"
$cyan = 0
$dark = 0
for ($y = 0; $y -lt $crop.Height; $y += 2) {
    for ($x = 0; $x -lt $crop.Width; $x += 2) {
        $c = $crop.GetPixel($x, $y)
        if (($c.G -gt 195) -and ($c.B -gt 185) -and ($c.R -lt 185)) { $cyan++ }
        if (($c.R -lt 90) -and ($c.G -lt 90) -and ($c.B -lt 90)) { $dark++ }
    }
}
$crop.Dispose()
$full.Dispose()

Add-Check ($cyan -gt 20) '屏幕上有指示点（极光青像素）' ("cyan=$cyan")
Add-Check ($dark -gt 30) '屏幕上有图标像素（深色块）' ("dark=$dark")

# 悬停放大：不再依赖物理鼠标。真实指针随时会被用户挪走（我们踩过：断言"画面没变"
# 其实是鼠标根本没停在 Dock 上），所以改用进程内的 QA 钩子
# ISLEDESK_DOCK_FORCE_HOVER=<n> 强制指定悬停格，再把合成帧落盘逐像素量图标宽度。
$hoverPng = Join-Path $OutDir 'dock-crop-hover.png'
$frameIdle = Join-Path $OutDir 'frame-idle.bmp'
$frameHover = Join-Path $OutDir 'frame-hover.bmp'
$hoverIndex = 1

# 1) 空闲帧：当前实例已经在跑，直接让它把下一帧落盘需要重启（环境变量在启动时读取），
#    所以先收盘，再按"带 dump、不带 hover"重启抓空闲帧。
$quit0 = Start-Process -FilePath $Exe -ArgumentList '--quit' -PassThru -Wait
Wait-NoIsled
$env:ISLEDESK_DOCK_DUMP = $frameIdle
Remove-Item Env:\ISLEDESK_DOCK_FORCE_HOVER -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $frameIdle -ErrorAction SilentlyContinue
$procIdle = Start-Process -FilePath $Exe -ArgumentList '--no-tray' -PassThru `
    -RedirectStandardOutput (Join-Path $OutDir 'frame-idle.out') -RedirectStandardError (Join-Path $OutDir 'frame-idle.err')
Start-Sleep -Milliseconds 2500
if ($procIdle.HasExited -and -not (Test-Path -LiteralPath $frameIdle)) {
    Write-Output "空闲帧实例提前退出（code=$($procIdle.ExitCode)）："
    Get-Content (Join-Path $OutDir 'frame-idle.out') -ErrorAction SilentlyContinue | Select-Object -Last 5
    Get-Content (Join-Path $OutDir 'frame-idle.err') -ErrorAction SilentlyContinue | Select-Object -Last 5
}
Start-Process -FilePath $Exe -ArgumentList '--quit' -PassThru -Wait | Out-Null
Start-Sleep -Milliseconds 400
Wait-NoIsled | Out-Null

# 2) 悬停帧：强制悬停第 $hoverIndex 格，并截屏留证
$env:ISLEDESK_DOCK_DUMP = $frameHover
$env:ISLEDESK_DOCK_FORCE_HOVER = "$hoverIndex"
Remove-Item -LiteralPath $frameHover -ErrorAction SilentlyContinue
$procHover = Start-Process -FilePath $Exe -ArgumentList '--no-tray' -PassThru
Start-Sleep -Seconds 2
$hwnd2 = [IsleQaUser32]::FindWindowW('IsleDesk.Dock.Window', 'IsleDesk Dock')
if ($hwnd2 -ne [IntPtr]::Zero) {
    [void][IsleQaUser32]::SetWindowPos($hwnd2, [IntPtr](-1), 0, 0, 0, 0, 0x0001 -bor 0x0002 -bor 0x0010)
}
Start-Sleep -Milliseconds 900
$screen2 = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$full2 = New-Object System.Drawing.Bitmap $screen2.Width, $screen2.Height
$g2 = [System.Drawing.Graphics]::FromImage($full2)
$g2.CopyFromScreen($screen2.X, $screen2.Y, 0, 0, $full2.Size)
$g2.Dispose()
$crop2 = $full2.Clone($cropRect, $full2.PixelFormat)
$crop2.Save($hoverPng, [System.Drawing.Imaging.ImageFormat]::Png)
$crop2.Dispose()
$full2.Dispose()
Start-Sleep -Milliseconds 300
$quitHover = Start-Process -FilePath $Exe -ArgumentList '--quit' -PassThru -Wait
Start-Sleep -Milliseconds 400
Remove-Item Env:\ISLEDESK_DOCK_FORCE_HOVER -ErrorAction SilentlyContinue
Remove-Item Env:\ISLEDESK_DOCK_DUMP -ErrorAction SilentlyContinue

Add-Check (Test-Path -LiteralPath $frameIdle) '空闲帧已落盘' ("$frameIdle")
Add-Check (Test-Path -LiteralPath $frameHover) '悬停帧已落盘' ("$frameHover")

if ((Test-Path -LiteralPath $frameIdle) -and (Test-Path -LiteralPath $frameHover)) {
    $idleWidths = Measure-IconColumns -Path $frameIdle
    $hoverWidths = Measure-IconColumns -Path $frameHover
    Add-Check ($idleWidths.Count -eq 6) '空闲帧量到 6 条图标带' ("widths=" + ($idleWidths -join ','))
    Add-Check ($hoverWidths.Count -eq 6) '悬停帧量到 6 条图标带' ("widths=" + ($hoverWidths -join ','))
    if (($idleWidths.Count -eq 6) -and ($hoverWidths.Count -eq 6)) {
        # 同一格前后对比：同一个图标的可见宽度只会因放大而变，不受图标自身留白影响
        $ratioHover = [Math]::Round($hoverWidths[$hoverIndex] / [double]$idleWidths[$hoverIndex], 2)
        $ratioLeft = [Math]::Round($hoverWidths[$hoverIndex - 1] / [double]$idleWidths[$hoverIndex - 1], 2)
        $ratioRight = [Math]::Round($hoverWidths[$hoverIndex + 1] / [double]$idleWidths[$hoverIndex + 1], 2)
        $ratioFar = [Math]::Round($hoverWidths[5] / [double]$idleWidths[5], 2)
        # 设计值 40 DIP → 60 DIP（1.5×）；抗锯齿与整数取整会吃掉几个百分点，门槛 1.35
        Add-Check ($ratioHover -ge 1.35) '悬停图标确实放大（1.5× 设计值）' ("w " + $idleWidths[$hoverIndex] + '→' + $hoverWidths[$hoverIndex] + " ratio=$ratioHover")
        # 左右邻格按规格取 15% 权重：应当变大，但明显小于悬停格
        Add-Check (($ratioLeft -gt 1.0) -and ($ratioLeft -lt 1.35) -and ($ratioRight -gt 1.0) -and ($ratioRight -lt 1.35)) `
            '左右邻格被轻微带动（15% 权重）' ("left=$ratioLeft right=$ratioRight")
        # 远端格不受影响：证明放大是局部的，不是整条 Dock 缩放
        Add-Check (($ratioFar -gt 0.93) -and ($ratioFar -lt 1.07)) '远端图标不受影响（放大是局部的）' ("ratio=$ratioFar")
    }
}

# 退出：用悬停那一轮的 --quit 退出码断言（此时进程确实还在跑）
Add-Check ($quitHover.ExitCode -eq 0) '--quit 退出码' ("code=" + $quitHover.ExitCode)

$gone = $false
for ($i = 0; $i -lt 20; $i++) {
    Start-Sleep -Milliseconds 250
    if (-not (Get-Process isled -ErrorAction SilentlyContinue)) { $gone = $true; break }
}
if (-not $gone) { Get-Process isled -ErrorAction SilentlyContinue | Stop-Process -Force }
Add-Check $gone '进程已退出（不残留）'

Start-Sleep -Milliseconds 400
$left = [IsleQaUser32]::FindWindowW('IsleDesk.Dock.Window', 'IsleDesk Dock')
Add-Check ($left -eq [IntPtr]::Zero) 'Dock 窗口已销毁'

$results | ForEach-Object { Write-Output $_ }
Write-Output "----"
Write-Output "截图：$fullPng"
Write-Output "截图：$cropPng"
Write-Output "$($results.Count - $failed) passed, $failed failed, $($results.Count) total"
if ($failed -gt 0) { exit 1 } else { exit 0 }