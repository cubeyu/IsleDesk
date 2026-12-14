#Requires -Version 5.1
<#
.SYNOPSIS
    IsleDesk QA 公共库（tools/qa）。只做采集与断言，不承载产品逻辑。

.DESCRIPTION
    依据《桌面美化套件-开发文档-IsleDesk-v1.0.md》§9.10 的公共函数设计：
    所有采集函数不修改产品状态；需要注入崩溃/停放窗口的动作单独走 *-Inject / Invoke-* 命令。
    阈值集中在本文件顶部，与文档附录 D / §1.4 一一对应；改动阈值须同步回开发文档。

    跨平台纪律：本模块可在非 Windows（CI Linux / macOS）被导入；任何 Win32 / 进程
    探测在不满足前置时返回带 Skip 原因的结果对象，绝不抛异常、绝不假 PASS。
#>

# ---------------------------------------------------------------------------
# 0. 阈值常量（回指文档条目；修改须同步开发文档）
# ---------------------------------------------------------------------------

Set-Variable -Name QaThreshold -Option Constant -Value ([PSCustomObject]@{
    # §1.4 / §6.8.5 工作集（MB）
    WorkingSetMbV01        = 40
    WorkingSetMbV10        = 60
    # §1.4 空闲 CPU 均值（%，8 核 8h 均值）
    IdleCpuPctV01          = 0.5
    IdleCpuPctV10          = 0.3
    # §6.2.2 / ACC-TOP-001 顶栏高度（DIP）
    TopBarHeightDip        = 36
    # §6.1.2 Dock 图标基础 / 悬停最大（DIP）
    DockIconBaseDip        = 40
    DockIconHoverDip       = 60
    # §6.3.2 岛胶囊 / 展开宽（DIP）
    IslandCapsuleWDip      = 128
    IslandCapsuleHDip      = 48
    IslandExpandedWDip     = 320
    # §2.3 几何断言容差（px）
    TolerancePx            = 1
    # §1.4 壁纸过渡（ms）与容差
    WallpaperCrossfadeMs   = 2500
    WallpaperCrossfadeTolMs = 100
    # §4.4.4 AppBar 位置提交节流（ms）
    AppBarThrottleMs       = 150
    # §4.2.5 主题去抖（ms）
    ThemeDebounceMs        = 8000
    # §4.3.4 崩溃最大丢失窗口（s）
    JournalMaxLossSec      = 2
    # §4.5.3 钩子队列容量 / 回调预算（ms）
    HotkeyQueueCapacity    = 64
    HookBudgetMs           = 2
})

# ---------------------------------------------------------------------------
# 1. 上下文探测
# ---------------------------------------------------------------------------

function Get-QaContext {
    <#
    .SYNOPSIS
        探测当前 QA 运行环境上下文。返回结构化对象；脚本据此决定 PASS/FAIL/SKIP。
    #>
    $isWindows = [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform(
        [System.Runtime.InteropServices.OSPlatform]::Windows)

    $isAdmin = $false
    if ($isWindows) {
        try {
            $id = [System.Security.Principal.WindowsIdentity]::GetCurrent()
            $principal = New-Object System.Security.Principal.WindowsPrincipal($id)
            $isAdmin = $principal.IsInRole(
                [System.Security.Principal.WindowsBuiltInRole]::Administrator)
        } catch { $isAdmin = $false }
    }

    $isleRoot = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'IsleDesk' } else { $null }

    [PSCustomObject]@{
        IsWindows    = $isWindows
        IsAdmin      = $isAdmin
        Is64Bit      = [System.Environment]::Is64BitOperatingSystem
        MachineName  = $env:COMPUTERNAME
        OsVersion    = [System.Environment]::OSVersion.Version.ToString()
        IsleRoot     = $isleRoot
        JournalDir   = if ($isleRoot) { Join-Path $isleRoot 'journal' } else { $null }
        ConfigDir    = if ($isleRoot) { Join-Path $isleRoot 'config' } else { $null }
        TimestampUtc = (Get-Date).ToUniversalTime().ToString('o')
    }
}

function Test-IsledPresent {
    <#
    .SYNOPSIS
        探测 isled.exe 是否在 PATH 或给定路径存在。
    .PARAMETER IsledPath
        可选显式路径；不传则查 PATH。
    #>
    param(
        [string]$IsledPath
    )
    $result = [PSCustomObject]@{
        Present  = $false
        Path     = $null
        Reason   = $null
    }
    if ($IsledPath) {
        if (Test-Path -LiteralPath $IsledPath) {
            $result.Present = $true
            $result.Path = (Resolve-Path -LiteralPath $IsledPath).Path
        } else {
            $result.Reason = "指定路径不存在: $IsledPath"
        }
        return $result
    }
    $cmd = Get-Command -Name 'isled' -ErrorAction SilentlyContinue
    if ($cmd) {
        $result.Present = $true
        $result.Path = $cmd.Source
    } else {
        $result.Reason = 'PATH 中未找到 isled.exe'
    }
    return $result
}

