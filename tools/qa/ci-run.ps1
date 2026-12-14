#Requires -Version 5.1
<#
.SYNOPSIS
    CI 可运行的 QA 静态自检（tools/qa）。不依赖真机交互、不依赖 isled.exe、不调用 Win32。

.DESCRIPTION
    执行三项检查：
      1. PowerShell 语法解析（AST Parser）：本目录所有 .ps1 / .psm1 无解析错误；
      2. PSScriptAnalyzer 静态检查（模块可用时；不可用则 SKIP，不计失败）；
      3. lib.psm1 纯函数自测：DIP 换算、矩形比对、结果对象、JSON 报告往返。

    退出码：0 = 全部通过（或仅 SKIP）；1 = 存在解析错误 / 自测失败 / Analyzer 违规。

.EXAMPLE
    pwsh ./tools/qa/ci-run.ps1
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

# --- 1. 语法解析 --------------------------------------------------------------

$psFiles = Get-ChildItem -LiteralPath $scriptDir -Filter '*.ps1' -File
$psmFiles = Get-ChildItem -LiteralPath $scriptDir -Filter '*.psm1' -File
$allFiles = @($psFiles) + @($psmFiles)

$parseErrors = New-Object System.Collections.Generic.List[object]
foreach ($f in $allFiles) {
    $tokens = $null; $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($f.FullName, [ref]$tokens, [ref]$errors)
    if ($errors -and $errors.Count -gt 0) {
        foreach ($e in $errors) {
            $parseErrors.Add([PSCustomObject]@{ File = $f.Name; Message = $e.Message; Line = $e.Extent.StartLineNumber })
        }
    }
}

if ($parseErrors.Count -eq 0) {
    Add-Result 'CI-PARSE' 'PASS' '§8.7' "AST 解析通过：$($allFiles.Count) 个脚本无语法错误。" `
        -Actual ($allFiles.Name) -Expected '无解析错误'
} else {
    Add-Result 'CI-PARSE' 'FAIL' '§8.7' "存在 $($parseErrors.Count) 个语法解析错误。" -Actual $parseErrors
}

# --- 2. PSScriptAnalyzer（模块可用才跑） -------------------------------------

$analyzer = Get-Module -ListAvailable -Name PSScriptAnalyzer | Select-Object -First 1
if ($analyzer) {
    try {
        $violations = Invoke-ScriptAnalyzer -Path $scriptDir -Recurse -ErrorAction Stop
        $errs = $violations | Where-Object { $_.Severity -eq 'Error' }
        if ($errs.Count -eq 0) {
            Add-Result 'CI-ANALYZER' 'PASS' '§8.7' "PSScriptAnalyzer 无 Error 级违规（warn=$($violations.Count - $errs.Count)）。"
        } else {
            Add-Result 'CI-ANALYZER' 'FAIL' '§8.7' "PSScriptAnalyzer 报告 $($errs.Count) 个 Error 级违规。" -Actual $errs
        }
    } catch {
        Add-Result 'CI-ANALYZER' 'FAIL' '§8.7' "Analyzer 执行异常: $($_.Exception.Message)" -Actual $_.Exception.Message
    }
} else {
    Add-Result 'CI-ANALYZER' 'SKIP' '§8.6.3' 'PSScriptAnalyzer 模块未安装，跳过静态规则检查。' `
        -SkipReason 'CI 镜像未提供 PSScriptAnalyzer（建议后续在 workflow 安装 PSGallery 模块）'
}

# --- 3. lib.psm1 纯函数自测 ---------------------------------------------------

# 3.1 DIP → px（§2.3，half away from zero）
$dipCases = @(
    @{ Dip = 36;  Dpi = 96;  Expected = 36 },
    @{ Dip = 36;  Dpi = 150; Expected = 56 },   # 36*150/96 = 56.25 → 56
    @{ Dip = 128; Dpi = 96;  Expected = 128 },
    @{ Dip = 48;  Dpi = 200; Expected = 100 },  # 48*200/96 = 100
    @{ Dip = 40;  Dpi = 150; Expected = 63 }    # 40*150/96 = 62.5 → 63（away from zero）
)
$dipFail = @()
foreach ($c in $dipCases) {
    $px = Convert-DipToPx -Dip $c.Dip -Dpi $c.Dpi
    if ($px -ne $c.Expected) { $dipFail += @{ Case = $c; Actual = $px } }
}
if ($dipFail.Count -eq 0) {
    Add-Result 'CI-DIP' 'PASS' '§2.3' 'DIP→px 换算用例全部通过。' -Actual ($dipCases | ForEach-Object { "$($_.Dip)@$($_.Dpi)=$($_.Expected)" })
} else {
    Add-Result 'CI-DIP' 'FAIL' '§2.3' 'DIP→px 换算存在偏差。' -Actual $dipFail
}

# 3.2 矩形比对（容差 ±1 px）
$exp = [PSCustomObject]@{ X = 0; Y = 0; W = 128; H = 48 }
$okActual = [PSCustomObject]@{ X = 1; Y = 0; W = 128; H = 49 }
$badActual = [PSCustomObject]@{ X = 5; Y = 0; W = 130; H = 48 }
$cmpOk = Compare-Rect -Expected $exp -Actual $okActual
$cmpBad = Compare-Rect -Expected $exp -Actual $badActual
if ($cmpOk.Pass -and -not $cmpBad.Pass) {
    Add-Result 'CI-RECT' 'PASS' '§9.10' '矩形容差比对：±1 px 通过，越界失败。'
} else {
    Add-Result 'CI-RECT' 'FAIL' '§9.10' "矩形比对判定错误: ok=$($cmpOk.Pass) bad=$($cmpBad.Pass)"
}

# 3.3 结果对象与报告往返
$r1 = New-QaResult -Id 'SELF-1' -Status 'PASS' -DocRef '§1' -Message 'self test'
$r2 = New-QaResult -Id 'SELF-2' -Status 'FAIL' -DocRef '§1' -Message 'self fail'
if (-not $ReportPath) {
    $ReportPath = Join-Path $scriptDir 'evidence/ci-run-selfcheck.json'
}
$report = Export-QaReport -Results @($r1, $r2) -OutPath $ReportPath -Suite 'ci-run'
$readBack = Get-Content -LiteralPath $ReportPath -Raw | ConvertFrom-Json
if ($readBack.Summary.PASS -eq 1 -and $readBack.Summary.FAIL -eq 1 -and $readBack.Results.Count -eq 2) {
    Add-Result 'CI-REPORT' 'PASS' '§9.10' 'JSON 报告往返：汇总计数与结果条目一致。'
} else {
    Add-Result 'CI-REPORT' 'FAIL' '§9.10' '报告汇总计数不符。' -Actual $readBack.Summary
}

# --- 汇总 ---------------------------------------------------------------------

$report = Export-QaReport -Results $results -OutPath $ReportPath -Suite 'ci-run'
$fail = ($results | Where-Object { $_.Status -eq 'FAIL' }).Count
$pass = ($results | Where-Object { $_.Status -eq 'PASS' }).Count
$skip = ($results | Where-Object { $_.Status -eq 'SKIP' }).Count
Write-QaLog 'INFO' "汇总: PASS=$pass FAIL=$fail SKIP=$skip 报告=$ReportPath"
if ($fail -gt 0) { exit 1 }
exit 0
