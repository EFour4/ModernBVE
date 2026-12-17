# PowerShell 7. Compile CombineFile, CombineDirectory and their helpers from the Step 1 snapshot.
$ErrorActionPreference = 'Stop'
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot '../../../../../../reference/OpenBVE-master/source/OpenBveApi/System/Path.cs')
$body = ($source[13..16] + $source[24..234] + $source[340..347] + $source[380..383]) -join [Environment]::NewLine
Add-Type -TypeDefinition "using System; using System.IO; namespace Golden { public class Path { $body } }"
[Text.Encoding]::RegisterProvider([Text.CodePagesEncodingProvider]::Instance)
$object = Join-Path $PSScriptRoot 'Object/駅'
$train = Join-Path $PSScriptRoot 'Train/車庫'
[void][IO.Directory]::CreateDirectory($object)
[void][IO.Directory]::CreateDirectory($train)
# A single blue BGR pixel plus DWORD row padding.
[IO.File]::WriteAllBytes((Join-Path $train '藍色.BMP'),[Convert]::FromHexString('424D3A000000000000003600000028000000010000000100000001001800000000000400000000000000000000000000000000000000FF000000'))
$crlf = "`r`n"
$sjis = '; 東京の鉄道駅と電車を表示します。' + $crlf + 'LoadTexture,..\../tRaIn/車庫\藍色.bmp ; 色'
$big5 = '; 香港鐵路車站繁體中文列車模型' + $crlf + 'LoadTexture,.\藍色.bmp ; 顏色'
foreach($case in @(@($object,'日本.csv',932,$sjis),@($train,'車站.csv',950,$big5))) {
    $codec = [Text.Encoding]::GetEncoding($case[2],[Text.EncoderFallback]::ExceptionFallback,[Text.DecoderFallback]::ExceptionFallback)
    $bytes = $codec.GetBytes($case[3])
    [IO.File]::WriteAllBytes((Join-Path $case[0] $case[1]),$bytes)
    $relative = $codec.GetString($bytes).Split(',')[1].Split(';')[0].Trim()
    $resolved = [Golden.Path]::CombineFile($case[0],$relative)
    if (![IO.File]::Exists($resolved)) { throw "Failed to resolve $resolved" }
    $objectText = @($case[3].Split("`r")[0], 'CreateMeshBuilder', 'AddVertex,0,0,0', 'AddVertex,1,0,0',
        'AddVertex,0,1,0', 'AddFace,0,1,2', "LoadTexture,$relative,$relative", 'SetDecalTransparentColor,0,0,255') -join $crlf
    [IO.File]::WriteAllBytes((Join-Path $case[0] 'decal.csv'),$codec.GetBytes($objectText))
}
if (![IO.File]::Exists([Golden.Path]::CombineFile($object,'missing ?? ...\Train\車庫/藍色.BMP'))) { throw 'Fallback failed' }
if (![IO.Directory]::Exists([Golden.Path]::CombineDirectory($object,'../..\train'))) { throw 'Parent segments failed' }
# OrdinalIgnoreCase compares names without locale-sensitive casing or expansions.
foreach ($pair in @(@('Traın','Train'),@('Straße','STRASSE'),@('ſ','S'))) {
    if ([String]::Equals($pair[0],$pair[1],[StringComparison]::OrdinalIgnoreCase)) { throw 'Ordinal comparison changed' }
}
