# @author kongweiguang
# nnDesk Web 一键构建脚本（Windows PowerShell 5.1 / 7 兼容）：
# 1. 编译纯 Rust WASM 核心（wasm32-unknown-unknown --release，无需 clang/C 工具链）；
# 2. 运行 wasm-bindgen 输出 ES 模块至 dist/pkg；
# 3. 拷贝 web/** 静态资源至 dist/，供 `nndesk-server --web-dir code/nndesk-web/dist` 直接挂载。

$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$DistDir = Join-Path $RootDir "dist"
$PkgDir = Join-Path $DistDir "pkg"
$WebSrcDir = Join-Path $RootDir "web"
$WasmOut = Join-Path $RootDir "target\wasm32-unknown-unknown\release\nndesk_web.wasm"

function Invoke-Native {
    param([string]$Exe, [string[]]$ArgsList, [string]$Label)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $Exe @ArgsList
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prev
    }
    if ($code -ne 0) {
        throw "$Label 失败（退出码 $code）"
    }
}

Write-Host "==> [1/4] 编译 nndesk-web -> wasm32-unknown-unknown (release)..." -ForegroundColor Cyan
Push-Location $RootDir
$prevRustFlags = $env:RUSTFLAGS
try {
    $env:RUSTFLAGS = '--cfg getrandom_backend="wasm_js"'
    Invoke-Native "cargo" @("build", "--locked", "--target", "wasm32-unknown-unknown", "--release") "cargo build wasm32"
} finally {
    if ($null -eq $prevRustFlags) {
        Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    } else {
        $env:RUSTFLAGS = $prevRustFlags
    }
    Pop-Location
}

if (-not (Test-Path $WasmOut)) {
    throw "未找到预期 WASM 产物：$WasmOut"
}

Write-Host "==> [2/4] 准备输出目录 $DistDir ..." -ForegroundColor Cyan
if (Test-Path $DistDir) {
    Remove-Item -Recurse -Force $DistDir
}
New-Item -ItemType Directory -Force -Path $PkgDir | Out-Null

Write-Host "==> [3/4] 拷贝前端静态资源到 $DistDir ..." -ForegroundColor Cyan
Copy-Item -Recurse -Force (Join-Path $WebSrcDir "*") $DistDir

Write-Host "==> [4/4] 运行 wasm-bindgen 生成 ES 绑定 -> $PkgDir ..." -ForegroundColor Cyan
$wasmBindgen = Get-Command wasm-bindgen -ErrorAction SilentlyContinue
if (-not $wasmBindgen) {
    throw "未检测到 wasm-bindgen CLI，请先运行：cargo install wasm-bindgen-cli --version 0.2.130 --locked"
}
Invoke-Native $wasmBindgen.Source @("--target", "web", "--no-typescript", "--out-dir", $PkgDir, $WasmOut) "wasm-bindgen"

$wasmOpt = Get-Command wasm-opt -ErrorAction SilentlyContinue
if ($wasmOpt) {
    Write-Host "==> [可选] 使用 wasm-opt (-Oz) 压缩体积..." -ForegroundColor DarkCyan
    $bgWasm = Join-Path $PkgDir "nndesk_web_bg.wasm"
    Invoke-Native $wasmOpt.Source @("-Oz", "--strip-debug", "--enable-bulk-memory", "--enable-nontrapping-float-to-int", "--enable-sign-ext", $bgWasm, "-o", $bgWasm) "wasm-opt"
}

Write-Host "==> [5/5] 计算产物内容哈希并原子注入 dist/sw.js 与 dist/transport.js ..." -ForegroundColor Cyan
$hashInputFiles = Get-ChildItem -Recurse -File $DistDir |
    Where-Object { $_.Extension -in @(".wasm", ".js", ".html", ".css", ".svg", ".webmanifest") }
$entries = New-Object System.Collections.Generic.List[string]
foreach ($f in $hashInputFiles) {
    $fh = (Get-FileHash -Algorithm SHA256 -Path $f.FullName).Hash.ToLowerInvariant()
    $rel = $f.FullName.Substring($DistDir.Length + 1).Replace('\', '/')
    $entries.Add("${rel}:${fh}")
}
$entries.Sort([System.StringComparer]::Ordinal)
$sha = [System.Security.Cryptography.SHA256]::Create()
$payload = if ($entries.Count -gt 0) { ($entries -join "`n") + "`n" } else { "" }
$bytes = [System.Text.Encoding]::UTF8.GetBytes($payload)
$buildHash = ([System.BitConverter]::ToString($sha.ComputeHash($bytes)).Replace("-", "").ToLowerInvariant()).Substring(0, 12)
$sha.Dispose()

foreach ($targetRel in @("sw.js", "transport.js")) {
    $targetPath = Join-Path $DistDir $targetRel
    $raw = [System.IO.File]::ReadAllText($targetPath, [System.Text.Encoding]::UTF8)
    $updated = $raw.Replace("__NNDESK_BUILD_ID__", $buildHash)
    [System.IO.File]::WriteAllText($targetPath, $updated, (New-Object System.Text.UTF8Encoding($false)))
}
Write-Host "    BUILD_ID = $buildHash" -ForegroundColor DarkGreen

Write-Host "==> 构建完成！可直接挂载：nndesk-server --web-dir `"$DistDir`"" -ForegroundColor Green
Get-ChildItem -Recurse -File $DistDir | Select-Object @{N="File";E={$_.FullName.Substring($DistDir.Length + 1)}}, Length | Format-Table -AutoSize
