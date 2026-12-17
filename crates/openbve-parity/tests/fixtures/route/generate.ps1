# Compile the geometry cases in Namespaces/Track/Track.cs. The shim supplies
# storage for one block, splits these simple rows and accepts diagnostics.
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../../../../../..")).Path
$source = Join-Path $root "reference/OpenBVE-master/source"
$parser = Join-Path $source "Plugins/Route.CsvRw/Namespaces/Track"
$framework = Join-Path $env:SystemRoot "Microsoft.NET/Framework64/v4.0.30319"
$sdk = Get-ChildItem "$env:ProgramFiles/dotnet/sdk" -Directory | Sort-Object Name -Descending | Select-Object -First 1
$csc = Join-Path $sdk.FullName "Roslyn/bincore/csc.dll"
$temp = Join-Path $root "openbve-rs/target/route-geometry-reference"
New-Item -Path $temp -ItemType Directory -Force | Out-Null
$shim = Join-Path $temp "Fixture.cs"
$exe = Join-Path $temp "Fixture.exe"
$lines = Get-Content -LiteralPath "$parser/Track.cs"
$start = ($lines | Select-String 'case TrackCommand.Accuracy:').LineNumber
$end = ($lines | Select-String 'case TrackCommand.Brightness:').LineNumber
$arms = ($lines[($start-1)..($end-2)] -join [Environment]::NewLine)
$unit = (Get-Content "$parser/Track.Functions.cs" | Select-String 'private const double MmToM =').Line
@"
using System;
using System.IO;
using System.Globalization;
using OpenBveApi.Math;
namespace CsvRwRouteParser {
enum MessageType { Error }
class Block {
    public double Pitch, Turn, CurveRadius, CurveCant, CurveCantTangent, Accuracy, AdhesionMultiplier;
    public Block CurrentTrackState => this;
    public Block[] Rails => Data.Blocks;
}
static class Data {
    public static Block[] Blocks = { new Block() };
    public static bool SignedCant, TurnUsed;
}
class Plugin {
    $unit
    public static class CurrentHost {
        public static void AddMessage(MessageType type, bool missing, string msg) {Console.Error.WriteLine(msg);}
    }
    static string At(object expr) => "";
    static void Main(string[] args) {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        int BlockIndex = 0;
        object Expression = null;
        double[] UnitOfLength = {1};
        using(var writer = new StreamWriter(args[1],false,new System.Text.UTF8Encoding(false))) {
            foreach(bool signed in new[]{false,true}) {
                Data.SignedCant = signed;
                foreach(string line in File.ReadAllLines(args[0])) {
                    if(line.Length == 0) continue;
                    foreach(string item in line.Split(',')) {
                        if(!item.StartsWith("Track.")) continue;
                        var split = item.Substring(6).Split(' ');
                        TrackCommand Command = (TrackCommand)Enum.Parse(typeof(TrackCommand),split[0]);
                        string[] Arguments = split[1].Split(';');
                        switch(Command) {
                            $arms
                        }
                    }
                    var b=Data.Blocks[0];
                    writer.WriteLine("{0:R} {1:R} {2:R} {3:R} {4:R} {5:R}",b.Pitch,b.CurveRadius,b.CurveCant,b.Accuracy,b.Turn,b.AdhesionMultiplier);
                }
            }
        }
    }
}
}
"@ | Set-Content -LiteralPath $shim -Encoding utf8
dotnet $csc -nologo -noconfig -nostdlib "-r:$framework/mscorlib.dll" "-r:$framework/System.dll" "-r:$framework/System.Core.dll" "-out:$exe" $shim "$parser/Track.Commands.cs" "$source/OpenBveApi/Math/Math.cs"
if ($LASTEXITCODE) { throw "Reference compile failed" }
& $exe "$PSScriptRoot/geometry.csv" "$PSScriptRoot/geometry.txt"
if ($LASTEXITCODE) { throw "Reference parsing failed" }
