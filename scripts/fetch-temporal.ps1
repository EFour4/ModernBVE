#Requires -Version 5.1
# Optional DX12 files. The release ships this as install-temporal.ps1.
param([string] $Cache)
$ErrorActionPreference = "Stop"
$runtime = $MyInvocation.MyCommand.Name -eq "install-temporal.ps1"
if (!$Cache) {
    $Cache = if ($runtime) { "$env:LOCALAPPDATA/ModernBVE/graphics-sdk" } else { "$PSScriptRoot/../target/graphics-sdk" }
}
$root = (New-Item -ItemType Directory -Force -Path $Cache).FullName
$ProgressPreference = 'SilentlyContinue'
if ($runtime) {
    $out = Join-Path $PSScriptRoot "temporal"
    if (!(Test-Path -LiteralPath "$out/ModernBVETemporal.dll")) { throw "Extract the entire Windows ZIP first." }
    Write-Host "Fetching Streamline 2.14.16 and FidelityFX 1.1.4. See the licenses in temporal before use."
}
function Get-VerifiedSdkFile([string]$Url, [string]$Destination, [string]$Sha256) {
    if ((Test-Path -LiteralPath $Destination) -and (Get-FileHash -LiteralPath $Destination).Hash -eq $Sha256) { return }
    New-Item -ItemType Directory -Path (Split-Path -Parent $Destination) -Force | Out-Null
    Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile "$Destination.partial"
    if ((Get-FileHash -LiteralPath "$Destination.partial").Hash -ne $Sha256) { throw "SHA-256 mismatch for $Url" }
    Move-Item -LiteralPath "$Destination.partial" -Destination $Destination -Force
}
Get-VerifiedSdkFile "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip" "$root/streamline.zip" "32041E51DB0CAB709A271B72A352281B690C2ABBD669A827809401A5DD23956B"
if (!$runtime) {
    Expand-Archive -LiteralPath "$root/streamline.zip" -DestinationPath "$root/streamline" -Force
}
$files = @{
    "ffx-api/include/ffx_api/ffx_api_loader.h" = "7BE51B7BF1E640B84C0C7F22A9DB50A6816DEBCE3755B51224E56C89501659C3"
    "ffx-api/include/ffx_api/ffx_api_types.h" = "DEE2782813D22047C068E0FB27D1347324F8CE79D280A4672848B3B294CB12FE"
    "ffx-api/include/ffx_api/ffx_api.h" = "408B4203545E8299ED188FBB1D9DDFE0932B73EA6E8B14FE10EDCF1F45771561"
    "ffx-api/include/ffx_api/ffx_framegeneration.h" = "344936DCCF49267D4421D1D74DC6DB617D0A83C5A9F5991841325E812A38F127"
    "ffx-api/include/ffx_api/ffx_upscale.h" = "1155BCDCEA9C10E6A95507BC9422CA062A853AC84250F0B09A637A66836B3AC1"
    "ffx-api/include/ffx_api/dx12/ffx_api_dx12.h" = "215804FBA316ACB81D2C463B6BBCE36C53CC63465C15B8C9858554C8111FAE24"
    "PrebuiltSignedDLL/amd_fidelityfx_dx12.dll" = "12A5081257EC95B0B53AD51B4A87FB3C03F97FE0BBB59F9496968F8D50EF93A6"
}
foreach ($path in $files.Keys) {
    if ($runtime -and !$path.EndsWith('.dll')) { continue }
    Get-VerifiedSdkFile "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/v1.1.4/$path" "$root/amd/$path" $files[$path]
}
if ($runtime) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead("$root/streamline.zip")
    try {
        foreach ($name in "sl.common","sl.interposer","sl.dlss","sl.dlss_d","sl.dlss_g","sl.pcl","sl.reflex","nvngx_dlss","nvngx_dlssd","nvngx_dlssg") {
            $entry = $zip.GetEntry("bin/x64/$name.dll")
            if (!$entry) { throw "Missing $name.dll in Streamline" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, "$out/$name.dll", $true)
        }
    } finally { $zip.Dispose() }
    Copy-Item -LiteralPath "$root/amd/PrebuiltSignedDLL/amd_fidelityfx_dx12.dll" -Destination $out -Force
    Write-Host "Installed DX12 runtimes in $out"
}
