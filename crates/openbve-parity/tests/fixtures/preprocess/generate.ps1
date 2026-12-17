# Windows parity harness. Use Roslyn from the .NET SDK and .NET Framework 4.
# Compile the checked-out preprocessor unchanged, providing only host, path,
# UTF-8 encoding and message shims for the fixture's ASCII input files.
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../../../../../..")).Path
$source = Join-Path $root "reference/OpenBVE-master/source"
$parser = Join-Path $source "Plugins/Route.CsvRw"
$framework = Join-Path $env:SystemRoot "Microsoft.NET/Framework64/v4.0.30319"
$sdk = Get-ChildItem "$env:ProgramFiles/dotnet/sdk" -Directory | Sort-Object Name -Descending | Select-Object -First 1
$csc = Join-Path $sdk.FullName "Roslyn/bincore/csc.dll"
$temp = Join-Path $root "openbve-rs/target/route-preprocess-reference"
New-Item -Path $temp -ItemType Directory -Force | Out-Null
$shim = Join-Path $temp "Fixture.cs"
$exe = Join-Path $temp "Fixture.exe"
$expression = (Get-Content (Join-Path $parser 'Structures/Expression.cs') -TotalCount 26) -join [Environment]::NewLine
@"
$expression
    }
    enum RoutefileFormat { CSV, RW }
    static class Data { public static RoutefileFormat FileFormat = RoutefileFormat.CSV; }
    static class CurrentRoute { public static string Comment = ""; }
    static class EnabledHacks { public static bool AllowArgumentsAfterClosingBracket = false; }
    static class Plugin {
        public static class CurrentOptions { public static bool EnableBveTsHacks = false; }
        public static class CurrentHost {
            public static readonly Random Random = new Random(42);
            public static void AddMessage(MessageType level, bool missing, string detail) {
                throw new InvalidOperationException(detail);
            }
        }
    }
    partial class Parser {
        bool SplitLineHack = false;
        readonly System.Globalization.CultureInfo Culture = System.Globalization.CultureInfo.InvariantCulture;
        static void Main(string[] args) {
            var runner = new Parser();
            var file = args[0];
            runner.PreprocessSplitIntoExpressions(file, System.IO.File.ReadAllLines(file).ToList(), out var items, true);
            runner.PreprocessChrRndSub(file, System.Text.Encoding.UTF8, ref items);
            runner.PreprocessSortByTrackPosition(new double[] { 1 }, ref items);
            var positions = new System.Collections.Generic.List<string>();
            string position = "0";
            foreach(var item in items) {
                if(item.Line == -1) position = item.Text;
                else if(item.Text.StartsWith("."))
                    positions.Add(string.Join("|",position,System.IO.Path.GetFileName(item.File),item.Line,item.Column,item.Text));
            }
            System.IO.File.WriteAllLines(args[1], positions, new System.Text.UTF8Encoding(false));
        }
    }
}
namespace OpenBveApi {
    static class Path {
        public static string GetDirectoryName(string path) => System.IO.Path.GetDirectoryName(path);
        public static string CombineFile(string dir,string file) => System.IO.Path.Combine(dir,file);
    }
    static class TextEncoding {
        public static System.Text.Encoding GetSystemEncodingFromFile(string path) => System.Text.Encoding.UTF8;
    }
}
namespace OpenBveApi.Interface { enum MessageType { Warning, Error } }
"@ | Set-Content -LiteralPath $shim -Encoding utf8
dotnet $csc -nologo -noconfig -nostdlib "-r:$framework/mscorlib.dll" "-r:$framework/System.dll" "-r:$framework/System.Core.dll" "-out:$exe" $shim "$parser/CsvRwRouteParser.Preprocess.cs" "$parser/Namespaces/NonTrack/Control.Commands.cs" "$source/OpenBveApi/Math/Math.cs"
if ($LASTEXITCODE) { throw "Reference compile failed" }
& $exe "$PSScriptRoot/main.csv" "$PSScriptRoot/trace.txt"
if ($LASTEXITCODE) { throw "Reference preprocessing failed" }
