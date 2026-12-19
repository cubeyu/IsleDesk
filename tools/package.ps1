<#
.SYNOPSIS
  IsleDesk 绿色版打包脚本：把 release 产物组装成可直接解压运行的 zip。

.DESCRIPTION
  流程（每步打印耗时，可重复执行，先清输出目录）：
    1. 校验 isled.exe 存在；
    2. 清理并重建 staging 目录；
    3. 复制 exe，尽力剥离符号（strip.exe 不可用则跳过并说明；release profile 已 strip symbols）；
    4. 生成 README.txt / 自启脚本，拷贝 LICENSE / THIRD-PARTY.md；
    5. 对 zip 内全部 payload 文件算 SHA256，写入 SHA256SUMS.txt；
    6. 用 System.IO.Compression.ZipFile 打包（保 UTF-8 文件名），再对 zip 本身算一份校验和。
  全部文本文件以 UTF-8 无 BOM 写出。

.PARAMETER Version
  发布版本号，默认 0.0.6（与 Cargo.toml 的 [workspace.package] version 对齐）。用于 zip 文件名与 README.txt 标注。

.PARAMETER ExePath
  编译产物 isled.exe 路径，默认 target/release/isled.exe。

.PARAMETER OutDir
  产物输出目录（zip、SHA256SUMS.txt、staging 都放在这里），默认 dist。

.PARAMETER RepoRoot
  仓库根目录（查找 LICENSE / THIRD-PARTY.md），默认脚本上级目录。

.EXAMPLE
  pwsh tools/package.ps1 -Version 0.0.6 -ExePath target/release/isled.exe
#>

