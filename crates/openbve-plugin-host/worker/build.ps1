param(
    [Parameter(Mandatory)][string] $Output,
    [string] $Api,
    [switch] $Fixtures
)
$ErrorActionPreference = 'Stop'
$Output = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)).FullName
$apiDll = Join-Path $Output 'OpenBveApi.dll'
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path $vswhere) {
    $vs = & $vswhere -latest -products '*' -requires Microsoft.Component.MSBuild -property installationPath
}
$csc = "$vs\MSBuild\Current\Bin\Roslyn\csc.exe"
if (!(Test-Path $csc)) { throw 'Install Visual Studio Build Tools with MSBuild and Roslyn.' }
function Invoke-CSharpCompiler {
    & $csc /nologo /optimize+ /warnaserror+ /reference:System.Runtime.Serialization.dll @args
    if ($LASTEXITCODE -ne 0) { throw 'C# build failed' }
}

if (!$Api -or $Fixtures) {
    $ref = (Resolve-Path "$PSScriptRoot\..\..\..\..\reference\OpenBVE-master\source\OpenBveApi").Path
}
if ($Api) {
    $Api = (Resolve-Path -LiteralPath $Api).Path
    if ($Api -ne $apiDll) { Copy-Item -LiteralPath $Api -Destination $apiDll }
    # TGMTNetBridge's WCU references simulator assemblies beyond IRuntime.
    # Copy only these managed sidecars from the selected API distribution.
    foreach ($name in @('RouteManager2.dll', 'TrainManager.dll', 'LibRender2.dll', 'OpenTK.dll')) {
        $source = Join-Path (Split-Path -Parent $Api) $name
        $destination = Join-Path $Output $name
        if ($source -ne $destination -and (Test-Path -LiteralPath $source -PathType Leaf)) {
            Copy-Item -LiteralPath $source -Destination $destination
        }
    }
} else {
    # Build the checked-out API's actual IRuntime types without pulling the
    # simulator, package manager or graphics stack into the worker.
    $files = (Get-ChildItem "$ref\Runtime" -Recurse -Filter '*.cs').FullName
    Invoke-CSharpCompiler /target:library "/out:$apiDll" @files "$ref\Properties\AssemblyInfo.cs" `
        "$ref\Graphics\Colors.MessageColors.cs" "$ref\Interface\Key.cs" "$ref\Interface\Input\Commands.cs" `
        "$ref\System\Path.cs" "$PSScriptRoot\TrackFollower.cs"
}

# Only a full simulator API exposes IInputDevice. Keep the minimal ATS fixture build independent.
$inputSupport = @()
if ($Api) {
    $inputSupport = @('/define:INPUT_CONFIG', '/reference:System.Windows.Forms.dll', "$PSScriptRoot\InputConfig.cs")
}
$signals = @()
if ($Api -and (Test-Path -LiteralPath "$Output/TrainManager.dll") -and (Test-Path -LiteralPath "$Output/RouteManager2.dll") -and (Test-Path -LiteralPath "$Output/LibRender2.dll")) {
    $signals = @('/define:ROUTE_SECTIONS', "/reference:$Output/TrainManager.dll", "/reference:$Output/RouteManager2.dll", "/reference:$Output/LibRender2.dll", "$PSScriptRoot/Signals.cs")
}
Invoke-CSharpCompiler @inputSupport @signals /target:exe /platform:x86 /baseaddress:0x00400000 "/out:$Output\openbve-plugin-worker.exe" "/reference:$apiDll" `
    "$PSScriptRoot\Worker.cs" "$PSScriptRoot\Native.cs" "$PSScriptRoot\PreferredImage.cs"

if ($Fixtures -and $Api) {
    Invoke-CSharpCompiler /target:library /reference:System.Windows.Forms.dll "/out:$Output\Input.dll" "/reference:$apiDll" "$PSScriptRoot\fixtures\Input.cs"
    $probe = [IO.Directory]::CreateDirectory((Join-Path $Output 'input-settings'))
    & "$Output\openbve-plugin-worker.exe" --input-config "$Output\Input.dll" $probe.FullName
    if ($LASTEXITCODE -ne 0 -or (Get-Content -Raw -LiteralPath (Join-Path $probe.FullName 'input-test.txt')) -ne 'Load Config Unload') {
        throw 'Input configuration lifecycle failed'
    }
}
if ($Fixtures) {
    $ats = (Get-ChildItem "$ref\..\Plugins\OpenBveAts" -Filter '*.cs').FullName
    Invoke-CSharpCompiler /target:library "/out:$Output\OpenBveAts.dll" "/reference:$apiDll" @ats
    Invoke-CSharpCompiler /target:library "/out:$Output\Managed.dll" "/reference:$apiDll" "$PSScriptRoot\fixtures\Managed.cs"
    Invoke-CSharpCompiler /target:library /define:PASS "/out:$Output\Pass.dll" "/reference:$apiDll" "$PSScriptRoot\fixtures\Managed.cs"
    $vc = Get-ChildItem "$vs\VC\Tools\MSVC" -Directory | Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
    $sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\Lib" -Directory |
        Where-Object { Test-Path "$($_.FullName)\um\x86\kernel32.lib" } | Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
    & "$vc\bin\Hostx64\x86\cl.exe" /nologo /LD /MT /W4 /WX "/Fo$Output\Native.obj" "$PSScriptRoot\fixtures\Native.c" `
        /link /base:0x6C900000 "/libpath:$vc\lib\x86" "/libpath:$sdk\um\x86" "/libpath:$sdk\ucrt\x86" `
        "/def:$PSScriptRoot\fixtures\Native.def" "/out:$Output\Native.dll" "/implib:$Output\Native.lib"
    if ($LASTEXITCODE -ne 0) { throw 'C fixture build failed' }
    # Relink the same object with only the Elve spelling exported.
    (Get-Content "$PSScriptRoot\fixtures\Native.def") -replace 'Elapse','Elve=Elapse' |
        Set-Content -Encoding Ascii -LiteralPath "$Output\Elve.def"
    & "$vc\bin\Hostx64\x86\link.exe" /nologo /dll "/libpath:$vc\lib\x86" "/libpath:$sdk\um\x86" "/libpath:$sdk\ucrt\x86" `
        "$Output\Native.obj" "/def:$Output\Elve.def" "/out:$Output\Elve.dll" "/implib:$Output\Elve.lib"
    if ($LASTEXITCODE -ne 0) { throw 'Elve fixture build failed' }
}