# ---------------------------------------------------------------------------
# 2. 结果对象与日志
# ---------------------------------------------------------------------------

function New-QaResult {
    <#
    .SYNOPSIS
        构造统一结果对象。Status ∈ PASS / FAIL / SKIP / BLOCKED。
    #>
    param(
        [Parameter(Mandatory)][string]$Id,
        [Parameter(Mandatory)][string]$Status,
        [string]$DocRef,
        [string]$Message,
        [object]$Actual,
        [object]$Expected,
        [string]$SkipReason
    )
    [PSCustomObject]@{
        Id         = $Id
        Status     = $Status
        DocRef     = $DocRef
        Message    = $Message
        Actual     = $Actual
        Expected   = $Expected
        SkipReason = $SkipReason
        TimestampUtc = (Get-Date).ToUniversalTime().ToString('o')
    }
}

function Write-QaLog {
    param(
        [Parameter(Mandatory)][string]$Level,   # INFO / WARN / FAIL / SKIP
        [Parameter(Mandatory)][string]$Message
    )
    $ts = (Get-Date).ToUniversalTime().ToString('HH:mm:ss.fff')
    Write-Host ("[{0}] [{1}] {2}" -f $ts, $Level, $Message)
}

function Export-QaReport {
    <#
    .SYNOPSIS
        汇总结果并落 JSON 报告。
    .PARAMETER Results
        New-QaResult 产出的对象数组。
    .PARAMETER OutPath
        JSON 报告写出路径。
    .PARAMETER Suite
        套件名（crash-inject / verify-surfaces / ci-run）。
    #>
    param(
        [Parameter(Mandatory)]$Results,
        [Parameter(Mandatory)][string]$OutPath,
        [string]$Suite = 'qa'
    )
    $ctx = Get-QaContext
    $group = $Results | Group-Object -Property Status
    $summary = [ordered]@{}
    foreach ($g in $group) { $summary[$g.Name] = $g.Count }
    foreach ($s in 'PASS','FAIL','SKIP','BLOCKED') {
        if (-not $summary.Contains($s)) { $summary[$s] = 0 }
    }

    $report = [PSCustomObject]@{
        Suite       = $Suite
        TimestampUtc = $ctx.TimestampUtc
        Context     = $ctx
        Summary     = [PSCustomObject]$summary
        Results     = $Results
    }

    $dir = Split-Path -Parent $OutPath
    if ($dir -and -not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutPath -Encoding UTF8
    return $report
}

# ---------------------------------------------------------------------------
# 3. 几何与换算
# ---------------------------------------------------------------------------

function Convert-DipToPx {
    <#
    .SYNOPSIS
        DIP → 物理像素：px = round(DIP * Dpi / 96)，half away from zero（§2.3）。
    #>
    param(
        [Parameter(Mandatory)][double]$Dip,
        [Parameter(Mandatory)][int]$Dpi
    )
    $scaled = $Dip * $Dpi / 96.0
    # half away from zero
    $sign = [Math]::Sign($scaled)
    return [int]([Math]::Round([Math]::Abs($scaled), [System.MidpointRounding]::AwayFromZero) * $sign)
}

function Compare-Rect {
    <#
    .SYNOPSIS
        矩形四值（X/Y/W/H）偏差断言，容差默认 1 px（§9.10 Assert-Rect）。
    #>
    param(
        [Parameter(Mandatory)][PSCustomObject]$Expected,
        [Parameter(Mandatory)][PSCustomObject]$Actual,
        [int]$TolerancePx = $QaThreshold.TolerancePx
    )
    $deltas = @(
        [Math]::Abs($Actual.X - $Expected.X),
        [Math]::Abs($Actual.Y - $Expected.Y),
        [Math]::Abs($Actual.W - $Expected.W),
        [Math]::Abs($Actual.H - $Expected.H)
    )
    $pass = ($deltas | Where-Object { $_ -gt $TolerancePx }).Count -eq 0
    [PSCustomObject]@{
        Pass       = $pass
        Deltas     = $deltas
        TolerancePx = $TolerancePx
        Expected   = $Expected
        Actual     = $Actual
    }
}

# ---------------------------------------------------------------------------
# 4. Win32 采集（仅 Windows；前置不足时返回 SKIP 风格对象）
# ---------------------------------------------------------------------------

function Add-IsleDeskPInvoke {
    <#
    .SYNOPSIS
        按需引入 user32 / shell32 P/Invoke。非 Windows 直接返回 $false。
    #>
    param([switch]$Force)
    if (-not [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform(
        [System.Runtime.InteropServices.OSPlatform]::Windows)) { return $false }
    if ($script:__pinvokeReady -and -not $Force) { return $true }

    try {
        $src = @'
using System;
using System.Runtime.InteropServices;
public static class IsleDeskNative {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct APPBARDATA {
        public int cbSize;
        public IntPtr hWnd;
        public int uCallbackMessage;
        public uint uEdge;
        public RECT rc;
        public IntPtr lParam;
    }

    [DllImport("user32.dll")]
    public static extern bool SystemParametersInfo(uint uiAction, uint uiParam, ref RECT pvParam, uint fWinIni);

    [DllImport("shell32.dll")]
    public static extern uint SHAppBarMessage(uint dwMessage, ref APPBARDATA pData);

    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetWindowTextW(IntPtr hWnd, System.Text.StringBuilder lpString, int nMaxCount);

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
}
'@
        Add-Type -TypeDefinition $src -Language CSharp -ErrorAction Stop
        $script:__pinvokeReady = $true
        return $true
    } catch {
        Write-QaLog 'WARN' "P/Invoke 加载失败: $($_.Exception.Message)"
        $script:__pinvokeReady = $false
        return $false
    }
}

function Get-WorkAreaRect {
    <#
    .SYNOPSIS
        读取系统工作区矩形（SPI_GETWORKAREA = 0x0030）。非 Windows / API 失败返回 SKIP 对象。
    #>
    param([switch]$Force)
    $ctx = Get-QaContext
    if (-not $ctx.IsWindows) {
        return [PSCustomObject]@{ Available = $false; Reason = '非 Windows 环境'; Rect = $null }
    }
    if (-not (Add-IsleDeskPInvoke -Force:$Force)) {
        return [PSCustomObject]@{ Available = $false; Reason = 'P/Invoke 不可用'; Rect = $null }
    }
    try {
        $rect = New-Object IsleDeskNative.RECT
        $ok = [IsleDeskNative]::SystemParametersInfo(0x0030, 0, [ref]$rect, 0)
        if (-not $ok) {
            return [PSCustomObject]@{ Available = $false; Reason = 'SPI_GETWORKAREA 返回失败'; Rect = $null }
        }
        $rectObj = [PSCustomObject]@{
            X = $rect.Left; Y = $rect.Top
            W = $rect.Right - $rect.Left; H = $rect.Bottom - $rect.Top
            Left = $rect.Left; Top = $rect.Top; Right = $rect.Right; Bottom = $rect.Bottom
        }
        return [PSCustomObject]@{ Available = $true; Reason = $null; Rect = $rectObj }
    } catch {
        return [PSCustomObject]@{ Available = $false; Reason = $_.Exception.Message; Rect = $null }
    }
}

function Get-TaskbarPos {
    <#
    .SYNOPSIS
        ABM_GETTASKBARPOS = 0x0005，读取系统任务栏席位矩形（用于对比工作区是否被我方改动）。
    #>
    param([switch]$Force)
    $ctx = Get-QaContext
    if (-not $ctx.IsWindows) {
        return [PSCustomObject]@{ Available = $false; Reason = '非 Windows 环境'; Data = $null }
    }
    if (-not (Add-IsleDeskPInvoke -Force:$Force)) {
        return [PSCustomObject]@{ Available = $false; Reason = 'P/Invoke 不可用'; Data = $null }
    }
    try {
        $data = New-Object IsleDeskNative.APPBARDATA
        $data.cbSize = [System.Runtime.InteropServices.Marshal]::SizeOf($data)
        [void][IsleDeskNative]::SHAppBarMessage(0x0005, [ref]$data)
        $r = $data.rc
        $dataObj = [PSCustomObject]@{
            Edge = $data.uEdge
            Rect = [PSCustomObject]@{
                X = $r.Left; Y = $r.Top
                W = $r.Right - $r.Left; H = $r.Bottom - $r.Top
            }
        }
        return [PSCustomObject]@{ Available = $true; Reason = $null; Data = $dataObj }
    } catch {
        return [PSCustomObject]@{ Available = $false; Reason = $_.Exception.Message; Data = $null }
    }
}

# ---------------------------------------------------------------------------
# 5. 注册表 / 启动项 / 台账 / 进程快照
# ---------------------------------------------------------------------------

function Get-AutostartSnapshot {
    <#
    .SYNOPSIS
        快照本方开机启动项：HKCU/HKLM Run 键 + 启动文件夹。仅返回匹配 IsleDesk/isled 的条目。
    #>
    param([string]$Keyword = 'IsleDesk')

    $entries = New-Object System.Collections.Generic.List[object]
    if (-not [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform(
        [System.Runtime.InteropServices.OSPlatform]::Windows)) {
        return [PSCustomObject]@{ Available = $false; Reason = '非 Windows 环境'; Entries = $entries }
    }

    $runKeys = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run'
    )
    foreach ($key in $runKeys) {
        if (Test-Path $key) {
            $props = Get-ItemProperty -Path $key -ErrorAction SilentlyContinue
            if ($props) {
                $props.PSObject.Properties | Where-Object {
                    $_.Name -notlike 'PS*' -and (
                        $_.Name -like "*$Keyword*" -or "$($_.Value)" -like '*isled*' -or
                        "$($_.Value)" -like '*IsleDesk*')
                } | ForEach-Object {
                    $entries.Add([PSCustomObject]@{
                        Source = $key; Name = $_.Name; Value = "$($_.Value)"
                    })
                }
            }
        }
    }

    $startup = [Environment]::GetFolderPath('Startup')
    if ($startup -and (Test-Path $startup)) {
        Get-ChildItem -LiteralPath $startup -ErrorAction SilentlyContinue | Where-Object {
            $_.Name -like "*$Keyword*" -or $_.Name -like '*isled*'
        } | ForEach-Object {
            $entries.Add([PSCustomObject]@{
                Source = $startup; Name = $_.Name; Value = $_.FullName
            })
        }
    }

    return [PSCustomObject]@{ Available = $true; Reason = $null; Entries = $entries }
}

function Get-JournalSnapshot {
    <#
    .SYNOPSIS
        台账目录快照：逐文件统计总行数 / 可解析行数 / 损坏行数 / 末条是否带 crc。
        仅做读取与 JSON 解析，不改台账（§4.3）。
    #>
    param([string]$JournalDir)

    $ctx = Get-QaContext
    $dir = if ($JournalDir) { $JournalDir } else { $ctx.JournalDir }
    $files = New-Object System.Collections.Generic.List[object]
    if (-not $dir -or -not (Test-Path -LiteralPath $dir)) {
        return [PSCustomObject]@{ Available = $true; Reason = '台账目录不存在（视为空台账）'; Dir = $dir; Files = $files }
    }

    Get-ChildItem -LiteralPath $dir -Filter '*.jsonl' -ErrorAction SilentlyContinue | ForEach-Object {
        $total = 0; $ok = 0; $bad = 0; $hasCrc = $false
        foreach ($line in [System.IO.File]::ReadLines($_.FullName)) {
            if ([string]::IsNullOrWhiteSpace($line)) { continue }
            $total++
            try {
                $obj = $line | ConvertFrom-Json
                if ($obj.crc) { $hasCrc = $true }
                $ok++
            } catch { $bad++ }
        }
        $files.Add([PSCustomObject]@{
            File        = $_.Name
            TotalLines  = $total
            ParsedLines = $ok
            BadLines    = $bad
            HasCrc      = $hasCrc
        })
    }
    return [PSCustomObject]@{ Available = $true; Reason = $null; Dir = $dir; Files = $files }
}

function Test-GhostProcess {
    <#
    .SYNOPSIS
        枚举本方进程，返回是否存在幽灵进程（isled / isle-settings / isle-cli）。
    #>
    param([string[]]$ProcessNames = @('isled', 'isle-settings', 'isle-cli'))
    $found = New-Object System.Collections.Generic.List[object]
    if (-not [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform(
        [System.Runtime.InteropServices.OSPlatform]::Windows)) {
        return [PSCustomObject]@{ Available = $false; Reason = '非 Windows 环境'; Ghosts = $found }
    }
    foreach ($name in $ProcessNames) {
        Get-Process -Name $name -ErrorAction SilentlyContinue | ForEach-Object {
            $found.Add([PSCustomObject]@{ Name = $name; Id = $_.Id; StartTime = $_.StartTime })
        }
    }
    return [PSCustomObject]@{ Available = $true; Reason = $null; Ghosts = $found }
}

# ---------------------------------------------------------------------------
# 导出
# ---------------------------------------------------------------------------

Export-ModuleMember -Variable QaThreshold -Function @(
    'Get-QaContext', 'Test-IsledPresent', 'New-QaResult', 'Write-QaLog',
    'Export-QaReport', 'Convert-DipToPx', 'Compare-Rect',
    'Add-IsleDeskPInvoke', 'Get-WorkAreaRect', 'Get-TaskbarPos',
    'Get-AutostartSnapshot', 'Get-JournalSnapshot', 'Test-GhostProcess'
)
