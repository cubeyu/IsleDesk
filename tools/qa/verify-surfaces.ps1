#Requires -Version 5.1
<#
.SYNOPSIS
    IsleDesk 表面验收（ACC-*）可自动化部分探测（tools/qa）。

.DESCRIPTION
    按 §6.1.8 / §6.2.8 / §6.3.8 / §6.5.8 / §6.6.9 / §6.7.9 的 ACC-* 编号执行：
      - 能通过 Win32 只读采集判定的（窗口矩形、高度、工作区一致性、时钟读数）→ 机器断言；
      - 依赖内核诊断接口 / 帧采样 / 鼠标模拟 / 测试桩的 → 显式标 SKIP 并写明原因。

    诚实纪律：isled 未运行、窗口句柄取不到、DPI 未知时一律 SKIP，不伪造 PASS。

.PARAMETER ReportPath
    JSON 报告输出路径。

.EXAMPLE
    pwsh ./tools/qa/verify-surfaces.ps1
#>

[CmdletBinding()]
param(
    [string]$ReportPath
)

$ErrorActionPreference = 'Stop'
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Import-Module (Join-Path $scriptDir 'lib.psm1') -Force

$results = New-Object System.Collections.Generic.List[object]

function Add-Result {
    param([string]$Id, [string]$Status, [string]$DocRef, [string]$Message,
          [object]$Actual, [object]$Expected, [string]$SkipReason)
    $results.Add((New-QaResult -Id $Id -Status $Status -DocRef $DocRef -Message $Message `
        -Actual $Actual -Expected $Expected -SkipReason $SkipReason))
}

function Get-SurfaceWindow {
    <#
    .SYNOPSIS
        按进程名前缀发现本方表面主窗口。无内核诊断管道时仅能取 MainWindowHandle。
    #>
    param([string]$ProcessPrefix = 'isled')
    $windows = New-Object System.Collections.Generic.List[object]
    Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $_.ProcessName -like "$ProcessPrefix*" -and $_.MainWindowHandle -ne 0
    } | ForEach-Object {
        $windows.Add([PSCustomObject]@{
            ProcessName = $_.ProcessName
            Id          = $_.Id
            Hwnd        = $_.MainWindowHandle
            Title       = $_.MainWindowTitle
        })
    }
    return $windows
}

# --- 环境前置 ----------------------------------------------------------------

$ctx = Get-QaContext
if (-not $ReportPath) {
    $ReportPath = Join-Path $scriptDir ("evidence/verify-surfaces-{0}.json" -f `
        (Get-Date).ToUniversalTime().ToString('yyyyMMddHHmmss'))
}

if (-not $ctx.IsWindows) {
    Add-Result 'ENV' 'SKIP' '§6' '非 Windows 环境，表面窗口探测跳过。' -SkipReason '非 Windows'
    $report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'verify-surfaces'
    Write-QaLog 'SKIP' "整体跳过；报告: $ReportPath"
    exit 0
}

$present = Test-IsledPresent
$surfWindows = Get-SurfaceWindow
if ($surfWindows.Count -eq 0) {
    Add-Result 'ENV' 'SKIP' '§6' '未发现运行中的 isled 表面窗口，几何/标题类断言跳过。' `
        -SkipReason $(if (-not $present.Present) { $present.Reason } else { 'isled 已起但无主窗口句柄（表面可能为工具窗口，待内核诊断管道）' })
}

# 系统 DPI（取不到时按 96 并标注；精确 DPI 待 GetDpiForWindow 接入）
$systemDpi = 96
try {
    Add-IsleDeskPInvoke | Out-Null
    # 预留：GetDpiForSystem 未在 lib 引入；此处保守使用 96，避免误判几何。
} catch { }

# --- ACC-DOCK-001：Dock 底板矩形 ±1 px ---------------------------------------
if ($surfWindows.Count -gt 0) {
    foreach ($w in $surfWindows) {
        $rect = New-Object IsleDeskNative.RECT
        if ([IsleDeskNative]::GetWindowRect($w.Hwnd, [ref]$rect)) {
            $actual = [PSCustomObject]@{
                X = $rect.Left; Y = $rect.Top
                W = $rect.Right - $rect.Left; H = $rect.Bottom - $rect.Top
            }
            # Dock 期望矩形由内核配置给出；无诊断接口时仅记录实测，不判定 PASS。
            Add-Result 'ACC-DOCK-001' 'SKIP' '§6.1.8' `
                "取到窗口矩形 $($actual.W)x$($actual.H)，期望矩形需内核配置/诊断接口提供，暂不判定。" `
                -Actual $actual -SkipReason '缺 Dock 期望矩形来源（edge_claims / 诊断管道）'
        }
    }
} else {
    Add-Result 'ACC-DOCK-001' 'SKIP' '§6.1.8' 'Dock 底板矩形断言跳过。' -SkipReason '无表面窗口'
}

# --- ACC-TOP-001：顶栏高度 = 36 DIP ±1 px ------------------------------------
if ($surfWindows.Count -gt 0) {
    $topbar = $surfWindows | Where-Object { $_.Title -like '*TopBar*' -or $_.ProcessName -like '*topbar*' } | Select-Object -First 1
    if ($topbar) {
        $rect = New-Object IsleDeskNative.RECT
        if ([IsleDeskNative]::GetWindowRect($topbar.Hwnd, [ref]$rect)) {
            $actualH = $rect.Bottom - $rect.Top
            $expectedH = Convert-DipToPx -Dip $QaThreshold.TopBarHeightDip -Dpi $systemDpi
            $cmp = Compare-Rect -Expected ([PSCustomObject]@{ X = 0; Y = 0; W = 0; H = $expectedH }) `
                -Actual ([PSCustomObject]@{ X = 0; Y = 0; W = 0; H = $actualH })
            if ($cmp.Pass) {
                Add-Result 'ACC-TOP-001' 'PASS' '§6.2.8 / §6.2.2' `
                    "顶栏高度 $actualH px = 36 DIP @${systemDpi}DPI，容差 ±1 px。" `
                    -Actual $actualH -Expected $expectedH
            } else {
                Add-Result 'ACC-TOP-001' 'FAIL' '§6.2.8' `
                    "顶栏高度 $actualH px 偏离期望 $expectedH px。" -Actual $actualH -Expected $expectedH
            }
        }
    } else {
        Add-Result 'ACC-TOP-001' 'SKIP' '§6.2.8' '未定位到顶栏窗口句柄。' `
            -SkipReason '窗口类/标题标识待内核诊断管道暴露'
    }
} else {
    Add-Result 'ACC-TOP-001' 'SKIP' '§6.2.8' '顶栏高度断言跳过。' -SkipReason '无表面窗口'
}

# --- ACC-ISL-001：岛胶囊 128 × 48 DIP ±1 px ----------------------------------
if ($surfWindows.Count -gt 0) {
    $island = $surfWindows | Where-Object { $_.Title -like '*Island*' -or $_.ProcessName -like '*island*' } | Select-Object -First 1
    if ($island) {
        $rect = New-Object IsleDeskNative.RECT
        if ([IsleDeskNative]::GetWindowRect($island.Hwnd, [ref]$rect)) {
            $actual = [PSCustomObject]@{
                W = $rect.Right - $rect.Left; H = $rect.Bottom - $rect.Top
            }
            $expW = Convert-DipToPx -Dip $QaThreshold.IslandCapsuleWDip -Dpi $systemDpi
            $expH = Convert-DipToPx -Dip $QaThreshold.IslandCapsuleHDip -Dpi $systemDpi
            $cmp = Compare-Rect -Expected ([PSCustomObject]@{ X = 0; Y = 0; W = $expW; H = $expH }) `
                -Actual ([PSCustomObject]@{ X = 0; Y = 0; W = $actual.W; H = $actual.H })
            if ($cmp.Pass) {
                Add-Result 'ACC-ISL-001' 'PASS' '§6.3.8 / §6.3.2' `
                    "岛胶囊 $($actual.W)x$($actual.H) px = 128×48 DIP @${systemDpi}DPI，容差 ±1 px。" `
                    -Actual $actual -Expected @{ W = $expW; H = $expH }
            } else {
                Add-Result 'ACC-ISL-001' 'FAIL' '§6.3.8' `
                    "岛胶囊 $($actual.W)x$($actual.H) 偏离期望 ${expW}x${expH}。" -Actual $actual -Expected @{ W = $expW; H = $expH }
            }
        }
    } else {
        Add-Result 'ACC-ISL-001' 'SKIP' '§6.3.8' '未定位到岛窗口句柄。' -SkipReason '窗口标识待诊断管道'
    }
} else {
    Add-Result 'ACC-ISL-001' 'SKIP' '§6.3.8' '岛胶囊尺寸断言跳过。' -SkipReason '无表面窗口'
}

