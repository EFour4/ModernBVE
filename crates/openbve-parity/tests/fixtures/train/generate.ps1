# Exercise the checked-out TrainDatParser acceleration switch arm verbatim.
# Only file selection, host logging and selection of the format are shimmed.
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../../../../../..")).Path
$source = Join-Path $root "reference/OpenBVE-master/source"
$parser = Join-Path $source "Plugins/Train.OpenBve/Train/BVE"
$framework = Join-Path $env:SystemRoot "Microsoft.NET/Framework64/v4.0.30319"
$sdk = Get-ChildItem "$env:ProgramFiles/dotnet/sdk" -Directory | Sort-Object Name -Descending | Select-Object -First 1
$csc = Join-Path $sdk.FullName "Roslyn/bincore/csc.dll"
$temp = Join-Path $root "openbve-rs/target/train-reference"
New-Item -Path $temp -ItemType Directory -Force | Out-Null
$shim = Join-Path $temp "Fixture.cs"
$exe = Join-Path $temp "Fixture.exe"
$lines = Get-Content -LiteralPath "$parser/TrainDatParser.cs"
$start = ($lines | Select-String 'case "#acceleration":' | Select-Object -Last 1).LineNumber
$end = ($lines | Select-String 'case "#performance":' | Where-Object LineNumber -gt $start | Select-Object -First 1).LineNumber
$arm = ($lines[($start-1)..($end-2)] -join [Environment]::NewLine)
$unit = ($lines | Select-String 'private const double KmhToMs =').Line
@"
using System;
using System.IO;
using System.Globalization;
using TrainManager.Power;
using Train.OpenBve;
using OpenBveApi.Math;
enum MessageType { Error }
class Plugin {
    $unit
    public static class CurrentHost {
        public static void AddMessage(MessageType t, bool missing, string msg) { Console.Error.WriteLine(msg); }
    }
    static string At(int line, string file) => " at " + file + ":" + line;
    static void Main(string[] args) {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        string FileName = args[0];
        string[] Lines = File.ReadAllLines(FileName);
        using (var output = new StreamWriter(args[1],false,new System.Text.UTF8Encoding(false))) {
            foreach(var currentFormat in new[]{ TrainDatFormats.openBVE, TrainDatFormats.BVE1200000 }) {
                int i = Array.IndexOf(Lines, "#ACCELERATION"), n = 0;
                BveAccelerationCurve[] AccelerationCurves = {};
                switch(Lines[i].ToLowerInvariant()) {
                    $arm
                }
                foreach(var curve in AccelerationCurves) {
                    curve.Multiplier = 1.0;
                    foreach(double speed in new double[]{ -1, 0, 5, 10, 15, 20, 27.5, 40 })
                        output.WriteLine("{0} {1:R} {2:R}",currentFormat,speed,curve.GetAccelerationOutput(speed));
                }
            }
        }
    }
}
"@ | Set-Content -LiteralPath $shim -Encoding utf8
dotnet $csc -nologo -noconfig -nostdlib "-r:$framework/mscorlib.dll" "-r:$framework/System.dll" "-r:$framework/System.Core.dll" "-out:$exe" $shim "$parser/TrainDatparser.Formats.cs" "$source/TrainManager/Power/AccelerationCurve.cs" "$source/TrainManager/Power/BVE/BVEAccelerationCurve.cs" "$source/OpenBveApi/Math/Math.cs"
if ($LASTEXITCODE) { throw "Reference compile failed" }
& $exe "$PSScriptRoot/train.dat" "$PSScriptRoot/curves.txt"
if ($LASTEXITCODE) { throw "Reference parsing failed" }