[CmdletBinding()]
param(
    [string]$Version = '0.0.6',
    [string]$ExePath = 'target/release/isled.exe',
    [string]$OutDir = 'dist',
    [string]$RepoRoot = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'

# UTF-8 无 BOM 编码器（README / 脚本 / 校验和文件一律走它）
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Write-Utf8NoBom([string]$Path, [string]$Content) {
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function Get-Sha256([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $fs = [System.IO.File]::OpenRead($Path)
        try {
            $bytes = $sha.ComputeHash($fs)
        } finally {
            $fs.Dispose()
        }
    } finally {
        $sha.Dispose()
    }
    return ([BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
}

$stepWatch = [System.Diagnostics.Stopwatch]::StartNew()
function Step([string]$Label) {
    $stepWatch.Stop()
    Write-Host ("[{0,-28}] {1,7:N1} ms" -f $Label, $stepWatch.Elapsed.TotalMilliseconds)
    $stepWatch.Restart()
}

# ---------------------------------------------------------------------------
# 1. 校验 exe
# ---------------------------------------------------------------------------
if (-not (Test-Path -LiteralPath $ExePath)) {
    Write-Error "isled.exe not found: $ExePath"
    exit 2
}
$exeItem = Get-Item -LiteralPath $ExePath
Write-Host ("exe: {0} ({1:N0} bytes)" -f $exeItem.FullName, $exeItem.Length)
Step '1. 校验 exe'

# ---------------------------------------------------------------------------
# 2. 清理输出目录（可重复执行）
# ---------------------------------------------------------------------------
if (Test-Path -LiteralPath $OutDir) {
    Get-ChildItem -LiteralPath $OutDir -Force | Remove-Item -Recurse -Force
} else {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
}
$stage = Join-Path $OutDir 'stage'
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Step '2. 清理并重建 staging'

# ---------------------------------------------------------------------------
# 3. 复制 exe + 尽力 strip 符号
# ---------------------------------------------------------------------------
$stageExe = Join-Path $stage 'isled.exe'
Copy-Item -LiteralPath $ExePath -Destination $stageExe -Force

# 找 strip.exe：先 PATH，再 devshell 便携 mingw 常见位置。
$strip = $null
$stripCmd = Get-Command strip.exe -ErrorAction SilentlyContinue
if ($stripCmd) {
    $strip = $stripCmd.Source
} else {
    $stripCandidates = @(
        (Join-Path $env:LOCALAPPDATA 'IsleDesk\toolchain\mingw64\bin\strip.exe'),
        (Join-Path $env:USERPROFILE '.rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\rust-llvm-strip.exe')
    )
    $strip = $stripCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}

if ($strip) {
    Write-Host "strip: $strip"
    & $strip -s $stageExe
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "strip exited with code $LASTEXITCODE; keeping unstripped copy."
    } else {
        Write-Host "strip: 已剥离符号（release profile 另带 strip=symbols）"
    }
} else {
    Write-Warning 'strip.exe 未找到，跳过符号剥离；release profile 已配置 strip="symbols"，产物不带调试符号。'
}
Step '3. 复制 exe / 尽力 strip'

# ---------------------------------------------------------------------------
# 4. 生成 README.txt、自启脚本；拷贝 LICENSE / THIRD-PARTY.md
# ---------------------------------------------------------------------------
$readme = @"
IsleDesk v$Version — Windows 桌面 Dock / 外观调度托盘程序（绿色免安装版，MIT 许可）。
双击 isled.exe 运行；托盘出现绿色图标即正常，本程序不弹主窗口。
卸载：先运行 uninstall-autostart.ps1 移除开机自启，再删除本目录与 %APPDATA%\IsleDesk。
"@
Write-Utf8NoBom (Join-Path $stage 'README.txt') ($readme.TrimEnd() + "`r`n")

$installScript = @'
# install-autostart.ps1 — 注册 IsleDesk 开机自启（HKCU Run，不需要管理员）
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'isled.exe'
if (-not (Test-Path -LiteralPath $exe)) {
    Write-Error "isled.exe not found next to this script: $exe"
    exit 2
}
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
New-Item -Path $runKey -Force | Out-Null
New-ItemProperty -Path $runKey -Name 'IsleDesk' -Value "`"$exe`"" -PropertyType String -Force | Out-Null
Write-Host "已写入自启值：$runKey\IsleDesk -> `"$exe`""
'@
Write-Utf8NoBom (Join-Path $stage 'install-autostart.ps1') ($installScript.TrimEnd() + "`r`n")

$uninstallScript = @'
# uninstall-autostart.ps1 — 移除 IsleDesk 开机自启（HKCU Run）
$ErrorActionPreference = 'Stop'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$existing = Get-ItemProperty -Path $runKey -Name 'IsleDesk' -ErrorAction SilentlyContinue
if ($existing) {
    Remove-ItemProperty -Path $runKey -Name 'IsleDesk' -Force
    Write-Host '已删除自启值 IsleDesk。'
} else {
    Write-Host '自启值 IsleDesk 不存在，无需删除。'
}
'@
Write-Utf8NoBom (Join-Path $stage 'uninstall-autostart.ps1') ($uninstallScript.TrimEnd() + "`r`n")

foreach ($doc in 'LICENSE', 'THIRD-PARTY.md') {
    $src = Join-Path $RepoRoot $doc
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination (Join-Path $stage $doc) -Force
        Write-Host "packaged $doc"
    } else {
        Write-Warning "missing optional file: $doc"
    }
}
Step '4. 生成文档 / 自启脚本'

# ---------------------------------------------------------------------------
# 5. 对 zip 内 payload 算 SHA256 → SHA256SUMS.txt
# ---------------------------------------------------------------------------
$payload = Get-ChildItem -LiteralPath $stage -File | Where-Object { $_.Name -ne 'SHA256SUMS.txt' }
$manifest = @()
$sumsLines = @()
foreach ($f in $payload) {
    $hash = Get-Sha256 $f.FullName
    $manifest += [pscustomobject]@{ Name = $f.Name; Bytes = $f.Length; Sha256 = $hash }
    $sumsLines += ("{0}  {1}" -f $hash, $f.Name)
}

$nowUtc = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd HH:mm:ss UTC')
$sumsHeader = "# IsleDesk v$Version 绿色版校验和（SHA256）`r`n# 生成: $nowUtc`r`n"
$sumsContent = $sumsHeader + ($sumsLines -join "`r`n") + "`r`n"
Write-Utf8NoBom (Join-Path $stage 'SHA256SUMS.txt') $sumsContent
Step '5. 计算 payload SHA256'

# ---------------------------------------------------------------------------
# 6. 打包 zip（ZipFile，保 UTF-8 名），再算 zip 自身校验和
# ---------------------------------------------------------------------------
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipName = "isled-v$Version-win64.zip"
$zipPath = Join-Path $OutDir $zipName
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -Force -LiteralPath $zipPath
}
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stage, $zipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)
$zipItem = Get-Item -LiteralPath $zipPath
$zipHash = Get-Sha256 $zipPath

# 输出目录留一份完整校验和：zip 内条目 + zip 归档自身
$archiveSums = $sumsHeader + ($sumsLines -join "`r`n") + "`r`n" +
    ("# archive: $zipName`r`n{0}  {1}`r`n" -f $zipHash, $zipName)
Write-Utf8NoBom (Join-Path $OutDir 'SHA256SUMS.txt') $archiveSums
Step '6. 打包 zip / 归档校验和'

# ---------------------------------------------------------------------------
# 汇报
# ---------------------------------------------------------------------------
Write-Host ''
Write-Host '===== 绿色版打包结果 ====='
Write-Host ("zip: {0}" -f $zipItem.FullName)
Write-Host ("zip size: {0:N0} bytes" -f $zipItem.Length)
Write-Host ("zip SHA256: {0}" -f $zipHash)
Write-Host '--- 包内文件 ---'
$manifest | ForEach-Object {
    Write-Host ("  {0,-26} {1,10:N0} B  {2}" -f $_.Name, $_.Bytes, $_.Sha256)
}
Write-Host 'SHA256SUMS.txt: ' (Join-Path $OutDir 'SHA256SUMS.txt')

# 清 staging
Remove-Item -Recurse -Force -LiteralPath $stage

exit 0
