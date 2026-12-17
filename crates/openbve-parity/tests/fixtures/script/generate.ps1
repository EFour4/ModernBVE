# PowerShell 7. Isolate the numerical C# compiler and interpreter from host objects.
# Seed the host Random stream for reproducible arithmetic traces.
# Input cases do not use timetable literals or car validation.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '../../../../../../reference/OpenBVE-master/source'
function Read-Lines($file,$first,$last) {
    $source=Get-Content -LiteralPath (Join-Path $root $file)
    $source[($first-1)..($last-1)] -join "`n"
}
$api='OpenBveApi/FunctionScripts'
$code="$api/FunctionScript.cs"
$hostFile='OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs'
Add-Type -TypeDefinition @"
using System;
using System.Globalization;
using OpenBveApi.FunctionScripting;
using OpenBveApi.Math;
$(Get-Content -LiteralPath (Join-Path $root "$api/Instructions.cs") -Raw)
$(Get-Content -LiteralPath (Join-Path $root "$api/FunctionScript.Notation.cs") -Raw | ForEach-Object { $_.Substring($_.IndexOf('namespace ')) })
$(Get-Content -LiteralPath (Join-Path $root 'OpenBveApi/Math/Extensions.cs') -Raw)
$(Get-Content -LiteralPath (Join-Path $root 'OpenBveApi/Objects/Damping.cs') -Raw | ForEach-Object { $_.Substring($_.IndexOf('namespace ')) })
public class NumericScript {
    public static class Program {
        public static NumericScript CurrentHost;
    }
    public Random Random = new Random(0);
    public Instructions[] InstructionSet;
    public double[] Stack, Constants;
    public double LastResult;
    public NumericScript(string Expression, bool Infix) {
        $(Read-Lines $code 127 145)
        }
        $(Read-Lines $code 154 340)
        $(Read-Lines $code 357 1147)
    public double Step(double TimeElapsed) {
        Program.CurrentHost=this;
        var Function=this;
        $(Read-Lines $hostFile 21 204)
        default: throw new InvalidOperationException();
        }}
        return Function.LastResult = Function.Stack[s - 1];
    }
}
"@
$rows = @(
    foreach ($expr in '8/4/2','if[value==0,1,if[value<4,value+1,0]]','value+delta*3','quotient[-7,3]+mod[-7,3]','round[2.5]+round[3.5]','!0 & 2>1 | 1^1','sin[pi/2]+cos[pi]+tan[pi/2]','log[0]+sqrt[-1]+1/0','power[2,3,2]','power[2,-2]+power[0,2]','max[2,min[3,4]]','!!delta','!!1.25','(value+2)*3-4','(delta*5+4)*3','and[0,1,1]','reciprocal[0]+floor[delta/0]','plus[1,2,3,4]') {
        $program=[NumericScript]::new($expr,$true)
        $trace=foreach ($i in 0..11) { $program.Step(0.125).ToString('R',[CultureInfo]::InvariantCulture) }
        "$expr`t$($trace -join ' ')"
    }
    foreach ($expr in 'random[-2,5]', 'randomint[-5,12]', 'randomint[-2147483648,2147483647]', 'if[delta,random[3,10],random[1,5]]') {
        $program=[NumericScript]::new($expr,$true)
        $trace=foreach ($i in 0..11) { $program.Step(0.125).ToString('R',[CultureInfo]::InvariantCulture) }
        "$expr`t$($trace -join ' ')"
    }
    foreach ($expr in '1 2 <> -','delta 3 <> -','delta ~ *','0 0 !&','1 0 !|','4 3 5 fma ++ --') {
        $program=[NumericScript]::new($expr,$false)
        $trace=foreach ($i in 0..11) { $program.Step(0.125).ToString('R',[CultureInfo]::InvariantCulture) }
        "rpn:$expr`t$($trace -join ' ')"
    }
    foreach ($ratio in '0','0.4','1','1.8') {
        $spring=[OpenBveApi.Objects.Damping]::new(5,[double]$ratio)
        $trace=foreach ($i in 0..11) {
            [double]$angle=if($i -lt 7){1.0}else{-0.5}
            $spring.Update(0.125,[ref]$angle,$true)
            $angle.ToString('R',[CultureInfo]::InvariantCulture)
        }
        "spring:$ratio`t$($trace -join ' ')"
    }
)
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'traces.txt'), ($rows -join "`n") + "`n")
# Compile every accepted host query with the reference constructor.
$queries=foreach($token in [regex]::Matches((Read-Lines $code 412 1135),'case "([^"]+)"')) {
    $name=$token.Groups[1].Value
    $expr=if ($name.EndsWith('index') -or $name -in 'raindrop','snowflake','pluginstate','ats') { "2 $name" } else { $name }
    $program=[NumericScript]::new($expr,$false)
    "$expr`t$($program.InstructionSet[-1])"
}
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'queries.txt'), ($queries -join "`n") + "`n")