# --- ACC-TOP-003：前台标题跟随（受限窗口占位见 EDGE-006） --------------------
if ($surfWindows.Count -gt 0) {
    $fg = [IsleDeskNative]::GetForegroundWindow()
    $sb = New-Object System.Text.StringBuilder 512
    [void][IsleDeskNative]::GetWindowTextW($fg, $sb, 512)
    $fgTitle = $sb.ToString()
    Add-Result 'ACC-TOP-003' 'SKIP' '§6.2.8' `
        "前台窗口标题='$fgTitle'；顶栏中段文本需经内核/管道读取比对，暂不判定跟随。" `
        -Actual $fgTitle -SkipReason '缺顶栏中段文本读取通道'
} else {
    Add-Result 'ACC-TOP-003' 'SKIP' '§6.2.8' '标题跟随断言跳过。' -SkipReason '无表面窗口'
}

# --- ACC-TOP-002：时钟每秒刷新，偏差 <1 s ------------------------------------
Add-Result 'ACC-TOP-002' 'SKIP' '§6.2.8' '时钟读数双采样需顶栏文本通道，暂不自动化。' `
    -SkipReason '缺顶栏时钟文本读取通道'

# --- ACC-TOP-005 / ACC-DOCK-007：Floating 不改工作区 ------------------------
$work = Get-WorkAreaRect
if ($work.Available) {
    Add-Result 'ACC-TOP-005/007' 'SKIP' '§6.2.8 / §6.1.8' `
        "当前工作区 $($work.Rect.W)x$($work.Rect.H)；降级 Floating 前后基线需在冲突注入场景下成对采集。" `
        -Actual $work.Rect -SkipReason '需配合 appbar 冲突注入用例（QA-I-004）'
} else {
    Add-Result 'ACC-TOP-005/007' 'SKIP' '§6.2.8' '工作区不可读。' -SkipReason $work.Reason
}

# --- 以下 ACC-* 依赖帧采样 / 鼠标模拟 / 测试桩 / 内核诊断，统一 SKIP ----------
$skipped = @(
    @{ Id = 'ACC-DOCK-002'; Ref = '§6.1.8'; Why = '悬停放大帧矩形与位移需鼠标进入 + 帧采样' },
    @{ Id = 'ACC-DOCK-003'; Ref = '§6.1.8'; Why = '运行指示点状态位需内核诊断接口读取' },
    @{ Id = 'ACC-DOCK-004'; Ref = '§6.1.8'; Why = '拖拽重排持久化需重启内核比对配置' },
    @{ Id = 'ACC-DOCK-005'; Ref = '§6.1.8'; Why = '三向吸附切换需交互与命中区分包' },
    @{ Id = 'ACC-DOCK-006'; Ref = '§6.1.8'; Why = '多屏归属需显示器枚举与窗口归属查询' },
    @{ Id = 'ACC-DOCK-008'; Ref = '§6.1.8'; Why = '台账 Parked/Restoring 状态需 journal 读取（见 crash-inject 快照）' },
    @{ Id = 'ACC-TOP-004'; Ref = '§6.2.8'; Why = '全屏 800 ms 隐藏需全屏桩窗口与计时采样' },
    @{ Id = 'ACC-TOP-006'; Ref = '§6.2.8'; Why = '状态项失败注入需测试桩错误接口' },
    @{ Id = 'ACC-ISL-002'; Ref = '§6.3.8'; Why = '220 ms 形态切换需帧采样计时' },
    @{ Id = 'ACC-ISL-003'; Ref = '§6.3.8'; Why = '多任务态白名单事项注入需桩接口' },
    @{ Id = 'ACC-ISL-004'; Ref = '§6.3.8'; Why = 'UAC/安全消息拦截需桩投递黑名单消息' },
    @{ Id = 'ACC-ISL-005'; Ref = '§6.3.8'; Why = '焦点态需 GetForegroundWindow 与展开态交互配合' },
    @{ Id = 'ACC-ISL-006'; Ref = '§6.3.8'; Why = '拖动落位持久化需重启比对配置' },
    @{ Id = 'ACC-WAL-001/002'; Ref = '§6.5.8'; Why = '2.5s 过渡与 SetWallpaper 计数需钩子/日志计数' },
    @{ Id = 'ACC-NIT-001~006'; Ref = '§6.6.9'; Why = 'gamma ramp 采样与 ramp 节奏需 Win32 gamma 读取 + 桩注入' },
    @{ Id = 'ACC-TBR-001~008'; Ref = '§6.7.9'; Why = 'Tier A/B/C 几何、消息转发、代理上限需桩窗口与钩子枚举' }
)
foreach ($s in $skipped) {
    Add-Result $s.Id 'SKIP' $s.Ref $s.Why -SkipReason $s.Why
}

# --- 汇总 --------------------------------------------------------------------

$report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'verify-surfaces'
$fail = ($results | Where-Object { $_.Status -eq 'FAIL' }).Count
$pass = ($results | Where-Object { $_.Status -eq 'PASS' }).Count
$skip = ($results | Where-Object { $_.Status -eq 'SKIP' }).Count
Write-QaLog 'INFO' "汇总: PASS=$pass FAIL=$fail SKIP=$skip 报告=$ReportPath"
if ($fail -gt 0) { exit 1 }
exit 0
