#Requires -Version 7.0
# run-surface.ps1 —— 表面像素门禁的一键入口（pwsh 7）
#
# 它自己不做像素判定：定位目标窗口 → 校验几何 → 调 surface-probe.ps1 抓像素 →
# 把两份结果合成一份 JSON（数值 + PASS/FAIL/SKIP + 几何校验 + 证据路径）。
#
# 为什么需要这一层：
#   surface-probe.ps1 是"纯探针"，只能按进程名或手写矩形采；接进流程时真正要回答的
#   是两个问题——① 我要验的那个窗口在不在、位置对不对（几何）；② 它在屏幕上到底有
#   没有画出东西（像素）。第一问只有探针外层知道目标是谁，所以放在这里。
#
# 诚实纪律（与探针一致）：
#   · 找不到窗口 → 几何 SKIP、像素 SKIP，退出码 2，绝不因为没有窗口就当 PASS。
#   · 几何不符 → 几何 FAIL；像素仍然采（采实际矩形），因为"位置错了但确实画了东西"
#     和"没画"是两种故障，报告里要能分开看。
#   · 一律 Graphics.CopyFromScreen 抓屏（cu.screenshot() 在本机抓到空桌面，禁用）。
#
# 用法：
#   # 按窗口类定位，并校验预期矩形（±4px）
#   pwsh -NoProfile -File tools\qa\run-surface.ps1 `
#        -WindowClass IsleDesk.GlassBench -ExpectRect '555,718,1506,132' -Static `
#        -DumpPng target\qa-surface\evidence
#
#   # 只按进程名定位，不校验几何
#   pwsh -NoProfile -File tools\qa\run-surface.ps1 -ProcessName isled -ExpectRect auto -ExpectIcons 7
#
# 退出码：0 = 全 PASS；1 = 任一 FAIL；2 = 全部 SKIP（没窗口 / 采不到）

[CmdletBinding()]
param(
    # 目标窗口类名（FindWindowW 精确匹配，失败再回退 EnumWindows 扫类名）
    [string]$WindowClass = '',
    # 目标进程名（不含 .exe 亦可）
    [string]$ProcessName = '',
    # 标题包含匹配（可选，进一步收窄）
    [string]$WindowTitleLike = '',
    # 预期矩形 'x,y,w,h'（屏幕物理像素）；`auto` 或留空 = 不校验几何
    [string]$ExpectRect = 'auto',
    # 几何允许误差（px）
    [int]$TolerancePx = 4,
    # 透传给探针
    [int]$ExpectIcons = 0,
    [switch]$Static,
    [double]$MinNonBlackRatio = 0.25,
    [double]$MinVariance = 25,
    [double]$MinEdgeStep = 6.0,
    [double]$MinFrameDiff = 0.5,
    [int]$DiffMs = 400,
    [string]$DumpPng = '',
    # 透传给探针：注入命令（pointer.move@(x,y) 等），走 \\.\pipe\isledesk.qa
    [string]$Inject = '',
    [switch]$InjectLeave,
    [int]$InjectSettleMs = 300,
    [double]$MinInjectPeak = 24,
    [string]$ReportPath = '',
    # 探针脚本路径（默认同目录）
    [string]$ProbePath = ''
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $ProbePath) { $ProbePath = Join-Path $PSScriptRoot 'surface-probe.ps1' }
if (-not $ReportPath) { $ReportPath = Join-Path $repoRoot 'target/qa-surface/run-surface.json' }
$probeReport = Join-Path ([IO.Path]::GetDirectoryName($ReportPath)) 'surface-probe.json'

$script:Errors = New-Object System.Collections.Generic.List[string]
function Add-Error { param([string]$m) $script:Errors.Add($m); Write-Host "[ERROR] $m" }

if (-not (Test-Path -LiteralPath $ProbePath)) {
    Write-Host "[SKIP] 找不到探针 $ProbePath"
    exit 2
}

