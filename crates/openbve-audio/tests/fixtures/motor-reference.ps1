# The default input and output are synthetic. Keep installed traces under target/.
param([string]$TrainDat, [string]$TraceName)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../../../..')).Path
$source = Join-Path $repo '../reference/OpenBVE-master/source'
$motor = Join-Path $source 'TrainManager/Motor'
$build = Join-Path $repo 'target/motor-reference'
New-Item -Path $build -ItemType Directory -Force | Out-Null
if ($TrainDat) {
    if ($TraceName -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Specify a simple trace name' }
    $output = Join-Path $build "$TraceName.txt"
} else {
    $TrainDat = Join-Path $PSScriptRoot 'motor.dat'
    $output = Join-Path $PSScriptRoot 'motor.txt'
}
$parser = Get-Content -Raw -LiteralPath "$source/Plugins/Train.OpenBve/Train/BVE/TrainDatParser.cs"
$init = $parser.Substring($parser.IndexOf('BVEMotorSoundTable[] Tables ='))
$init = $init.Substring(0, $init.IndexOf('// parse configuration'))
$cases = $parser.Substring($parser.IndexOf('case "#motor_p1":'))
$cases = $cases.Substring(0, $cases.IndexOf('} break;', $cases.IndexOf('Array.Resize(ref Tables[msi].Entries, n);')) + 8)
$code = Get-Content -Raw -LiteralPath "$PSScriptRoot/motor-reference.cs"
$code.Replace('// INITIALIZE_TABLES', $init).Replace('// MOTOR_CASES', $cases) |
    Set-Content -LiteralPath "$build/Reference.cs" -Encoding utf8
$sdk = Get-ChildItem "$env:ProgramFiles/dotnet/sdk" -Directory | Sort-Object Name -Descending | Select-Object -First 1
$fx = Join-Path $env:SystemRoot 'Microsoft.NET/Framework64/v4.0.30319'
dotnet "$($sdk.FullName)/Roslyn/bincore/csc.dll" -nologo -noconfig -nostdlib "-r:$fx/mscorlib.dll" "-r:$fx/System.dll" "-r:$fx/System.Core.dll" "-out:$build/Reference.exe" "$build/Reference.cs" "$source/OpenBveApi/Math/Math.cs" "$motor/AbstractMotorSound.cs" "$motor/BVE4/MotorSound.cs" "$motor/BVE4/MotorSoundTable.cs" "$motor/BVE4/MotorSoundTable.Entry.cs"
if ($LASTEXITCODE) { throw 'Reference compilation failed' }
& "$build/Reference.exe" $TrainDat $output
if ($LASTEXITCODE) { throw 'Reference execution failed' }
