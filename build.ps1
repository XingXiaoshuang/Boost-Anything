param([string]$Iscc = 'F:\Inno Setup 6\ISCC.exe')
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

# 优先采用已安装的 Rust。此机器使用 E 盘缓存的 rustup，避免依赖开发者的登录配置。
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cache = 'E:\DevCaches\mt-rust'
    if (-not (Test-Path "$cache\cargo\bin\cargo.exe")) { throw '请先安装 Rust x64 MSVC 工具链。' }
    $env:CARGO_HOME = "$cache\cargo"
    $env:RUSTUP_HOME = "$cache\rustup"
    $env:Path = "$env:CARGO_HOME\bin;$env:Path"
}
if (-not $env:GPUI_FXC_PATH) {
    $kits = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' KitsRoot10
    $env:GPUI_FXC_PATH = (Get-Item "$kits\bin\10.*\x64\fxc.exe" | Sort-Object FullName -Descending | Select-Object -First 1).FullName
}
if (-not (Test-Path -LiteralPath $Iscc)) { throw "找不到 Inno Setup 编译器 $Iscc" }
if (-not $env:GPUI_FXC_PATH -or -not (Test-Path -LiteralPath $env:GPUI_FXC_PATH)) { throw '找不到 Windows SDK 的 fxc.exe。' }

function Invoke-CargoStep {
    Write-Host "cargo $args"
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args 失败" }
}
Invoke-CargoStep fmt --check
Invoke-CargoStep clippy --locked --all-targets '--' -D warnings
Invoke-CargoStep test --locked
Invoke-CargoStep build --locked
Invoke-CargoStep build --locked --release
$target = (& cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json).target_directory
if ($LASTEXITCODE -ne 0 -or -not $target) { throw '读取 Cargo 输出目录失败。' }
New-Item -ItemType Directory -Path dist -Force | Out-Null
Copy-Item -LiteralPath "$target\release\Boost-Anything.exe" -Destination 'dist\Boost-Anything.exe' -Force
& $Iscc 'Boost-Anything.iss'
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup 打包失败。' }
Get-ChildItem -LiteralPath dist -Filter '*.exe' | Select-Object Name, Length
