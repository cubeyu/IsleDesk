#Requires -Version 7.0
# surface-probe.ps1 —— 通用表面像素级探针（pwsh 7 + .NET System.Drawing）
#
# 为什么要有它（v0.0.3 真实事故）：
#   Dock 进程在跑、窗口句柄非空、UpdateLayeredWindow 返回成功，但用户屏幕上什么都
#   看不到，旧脚本仍然报 PASS——"窗口存在"被当成了"用户看得见"。本探针只靠
#   **像素**判定，不依赖句柄、IPC 返回值或 ULW 调用结果。
#
# 采集纪律：
#   · 抓屏一律走 `Graphics.CopyFromScreen`；cu.screenshot() 在本机抓到空桌面，禁用。
#   · DPI 感知必须在第一次抓屏之前设置，否则 150% 缩放下坐标与尺寸全错。
#   · 诚实纪律：进程不在 / 窗口取不到 / 区域超出屏幕 / CopyFromScreen 抛异常，
#     一律 SKIP + 原因，绝不伪造 PASS；异常落进 JSON 的 errors 数组。
#
# 用法：
#   pwsh -NoProfile -File tools\qa\surface-probe.ps1 -ProcessName isled -ExpectIcons 7 -DumpPng target\qa-probe

[CmdletBinding()]
param(
    # 待采集区域 'x,y,w,h'（屏幕物理像素）；`auto` 时按 -ProcessName / -WindowTitleLike 定位窗口
    [string]$Region = 'auto',
    # 目标进程名（取 MainWindowHandle，取不到再退回 EnumWindows + 标题匹配）
    [string]$ProcessName = 'isled',
    # 标题包含匹配（可选）
    [string]$WindowTitleLike = '',
    # 图标带期望峰值数；0 = 不判定 P4
    [int]$ExpectIcons = 0,
    # P1：非黑像素占比下限
    [double]$MinNonBlackRatio = 0.25,
    # P2：亮度方差下限
    [double]$MinVariance = 25,
    # P3：上边缘阶跃（逐行相邻行平均绝对差）下限
    [double]$MinEdgeStep = 6.0,
    # P5：两帧平均绝对差阈值（活动态下限 / 静态态上限）
    [double]$MinFrameDiff = 0.5,
    # 两帧间隔（ms）
    [int]$DiffMs = 400,
    # 证据图输出目录（区域裁图 + 两帧差分图）；留空不落地
    [string]$DumpPng = '',
    # JSON 报告路径
    [string]$ReportPath = '',
    # 传入后 P5 改为"两帧应一致"（静态表面验收）
    [switch]$Static,
    # 注入命令：'pointer.move@(120,48)' / 'pointer.click@(120,48,left)' / 'surface.dump@(C:\x.png)'
    # 走 \\.\pipe\isledesk.qa（协议见 docs/qa/inject-protocol-v1.md）；留空则不注入
    [string]$Inject = '',
    # 注入后再发一条 pointer.leave，验"离开态不粘住"（P8）
    [switch]$InjectLeave,
    # 注入后等待宿主重绘 + DWM 合成的毫秒数
    [int]$InjectSettleMs = 300,
    # P7/P8/P9 的峰值阈值（逐像素亮度差的最大值，0..255）
    [double]$MinInjectPeak = 24
)

$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------------------
# 0. 基础路径 / 错误与产物收集
# ---------------------------------------------------------------------------

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $ReportPath) { $ReportPath = Join-Path $repoRoot 'target/qa-probe/surface-probe.json' }

$script:Errors = New-Object System.Collections.Generic.List[string]
$script:Artifacts = New-Object System.Collections.Generic.List[string]

function Add-Error {
    param([string]$Message)
    $script:Errors.Add($Message)
    Write-Host "[ERROR] $Message"
}

# ---------------------------------------------------------------------------
# 1. P/Invoke 注册（user32 只读探测；失败不致命，后续判定一律 SKIP）
# ---------------------------------------------------------------------------

$native = $null
try {
    Add-Type -AssemblyName System.Drawing.Common -ErrorAction Stop
} catch {
    Add-Error "System.Drawing 程序集不可用：$($_.Exception.Message)"
}

if (-not ('SurfaceProbeNative' -as [type])) {
    try {
        Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;

public static class SurfaceProbeNative {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rc);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int idx);
}
'@
    } catch {
        Add-Error "P/Invoke 类型注册失败：$($_.Exception.Message)"
    }
}
$native = 'SurfaceProbeNative' -as [type]

