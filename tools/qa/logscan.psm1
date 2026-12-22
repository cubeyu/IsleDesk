# 会话日志扫描：把「这一次运行的日志」从 isled.log 里切出来，并做有界等待。
#
# 为什么要有这个模块（第一百零五批）：`tools/qa/dock-smoke.ps1` 原来用
# `Get-Content $logPath -Tail 60` 数 `[quit]` 与 `present ok`。两处都会骗人：
#
#   1. 按行数截尾。`present ok` 由 `bins/isled/src/dock.rs:982 log_present()` 写，
#      只在第 1–3 帧与每 120 帧各写一条，落在**日志开头**；会话一长就落出尾巴，
#      尾巴里数到 0 条 → 判红的是读法，不是产品。（这与第一百零四批修掉的
#      `crates/isle-selftest` 那条判据是同一个病。）
#   2. 不区分是「哪一次运行」。`log_rotate::rotate()` 在启动时把上一次的
#      `isled.log` 排成 `.1`，正常路径下当前文件就是本次会话；但轮转失败时
#      （`rotate` 出错只写一条警告、不阻断启动）当前文件里还留着上一轮的行，
#      整段扫描会把上一轮的 `[quit]` 数进来 → 假绿。
#
# 所以这里切两个口子：
#   · 「不按行数截断」——读整份文件，只在**最后一条** `日志策略：保留` 之后取会话。
#     那一行是 `bins/isled/src/app.rs rotate_logs()` 在 `rotate()` **之前**写的第一条
#     日志，每次启动恰好一条：轮转成功时它跟老日志一起被搬进 `.1`（当前文件里没有，
#     此时当前文件本身就是本次会话，切不到就当整份算）；轮转失败时它留在当前文件里，
#     正好成了本次会话的分界线。
#   · 「有界等待」——`--quit` 只是把消息投给主实例，teardown 里还要 join 帧线程，
#     进程消失 ≠ 清理写完。等 teardown 的最后一行 `[quit] 内核窗口已销毁，退出`
#     真的落到日志里（最多几秒），再数；等不到就把「等了多久、读到几行、读盘报错」
#     一起交出去，不许把「没读到时的情况」当成「没有这行」。
#
# 纯逻辑，不碰窗口、不碰桌面：`tools/qa/logscan_test.ps1` 在 Linux 上就能跑。

# `rotate_logs()` 每次启动写的第一条日志，也是会话分界线。
$script:SessionAnchor = '日志策略：保留'

# teardown 的最后一行：它落了，说明这一轮的清理已经写完。
$script:TeardownFinal = '\[quit\] 内核窗口已销毁，退出'

function Get-LogScanAnchor {
    return $script:SessionAnchor
}

function Get-LogScanFinalLine {
    return $script:TeardownFinal
}

# 读整份 isled.log，切出最后一次启动之后的会话部分。
#
# 读盘失败**往上抛**：调用方要么把错误写进判据 detail，要么自己判红；
# 不许在这里把它变成空串——「读不到」和「没有这行」是两件事。
function Get-SessionLog {
    param([Parameter(Mandatory = $true)][string]$Path)

    $bytes = [IO.File]::ReadAllBytes($Path)
    $text = [Text.Encoding]::UTF8.GetString($bytes).Replace("`r", '')
    $anchor = $text.LastIndexOf($script:SessionAnchor)
    $anchored = $anchor -ge 0
    $session = if ($anchored) { $text.Substring($anchor) } else { $text }
    $trimmed = $session.TrimEnd("`n")
    [pscustomobject]@{
        Text     = $session
        Anchored = $anchored
        Lines    = if ($trimmed.Length -eq 0) { 0 } else { @($trimmed -split "`n").Count }
        Bytes    = $bytes.Length
    }
}

# 在给定文本里按行数匹配（不做截尾、不做 head/tail）。
function Measure-LogLine {
    param(
        [string]$Text = '',
        [Parameter(Mandatory = $true)][string]$Pattern
    )

    if ([string]::IsNullOrEmpty($Text)) { return 0 }
    return @($Text -split "`n" | Where-Object { $_ -match $Pattern }).Count
}

# 有界等待：反复读会话日志，直到 `Pattern` 的行数 ≥ 1，或到点收工。
#
# 返回的 `Session` 是**最后一次成功读到**的会话快照（没读到过就是 $null），
# 所以调用方在 `Ok = $false` 时也能报出「读到了几行、最后读到的是什么」。
function Wait-SessionLog {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [string]$Pattern = $script:TeardownFinal,
        [int]$TimeoutMs = 5000,
        [int]$PollMs = 100
    )

    if ($TimeoutMs -lt 0) { throw "TimeoutMs 不能为负：$TimeoutMs" }
    if ($PollMs -lt 1) { throw "PollMs 必须 ≥1：$PollMs" }

    $sw = [Diagnostics.Stopwatch]::StartNew()
    $session = $null
    $readError = ''
    while ($true) {
        try {
            $session = Get-SessionLog -Path $Path
            $readError = ''
            if ((Measure-LogLine -Text $session.Text -Pattern $Pattern) -ge 1) {
                return [pscustomobject]@{
                    Ok       = $true
                    WaitedMs = [int]$sw.ElapsedMilliseconds
                    Session  = $session
                    Error    = ''
                }
            }
        } catch {
            $readError = $_.Exception.Message
        }
        if ($sw.ElapsedMilliseconds -ge $TimeoutMs) { break }
        Start-Sleep -Milliseconds $PollMs
    }

    [pscustomobject]@{
        Ok       = $false
        WaitedMs = [int]$sw.ElapsedMilliseconds
        Session  = $session
        Error    = $readError
    }
}

Export-ModuleMember -Function Get-SessionLog, Measure-LogLine, Wait-SessionLog, Get-LogScanAnchor, Get-LogScanFinalLine
