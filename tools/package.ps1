<#
.SYNOPSIS
  IsleDesk Release 打包脚本：把 isled.exe、示例配置与随仓库文档组装成可下载 zip。

.DESCRIPTION
  校验 exe 存在后组装 staging 目录，调用 Compress-Archive 产出
  IsleDesk-v<Version>-windows-x64.zip。缺失的文档 / 示例配置只告警，不阻断打包。

.PARAMETER Version
  发布版本号（取自根 Cargo.toml 的 [workspace.package] version），默认 0.0.2。

.PARAMETER ExePath
  编译产物 isled.exe 路径，默认 target/release/isled.exe。

.PARAMETER OutDir
  产物输出目录（zip 与 staging 都放在这里），默认 dist。

.PARAMETER RepoRoot
  仓库根目录（用于查找 README.md / RUNBOOK.md / LICENSE），默认脚本上级目录。

.EXAMPLE
  pwsh tools/package.ps1 -Version 0.0.2 -ExePath target/release/isled.exe
#>

[CmdletBinding()]
param(
    [string]$Version = '0.0.2',
    [string]$ExePath = 'target/release/isled.exe',
    [string]$OutDir = 'dist',
    [string]$RepoRoot = (Split-Path -Parent $PSScriptRoot)
)

$ErrorActionPreference = 'Stop'

# 1. 校验 exe 存在；缺失视为打包失败（exit 2）。
if (-not (Test-Path -LiteralPath $ExePath)) {
    Write-Error "isled.exe not found: $ExePath"
    exit 2
}

# 2. 准备干净的 staging 目录。
$stage = Join-Path $OutDir 'stage'
if (Test-Path -LiteralPath $stage) {
    Remove-Item -Recurse -Force -LiteralPath $stage
}
New-Item -ItemType Directory -Force -Path $stage | Out-Null

# exe → stage/isled.exe
Copy-Item -LiteralPath $ExePath -Destination (Join-Path $stage 'isled.exe') -Force

# config.sample.toml：依次在 exe 同级、RepoRoot\dist 下找；找不到只告警。
$configSample = @(
    (Join-Path (Split-Path -Parent $ExePath) 'config.sample.toml'),
    (Join-Path $RepoRoot (Join-Path 'dist' 'config.sample.toml'))
) | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1

if ($configSample) {
    Copy-Item -LiteralPath $configSample -Destination (Join-Path $stage 'config.sample.toml') -Force
    Write-Host "packaged config.sample.toml from $configSample"
} else {
    Write-Warning "config.sample.toml not found; zip will ship without it"
}

# 可选文档：README.md / RUNBOOK.md / LICENSE，缺一个 warn 即可，不报错。
$docs = @('README.md', 'RUNBOOK.md', 'LICENSE')
foreach ($doc in $docs) {
    $src = Join-Path $RepoRoot $doc
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination (Join-Path $stage $doc) -Force
        Write-Host "packaged $doc"
    } else {
        Write-Warning "missing optional file: $doc"
    }
}

# 3. 打 zip。
$zipName = "IsleDesk-v$Version-windows-x64.zip"
$zipPath = Join-Path $OutDir $zipName
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -Force -LiteralPath $zipPath
}

Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zipPath -Force

# 4. 汇报 zip 绝对路径与大小。
$zip = Get-Item -LiteralPath $zipPath
$size = $zip.Length
Write-Host "zip: $($zip.FullName)"
Write-Host "size: $size bytes"

# 清理 staging。
Remove-Item -Recurse -Force -LiteralPath $stage

exit 0
