# Run in PowerShell 7. C# numeric bodies are pulled from the Step 1 reference
# snapshot. The small Texture container exposes the decoder's raw bytes.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '../../../../../../reference/OpenBVE-master/source'
function Read-SourceLines($file, $first, $last) {
    $lines = Get-Content -LiteralPath (Join-Path $root $file)
    $lines[($first-1)..($last-1)] -join "`n"
}
$ace = 'Plugins/Texture.Ace/Plugin.Parser.cs'
$colors = 'OpenBveApi/Graphics/Colors.Color32.cs'
$bmp = 'Plugins/Texture.BmpGifJpegPngTiff/BMP/BmpDecoder.cs'
Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.IO.Compression;
using OpenBveApi.Colors;
using OpenBveApi.Textures;
using Plugin.BMP;

$(Get-Content -Raw -LiteralPath (Join-Path $root 'OpenBveApi/Textures/Textures.PixelFormat.cs'))
$(Get-Content -Raw -LiteralPath (Join-Path $root 'Plugins/Texture.BmpGifJpegPngTiff/BMP/BitsPerPixel.cs'))
namespace OpenBveApi.Colors {
    $(Read-SourceLines $colors 10 42)
    $(Read-SourceLines $colors 140 140)
    $(Read-SourceLines $colors 156 156)
    }
    $(Read-SourceLines 'OpenBveApi/Graphics/Colors.Color24.cs' 14 31)
    $(Read-SourceLines 'OpenBveApi/Graphics/Colors.Color24.cs' 91 107)
    }
}
namespace OpenBveApi.Textures {
    public class Texture {
        public byte[] Bytes;
        public PixelFormat PixelFormat;
        public Color24 GetPixel(int i) {
            return new Color24(Bytes[i*4],Bytes[i*4+1],Bytes[i*4+2]);
        }
        public byte GetAlpha(int i) {return Bytes[i*4+3];}
        public Texture(int w, int h, PixelFormat format, byte[] data, Color24[] palette) {
            PixelFormat=format;
            if (format == PixelFormat.RGBAlpha) { Bytes=data; return; }
            Bytes = new byte[w*h*4];
            for(int i=0; i<w*h; i++) {
                Array.Copy(data, i*3, Bytes, i*4, 3);
                Bytes[i*4+3]=255;
            }
        }
    }
}
public class TextureFixtures {
    $(Read-SourceLines $ace 12 72)
    $(Read-SourceLines $ace 197 548)
    $(Read-SourceLines 'OpenBveApi/Textures/Textures.Functions.cs' 496 590)
    $(Read-SourceLines 'OpenBveApi/Textures/Textures.Functions.cs' 324 435)
    public static string Mask(bool withAlpha) {
        var source = new byte[]{0,0,255,1,10,20,30,180,40,50,60,40};
        var mask = withAlpha
            ? new Texture(3,1,PixelFormat.RGBAlpha,new byte[]{255,1,0,0,10,20,30,120,0,255,0,245},null)
            : new Texture(3,1,PixelFormat.RGB,new byte[]{255,1,0,10,20,30,0,255,0},null);
        return Convert.ToHexString(ApplyTransparentTexture(source,PixelFormat.RGBAlpha,3,1,mask));
    }
    public static string Key() {
        // Two bottom-up scanlines, each padded to four bytes.
        string oracle = KeyedBitmap(1,new byte[]{0x75,0,0,0,0x2f,0,0,0});
        foreach(int bits in new[]{4,8,24,32}) {
            byte[] packed = new byte[bits*2];
            int i=0;
            foreach(char c in "0111010100101111") {
                bool red=c=='1';
                if(bits<=8 && red) packed[i*bits/8] |= (byte)(1<<(8-bits-i*bits%8));
                if(bits>8) packed[i*bits/8+(red?2:0)]=255;
                i++;
            }
            if(KeyedBitmap(bits,packed)!=oracle) throw new InvalidDataException("BMP decoder mismatch");
        }
        return oracle;
    }
    // Extract only the applicable BI_RGB cases. Both compatibility hacks
    // (missing palette indices, reduced-depth palette) are disabled.
    static string KeyedBitmap(int bits, byte[] buffer) {
        BitsPerPixel BitsPerPixel = (BitsPerPixel)bits;
        Color24[] ColorTable = {new Color24{B=255},new Color24{R=255}};
        bool TopDown=false;
        int Width=8, Height=2, currentRow;
        byte[] ImageData;
        $(Read-SourceLines $bmp 327 329)
        $(Read-SourceLines $bmp 333 365)
        $(Read-SourceLines $bmp 420 459)
        $(Read-SourceLines $bmp 476 489)
        $(Read-SourceLines $bmp 520 532)
        $(Read-SourceLines $bmp 538 551)
        bool used=false;
        return Convert.ToHexString(ApplyTransparentColor(ImageData, PixelFormat.RGBAlpha,8,2,new Color24{B=255},ref used));
    }
    public static string Ace(int type, int channels) {
        bool dxt=type==18;
        int width=dxt ? 8 : 9;
        int height=dxt ? 4 : 2;
        using var storage=new MemoryStream();
        using var w=new BinaryWriter(storage);
        w.Write(UncompressedACE); w.Write(DataStart); w.Write(1); w.Write(0);
        w.Write(width); w.Write(height); w.Write(type); w.Write(channels);
        w.Write(new byte[128 + channels * 16]);
        if(dxt) {
            w.Write((int)storage.Position + 4 - 16);
            w.Write(16); // mip level length
            w.Write((ushort)0xf800); w.Write((ushort)0x07e0); w.Write(0xe4e4e4e4u);
            w.Write((ushort)0x001f); w.Write((ushort)0xf800); w.Write(0x1b1b1b1bu);
        } else {
            int row0=(int)storage.Position+8-16;
            int stride=3*width+(channels>3 ? 2:0)+(channels>4 ? width:0);
            // Reversed row locations exercise the actual offset table.
            w.Write(row0+stride); w.Write(row0);
            for(int y=0; y<height; ++y) {
                for(int i=0;i<3*width;i++) w.Write((byte)(y*100+i));
                if(channels>3) w.Write(new byte[]{0x81,0x80});
                if(channels>4) for(int j=0;j<width;j++) w.Write((byte)(j*31));
            }
        }
        byte[] original=storage.ToArray();
        using var compressed=new MemoryStream();
        using var header=new BinaryWriter(compressed);
        header.Write(CompressedACE); header.Write(original.Length-16); header.Write(0x40404040);
        using(var z=new ZLibStream(compressed, CompressionLevel.Optimal, true)) {
            z.Write(original,16,original.Length-16);
        }
        byte[] packed=compressed.ToArray();
        var expected=Convert.ToHexString(LoadFromUncompressedData(original).Bytes);
        if(expected!=Convert.ToHexString(LoadFromUncompressedData(DecompressAce(packed)).Bytes))
            throw new InvalidDataException();
        return String.Join(" ", type,channels,width,height,Convert.ToHexString(original),Convert.ToHexString(packed),expected);
    }
}
"@
$rows = @(
    '# key output for expanded 8x2 bitmap, RGB and RGBA mask outputs, then ACE type channels width height raw zlib rgba'
    [TextureFixtures]::Key()
    [TextureFixtures]::Mask($false)
    [TextureFixtures]::Mask($true)
    [TextureFixtures]::Ace(14,3)
    [TextureFixtures]::Ace(16,4)
    [TextureFixtures]::Ace(17,5)
    [TextureFixtures]::Ace(18,3)
    [TextureFixtures]::Ace(18,4)
)
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'pixels.txt'), ($rows -join "`n") + "`n")
