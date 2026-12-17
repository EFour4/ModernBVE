# Run on Windows with .NET SDK + .NET Framework. Keep generated C# under target/.
# Compile upstream methods unedited, dropping only override where the host base
# class is absent. Fail instead of silently accepting a moved signature.
$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "../../../../..")).Path
$tm = Join-Path $repo "../reference/OpenBVE-master/source/TrainManager"
$framework = Join-Path $env:SystemRoot "Microsoft.NET/Framework64/v4.0.30319"
$sdk = Get-ChildItem "$env:ProgramFiles/dotnet/sdk" -Directory | Sort-Object Name -Descending | Select-Object -First 1
$csc = Join-Path $sdk.FullName "Roslyn/bincore/csc.dll"
$temp = Join-Path $repo "target/physics-reference"
New-Item -Path $temp -ItemType Directory -Force | Out-Null
$shim = Join-Path $temp "Fixture.cs"
$exe = Join-Path $temp "Fixture.exe"
$template = Get-Content -LiteralPath "$PSScriptRoot/Fixture.cs.in" -Raw
function Get-ReferenceMember($source, $signature) {
    $code = Get-Content -LiteralPath (Join-Path $tm $source) -Raw
    $match = [regex]::Match($code, '(?ms)^(\t+)' + [regex]::Escape($signature) + '.*?^\1\}')
    if (!$match.Success) { throw "Cannot extract $signature in $source" }
    if ($signature -eq 'public override void Update(') { return $match.Value }
    return $match.Value.Replace('public override ', 'public ')
}
$members = @{
    Resistance = 'Car/Axle/BVEAxle.cs', 'public override double GetResistance('
    MotorLimit = 'Car/Axle/BVEAxle.cs', 'public override double CriticalWheelSlipAccelerationForElectricMotor('
    BrakeLimit = 'Car/Axle/BVEAxle.cs', 'public override double CriticalWheelSlipAccelerationForFrictionBrake('
    Jerk = 'Car/CarBase.cs', 'private static double GetJerkValue('
    Speed = 'Car/CarBase.cs', 'public void UpdateSpeed('
    Consist = 'Train/TrainBase.cs', 'private void UpdateSpeeds('
    ConstantSpeed = 'Car/Systems/ConstantSpeedDevice.cs', 'public void Update(ref double Acceleration)'
    HoldBrake = 'Car/Systems/HoldBrake.cs', 'public void Update(ref double Deceleration, bool Enabled)'
    Target = 'Motor/BVE4/BVEMotorCar.cs', 'public override double TargetAcceleration'
    Rate = 'Brake/CarBrake.cs', 'internal double GetRate('
    Deceleration = 'Brake/CarBrake.cs', 'public double DecelerationAtServiceMaximumPressure('
    Pneumatic = 'Brake/AirBrake/ElectricCommandBrake.cs', 'public override void Update('
    Straight = 'Brake/AirBrake/ElectromagneticStraightAirBrake.cs', 'public override void Update('
    Automatic = 'Brake/AirBrake/AutomaticAirBrake.cs', 'public override void Update('
    AutomaticHandle = 'Handles/Brake/Handles.AirBrake.cs', 'public override void Update('
    Regenerative = 'Brake/AirBrake/ElectricCommandBrake.cs', 'public override double CurrentMotorDeceleration('
}
foreach ($entry in $members.GetEnumerator()) {
    $member = Get-ReferenceMember $entry.Value[0] $entry.Value[1]
    $template = $template.Replace("/*$($entry.Key)*/", $member)
}
$template | Set-Content -LiteralPath $shim -Encoding utf8
dotnet $csc -nologo -noconfig -nostdlib "-r:$framework/mscorlib.dll" "-r:$framework/System.dll" "-out:$exe" $shim "$tm/Power/AccelerationCurve.cs" "$tm/Power/BVE/BVEAccelerationCurve.cs" "$tm/Brake/CarBrake.BrakeType.cs" "$tm/Brake/ElectroPneumaticBrakeType.cs" "$tm/Handles/Brake/Handles.AirBrake.States.cs"
if ($LASTEXITCODE) { throw "Reference compile failed" }
& $exe "$PSScriptRoot/traces.txt" "$PSScriptRoot/consist.txt"
if ($LASTEXITCODE) { throw "Reference run failed" }
$handles = Join-Path $temp "Handles.exe"
dotnet $csc -nologo -noconfig -nostdlib "-r:$framework/mscorlib.dll" "-out:$handles" "$PSScriptRoot/Handles.cs" "$tm/Handles/CabHandles.cs" "$tm/Handles/Brake/Handles.AirBrake.States.cs"
if ($LASTEXITCODE) { throw "CabHandles reference compile failed" }
& $handles "$PSScriptRoot/handles.txt"
if ($LASTEXITCODE) { throw "CabHandles reference run failed" }
