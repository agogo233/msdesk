# @author kongweiguang

<#
.SYNOPSIS
    构建 NNDesk Windows x64 便携包（免安装 zip）。
.DESCRIPTION
    将 release 构建产出的 nndesk-desktop.exe（重命名为 nnDesk.exe）与 nndesk-host.exe
    连同 LICENSE、README 打包为免安装便携 zip。不含 Inno Setup 依赖，输出
    nnDesk-<Version>-windows-x86_64-portable.zip，供用户免安装直接运行。
#>

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [Parameter(Mandatory = $true)]
    [string]$OutputDirectory,
    [string]$Target = 'x86_64-pc-windows-msvc'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# 校验目录路径不是磁盘根目录，避免清空暂存目录时发生破坏性误删。
function Resolve-SafeDirectory {
    param([Parameter(Mandatory = $true)][string]$Path)

    $resolved = [IO.Path]::GetFullPath($Path)
    if ([string]::IsNullOrWhiteSpace($resolved) -or [IO.Path]::GetPathRoot($resolved) -eq $resolved) {
        throw "Unsafe directory path: $resolved"
    }
    return $resolved
}

$repository = Resolve-SafeDirectory (Join-Path $PSScriptRoot '..')
$output = Resolve-SafeDirectory $OutputDirectory
$stage = Resolve-SafeDirectory (Join-Path $output 'windows-portable-stage')

$releaseDir = Join-Path $repository "target\$Target\release"
if (-not (Test-Path -LiteralPath (Join-Path $releaseDir 'nndesk-desktop.exe') -PathType Leaf)) {
    $fallbackDir = Join-Path $repository 'target\release'
    if (Test-Path -LiteralPath (Join-Path $fallbackDir 'nndesk-desktop.exe') -PathType Leaf) {
        $releaseDir = $fallbackDir
    }
}

$desktopBin = Join-Path $releaseDir 'nndesk-desktop.exe'
$hostBin = Join-Path $releaseDir 'nndesk-host.exe'
$licenseFile = Join-Path $repository 'LICENSE'
$readmeFile = Join-Path $repository 'README.md'

foreach ($required in @($desktopBin, $hostBin, $licenseFile, $readmeFile)) {
    if (-not (Test-Path -LiteralPath $required -PathType Leaf)) {
        throw "Required portable packaging input is missing: $required"
    }
}

if (Test-Path -LiteralPath $stage) {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
New-Item -ItemType Directory -Path $stage, $output -Force | Out-Null

Copy-Item -LiteralPath $desktopBin -Destination (Join-Path $stage 'nnDesk.exe') -Force
Copy-Item -LiteralPath $hostBin -Destination (Join-Path $stage 'nndesk-host.exe') -Force
Copy-Item -LiteralPath $licenseFile -Destination (Join-Path $stage 'LICENSE.txt') -Force
Copy-Item -LiteralPath $readmeFile -Destination (Join-Path $stage 'README.md') -Force

$portablePath = Join-Path $output "nnDesk-v$Version-windows-x86_64-portable.zip"
if (Test-Path -LiteralPath $portablePath) {
    Remove-Item -LiteralPath $portablePath -Force
}
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $portablePath -CompressionLevel Optimal
Remove-Item -LiteralPath $stage -Recurse -Force

Write-Output "Built portable package: $portablePath"
