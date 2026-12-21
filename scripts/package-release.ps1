#Requires -Version 5.1
[CmdletBinding()]
param(
    [switch] $Preview,
    [string] $Api = $env:OPENBVE_API,
    [string] $Sdk = "${env:ProgramFiles(x86)}\Windows Kits\10"
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$base = 'ModernBVE-v1.14.1.4rs-beta4-hotfix1-win64'
if ($Preview) {
    # Never replace the published ZIP when testing an unreleased build.
    $base = $base.Replace('-win64', '-preview-win64')
}
$display = 'ModernBVE v1.14.1.4rs beta 4 Hotfix 1'
$ref = (Resolve-Path -LiteralPath "$root\..\reference\OpenBVE-master").Path
if (!$Api) { throw 'Supply -Api with the path to the full OpenBVE 1.14.1.4 OpenBveApi.dll.' }
$Api = (Resolve-Path -LiteralPath $Api).Path
$Sdk = (Resolve-Path -LiteralPath $Sdk).Path
$dist = [IO.Directory]::CreateDirectory("$root\dist").FullName
$stage = Join-Path $dist $base
$zip = "$stage.zip"
$utf8 = [Text.UTF8Encoding]::new($false)

function New-ReleaseDirectory([string] $Path) {
    [void][IO.Directory]::CreateDirectory($Path)
}

function Copy-ReleaseFile([string] $Source, [string] $Directory) {
    if (!(Test-Path -LiteralPath $Source -PathType Leaf)) { throw "Missing $Source" }
    Copy-Item -LiteralPath $Source -Destination $Directory
}

function Write-DependencyNotices {
    $dir = "$stage\licenses"
    New-ReleaseDirectory $dir
    Copy-ReleaseFile "$ref\licenses\OpenTK.txt" $dir
    Copy-ReleaseFile "$root\LICENSE-Fidelity-MIT" $stage
    $notice = Get-ChildItem -LiteralPath "$Sdk\Licenses" -Directory |
        Where-Object { Test-Path -LiteralPath "$($_.FullName)\sdk_third_party_notices.rtf" } |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    Copy-ReleaseFile "$($notice.FullName)\sdk_third_party_notices.rtf" $dir
    $meta = cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw 'Cannot read Cargo dependency metadata' }
    $text = [Text.StringBuilder]::new()
    [void]$text.AppendLine('Rust dependencies and source downloads')
    [void]$text.AppendLine('Symphonia (c) The Project Symphonia Developers. Unmodified MPL-2.0 sources at the URLs below. License at https://mozilla.org/MPL/2.0/')
    foreach ($pkg in ($meta | ConvertFrom-Json).packages | Where-Object source | Sort-Object name,version) {
        $id = "$($pkg.name)-$($pkg.version)"
        [void]$text.AppendLine("$id   $($pkg.license)   https://crates.io/api/v1/crates/$($pkg.name)/$($pkg.version)/download")
        $files = Get-ChildItem -LiteralPath (Split-Path -Parent $pkg.manifest_path) -File |
            Where-Object { $_.Name -match '^(COPYING|LICEN[CS]E|NOTICE)' }
        foreach ($file in $files) {
            New-ReleaseDirectory "$dir\rust\$id"
            Copy-ReleaseFile $file.FullName "$dir\rust\$id"
        }
    }
    [IO.File]::WriteAllText("$dir\Rust.txt", $text.ToString(), $utf8)
}