# --- DPI 感知：必须在第一次抓屏之前；两种 API 都试，失败不报错 ----------------
$script:DpiX = 96
if ($native) {
    try { [void]$native::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch { }
    try { [void]$native::SetProcessDPIAware() } catch { }
}
try {
    $dc = [System.Drawing.Graphics]::FromHwnd([IntPtr]::Zero)
    $script:DpiX = [int][Math]::Round($dc.DpiX)
    $dc.Dispose()
} catch { }

# ---------------------------------------------------------------------------
# 2. 屏幕几何 / 窗口定位
# ---------------------------------------------------------------------------

function Get-ScreenMetrics {
    if (-not $native) { return $null }
    try {
        return [PSCustomObject]@{
            X = $native::GetSystemMetrics(76)   # SM_XVIRTUALSCREEN
            Y = $native::GetSystemMetrics(77)   # SM_YVIRTUALSCREEN
            W = $native::GetSystemMetrics(78)   # SM_CXVIRTUALSCREEN
            H = $native::GetSystemMetrics(79)   # SM_CYVIRTUALSCREEN
        }
    } catch {
        Add-Error "读取屏幕尺寸失败：$($_.Exception.Message)"
        return $null
    }
}

function Resolve-TargetWindow {
    <#
    .SYNOPSIS
        按进程名 + 标题匹配定位表面窗口。先取 MainWindowHandle（工具窗口可能为 0），
        取不到再退回 EnumWindows 按 pid / 标题枚举。返回对象含 Rect 与 Reason。
    #>
    param([string]$ProcName, [string]$TitleLike)

    $result = [PSCustomObject]@{
        Hwnd        = [IntPtr]::Zero
        Pid         = 0
        Title       = ''
        ProcessName = ''
        Rect        = $null
        Reason      = $null
    }
    if (-not $native) { $result.Reason = 'P/Invoke 不可用'; return $result }

    $procs = @(Get-Process -Name $ProcName -ErrorAction SilentlyContinue)
    if ($procs.Count -eq 0) { $result.Reason = "进程 $ProcName 未运行"; return $result }

    # 第一顺位：MainWindowHandle
    foreach ($p in $procs) {
        if ($p.MainWindowHandle -ne 0) {
            $title = [string]$p.MainWindowTitle
            if (-not $TitleLike -or $title.Contains($TitleLike)) {
                $rc = New-Object 'SurfaceProbeNative+RECT'
                if ($native::GetWindowRect($p.MainWindowHandle, [ref]$rc)) {
                    $result.Hwnd = $p.MainWindowHandle
                    $result.Pid = $p.Id
                    $result.Title = $title
                    $result.ProcessName = $p.ProcessName
                    $result.Rect = $rc
                    return $result
                }
            }
        }
    }

    # 第二顺位：EnumWindows 兜底（WS_POPUP / 工具窗口的 MainWindowHandle 常为 0）
    $pidSet = @{}
    foreach ($p in $procs) { $pidSet[$p.Id] = $true }
    $hit = @{ Hwnd = [IntPtr]::Zero; Title = ''; Pid = 0 }
    $cb = [SurfaceProbeNative+EnumProc]{
        param($hWnd, $lParam)
        $procId = 0
        [void]$native::GetWindowThreadProcessId($hWnd, [ref]$procId)
        if (-not $pidSet.ContainsKey([int]$procId)) { return $true }
        $sb = New-Object System.Text.StringBuilder 256
        [void]$native::GetWindowTextW($hWnd, $sb, 256)
        $t = $sb.ToString()
        if (-not $TitleLike -or $t.Contains($TitleLike)) {
            $hit.Hwnd = $hWnd
            $hit.Title = $t
            $hit.Pid = $procId
            return $false
        }
        return $true
    }
    [void]$native::EnumWindows($cb, [IntPtr]::Zero)

    if ($hit.Hwnd -ne [IntPtr]::Zero) {
        $rc = New-Object 'SurfaceProbeNative+RECT'
        if ($native::GetWindowRect($hit.Hwnd, [ref]$rc)) {
            $result.Hwnd = $hit.Hwnd
            $result.Pid = $hit.Pid
            $result.Title = $hit.Title
            $result.ProcessName = $ProcName
            $result.Rect = $rc
            return $result
        }
    }
    $result.Reason = "进程 $ProcName 在跑，但未取到匹配标题（'$TitleLike'）的窗口矩形"
    return $result
}

function Parse-ManualRegion {
    param([string]$Text)
    $parts = $Text.Split(',')
    if ($parts.Count -ne 4) { return $null }
    $nums = @()
    foreach ($part in $parts) {
        $n = 0
        if (-not [int]::TryParse($part.Trim(), [ref]$n)) { return $null }
        $nums += $n
    }
    if ($nums[2] -le 0 -or $nums[3] -le 0) { return $null }
    return [PSCustomObject]@{ X = $nums[0]; Y = $nums[1]; W = $nums[2]; H = $nums[3] }
}

# ---------------------------------------------------------------------------
# 3. 抓屏与亮度图（CopyFromScreen，32bppArgb；禁止 cu.screenshot）
# ---------------------------------------------------------------------------

function Capture-RegionBitmap {
    param([int]$X, [int]$Y, [int]$W, [int]$H)
    $bmp = [System.Drawing.Bitmap]::new($W, $H, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    try {
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($X, $Y, 0, 0, $bmp.Size)
        $g.Dispose()
        return $bmp
    } catch {
        $bmp.Dispose()
        throw
    }
}

function Get-LumaMap {
    <#
    .SYNOPSIS
        从 32bppArgb 位图抽出逐像素亮度数组（Rec.709），避免逐点 GetPixel 的开销。
    #>
    param($Bmp)
    $w = $Bmp.Width
    $h = $Bmp.Height
    $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
    $data = $Bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly,
        [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $raw = New-Object byte[] ($data.Stride * $h)
    [Runtime.InteropServices.Marshal]::Copy($data.Scan0, $raw, 0, $raw.Length)
    $Bmp.UnlockBits($data)

    $luma = New-Object double[] ($w * $h)
    for ($y = 0; $y -lt $h; $y++) {
        $rowOff = $y * $data.Stride
        for ($x = 0; $x -lt $w; $x++) {
            $o = $rowOff + $x * 4
            $b = $raw[$o]; $g = $raw[$o + 1]; $r = $raw[$o + 2]
            $luma[$y * $w + $x] = 0.2126 * $r + 0.7152 * $g + 0.0722 * $b
        }
    }
    return [PSCustomObject]@{ W = $w; H = $h; Luma = $luma }
}

# ---------------------------------------------------------------------------
# 4. 指标计算
# ---------------------------------------------------------------------------

function Get-HistogramCorrelation {
    <#
    .SYNOPSIS
        两块亮度图 32 桶直方图的 Pearson 相关度；接近 1.0 且方差低 = 什么都没画。
    #>
    param($A, $B)
    $bins = 32
    $ha = New-Object double[] $bins
    $hb = New-Object double[] $bins
    foreach ($v in $A.Luma) {
        $b = [int]($v / 256.0 * $bins)
        if ($b -ge $bins) { $b = $bins - 1 }
        $ha[$b]++
    }
    foreach ($v in $B.Luma) {
        $b = [int]($v / 256.0 * $bins)
        if ($b -ge $bins) { $b = $bins - 1 }
        $hb[$b]++
    }
    $ma = 0.0; $mb = 0.0
    for ($i = 0; $i -lt $bins; $i++) { $ma += $ha[$i]; $mb += $hb[$i] }
    $ma /= $bins; $mb /= $bins
    $cov = 0.0; $sa = 0.0; $sb = 0.0
    for ($i = 0; $i -lt $bins; $i++) {
        $da = $ha[$i] - $ma; $db = $hb[$i] - $mb
        $cov += $da * $db; $sa += $da * $da; $sb += $db * $db
    }
    if ($sa -lt 1e-9 -or $sb -lt 1e-9) { return 0.0 }
    return $cov / [Math]::Sqrt($sa * $sb)
}

function Measure-SurfaceMetrics {
    <#
    .SYNOPSIS
        计算 7 项像素指标。RefMap 为桌面参考区亮度图；取不到时 cloneOfDesktop 为 null。
    #>
    param($Map, $RefMap)

    $w = $Map.W; $h = $Map.H; $L = $Map.Luma
    $n = $w * $h

    # ① 非黑占比：亮度 > 8 的像素
    $lumaSum = 0.0; $nonBlack = 0
    foreach ($v in $L) { $lumaSum += $v; if ($v -gt 8) { $nonBlack++ } }
    $lumaMean = $lumaSum / $n

    # ② 亮度方差（总体方差）
    $sq = 0.0
    foreach ($v in $L) { $d = $v - $lumaMean; $sq += $d * $d }
    $lumaVariance = [Math]::Max(0.0, $sq / $n)

    # ③ 边缘阶跃：逐行"与下一行的平均绝对差"取峰值，并记录峰值行
    $edgeStepTop = 0.0; $edgeRow = -1
    for ($y = 0; $y -lt $h - 1; $y++) {
        $acc = 0.0
        for ($x = 0; $x -lt $w; $x++) {
            $acc += [Math]::Abs($L[($y + 1) * $w + $x] - $L[$y * $w + $x])
        }
        $step = $acc / $w
        if ($step -gt $edgeStepTop) { $edgeStepTop = $step; $edgeRow = $y }
    }

    # ⑥ 平行占比：整行亮度极差 < 2 视为几乎纯色
    $uniformRows = 0
    for ($y = 0; $y -lt $h; $y++) {
        $mn = 255.0; $mx = 0.0
        for ($x = 0; $x -lt $w; $x++) {
            $v = $L[$y * $w + $x]
            if ($v -lt $mn) { $mn = $v }
            if ($v -gt $mx) { $mx = $v }
        }
        if ($mx - $mn -lt 2) { $uniformRows++ }
    }
    $uniformRowRatio = $uniformRows / $h

    # ④ 图标带峰值：面板中部横向带，按列求亮度 → 3 点平滑 → 局部极大值计数
    $bandY0 = [int]($h * 0.35); $bandY1 = [int]($h * 0.65)
    if ($bandY1 -le $bandY0) { $bandY0 = 0; $bandY1 = $h }
    $colLuma = New-Object double[] $w
    for ($x = 0; $x -lt $w; $x++) {
        $acc = 0.0; $cnt = 0
        for ($y = $bandY0; $y -lt $bandY1; $y++) { $acc += $L[$y * $w + $x]; $cnt++ }
        $colLuma[$x] = $acc / $cnt
    }
    $smooth = New-Object double[] $w
    for ($x = 0; $x -lt $w; $x++) {
        $left = if ($x -gt 0) { $colLuma[$x - 1] } else { $colLuma[$x] }
        $right = if ($x -lt $w - 1) { $colLuma[$x + 1] } else { $colLuma[$x] }
        $smooth[$x] = ($left + $colLuma[$x] + $right) / 3.0
    }
    $bandMean = 0.0
    foreach ($v in $smooth) { $bandMean += $v }
    $bandMean /= $w
    $peaks = 0
    for ($x = 1; $x -lt $w - 1; $x++) {
        if ($smooth[$x] -gt $smooth[$x - 1] -and $smooth[$x] -ge $smooth[$x + 1] -and
            $smooth[$x] -gt ($bandMean + 3.0)) { $peaks++ }
    }

    # ⑦ 桌面克隆：与参考区直方图相关度
    $clone = $null
    if ($null -ne $RefMap) { $clone = Get-HistogramCorrelation -A $Map -B $RefMap }

    return [PSCustomObject]@{
        nonBlackRatio      = $nonBlack / $n
        lumaMean           = $lumaMean
        luminanceVariance  = $lumaVariance
        edgeStepTop        = $edgeStepTop
        edgeRow            = $edgeRow
        iconBandPeaks      = $peaks
        uniformRowRatio    = $uniformRowRatio
        cloneOfDesktop     = $clone
    }
}

function Get-FrameDiff {
    param($A, $B)
    $n = $A.W * $A.H
    $acc = 0.0
    for ($i = 0; $i -lt $n; $i++) { $acc += [Math]::Abs($A.Luma[$i] - $B.Luma[$i]) }
    return $acc / $n
}

function Get-PeakDiff {
    <#
    .SYNOPSIS
        两帧之间**逐像素亮度差的最大值**（0..255）。注入验收用这个而不是平均值：
        一个 18x18 的标记铺在 1470x96 的面板上，平均差只有 0.5 量级，峰值却是 200+，
        峰值才能把"有一点变化"和"什么都没发生"分开。
    #>
    param($A, $B)
    if ($A.W -ne $B.W -or $A.H -ne $B.H) { return $null }
    $n = $A.W * $A.H
    $peak = 0.0
    for ($i = 0; $i -lt $n; $i++) {
        $d = [Math]::Abs($A.Luma[$i] - $B.Luma[$i])
        if ($d -gt $peak) { $peak = $d }
    }
    return $peak
}

function Invoke-QaPipe {
    <#
    .SYNOPSIS
        往 \\.\pipe\isledesk.qa 发一行 JSON，读一行回来。每次开新连接（协议允许）。
        失败不抛异常，返回 @{ ok=$false; err=... }，让上层走 SKIP 而不是 FAIL。
    #>
    param([string]$Line, [int]$TimeoutMs = 3000)
    $pipe = $null
    try {
        $pipe = [System.IO.Pipes.NamedPipeClientStream]::new('.', 'isledesk.qa', [System.IO.Pipes.PipeDirection]::InOut)
        $pipe.Connect($TimeoutMs)
        $enc = [Text.UTF8Encoding]::new($false)
        $wr = [System.IO.StreamWriter]::new($pipe, $enc)
        $wr.AutoFlush = $true
        $rd = [System.IO.StreamReader]::new($pipe, $enc)
        $wr.WriteLine($Line)
        $resp = $rd.ReadLine()
        if ($null -eq $resp) { return [PSCustomObject]@{ ok = $false; err = '管道对端没有回行（服务可能已退出）' } }
        $obj = $null
        try { $obj = $resp | ConvertFrom-Json } catch { }
        return [PSCustomObject]@{ ok = $true; line = $Line; raw = $resp; json = $obj }
    } catch {
        return [PSCustomObject]@{ ok = $false; line = $Line; err = $_.Exception.Message }
    } finally {
        if ($pipe) { try { $pipe.Dispose() } catch { } }
    }
}

function ConvertTo-InjectRequest {
    <#
    .SYNOPSIS
        把 '-Inject' 的简写（cmd@(a,b,c)）翻成协议 JSON 一行。
    #>
    param([string]$Spec)
    $m = [regex]::Match($Spec.Trim(), '^(?<cmd>[a-z][a-z0-9_.]*)\s*@\s*\((?<args>[^)]*)\)\s*$')
    if (-not $m.Success) {
        # 允许不带参数的形式：pointer.leave
        if ($Spec.Trim() -match '^[a-z][a-z0-9_.]*$') {
            return [PSCustomObject]@{ ok = $true; line = ('{{"cmd":"{0}"}}' -f $Spec.Trim()) }
        }
        return [PSCustomObject]@{ ok = $false; err = "注入语法非法：'$Spec'（应为 cmd@(a,b) 或 cmd）" }
    }
    $cmd = $m.Groups['cmd'].Value
    $args = @($m.Groups['args'].Value -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne '' })
    switch ($cmd) {
        'pointer.move' {
            if ($args.Count -lt 2) { return [PSCustomObject]@{ ok = $false; err = 'pointer.move 需要 (x,y)' } }
            $x = 0; $y = 0
            if (-not [int]::TryParse($args[0], [ref]$x) -or -not [int]::TryParse($args[1], [ref]$y)) {
                return [PSCustomObject]@{ ok = $false; err = 'pointer.move 的 x/y 必须是整数' }
            }
            return [PSCustomObject]@{ ok = $true; line = ('{{"cmd":"pointer.move","x":{0},"y":{1}}}' -f $x, $y) }
        }
        'pointer.click' {
            if ($args.Count -lt 2) { return [PSCustomObject]@{ ok = $false; err = 'pointer.click 需要 (x,y[,button])' } }
            $x = 0; $y = 0
            if (-not [int]::TryParse($args[0], [ref]$x) -or -not [int]::TryParse($args[1], [ref]$y)) {
                return [PSCustomObject]@{ ok = $false; err = 'pointer.click 的 x/y 必须是整数' }
            }
            $btn = if ($args.Count -ge 3) { $args[2] } else { 'left' }
            if ($btn -ne 'left' -and $btn -ne 'right') { return [PSCustomObject]@{ ok = $false; err = "button 只能是 left/right，收到 '$btn'" } }
            return [PSCustomObject]@{ ok = $true; line = ('{{"cmd":"pointer.click","x":{0},"y":{1},"button":"{2}"}}' -f $x, $y, $btn) }
        }
        'surface.dump' {
            if ($args.Count -lt 1) { return [PSCustomObject]@{ ok = $false; err = 'surface.dump 需要 (path)' } }
            $path = ($args -join ',').Replace('\', '\\').Replace('"', '\"')
            return [PSCustomObject]@{ ok = $true; line = ('{{"cmd":"surface.dump","path":"{0}"}}' -f $path) }
        }
        'pointer.leave' { return [PSCustomObject]@{ ok = $true; line = '{"cmd":"pointer.leave"}' } }
        default { return [PSCustomObject]@{ ok = $false; err = "未支持的注入命令 '$cmd'（pointer.move / pointer.click / pointer.leave / surface.dump）" } }
    }
}

function Save-DiffPng {
    param($A, $B, $Path)
    $w = $A.W; $h = $A.H
    $bmp = [System.Drawing.Bitmap]::new($W, $H, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
    $data = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::WriteOnly,
        [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $raw = New-Object byte[] ($data.Stride * $h)
    for ($y = 0; $y -lt $h; $y++) {
        $rowOff = $y * $data.Stride
        for ($x = 0; $x -lt $w; $x++) {
            $d = [Math]::Abs($A.Luma[$y * $w + $x] - $B.Luma[$y * $w + $x])
            $v = [Math]::Min(255, [int]($d * 4.0))
            $o = $rowOff + $x * 4
            $raw[$o] = $v; $raw[$o + 1] = $v; $raw[$o + 2] = $v; $raw[$o + 3] = 255
        }
    }
    [Runtime.InteropServices.Marshal]::Copy($raw, 0, $data.Scan0, $raw.Length)
    $bmp.UnlockBits($data)
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

# ---------------------------------------------------------------------------
# 5. 主流程：定位区域 → 抓两帧 → 算指标 → 判定
# ---------------------------------------------------------------------------

$checks = New-Object System.Collections.Generic.List[object]
function Add-Check {
    param([string]$Id, [string]$Name, [string]$Status, [string]$Reason,
          $Actual, $Threshold)
    $checks.Add([PSCustomObject]@{
        id        = $Id
        name      = $Name
        status    = $Status
        reason    = $Reason
        actual    = $Actual
        threshold = $Threshold
    })
    $tag = switch ($Status) { 'PASS' { '[PASS]' } 'FAIL' { '[FAIL]' } default { '[SKIP]' } }
    $actualText = if ($null -eq $Actual) { '-' } else { "$Actual" }
    Write-Host ("{0} {1} {2} — 实测 {3} vs 阈值 {4}" -f $tag, $Id, $Name, $actualText, $Threshold)
}

$regionRect = $null
$regionSource = 'manual'
$windowInfo = $null
$fatalReason = $null
$injectSkip = $null
$injectPeakAfter = $null
$injectPeakRepeat = $null
$injectPeakLeave = $null
$frameI1 = $null; $frameI2 = $null; $frameL = $null
$mapI1 = $null; $mapI2 = $null; $mapL = $null
$script:InjectLog = New-Object System.Collections.Generic.List[object]

try {
    $screen = Get-ScreenMetrics

    if ($Region -eq 'auto') {
        $regionSource = 'auto'
        $win = Resolve-TargetWindow -ProcName $ProcessName -TitleLike $WindowTitleLike
        $windowInfo = $win
        if ($null -ne $win.Reason) {
            $fatalReason = $win.Reason
        } elseif ($null -eq $win.Rect) {
            $fatalReason = '未取到窗口矩形'
        } else {
            $rc = $win.Rect
            $regionRect = [PSCustomObject]@{
                X = $rc.Left; Y = $rc.Top
                W = $rc.Right - $rc.Left; H = $rc.Bottom - $rc.Top
            }
        }
    } else {
        $regionRect = Parse-ManualRegion -Text $Region
        if ($null -eq $regionRect) { $fatalReason = "区域格式非法：'$Region'（应为 x,y,w,h）" }
    }

    # 区域必须落在虚拟屏幕范围内
    if ($null -eq $fatalReason -and $null -ne $screen) {
        if ($regionRect.X -lt $screen.X -or $regionRect.Y -lt $screen.Y -or
            ($regionRect.X + $regionRect.W) -gt ($screen.X + $screen.W) -or
            ($regionRect.Y + $regionRect.H) -gt ($screen.Y + $screen.H)) {
            $fatalReason = "区域 ($($regionRect.X),$($regionRect.Y),$($regionRect.W),$($regionRect.H)) 超出屏幕 ($($screen.X),$($screen.Y),$($screen.W),$($screen.H))"
        }
    }

    $frame1 = $null; $frame2 = $null; $refBmp = $null
    $map1 = $null; $map2 = $null; $refMap = $null
    $metrics = $null

    if ($null -eq $fatalReason) {
        # 第一帧
        $frame1 = Capture-RegionBitmap -X $regionRect.X -Y $regionRect.Y -W $regionRect.W -H $regionRect.H
        $map1 = Get-LumaMap -Bmp $frame1

        # 桌面参考区：区域正上方 2 倍高度处、同样宽度；越界则 P6 走 SKIP
        $refY = $regionRect.Y - 2 * $regionRect.H
        if ($null -ne $screen -and $refY -ge $screen.Y -and
            $regionRect.X -ge $screen.X -and ($regionRect.X + $regionRect.W) -le ($screen.X + $screen.W)) {
            $refBmp = Capture-RegionBitmap -X $regionRect.X -Y $refY -W $regionRect.W -H $regionRect.H
            $refMap = Get-LumaMap -Bmp $refBmp
        } else {
            Add-Error '桌面参考区越出屏幕，cloneOfDesktop 不参与判定'
        }

        # 第二帧（间隔 DiffMs）
        Start-Sleep -Milliseconds $DiffMs
        $frame2 = Capture-RegionBitmap -X $regionRect.X -Y $regionRect.Y -W $regionRect.W -H $regionRect.H
        $map2 = Get-LumaMap -Bmp $frame2

        $metrics = Measure-SurfaceMetrics -Map $map1 -RefMap $refMap
        $metrics | Add-Member -NotePropertyName frameDiff -NotePropertyValue (Get-FrameDiff -A $map1 -B $map2)

        # 证据图落地
        if ($DumpPng) {
            if (-not (Test-Path $DumpPng)) { New-Item -ItemType Directory -Path $DumpPng -Force | Out-Null }
            $p1 = Join-Path $DumpPng 'surface-frame1.png'
            $p2 = Join-Path $DumpPng 'surface-frame2.png'
            $pd = Join-Path $DumpPng 'surface-diff.png'
            $frame1.Save($p1, [System.Drawing.Imaging.ImageFormat]::Png)
            $frame2.Save($p2, [System.Drawing.Imaging.ImageFormat]::Png)
            Save-DiffPng -A $map1 -B $map2 -Path $pd
            $script:Artifacts.Add($p1); $script:Artifacts.Add($p2); $script:Artifacts.Add($pd)
        }

        # --- 注入（可选）：走 \\.\pipe\isledesk.qa ------------------------------
        # 验收里"会读像素"的那一半已经由 P1~P6 覆盖；这一段补"会造输入"的那一半：
        # 不靠 SetCursorPos 撞运气，直接让宿主收到确定性的指针消息。
        if ($Inject) {
            $req = ConvertTo-InjectRequest -Spec $Inject
            if (-not $req.ok) {
                $injectSkip = $req.err
                Add-Error $injectSkip
            } else {
                $ping = Invoke-QaPipe -Line '{"cmd":"ping"}'
                if (-not $ping.ok -or $null -eq $ping.json -or -not $ping.json.ok) {
                    $injectSkip = "QA 管道不可用（需 ISLEDESK_QA=1 且宿主已 start()）：$(if ($ping.err) { $ping.err } else { $ping.raw })"
                    Add-Error $injectSkip
                } else {
                    $script:InjectLog.Add([PSCustomObject]@{ cmd = 'ping'; ok = $true; response = $ping.json })

                    # 第 1 次注入
                    $r1 = Invoke-QaPipe -Line $req.line
                    $script:InjectLog.Add([PSCustomObject]@{ cmd = 'inject-1'; ok = $r1.ok; request = $req.line; response = $r1.json; err = $r1.err })
                    Start-Sleep -Milliseconds $InjectSettleMs
                    $frameI1 = Capture-RegionBitmap -X $regionRect.X -Y $regionRect.Y -W $regionRect.W -H $regionRect.H
                    $mapI1 = Get-LumaMap -Bmp $frameI1
                    $injectPeakAfter = Get-PeakDiff -A $map1 -B $mapI1

                    # 第 2 次同一条注入（幂等）
                    $r2 = Invoke-QaPipe -Line $req.line
                    $script:InjectLog.Add([PSCustomObject]@{ cmd = 'inject-2'; ok = $r2.ok; request = $req.line; response = $r2.json; err = $r2.err })
                    Start-Sleep -Milliseconds $InjectSettleMs
                    $frameI2 = Capture-RegionBitmap -X $regionRect.X -Y $regionRect.Y -W $regionRect.W -H $regionRect.H
                    $mapI2 = Get-LumaMap -Bmp $frameI2
                    $injectPeakRepeat = Get-PeakDiff -A $mapI1 -B $mapI2

                    # 离开：回落到基线
                    if ($InjectLeave) {
                        $r3 = Invoke-QaPipe -Line '{"cmd":"pointer.leave"}'
                        $script:InjectLog.Add([PSCustomObject]@{ cmd = 'pointer.leave'; ok = $r3.ok; response = $r3.json; err = $r3.err })
                        Start-Sleep -Milliseconds $InjectSettleMs
                        $frameL = Capture-RegionBitmap -X $regionRect.X -Y $regionRect.Y -W $regionRect.W -H $regionRect.H
                        $mapL = Get-LumaMap -Bmp $frameL
                        $injectPeakLeave = Get-PeakDiff -A $map1 -B $mapL
                    }

                    if ($DumpPng) {
                        $pi = Join-Path $DumpPng 'surface-injected.png'
                        $pl = Join-Path $DumpPng 'surface-left.png'
                        if ($frameI1) { $frameI1.Save($pi, [System.Drawing.Imaging.ImageFormat]::Png); $script:Artifacts.Add($pi) }
                        if ($frameL) { $frameL.Save($pl, [System.Drawing.Imaging.ImageFormat]::Png); $script:Artifacts.Add($pl) }
                    }
                }
            }
        }
    }
} catch {
    $fatalReason = "采集异常：$($_.Exception.Message)"
    Add-Error $fatalReason
}

# --- 判定（每条 PASS / FAIL / SKIP + 原因 + 实测值 + 阈值） ------------------

if ($null -ne $fatalReason) {
    Add-Check 'P1' '区域可抓且非全黑' 'SKIP' $fatalReason $null "≥ $MinNonBlackRatio"
    Add-Check 'P2' '区域有结构（非平灰/纯色）' 'SKIP' $fatalReason $null "方差 ≥ $MinVariance 且平行占比 < 0.6"
    Add-Check 'P3' '存在上边缘阶跃（1px 高光）' 'SKIP' $fatalReason $null "≥ $MinEdgeStep"
    Add-Check 'P4' '图标带峰值计数' 'SKIP' $fatalReason $null "期望 $ExpectIcons"
    Add-Check 'P5' '两帧差异（活着/在动）' 'SKIP' $fatalReason $null "≥ $MinFrameDiff"
    Add-Check 'P6' '不是桌面克隆（假绿）' 'SKIP' $fatalReason $null "< 0.995 或方差足够"
    Add-Check 'P7' '注入后画面有变化' 'SKIP' $fatalReason $null "峰值 ≥ $MinInjectPeak"
    Add-Check 'P8' '离开后回落静止' 'SKIP' $fatalReason $null "峰值 ≤ $MinInjectPeak"
    Add-Check 'P9' '重复注入幂等' 'SKIP' $fatalReason $null "峰值 ≤ $MinInjectPeak"
} else {
    # P1：可抓且非全黑
    $p1 = $metrics.nonBlackRatio -ge $MinNonBlackRatio
    Add-Check 'P1' '区域可抓且非全黑' $(if ($p1) { 'PASS' } else { 'FAIL' }) `
        $(if ($p1) { '区域内有可见亮度' } else { '区域几乎全黑，面板没画出来' }) `
        $metrics.nonBlackRatio "≥ $MinNonBlackRatio"

    # P2：有结构（方差 + 平行占比）
    $p2 = ($metrics.luminanceVariance -ge $MinVariance) -and ($metrics.uniformRowRatio -lt 0.6)
    $p2Reason = if ($metrics.luminanceVariance -lt $MinVariance) { '亮度方差过低，像一整块平灰' } `
        elseif ($metrics.uniformRowRatio -ge 0.6) { '平行占比过高，像纯色块' } else { '面板内有层次与图标' }
    Add-Check 'P2' '区域有结构（非平灰/纯色）' $(if ($p2) { 'PASS' } else { 'FAIL' }) $p2Reason `
        ([PSCustomObject]@{ variance = $metrics.luminanceVariance; uniformRowRatio = $metrics.uniformRowRatio }) `
        "方差 ≥ $MinVariance 且 uniformRowRatio < 0.6"

    # P3：上边缘阶跃
    $p3 = $metrics.edgeStepTop -ge $MinEdgeStep
    Add-Check 'P3' '存在上边缘阶跃（1px 高光）' $(if ($p3) { 'PASS' } else { 'FAIL' }) `
        $(if ($p3) { "峰值阶跃出现在第 $($metrics.edgeRow) 行" } else { '找不到上缘高光阶跃，面板边缘可能未绘制' }) `
        ([PSCustomObject]@{ edgeStepTop = $metrics.edgeStepTop; edgeRow = $metrics.edgeRow }) `
        "≥ $MinEdgeStep"

    # P4：图标带计数（ExpectIcons = 0 时 SKIP）
    if ($ExpectIcons -gt 0) {
        $diff = [Math]::Abs($metrics.iconBandPeaks - $ExpectIcons)
        $p4 = $diff -le 1
        Add-Check 'P4' '图标带峰值计数' $(if ($p4) { 'PASS' } else { 'FAIL' }) `
            $(if ($p4) { "峰值数与期望相差 $diff" } else { "峰值数 $($metrics.iconBandPeaks) 与期望 $ExpectIcons 偏差 >1" }) `
            $metrics.iconBandPeaks "期望 $ExpectIcons（±1）"
    } else {
        Add-Check 'P4' '图标带峰值计数' 'SKIP' '未传 -ExpectIcons，图标数量不判定' $metrics.iconBandPeaks '0（不判定）'
    }

    # P5：两帧差异（活动态 ≥ 阈值；-Static 时应一致，≤ 阈值）
    if ($Static) {
        $p5 = $metrics.frameDiff -le $MinFrameDiff
        Add-Check 'P5' '两帧一致（静态表面）' $(if ($p5) { 'PASS' } else { 'FAIL' }) `
            $(if ($p5) { '两帧基本一致' } else { '静态表面两帧仍在变化' }) `
            $metrics.frameDiff "≤ $MinFrameDiff"
    } else {
        $p5 = $metrics.frameDiff -ge $MinFrameDiff
        Add-Check 'P5' '两帧有差异（活着/在动）' $(if ($p5) { 'PASS' } else { 'FAIL' }) `
            $(if ($p5) { '两帧之间存在像素变化' } else { '两帧几乎相同，表面可能是死帧' }) `
            $metrics.frameDiff "≥ $MinFrameDiff"
    }

    # P6：不是桌面克隆
    if ($null -eq $metrics.cloneOfDesktop) {
        Add-Check 'P6' '不是桌面克隆（假绿）' 'SKIP' '参考区越界，无法比对直方图相关度' $null '< 0.995 或方差足够'
    } else {
        $p6 = ($metrics.cloneOfDesktop -lt 0.995) -or ($metrics.luminanceVariance -ge $MinVariance)
        Add-Check 'P6' '不是桌面克隆（假绿）' $(if ($p6) { 'PASS' } else { 'FAIL' }) `
            $(if ($p6) { '区域与桌面背景区分度足够' } else { '区域与桌面背景高度同构，极可能什么都没画' }) `
            ([PSCustomObject]@{ cloneOfDesktop = $metrics.cloneOfDesktop; variance = $metrics.luminanceVariance }) `
            "< 0.995 或 variance ≥ $MinVariance"
    }

    # P7/P8/P9：注入（造输入）——不靠 SetCursorPos，走 \\.\pipe\isledesk.qa
    if (-not $Inject) {
        Add-Check 'P7' '注入后画面有变化' 'SKIP' '未传 -Inject，不造输入' $null "峰值 ≥ $MinInjectPeak"
        Add-Check 'P8' '离开后回落静止' 'SKIP' '未传 -Inject，不造输入' $null "峰值 ≤ $MinInjectPeak"
        Add-Check 'P9' '重复注入幂等' 'SKIP' '未传 -Inject，不造输入' $null "峰值 ≤ $MinInjectPeak"
    } elseif ($null -ne $injectSkip) {
        Add-Check 'P7' '注入后画面有变化' 'SKIP' $injectSkip $null "峰值 ≥ $MinInjectPeak"
        Add-Check 'P8' '离开后回落静止' 'SKIP' $injectSkip $null "峰值 ≤ $MinInjectPeak"
        Add-Check 'P9' '重复注入幂等' 'SKIP' $injectSkip $null "峰值 ≤ $MinInjectPeak"
    } else {
        $p7 = $null -ne $injectPeakAfter -and $injectPeakAfter -ge $MinInjectPeak
        Add-Check 'P7' '注入后画面有变化' $(if ($p7) { 'PASS' } else { 'FAIL' }) `
            $(if ($p7) { '注入确实让面板重绘了' } else { '注入后画面几乎没变：宿主没接消息坐标，或重绘没提交' }) `
            $injectPeakAfter "峰值 ≥ $MinInjectPeak"

        if (-not $InjectLeave) {
            Add-Check 'P8' '离开后回落静止' 'SKIP' '未传 -InjectLeave' $null "峰值 ≤ $MinInjectPeak"
        } else {
            $p8 = $null -ne $injectPeakLeave -and $injectPeakLeave -le $MinInjectPeak
            Add-Check 'P8' '离开后回落静止' $(if ($p8) { 'PASS' } else { 'FAIL' }) `
                $(if ($p8) { 'pointer.leave 后画面回到注入前' } else { '离开后画面没回落，hover 状态粘住了' }) `
                $injectPeakLeave "峰值 ≤ $MinInjectPeak"
        }

        $p9 = $null -ne $injectPeakRepeat -and $injectPeakRepeat -le $MinInjectPeak
        Add-Check 'P9' '重复注入幂等' $(if ($p9) { 'PASS' } else { 'FAIL' }) `
            $(if ($p9) { '同一条注入连发两次，第二帧与第一帧一致' } else { '重复注入后画面仍在变，不是确定性渲染' }) `
            $injectPeakRepeat "峰值 ≤ $MinInjectPeak"
    }
}

# --- 汇总判定：任一 FAIL → 1；全 PASS → 0；全部 SKIP → 2 --------------------

$failCount = @($checks | Where-Object { $_.status -eq 'FAIL' }).Count
$passCount = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
if ($failCount -gt 0) { $verdict = 'FAIL' }
elseif ($passCount -gt 0) { $verdict = 'PASS' }
else { $verdict = 'SKIP' }

# --- 写 JSON 报告（UTF-8 无 BOM） -------------------------------------------

$regionOut = if ($null -ne $regionRect) {
    [PSCustomObject]@{ x = $regionRect.X; y = $regionRect.Y; w = $regionRect.W; h = $regionRect.H; source = $regionSource }
} else {
    [PSCustomObject]@{ x = $null; y = $null; w = $null; h = $null; source = $regionSource }
}
if ($null -ne $windowInfo) {
    $regionOut | Add-Member -NotePropertyName window -NotePropertyValue ([PSCustomObject]@{
        pid   = $windowInfo.Pid
        title = $windowInfo.Title
        hwnd  = ('0x{0:X}' -f [int64]$windowInfo.Hwnd)
    })
}

# 注意：$checks 是 List[object]，在本机 PS 7.6.4 上 @($list) 会抛
# "Argument types do not match"（@() 对该泛型列表的包装路径有坑），
# 统一用 .ToArray() 取快照，别再改回 @()。
$report = [ordered]@{
    tool         = 'surface-probe.ps1'
    timestampUtc = (Get-Date).ToUniversalTime().ToString('o')
    region       = $regionOut
    dpi          = $script:DpiX
    metrics      = $metrics
    checks       = $checks.ToArray()
    verdict      = $verdict
    injection    = [PSCustomObject]@{
        request      = $Inject
        leave        = [bool]$InjectLeave
        settleMs     = $InjectSettleMs
        peakAfter    = $injectPeakAfter
        peakRepeat   = $injectPeakRepeat
        peakLeave    = $injectPeakLeave
        skipReason   = $injectSkip
        log          = $script:InjectLog.ToArray()
    }
    errors       = $script:Errors.ToArray()
    artifacts    = $script:Artifacts.ToArray()
}

$reportDir = Split-Path -Parent $ReportPath
if ($reportDir -and -not (Test-Path $reportDir)) { New-Item -ItemType Directory -Path $reportDir -Force | Out-Null }
$json = $report | ConvertTo-Json -Depth 6
[IO.File]::WriteAllText($ReportPath, $json, (New-Object Text.UTF8Encoding($false)))
$script:Artifacts.Add($ReportPath)

Write-Host ''
Write-Host ("VERDICT: {0} ({1} 项)" -f $verdict, $checks.Count)
Write-Host ("报告: {0}" -f $ReportPath)

switch ($verdict) {
    'FAIL' { exit 1 }
    'PASS' { exit 0 }
    default { exit 2 }
}
