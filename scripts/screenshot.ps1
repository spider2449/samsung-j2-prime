# Saves what the phone's screen shows as a PNG, to check the panel from the computer.
# It reads the framebuffer's first page over the serial console, compressed with the
# stock gzip and encoded with toybox's base64, which has no link of its own.
param(
    [Parameter(Mandatory)][string]$OutFile,
    [int]$Width = 540,
    [int]$Height = 960,
    # Bytes per row: mtkfb pads rows to 544 pixels.
    [int]$Stride = 2176,
    # The first color channel in memory.
    [ValidateSet('RGBA', 'BGRA')][string]$Order = 'RGBA'
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$command = "sh dd if=/dev/graphics/fb0 bs=$Stride count=$Height 2>/dev/null | gzip -c | toybox base64"
$text = (& (Join-Path $PSScriptRoot 'console.ps1') -Seconds 60 -Lines $command | Select-Object -Skip 1) -join ''
$compressed = [Convert]::FromBase64String(($text -replace '[^A-Za-z0-9+/=]', ''))
$input = New-Object IO.MemoryStream(, $compressed)
$gzip = New-Object IO.Compression.GZipStream($input, [IO.Compression.CompressionMode]::Decompress)
$output = New-Object IO.MemoryStream
$gzip.CopyTo($output)
$frame = $output.ToArray()
if ($frame.Length -lt $Stride * $Height) { throw "short frame: $($frame.Length) bytes" }

# System.Drawing's 32-bit format is BGRA in memory, so swap red and blue for RGBA.
Add-Type -TypeDefinition @'
public static class FramePixels {
    public static byte[] Pack(byte[] frame, int width, int height, int stride, bool rgba) {
        byte[] pixels = new byte[width * height * 4];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                int from = y * stride + x * 4, to = (y * width + x) * 4;
                pixels[to] = frame[from + (rgba ? 2 : 0)];
                pixels[to + 1] = frame[from + 1];
                pixels[to + 2] = frame[from + (rgba ? 0 : 2)];
                pixels[to + 3] = 255;
            }
        }
        return pixels;
    }
}
'@
$pixels = [FramePixels]::Pack($frame, $Width, $Height, $Stride, $Order -eq 'RGBA')

$bitmap = New-Object System.Drawing.Bitmap($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
try {
    $area = New-Object System.Drawing.Rectangle(0, 0, $Width, $Height)
    $data = $bitmap.LockBits($area, 'WriteOnly', $bitmap.PixelFormat)
    [Runtime.InteropServices.Marshal]::Copy($pixels, 0, $data.Scan0, $pixels.Length)
    $bitmap.UnlockBits($data)
    $target = if ([IO.Path]::IsPathRooted($OutFile)) { $OutFile } else { Join-Path (Get-Location) $OutFile }
    $bitmap.Save($target, [System.Drawing.Imaging.ImageFormat]::Png)
    "saved $target"
}
finally { $bitmap.Dispose() }