function Test-PortableRelease {
    $temp = Join-Path ([IO.Path]::GetTempPath()) ("ModernBVE-" + [guid]::NewGuid().ToString('N'))
    if ($temp.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Set TEMP to a directory outside the checkout to verify portability.'
    }
    New-ReleaseDirectory $temp
    # Exercise the actual ZIP outside the checkout. Running a staged build
    # directly would include its freshly written logs in the archive.
    $unpacked = Join-Path $temp $base
    $exe = Join-Path $unpacked 'ModernBVE.exe'
    $saved = @{}
    foreach ($key in 'DXC','PATH','OPENBVE_PLUGIN_WORKER','MODERNBVE_CONTENT') {
        $saved[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
    }
    Push-Location -LiteralPath $temp
    try {
        [IO.Compression.ZipFile]::ExtractToDirectory($zip,$temp)
        foreach ($item in 'Settings','logs','LegacyContent','UserData','Railway','Train') {
            if (Test-Path -LiteralPath "$unpacked\$item") { throw "Unexpected $item in ZIP" }
        }
        foreach ($file in 'modernbve-mcp.exe','worker\openbve-plugin-worker.exe','dxcompiler.dll','dxil.dll','temporal\ModernBVETemporal.dll','install-temporal.ps1','assets\shaders-bin\manifest.json') {
            if (!(Test-Path -LiteralPath "$unpacked\$file" -PathType Leaf)) { throw "Missing $file in ZIP" }
        }
        # A forced nonexistent DXC prevents fallback to PATH or the Windows SDK.
        $env:DXC = "$temp\absent-dxc.exe"
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
        $env:OPENBVE_PLUGIN_WORKER = $null
        $env:MODERNBVE_CONTENT = "$temp\empty"
        $version = & $exe --version
        if ($LASTEXITCODE -or $version -ne "$display (x86_64-windows)") { throw "Wrong version: $version" }
        Write-Host "$version in $temp"
        $png = Join-Path $temp 'smoke.png'
        & $exe --backend dx12 --rt off --headless-frames 1 --preview hud --dump-frame $png
        if ($LASTEXITCODE) { throw 'Standalone DX12 smoke test failed' }
        $bytes = [IO.File]::ReadAllBytes($png)
        if ($bytes.Length -lt 100 -or [BitConverter]::ToString($bytes,0,8) -ne '89-50-4E-47-0D-0A-1A-0A') { throw 'Invalid smoke PNG' }
        Copy-Item -LiteralPath $png -Destination "$root\target\modernbve-release-smoke.png" -Force
        Remove-Item -LiteralPath $png
    } finally {
        Pop-Location
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key,$saved[$key],'Process') }
        if (Test-Path -LiteralPath $unpacked) {
            $dir = Get-Item -LiteralPath $unpacked
            if ($dir.FullName -ne [IO.Path]::GetFullPath($unpacked) -or
                $dir.Parent.FullName -ne [IO.Path]::GetFullPath($temp) -or
                $dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected smoke test directory' }
            Remove-Item -LiteralPath $dir.FullName -Recurse -Force
        }
        if (!(Get-ChildItem -LiteralPath $temp -Force)) { [IO.Directory]::Delete($temp) }
    }
}

