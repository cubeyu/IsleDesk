#Requires -Version 5.1
<#
.SYNOPSIS
    IsleDesk 崩溃注入与残留断言（tools/qa）。

.DESCRIPTION
    循环启动 isled → 等待心跳 → taskkill /F → 断言：
      1. 工作区矩形未被改动（SPI_GETWORKAREA / ABM_GETTASKBARPOS 前后一致）；
      2. 无残留 AppBar 席位（工作区未缩窄；无幽灵进程）；
      3. 注册表 Run 键 / 启动文件夹快照前后一致；
      4. 台账 JSONL 可解析，损坏行数计入报告；
      5. 无幽灵进程。
    N 次后输出 PASS/FAIL 汇总与 JSON 报告。

    环境纪律：
      - 非 Windows、缺 isled.exe、P/Invoke 不可用 → 整体 SKIP 并写明原因，不假 PASS。
      - 本脚本不修改配置、不写台账；采集动作只读。

.PARAMETER Iterations
    注入次数（默认 10，对应 §1.4 崩溃回放 10 次成功率 100%）。

.PARAMETER IsledPath
    isled.exe 显式路径；不传则查 PATH。

.PARAMETER HeartbeatTimeoutSec
    等待进程出现的超时秒数（默认 15，对齐 §4.3.8 判挂阈值）。

.PARAMETER ReportPath
    JSON 报告输出路径。

.EXAMPLE
    pwsh ./tools/qa/crash-inject.ps1 -Iterations 10 -IsledPath .\target\debug\isled.exe
#>

