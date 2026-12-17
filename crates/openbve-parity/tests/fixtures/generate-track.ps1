# Run in PowerShell 7. Compile only numeric slices from the Step 1 snapshot.
# The harness supplies resolved block data, a single track and no event dispatch.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '../../../../../reference/OpenBVE-master/source'
function Read-SourceLines($file, $first, $last) {
    $lines = Get-Content -LiteralPath (Join-Path $root $file)
    $lines[($first-1)..($last-1)] -join "`n"
}
$v2 = 'OpenBveApi/Math/Vectors/Vector2.cs'
$v3 = 'OpenBveApi/Math/Vectors/Vector3.cs'
$track = 'OpenBveApi/Routes/Track.cs'
$follower = 'OpenBveApi/Routes/Track.TrackFollower.cs'
$apply = 'Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs'
$smooth = (Read-SourceLines $track 108 400).Replace('Elements[i].Events = new List<GeneralEvent>();','')
$sample = (Read-SourceLines $follower 196 202) + "`n" + (Read-SourceLines $follower 208 366).Replace('else if (currentHost.Tracks[TrackIndex].Elements[i].CurveRadius != 0.0)', 'if (currentHost.Tracks[TrackIndex].Elements[i].CurveRadius != 0.0)')
Add-Type -TypeDefinition @"
using System;
using System.Linq;
using System.Globalization;

struct Vector2 {
    public double X,Y;
    $(Read-SourceLines $v2 27 30)
    $(Read-SourceLines $v2 270 279)
    $(Read-SourceLines $v2 298 302)
}
struct Vector3 {
    public double X,Y,Z;
    $(Read-SourceLines $v3 28 32)
    $(Read-SourceLines $v3 158 164)
    $(Read-SourceLines $v3 193 199)
    $(Read-SourceLines $v3 263 269)
    $(Read-SourceLines $v3 392 402)
    $(Read-SourceLines $v3 432 449)
    $(Read-SourceLines $v3 463 469)
    $(Read-SourceLines $v3 542 544)
    $(Read-SourceLines $v3 561 563)
    $(Read-SourceLines $v3 697 701)
    $(Read-SourceLines $v3 808 808)
}
struct TrackElement {
    public double StartingTrackPosition, CurveRadius, CurveCant, CurveCantTangent;
    public double AdhesionMultiplier, CsvRwAccuracyLevel, Pitch;
    public int RainIntensity, SnowIntensity;
    public Vector3 WorldPosition, WorldDirection, WorldUp, WorldSide;
}
class Block {
    public double Turn, Pitch;
}
class Track {
    public TrackElement[] Elements;
    public double RailGauge;
    $(Read-SourceLines $track 37 105)
    $smooth
    }
}
class HostInterface {
    public Track[] Tracks = {new Track()};
}
class TrackFollower {
    readonly HostInterface currentHost;
    const int TrackIndex = 0;
    public Vector3 WorldPosition, WorldDirection, WorldUp, WorldSide;
    public double CurveRadius, CurveCant, RawCant, AdhesionMultiplier, Pitch, CantDueToInaccuracy;
    public int RainIntensity, SnowIntensity;
    public TrackFollower(HostInterface host) { currentHost = host; }
    public void UpdateAbsolute(double newTrackPosition, bool updateWorldCoordinates, bool addTrackInaccuracy) {
        var elements = currentHost.Tracks[0].Elements;
        int i = Math.Max(0, Array.FindLastIndex(elements, e => e.StartingTrackPosition <= newTrackPosition));
        $sample
    }
}
public class RouteGolden {
    const int nBlocks = 161;
    readonly double BlockInterval = 25;
    Block[] Blocks = new Block[nBlocks];
    public static string[] Generate(int route, double gauge, bool rough, double[] positions) {
        bool turns = route != 0;
        var Data = new RouteGolden();
        var CurrentRoute = new HostInterface();
        var track = CurrentRoute.Tracks[0];
        track.RailGauge = gauge;
        int CurrentTrackLength = turns ? 6 : nBlocks;
        track.Elements = new TrackElement[CurrentTrackLength];
        Vector3 Position = new Vector3();
        Vector2 Direction = new Vector2(0, 1);
        for (int i=0; i<CurrentTrackLength; i++) {
            int n=i;
            double StartingDistance = i * Data.BlockInterval;
            Data.Blocks[i] = new Block {
                Turn = turns ? (i==2 ? 0.2 : i==4 ? -0.17 : 0) : 0,
                Pitch = route==2 ? (i<2 ? 0.05 : -0.03) : i<40 ? 0 : i<80 ? 0.12 : i<120 ? -0.09 : 0
            };
            var WorldTrackElement = new TrackElement {
                CurveRadius = route==2 && i>=4 ? -420 : i<20 ? 0 : i<60 ? 500 : i<100 ? -650 : 0,
                CurveCant = route==2 && i>=4 ? -0.09 : i<20 ? 0 : i<60 ? 0.1 : i<100 ? -0.08 : 0,
                CsvRwAccuracyLevel = i<60 ? 2 : 3,
                AdhesionMultiplier = 1, RainIntensity = 0, SnowIntensity = 0
            };
            Direction.Normalize();
            $(Read-SourceLines $apply 245 250)
            $(Read-SourceLines $apply 571 614)
            $(Read-SourceLines $apply 1044 1050)
        }
        {
            int i=0;
            $(Read-SourceLines $apply 1150 1170)
        }
        track.ComputeCantTangents();
        if (turns) {
            track.SmoothTurns(5,CurrentRoute);
            track.ComputeCantTangents();
        }
        var f = new TrackFollower(CurrentRoute);
        return positions.Select(p => {
            f.UpdateAbsolute(p,true,rough);
            var x=f.WorldPosition; var d=f.WorldDirection; var u=f.WorldUp; var s=f.WorldSide;
            var values=new double[]{route,gauge,rough?1:0,p,x.X,x.Y,x.Z,d.X,d.Y,d.Z,
                u.X,u.Y,u.Z,s.X,s.Y,s.Z,f.CurveCant,f.CantDueToInaccuracy,f.Pitch};
            return String.Join(" ",values.Select(v => v.ToString("R",CultureInfo.InvariantCulture)));
        }).ToArray();
    }
}
"@
$rows = @(
    '# route gauge rough distance position.xyz direction.xyz up.xyz side.xyz cant cantNoise pitchPermille'
    [RouteGolden]::Generate(0,1.435,$false,@(-2,0,481.25,500,712.125,1012.75,1493.75,1500,1509.5,1999,2234.25,2510,3250,4000,4012.5))
    foreach ($gauge in 1.435,1.067) {
        [RouteGolden]::Generate(0,$gauge,$true,@(481.25,1493.75,1500,1509.5,2345.625,4000))
    }
    [RouteGolden]::Generate(1,1.435,$false,@(43,47.5,50,52.5,68,99,101,122))
    [RouteGolden]::Generate(2,1.067,$true,@(43,47.5,50,52.5,68,86,99,101,109,122))
)
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'track.txt'),($rows -join "`n") + "`n")