$flags = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath $root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$root=ModernBVE", "--remap-path-prefix=$env:USERPROFILE=build", '-C', 'link-arg=/PDBALTPATH:%_PDB%') -join [char]31
    cargo build --release -p openbve-app -p openbve-mcp --locked
    if ($LASTEXITCODE) { throw 'Release build failed' }

    # Never archive a previous run's Settings, additional DLLs or user content.
    if ((Get-Item -LiteralPath $dist).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'dist must be a local directory' }
    $previous = "$root\target\package-backups\$([guid]::NewGuid().ToString('N'))"
    foreach ($path in @($stage, $zip, "$zip.sha256")) {
        if (Test-Path -LiteralPath $path) {
            $item = Get-Item -LiteralPath $path
            if ((Split-Path -Parent $item.FullName) -ne $dist) { throw 'Unexpected output path' }
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing to move a linked output' }
            New-ReleaseDirectory $previous
            Move-Item -LiteralPath $path -Destination $previous
        }
    }
    New-ReleaseDirectory $stage
    Copy-ReleaseFile "$root\target\release\ModernBVE.exe" $stage
    Copy-ReleaseFile "$root\target\release\modernbve-mcp.exe" $stage
    New-ReleaseDirectory "$stage\docs"
    foreach ($guide in 'DEBUGGING_MCP.md','REPORTING_ISSUES.md','OPENBVE_PARITY.md') {
        Copy-ReleaseFile "$root\docs\$guide" "$stage\docs"
    }
    # Ship our bridge and notices. Vendor binaries come directly from the
    # pinned upstream downloads when the player opts in.
    & "$root\scripts\build-temporal.ps1" -Output "target/release"
    if ($LASTEXITCODE) { throw 'DX12 temporal bridge build failed' }
    New-ReleaseDirectory "$stage\temporal"
    foreach ($file in 'ModernBVETemporal.dll','FidelityFX-license.txt','Streamline-license.txt','nis.license.txt','reflex.license.txt','nvngx_dlss.license.txt') {
        Copy-ReleaseFile "$root\target\release\temporal\$file" "$stage\temporal"
    }
    Copy-Item -LiteralPath "$root\scripts\fetch-temporal.ps1" -Destination "$stage\install-temporal.ps1"
    & "$root\crates\openbve-plugin-host\worker\build.ps1" -Output "$stage\worker" -Api $Api
    if ($LASTEXITCODE) { throw 'x86 worker build failed' }
    foreach ($file in 'openbve-plugin-worker.exe','OpenBveApi.dll','RouteManager2.dll','TrainManager.dll','LibRender2.dll','OpenTK.dll') {
        if (!(Test-Path -LiteralPath "$stage\worker\$file" -PathType Leaf)) { throw "Missing worker dependency $file" }
    }
    $inputPlugins = Join-Path (Split-Path -Parent $Api) 'Data\InputDevicePlugins'
    if (Test-Path -LiteralPath $inputPlugins -PathType Container) {
        New-ReleaseDirectory "$stage\InputDevicePlugins"
        foreach ($file in Get-ChildItem -LiteralPath $inputPlugins -File | Where-Object { $_.Name -match '\.dll(\.config)?$' }) {
            Copy-ReleaseFile $file.FullName "$stage\InputDevicePlugins"
        }
    }
    foreach ($file in 'dxcompiler.dll','dxil.dll') {
        Copy-ReleaseFile "$Sdk\Redist\D3D\x64\$file" $stage
    }
    foreach ($file in 'README.md','CHANGELOG.md','RELEASE_NOTES.md','LICENSE','LICENSE-OpenBVE-BSD','LICENSE-Studio-MIT') {
        Copy-ReleaseFile "$root\$file" $stage
    }
    $assets = "$stage\assets"
    New-ReleaseDirectory $assets
    & "$root\target\release\modernbve-shader-bake.exe" --out "$assets\shaders-bin" --dxc "$Sdk\Redist\D3D\x64\dxcompiler.dll"
    if ($LASTEXITCODE) { throw 'Offline shader precompilation failed' }
    Copy-ReleaseFile "$root\crates\openbve-app\branding\ModernBVE-128.png" $assets
    Copy-ReleaseFile "$root\crates\openbve-app\branding\ModernBVE.png" $assets
    $readme = [IO.File]::ReadAllText("$stage\README.md").Replace("crates/openbve-app/branding/", "assets/")
    [IO.File]::WriteAllText("$stage\README.md", $readme, $utf8)
    foreach ($sub in 'Languages','In-game','Controls','Menu','Compatibility','Flags','Cursors') {
        $src = "$ref\assets\$sub"
        New-ReleaseDirectory "$assets\$sub"
        foreach ($file in Get-ChildItem -LiteralPath $src -Recurse -File) {
            if ($file.Name -match '^(logo(_[0-9]+)?|banner)\.png$') { continue }
            if ($file.Extension -notin '.xlf','.png','.cfg','.controls','.wav' -and
                !($sub -eq 'Compatibility' -and $file.Extension -in '.csv','.b3d','.xml','.bmp','.dat','.txt')) { continue }
            $path = "$assets\$sub\" + $file.FullName.Substring($src.Length+1)
            New-ReleaseDirectory (Split-Path -Parent $path)
            Copy-ReleaseFile $file.FullName $path
        }
    }
    foreach ($file in 'Languages\en-US.xlf','Languages\zh-HK.xlf','Languages\zh-TW.xlf','Languages\ja-JP.xlf','Controls\Default.controls','In-game\Default\interface.cfg','Menu\icon_folder.png','Compatibility\Signals\Japanese.xml','Compatibility\Signals\Japanese\signal_post.csv','Compatibility\Signals\Graphics\light_red.png') {
        if (!(Test-Path -LiteralPath "$assets\$file" -PathType Leaf)) { throw "Missing UI file $file" }
    }
    Write-DependencyNotices
    if (Test-Path -LiteralPath "$stage\Settings") { throw 'Unexpected local Settings in release' }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage,$zip,[IO.Compression.CompressionLevel]::Optimal,$true)
    Test-PortableRelease
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$zip.sha256", "$hash  $base.zip" + [Environment]::NewLine, $utf8)
    Write-Host "$zip  SHA256 $hash"
} finally {
    Pop-Location
    $env:CARGO_ENCODED_RUSTFLAGS = $flags
}
