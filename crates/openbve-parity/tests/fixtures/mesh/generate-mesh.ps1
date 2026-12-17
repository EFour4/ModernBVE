# Compile the original MeshBuilder transformation bodies with minimal storage.
$ErrorActionPreference='Stop'
$root=Join-Path $PSScriptRoot '../../../../../../reference/OpenBVE-master/source/OpenBveApi'
function Read-Lines($part,$start,$end) {
    (Get-Content -LiteralPath (Join-Path $root $part))[($start-1)..($end-1)] -join "`n"
}
$v='Math/Vectors/Vector3.cs'
Add-Type -TypeDefinition @"
using System;
using System.Linq;
using System.Collections.Generic;
using System.Globalization;
struct Vector3 {
    public double X,Y,Z;
    $(Read-Lines $v 28 32)
    $(Read-Lines $v 158 164)
    $(Read-Lines $v 193 199)
    $(Read-Lines $v 251 257)
    $(Read-Lines $v 392 402)
    $(Read-Lines $v 432 449)
}
class Vertex { public Vector3 Coordinates; }
struct Corner { public Vector3 Normal; }
class Face {
    public Corner[] Vertices = new Corner[3];
    public void Flip() { Array.Reverse(Vertices); }
}
class Builder {
    public List<Vertex> Vertices = new List<Vertex>();
    public List<Face> Faces = new List<Face>();
    $(Read-Lines 'Objects/Helpers/MeshBuilder.cs' 175 331)
}
public static class MeshSample {
    $(Read-Lines 'Math/Math.cs' 13 42)
    $(Read-Lines 'Math/Math.cs' 205 212)
    public static string[] DecimalPrefixes() {
        string[] cases = { "1.2E+2m", "–1 0m", "2.5E+foo", "—1", ".25mm", "1.5e-2x", "+3", "1\u00a02" };
        return cases.Select(s => {
            if (!TryParseDoubleVb6(s, out double result)) throw new FormatException(s);
            return s + "\t" + result.ToString("R",CultureInfo.InvariantCulture);
        }).ToArray();
    }
    public static string[] Trace() {
        var b=new Builder();
        var f=new Face();
        b.Faces.Add(f);
        foreach(var p in new[]{new Vector3(1,2,3),new Vector3(2,2,3),new Vector3(1,3,3)})
            b.Vertices.Add(new Vertex{Coordinates=p});
        var normal=new Vector3(1,2,3);
        normal.Normalize();
        for (int i=0;i<3;i++) f.Vertices[i].Normal=normal;
        b.ApplyScale(-3,2,4);
        b.ApplyRotation(new Vector3(0,1,0), Math.PI / 3);
        b.ApplyTranslation(new Vector3(1,2,3));
        b.ApplyShear(new Vector3(1,0,0),new Vector3(0,2,0),0.25);
        b.ApplyMirror(false,false,true,false,false,true);
        return b.Vertices.Select(v=>{
            var p=v.Coordinates; var n=f.Vertices[0].Normal;
            return string.Join(" ",new double[]{p.X,p.Y,p.Z,n.X,n.Y,n.Z}.Select(x=>x.ToString("R",CultureInfo.InvariantCulture)));
        }).ToArray();
    }
}
"@
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'mesh.txt'),([MeshSample]::Trace() -join "`n")+"`n")
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'prefixes.txt'),([MeshSample]::DecimalPrefixes() -join "`n")+"`n")
