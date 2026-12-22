# `tools/qa/logscan.psm1` 的自检（纯逻辑，Linux 上就能跑）。
#
# 为什么要有它：dock-smoke.ps1 那条「日志里 present 结果打点」的判据，只有在
# 交互桌面上才会被走到；而它坏掉的方式（截尾、跨会话串号、读不到当没有）
# 恰恰是**在没有桌面时也完全能测的纯逻辑**。所以把逻辑抽进 psm1，在这里拿
# 造出来的日志逐条钉住——每次 CI 都跑，秒级。
#
# 用法：pwsh -NoProfile -File tools/qa/logscan_test.ps1
# 退出码：0 全过；1 有断言失败。

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'logscan.psm1') -Force

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('logscan-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null

$pass = 0
$fail = 0
function Assert-True {
    param([bool]$Ok, [string]$Name, [string]$Detail = '')
    if ($Ok) {
        $script:pass++
        Write-Host ("[PASS] {0}{1}" -f $Name, $(if ($Detail) { " — $Detail" } else { '' }))
    } else {
        $script:fail++
        Write-Host ("[FAIL] {0}{1}" -f $Name, $(if ($Detail) { " — $Detail" } else { '' }))
    }
}

function Write-Fixture {
    param([string]$Name, [string]$Text)
    $path = Join-Path $tmp $Name
    [IO.File]::WriteAllText($path, $Text, [Text.UTF8Encoding]::new($false))
    return $path
}

$utf8 = [Text.UTF8Encoding]::new($false)
$present = 'present ok 1032,1207 495x155（第 {0} 帧） app=85c44dd1'
$anchor = Get-LogScanAnchor

try {
    # --- 1. 不按行数截尾：present ok 在开头，会话一长旧读法就数不到 ----------
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add("2026-12-22 17:00:00 [info] {0}" -f ($present -f 1))
    $lines.Add("2026-12-22 17:00:00 [info] {0}" -f ($present -f 2))
    for ($i = 0; $i -lt 300; $i++) {
        $lines.Add('2026-12-22 17:00:00 [info] 采样第 ' + $i + ' 行（凑长度）')
    }
    $p1 = Write-Fixture 'long.log' (($lines -join "`n") + "`n")
    $s1 = Get-SessionLog -Path $p1
    $newWay = Measure-LogLine -Text $s1.Text -Pattern 'present ok'
    $oldWay = @(Get-Content -LiteralPath $p1 -Tail 60 | Where-Object { $_ -match 'present ok' }).Count
    Assert-True ($newWay -eq 2) '整份扫描数得到开头的 present ok' ("新读法 $newWay 条 / 共 $($s1.Lines) 行")
    Assert-True ($oldWay -eq 0) '旧读法（-Tail 60）在同一份日志上数不到' ("数到 $oldWay 条，这就是要修的病")

    # --- 2. 会话分界：上一轮的 [quit] 不许数进本轮 -----------------------------
    $prev = @()
    for ($i = 0; $i -lt 5; $i++) { $prev += "2026-12-22 16:00:00 [info] [quit] 上一轮第 $i 条" }
    $cur = @(
        "2026-12-22 17:00:00 [info] $anchor 5 份、单份上限 10 MB"
        '2026-12-22 17:00:00 [info] 日志保留 5 份，上一次的日志已排成 isled.log.1（挪 1 个，删 0 个）'
        "2026-12-22 17:00:00 [info] $($present -f 1)"
        '2026-12-22 17:00:01 [info] 按 --no-tray 跳过托盘图标'
    )
    $p2 = Write-Fixture 'rotate-failed.log' ((($prev + $cur) -join "`n") + "`n")
    $s2 = Get-SessionLog -Path $p2
    $anchoredQuit = Measure-LogLine -Text $s2.Text -Pattern '\[quit\]'
    $wholeQuit = Measure-LogLine -Text ([IO.File]::ReadAllText($p2, [Text.Encoding]::UTF8)) -Pattern '\[quit\]'
    Assert-True $s2.Anchored '能找到会话锚点' ("读到的会话 $($s2.Lines) 行")
    Assert-True ($anchoredQuit -eq 0) '锚点之前的 [quit] 不计入本轮' ("锚点后 $anchoredQuit 条 / 整份 $wholeQuit 条")
    Assert-True ((Measure-LogLine -Text $s2.Text -Pattern 'present ok') -eq 1) '锚点之后的 present ok 照常数到'

    # --- 3. 锚点缺失：整份算，但必须自报 Anchored=$false ----------------------
    $p3 = Write-Fixture 'no-anchor.log' "2026-12-22 17:00:00 [info] 只有普通行`n2026-12-22 17:00:01 [info] [quit] 假的`n"
    $s3 = Get-SessionLog -Path $p3
    Assert-True (-not $s3.Anchored) '锚点缺失时 Anchored=false（不假装定位成功）'
    Assert-True ($s3.Lines -eq 2) '锚点缺失时退回整份' ("$($s3.Lines) 行")

    # --- 4. 有界等待：后到的终止行能等到 -------------------------------------
    $p4 = Write-Fixture 'late.log' "2026-12-22 17:00:00 [info] $anchor 5 份`n"
    $job = Start-Job -ScriptBlock {
        param($P, $Line)
        Start-Sleep -Milliseconds 400
        [IO.File]::AppendAllText($P, $Line + "`n", [Text.UTF8Encoding]::new($false))
    } -ArgumentList $p4, '2026-12-22 17:00:02 [info] [quit] 内核窗口已销毁，退出'
    $w4 = Wait-SessionLog -Path $p4 -TimeoutMs 8000 -PollMs 50
    [void](Wait-Job $job -Timeout 10)
    Remove-Job $job -Force -ErrorAction SilentlyContinue
    Assert-True $w4.Ok '后到的终止行被等到' ("等了 $($w4.WaitedMs) ms")
    Assert-True ($w4.WaitedMs -ge 300) '确实是等出来的（不是一读就有）' ("$($w4.WaitedMs) ms")
    Assert-True ($w4.WaitedMs -lt 8000) '等到就立刻收工（不是死等到点）' ("$($w4.WaitedMs) ms")

    # --- 5. 有界等待：等不到就到点收工，且不把「没等到」当成「没有」 ----------
    $p5 = Write-Fixture 'never.log' "2026-12-22 17:00:00 [info] $anchor 5 份`n2026-12-22 17:00:01 [info] 没有终止行`n"
    $w5 = Wait-SessionLog -Path $p5 -TimeoutMs 300 -PollMs 50
    Assert-True (-not $w5.Ok) '等不到就 Ok=false'
    Assert-True ([string]::IsNullOrEmpty($w5.Error)) '等不到但读到了，Error 为空'
    Assert-True ($w5.WaitedMs -ge 300 -and $w5.WaitedMs -lt 1500) '耗时落在超时附近' ("$($w5.WaitedMs) ms")
    Assert-True ($null -ne $w5.Session -and $w5.Session.Lines -eq 2) 'Session 带回最后一次读到的内容' ("$($w5.Session.Lines) 行")

    # --- 6. 读不到要报错，不是当成空文件 -------------------------------------
    $w6 = Wait-SessionLog -Path (Join-Path $tmp 'does-not-exist.log') -TimeoutMs 200 -PollMs 50
    Assert-True (-not $w6.Ok) '读不到文件时 Ok=false'
    Assert-True (-not [string]::IsNullOrEmpty($w6.Error)) '读不到文件时 Error 带原因' ($w6.Error -replace "`n", ' ')
    Assert-True ($null -eq $w6.Session) '读不到文件时不给 Session 快照'

    # --- 7. 参数契约：非法取整直接抛，不静默夹取 -----------------------------
    $threw = $false
    try { [void](Wait-SessionLog -Path $p5 -TimeoutMs 100 -PollMs 0) } catch { $threw = $true }
    Assert-True $threw 'PollMs=0 直接抛错'
    $threw = $false
    try { [void](Wait-SessionLog -Path $p5 -TimeoutMs -1 -PollMs 50) } catch { $threw = $true }
    Assert-True $threw 'TimeoutMs<0 直接抛错'
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ('{0} passed, {1} failed, {2} total' -f $pass, $fail, ($pass + $fail))
if ($fail -gt 0) { exit 1 } else { exit 0 }