[CmdletBinding()]
param(
    [int]$Iterations = 10,
    [string]$IsledPath,
    [int]$HeartbeatTimeoutSec = 15,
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

# --- 环境前置 ----------------------------------------------------------------

$ctx = Get-QaContext
if (-not $ReportPath) {
    $ReportPath = Join-Path $scriptDir ("evidence/crash-inject-{0}.json" -f `
        (Get-Date).ToUniversalTime().ToString('yyyyMMddHHmmss'))
}

if (-not $ctx.IsWindows) {
    Add-Result 'CI-ENV' 'SKIP' '§3.1' '非 Windows 环境，崩溃注入与 Win32 残留断言跳过。' `
        -SkipReason 'RuntimeInformation 报告非 Windows'
    $report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'crash-inject'
    Write-QaLog 'SKIP' "整体跳过：$($results[0].SkipReason)；报告: $ReportPath"
    exit 0
}

$present = Test-IsledPresent -IsledPath $IsledPath
if (-not $present.Present) {
    Add-Result 'CI-ENV' 'SKIP' '§9.9 M7-09' 'isled.exe 不存在，崩溃注入跳过。' `
        -SkipReason $present.Reason
    $report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'crash-inject'
    Write-QaLog 'SKIP' "整体跳过：$($present.Reason)；报告: $ReportPath"
    exit 0
}

Write-QaLog 'INFO' "isled 路径: $($present.Path)；注入次数: $Iterations"

# --- 基线快照（崩溃前） ------------------------------------------------------

$baseWork = Get-WorkAreaRect
$baseTask = Get-TaskbarPos
$baseAuto = Get-AutostartSnapshot
$baseJournal = Get-JournalSnapshot

if (-not $baseWork.Available) {
    Add-Result 'CI-ENV' 'SKIP' '§4.4.7' '工作区矩形不可读，无法比对工作区是否被改动。' `
        -SkipReason $baseWork.Reason
    $report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'crash-inject'
    Write-QaLog 'SKIP' "跳过：$($baseWork.Reason)；报告: $ReportPath"
    exit 0
}

# --- 注入循环 ----------------------------------------------------------------

for ($i = 1; $i -le $Iterations; $i++) {
    $iterId = "CRASH-$('{0:D2}' -f $i)"
    Write-QaLog 'INFO' "--- 第 $i / $Iterations 轮 ---"

    $proc = $null
    try {
        # 1. 启动
        $proc = Start-Process -FilePath $present.Path -PassThru -ErrorAction Stop
        Write-QaLog 'INFO' "已启动 PID=$($proc.Id)"

        # 2. 等待心跳（进程存活即视为出现；内核诊断接口就绪后可改为心跳计数）
        $deadline = (Get-Date).AddSeconds($HeartbeatTimeoutSec)
        $up = $false
        while ((Get-Date) -lt $deadline) {
            $check = Get-Process -Id $proc.Id -ErrorAction SilentlyContinue
            if ($check) { $up = $true; break }
            Start-Sleep -Milliseconds 200
        }
        if (-not $up) {
            Add-Result $iterId 'FAIL' '§4.3.8' "等待心跳超时 ${HeartbeatTimeoutSec}s，进程未存活。" `
                -Actual @{ Pid = $proc.Id; Up = $false } -Expected @{ Up = $true }
            continue
        }

        # 3. 启动后工作区快照（用于确认运行中未缩窄工作区）
        $runWork = Get-WorkAreaRect
        $runTask = Get-TaskbarPos

        # 4. 强杀
        Stop-Process -Id $proc.Id -Force -ErrorAction Stop
        Start-Sleep -Milliseconds 500

        # 5. 杀后快照
        $postWork = Get-WorkAreaRect
        $postTask = Get-TaskbarPos
        $postAuto = Get-AutostartSnapshot
        $postJournal = Get-JournalSnapshot
        $ghost = Test-GhostProcess

        # 断言 1：工作区矩形前后一致（§4.4.3 / AC-4.4-02）
        $waPass = $postWork.Available -and $baseWork.Available -and (
            $postWork.Rect.X -eq $baseWork.Rect.X -and
            $postWork.Rect.Y -eq $baseWork.Rect.Y -and
            $postWork.Rect.W -eq $baseWork.Rect.W -and
            $postWork.Rect.H -eq $baseWork.Rect.H)
        if (-not $waPass) {
            Add-Result "$iterId-WORKAREA" 'FAIL' 'AC-4.4-02 / ACC-DOCK-007' `
                '强杀后工作区矩形被改动。' -Actual $postWork.Rect -Expected $baseWork.Rect
        }

        # 断言 2：任务栏席位矩形未被我方改动（ABM_GETTASKBARPOS）
        if ($baseTask.Available -and $postTask.Available) {
            $tbPass = (
                $postTask.Data.Rect.X -eq $baseTask.Data.Rect.X -and
                $postTask.Data.Rect.Y -eq $baseTask.Data.Rect.Y -and
                $postTask.Data.Rect.W -eq $baseTask.Data.Rect.W -and
                $postTask.Data.Rect.H -eq $baseTask.Data.Rect.H)
            if (-not $tbPass) {
                Add-Result "$iterId-TASKBAR" 'FAIL' 'AC-4.4-05' '强杀后任务栏席位矩形变化。' `
                    -Actual $postTask.Data.Rect -Expected $baseTask.Data.Rect
            }
        }

        # 断言 3：启动项快照一致（§11.5 #3）
        $autoBase = ($baseAuto.Entries | ForEach-Object { "$($_.Source)|$($_.Name)|$($_.Value)" })
        $autoPost = ($postAuto.Entries | ForEach-Object { "$($_.Source)|$($_.Name)|$($_.Value)" })
        $autoPass = ($null -eq (Compare-Object $autoBase $autoPost))
        if (-not $autoPass) {
            Add-Result "$iterId-AUTOSTART" 'FAIL' '§11.5 #3' '强杀后开机项快照不一致。' `
                -Actual $postAuto.Entries -Expected $baseAuto.Entries
        }

        # 断言 4：台账 JSONL 可解析（损坏行数计入；半行/CRC 自愈见 EDGE-032）
        $badTotal = ($postJournal.Files | Measure-Object -Property BadLines -Sum).Sum
        if ($null -eq $badTotal) { $badTotal = 0 }
        if ($badTotal -gt 0) {
            Add-Result "$iterId-JOURNAL" 'FAIL' 'AC-4.3-05' "台账存在 $badTotal 条不可解析行。" `
                -Actual $postJournal.Files -Expected @{ BadLines = 0 }
        }

        # 断言 5：无幽灵进程（§3.1 / M0 演示 6）
        if ($ghost.Ghosts.Count -gt 0) {
            Add-Result "$iterId-GHOST" 'FAIL' '§3.1' '强杀后仍有本方幽灵进程。' `
                -Actual $ghost.Ghosts -Expected @{ Count = 0 }
        }

        # 本轮汇总：任一断言失败即 FAIL
        $failed = $results | Where-Object { $_.Id -like "$iterId-*" -and $_.Status -eq 'FAIL' }
        if ($failed.Count -eq 0) {
            Add-Result $iterId 'PASS' '§1.4 / §4.4.6 / §11.5' `
                "第 $i 轮注入后工作区/席位/启动项/台账/进程均无残留。" `
                -Actual @{ WorkArea = $postWork.Rect; Ghosts = $ghost.Ghosts.Count; BadLines = $badTotal } `
                -Expected @{ Ghosts = 0; BadLines = 0 }
        }
    } catch {
        Add-Result $iterId 'FAIL' '§4.3.10' "轮次异常: $($_.Exception.Message)" `
            -Actual $_.Exception.Message
        # 兜底清理：尝试结束残留进程
        if ($proc -and -not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
    }
}

# --- 汇总 --------------------------------------------------------------------

$report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'crash-inject'
$failCount = ($results | Where-Object { $_.Status -eq 'FAIL' }).Count
$passCount = ($results | Where-Object { $_.Status -eq 'PASS' }).Count

Write-QaLog 'INFO' "汇总: PASS=$passCount FAIL=$failCount 报告=$ReportPath"
if ($failCount -gt 0) {
    Write-QaLog 'FAIL' "崩溃注入未通过：$failCount 项失败。"
    exit 1
}
Write-QaLog 'INFO' '崩溃注入通过：所有轮次无残留。'
exit 0
