#Requires -Version 5.1
param([string]$SDK="target/graphics-sdk", [string]$Output="target/release")
$ErrorActionPreference="Stop"
$root=(Resolve-Path "$PSScriptRoot/..").Path
Push-Location -LiteralPath $root
try {
    $sdkDir=(Resolve-Path -LiteralPath $SDK).Path
    $sl=Join-Path $sdkDir "streamline"
    $amd=Join-Path $sdkDir "amd"
    $src=Join-Path $root "crates\openbve-rhi\temporal"
    $out=(New-Item -Path (Join-Path $Output "temporal") -ItemType Directory -Force).FullName
    $obj=(New-Item -Path "target/temporal-obj" -ItemType Directory -Force).FullName
    $vs=& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    $dxc=Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\dxc.exe" | Sort-Object FullName -Descending | Select-Object -First 1
    if (!$vs -or !$dxc) {throw "MSVC x64 tools and Windows SDK DXC required"}
    & $dxc.FullName -T cs_6_6 -E unpack -Fh "$obj\unpack.h" -Vn extractShader "$src\convert.hlsl"
    if ($LASTEXITCODE) {throw "DXC unpack"}
    & $dxc.FullName -T cs_6_6 -E pack -Fh "$obj\pack.h" -Vn composeShader "$src\convert.hlsl"
    if ($LASTEXITCODE) {throw "DXC pack"}
    & "$src\build.cmd" "$vs" "$src" "$obj" "$sl" "$amd" "$out"
    if ($LASTEXITCODE) {throw "Failed to build temporal bridge"}
    foreach ($name in "sl.common","sl.interposer","sl.dlss","sl.dlss_d","sl.dlss_g","sl.pcl","sl.reflex","nvngx_dlss","nvngx_dlssd","nvngx_dlssg") {
        Copy-Item -LiteralPath "$sl\bin\x64\$name.dll" -Destination $out
    }
    Copy-Item -Path "$sl\bin\x64\*.license.txt" -Destination $out
    Copy-Item -LiteralPath "$sl\license.txt" -Destination "$out\Streamline-license.txt"
    Copy-Item -LiteralPath "$amd\PrebuiltSignedDLL\amd_fidelityfx_dx12.dll" -Destination $out
    Get-Content "$amd\ffx-api\include\ffx_api\ffx_upscale.h" -First 21 | Set-Content -Encoding UTF8 "$out\FidelityFX-license.txt"
} finally {Pop-Location}