# ---------------------------------------------------------------------------
# 1. 只读 P/Invoke：定位窗口用
# ---------------------------------------------------------------------------
if (-not ('RunSurfaceNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;

public static class RunSurfaceNative {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rc);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr hWnd);
}
'@
}
$native = 'RunSurfaceNative' -as [type]
try { [void]$native::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch { }
try { [void]$native::SetProcessDPIAware() } catch { }

function Get-ClassOf {
    param([IntPtr]$Hwnd)
    $sb = New-Object System.Text.StringBuilder 256
    [void]$native::GetClassNameW($Hwnd, $sb, $sb.Capacity)
    return $sb.ToString()
}

function Get-TitleOf {
    param([IntPtr]$Hwnd)
    $sb = New-Object System.Text.StringBuilder 512
    [void]$native::GetWindowTextW($Hwnd, $sb, $sb.Capacity)
    return $sb.ToString()
}

function Get-RectOf {
    param([IntPtr]$Hwnd)
    $rc = New-Object RunSurfaceNative+RECT
    if (-not $native::GetWindowRect($Hwnd, [ref]$rc)) { return $null }
    return [PSCustomObject]@{
        X = $rc.Left; Y = $rc.Top
        W = $rc.Right - $rc.Left; H = $rc.Bottom - $rc.Top
    }
}

function ConvertTo-PidOf {
    param([IntPtr]$Hwnd)
    $pidOut = [uint32]0
    [void]$native::GetWindowThreadProcessId($Hwnd, [ref]$pidOut)
    return [int]$pidOut
}

# ---------------------------------------------------------------------------
# 2. 定位目标窗口：类名优先 → 进程名 → 标题收窄
# ---------------------------------------------------------------------------
$target = $null
$targetReason = $null

if ($WindowClass) {
    $h = $native::FindWindowW($WindowClass, $null)
    if ($h -ne [IntPtr]::Zero) {
        $target = $h
    } else {
        $targetReason = "FindWindowW 未找到类名 '$WindowClass'"
    }
}

if ($null -eq $target) {
    # EnumWindows 回退：类名 / 进程名 / 标题三个条件同时满足才算命中
    $wantPid = 0
    if ($ProcessName) {
        $procName = $ProcessName -replace '\.exe$', ''
        $p = Get-Process -Name $procName -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($p) { $wantPid = $p.Id } else { $targetReason = "进程 '$procName' 不在运行" }
    }
    $script:found = [IntPtr]::Zero
    if ($null -eq $targetReason -or $WindowClass -or $ProcessName) {
        $cb = [RunSurfaceNative+EnumProc] {
            param([IntPtr]$hwnd, [IntPtr]$lp)
            if (-not $native::IsWindowVisible($hwnd)) { return $true }
            $cls = Get-ClassOf -Hwnd $hwnd
            if ($WindowClass -and $cls -ne $WindowClass) { return $true }
            if ($wantPid -ne 0) {
                $wpid = ConvertTo-PidOf -Hwnd $hwnd
                if ($wpid -ne $wantPid) { return $true }
            }
            if ($WindowTitleLike) {
                $t = Get-TitleOf -Hwnd $hwnd
                if ($t -notlike "*$WindowTitleLike*") { return $true }
            }
            if (-not $WindowClass -and -not $ProcessName -and -not $WindowTitleLike) { return $true }
            $r = Get-RectOf -Hwnd $hwnd
            if ($null -eq $r -or $r.W -le 1 -or $r.H -le 1) { return $true }
            $script:found = $hwnd
            return $false
        }
        [void]$native::EnumWindows($cb, [IntPtr]::Zero)
    }
    if ($script:found -ne [IntPtr]::Zero) { $target = $script:found }
    elseif (-not $targetReason) { $targetReason = 'EnumWindows 未匹配到可见窗口（检查 -WindowClass / -ProcessName / -WindowTitleLike）' }
}

$geometry = [PSCustomObject]@{
    status   = 'SKIP'
    reason   = $targetReason
    expected = $null
    actual   = $null
    delta    = $null
    tolerancePx = $TolerancePx
}

$winOut = $null
$regionText = 'auto'

if ($null -ne $target -and $native::IsWindow($target)) {
    $actual = Get-RectOf -Hwnd $target
    $winOut = [PSCustomObject]@{
        hwnd  = ('0x{0:X}' -f [int64]$target)
        class = (Get-ClassOf -Hwnd $target)
        title = (Get-TitleOf -Hwnd $target)
        pid   = (ConvertTo-PidOf -Hwnd $target)
        rect  = $actual
    }
    if ($null -eq $actual) {
        $geometry.reason = 'GetWindowRect 失败'
    } else {
        $regionText = "$($actual.X),$($actual.Y),$($actual.W),$($actual.H)"
    }

    if ($ExpectRect -and $ExpectRect -ne 'auto' -and $null -ne $actual) {
        $nums = @($ExpectRect -split '[,\s]+' | Where-Object { $_ -ne '' } | ForEach-Object { [int]$_ })
        if ($nums.Count -ne 4) {
            $geometry.reason = "预期矩形格式非法：'$ExpectRect'（应为 x,y,w,h）"
        } else {
            $exp = [PSCustomObject]@{ X = $nums[0]; Y = $nums[1]; W = $nums[2]; H = $nums[3] }
            $dx = $actual.X - $exp.X; $dy = $actual.Y - $exp.Y
            $dw = $actual.W - $exp.W; $dh = $actual.H - $exp.H
            $ok = ([Math]::Abs($dx) -le $TolerancePx) -and ([Math]::Abs($dy) -le $TolerancePx) -and
                  ([Math]::Abs($dw) -le $TolerancePx) -and ([Math]::Abs($dh) -le $TolerancePx)
            $geometry.status = if ($ok) { 'PASS' } else { 'FAIL' }
            $geometry.expected = $exp
            $geometry.actual = $actual
            $geometry.delta = [PSCustomObject]@{ dx = $dx; dy = $dy; dw = $dw; dh = $dh }
            $geometry.reason = if ($ok) { '窗口几何与预期一致' } else { "窗口几何偏差超出 ±$TolerancePx px" }
        }
    } elseif ($ExpectRect -eq 'auto' -or -not $ExpectRect) {
        $geometry.status = 'SKIP'
        $geometry.actual = $actual
        $geometry.reason = '未传 -ExpectRect，几何不判定（以实际矩形为采集区）'
    }
}

$geoTag = switch ($geometry.status) { 'PASS' { '[PASS]' } 'FAIL' { '[FAIL]' } default { '[SKIP]' } }
Write-Host "$geoTag G0 目标窗口几何 — $($geometry.reason)"
if ($null -ne $winOut) {
    Write-Host ("      窗口 {0} class={1} pid={2} rect={3}x{4}@({5},{6})" -f `
            $winOut.hwnd, $winOut.class, $winOut.pid, $winOut.rect.W, $winOut.rect.H, $winOut.rect.X, $winOut.rect.Y)
}

# ---------------------------------------------------------------------------
# 3. 调探针（拿到窗口就用实际矩形，拿不到就让它 SKIP 并说明原因）
# ---------------------------------------------------------------------------
$probeArgs = @(
    '-NoProfile', '-File', $ProbePath,
    '-Region', $regionText,
    '-ExpectIcons', $ExpectIcons,
    '-MinNonBlackRatio', $MinNonBlackRatio,
    '-MinVariance', $MinVariance,
    '-MinEdgeStep', $MinEdgeStep,
    '-MinFrameDiff', $MinFrameDiff,
    '-DiffMs', $DiffMs,
    '-ReportPath', $probeReport
)
if ($regionText -eq 'auto') {
    # 没有窗口矩形：把定位条件透传下去，探针会自己再试一次并给出 SKIP 原因
    if ($ProcessName) { $probeArgs += @('-ProcessName', $ProcessName) }
    if ($WindowTitleLike) { $probeArgs += @('-WindowTitleLike', $WindowTitleLike) }
}
if ($Static) { $probeArgs += '-Static' }
if ($DumpPng) { $probeArgs += @('-DumpPng', $DumpPng) }
if ($Inject) {
    $probeArgs += @('-Inject', $Inject, '-InjectSettleMs', $InjectSettleMs, '-MinInjectPeak', $MinInjectPeak)
    if ($InjectLeave) { $probeArgs += '-InjectLeave' }
}

$probeExit = 2
try {
    & pwsh @probeArgs | ForEach-Object { Write-Host "  [probe] $_" }
    $probeExit = $LASTEXITCODE
} catch {
    Add-Error "探针执行失败：$($_.Exception.Message)"
}

# ---------------------------------------------------------------------------
# 4. 合并报告：几何 + 像素
# ---------------------------------------------------------------------------
$probe = $null
if (Test-Path -LiteralPath $probeReport) {
    try { $probe = Get-Content -LiteralPath $probeReport -Raw | ConvertFrom-Json } catch {
        Add-Error "探针报告解析失败：$($_.Exception.Message)"
    }
} else {
    Add-Error "探针未产出报告：$probeReport"
}

$checks = New-Object System.Collections.Generic.List[object]
$checks.Add([PSCustomObject]@{
        id = 'G0'; name = '目标窗口几何'
        status = $geometry.status; reason = $geometry.reason
        actual = $geometry.actual; threshold = $geometry.expected
    })
if ($null -ne $probe) {
    foreach ($c in @($probe.checks)) { $checks.Add($c) }
}

$fail = @($checks | Where-Object { $_.status -eq 'FAIL' }).Count
$pass = @($checks | Where-Object { $_.status -eq 'PASS' }).Count
$verdict = if ($fail -gt 0) { 'FAIL' } elseif ($pass -gt 0) { 'PASS' } else { 'SKIP' }

$report = [ordered]@{
    tool         = 'run-surface.ps1'
    timestampUtc = (Get-Date).ToUniversalTime().ToString('o')
    target       = $winOut
    geometry     = $geometry
    probe        = [PSCustomObject]@{
        script    = $ProbePath
        exitCode  = $probeExit
        reportPath = $probeReport
        verdict   = if ($null -ne $probe) { $probe.verdict } else { $null }
        region    = if ($null -ne $probe) { $probe.region } else { $null }
        metrics   = if ($null -ne $probe) { $probe.metrics } else { $null }
        injection = if ($null -ne $probe) { $probe.injection } else { $null }
        errors    = if ($null -ne $probe) { @($probe.errors) } else { @() }
        artifacts = if ($null -ne $probe) { @($probe.artifacts) } else { @() }
    }
    checks       = $checks.ToArray()
    verdict      = $verdict
    errors       = $script:Errors.ToArray()
}

$dir = Split-Path -Parent $ReportPath
if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
[IO.File]::WriteAllText($ReportPath, ($report | ConvertTo-Json -Depth 8), (New-Object Text.UTF8Encoding($false)))

Write-Host ''
Write-Host ("VERDICT: {0}（{1} PASS / {2} FAIL / {3} SKIP）" -f $verdict, $pass, $fail, ($checks.Count - $pass - $fail))
Write-Host ("报告: {0}" -f $ReportPath)

switch ($verdict) {
    'FAIL' { exit 1 }
    'PASS' { exit 0 }
    default { exit 2 }
}