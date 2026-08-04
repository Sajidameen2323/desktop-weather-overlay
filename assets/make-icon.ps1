# Draws the Desktop Weather app icon and packs it into a multi-resolution .ico.
# Everything is drawn once at 256x256 and downsampled, so the small sizes stay clean.
# Run:  powershell -ExecutionPolicy Bypass -File assets\make-icon.ps1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$outIco = Join-Path $PSScriptRoot 'icon.ico'
$outPng = Join-Path $PSScriptRoot 'icon-256.png'

function New-Master {
    $S = 256
    $bmp = New-Object System.Drawing.Bitmap $S, $S, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.Clear([System.Drawing.Color]::Transparent)

    # --- rounded background plate -----------------------------------------
    $r = 54
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc(0, 0, 2*$r, 2*$r, 180, 90)
    $path.AddArc($S-2*$r, 0, 2*$r, 2*$r, 270, 90)
    $path.AddArc($S-2*$r, $S-2*$r, 2*$r, 2*$r, 0, 90)
    $path.AddArc(0, $S-2*$r, 2*$r, 2*$r, 90, 90)
    $path.CloseFigure()
    $grad = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        (New-Object System.Drawing.Point 0, 0),
        (New-Object System.Drawing.Point 0, $S),
        [System.Drawing.Color]::FromArgb(255, 42, 50, 68),
        [System.Drawing.Color]::FromArgb(255, 14, 17, 24))
    $g.FillPath($grad, $path)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(90, 150, 175, 220)), 3
    $g.DrawPath($pen, $path)

    # --- cloud -------------------------------------------------------------
    $cloud = New-Object System.Drawing.Drawing2D.GraphicsPath
    $cloud.FillMode = 'Winding'   # union the lobes instead of xor-ing holes into them
    $cloud.AddEllipse(38, 78, 84, 84)
    $cloud.AddEllipse(88, 52, 104, 104)
    $cloud.AddEllipse(150, 86, 74, 74)
    $cloud.AddRectangle((New-Object System.Drawing.RectangleF 60, 118, 132, 44))
    $cloudBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        (New-Object System.Drawing.Point 0, 50),
        (New-Object System.Drawing.Point 0, 165),
        [System.Drawing.Color]::FromArgb(255, 244, 248, 255),
        [System.Drawing.Color]::FromArgb(255, 198, 212, 235))
    $g.FillPath($cloudBrush, $cloud)

    # --- raindrop (blue) ---------------------------------------------------
    $drop = New-Object System.Drawing.Drawing2D.GraphicsPath
    $drop.FillMode = 'Winding'
    $drop.AddPolygon(@(
        (New-Object System.Drawing.PointF 66, 176),
        (New-Object System.Drawing.PointF 84, 208),
        (New-Object System.Drawing.PointF 48, 208)))
    $drop.AddEllipse(48, 192, 36, 36)
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 90, 169, 255))), $drop)

    # --- snowflake (white) -------------------------------------------------
    $cx = 128.0; $cy = 205.0; $len = 27.0
    $flakePen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 236, 245, 255)), 8
    $flakePen.StartCap = 'Round'; $flakePen.EndCap = 'Round'
    for ($i = 0; $i -lt 3; $i++) {
        $a = [Math]::PI * $i / 3.0
        $dx = [Math]::Cos($a) * $len; $dy = [Math]::Sin($a) * $len
        $g.DrawLine($flakePen, [single]($cx-$dx), [single]($cy-$dy), [single]($cx+$dx), [single]($cy+$dy))
    }
    $tickPen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 236, 245, 255)), 6
    $tickPen.StartCap = 'Round'; $tickPen.EndCap = 'Round'
    for ($i = 0; $i -lt 6; $i++) {
        $a = [Math]::PI * $i / 3.0
        $ex = $cx + [Math]::Cos($a) * $len * 0.62; $ey = $cy + [Math]::Sin($a) * $len * 0.62
        foreach ($s in -0.7, 0.7) {
            $b = $a + $s
            $g.DrawLine($tickPen, [single]$ex, [single]$ey, [single]($ex + [Math]::Cos($b)*11), [single]($ey + [Math]::Sin($b)*11))
        }
    }

    # --- lightning bolt (amber, with a soft halo) --------------------------
    $bx = 196.0; $by = 198.0
    foreach ($step in @(@(30, 34), @(20, 60))) {
        $rad = $step[0]; $alpha = $step[1]
        $g.FillEllipse(
            (New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb($alpha, 255, 200, 90))),
            [single]($bx-$rad), [single]($by-$rad), [single](2*$rad), [single](2*$rad))
    }
    $bolt = New-Object System.Drawing.Drawing2D.GraphicsPath
    $bolt.FillMode = 'Winding'
    $bolt.AddPolygon(@(
        (New-Object System.Drawing.PointF ($bx+7),  ($by-26)),
        (New-Object System.Drawing.PointF ($bx-11), ($by-26)),
        (New-Object System.Drawing.PointF ($bx-3),  ($by-4)),
        (New-Object System.Drawing.PointF ($bx-13), ($by-4)),
        (New-Object System.Drawing.PointF ($bx+9),  ($by+28)),
        (New-Object System.Drawing.PointF ($bx+1),  ($by+2)),
        (New-Object System.Drawing.PointF ($bx+11), ($by+2))))
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 255, 198, 84))), $bolt)

    $g.Dispose()
    return $bmp
}

function Resize-To([System.Drawing.Bitmap]$src, [int]$size) {
    $b = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($b)
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $g.SmoothingMode = 'AntiAlias'
    $g.DrawImage($src, (New-Object System.Drawing.Rectangle 0, 0, $size, $size))
    $g.Dispose()
    return $b
}

# 32-bit BMP entry: BITMAPINFOHEADER (doubled height) + bottom-up BGRA + empty AND mask.
function Get-DibBytes([System.Drawing.Bitmap]$b) {
    $w = $b.Width; $h = $b.Height
    $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
    $data = $b.LockBits($rect, 'ReadOnly', [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $stride = $data.Stride
    $px = New-Object byte[] ($stride * $h)
    [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $px, 0, $px.Length)
    $b.UnlockBits($data)

    $ms = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter $ms
    $bw.Write([uint32]40); $bw.Write([int32]$w); $bw.Write([int32](2*$h))
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]0)
    $bw.Write([uint32]($w*$h*4)); $bw.Write([int32]0); $bw.Write([int32]0)
    $bw.Write([uint32]0); $bw.Write([uint32]0)
    for ($y = $h - 1; $y -ge 0; $y--) { $bw.Write($px, $y * $stride, $w * 4) }
    $maskRow = [int][Math]::Ceiling($w / 32.0) * 4
    $bw.Write((New-Object byte[] ($maskRow * $h)), 0, $maskRow * $h)
    $bw.Flush()
    return $ms.ToArray()
}

function Get-PngBytes([System.Drawing.Bitmap]$b) {
    $ms = New-Object System.IO.MemoryStream
    $b.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    return $ms.ToArray()
}

$master = New-Master
$master.Save($outPng, [System.Drawing.Imaging.ImageFormat]::Png)

# Small sizes as uncompressed DIBs (widest compatibility), large ones as PNG.
$entries = @()
foreach ($size in 16, 20, 24, 32, 40, 48, 64) {
    $img = Resize-To $master $size
    $entries += [pscustomobject]@{ Size = $size; Bytes = (Get-DibBytes $img) }
    $img.Dispose()
}
foreach ($size in 128, 256) {
    $img = Resize-To $master $size
    $entries += [pscustomobject]@{ Size = $size; Bytes = (Get-PngBytes $img) }
    $img.Dispose()
}
$master.Dispose()

$fs = [System.IO.File]::Create($outIco)
$bw = New-Object System.IO.BinaryWriter $fs
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$entries.Count)
$offset = 6 + 16 * $entries.Count
foreach ($e in $entries) {
    $dim = if ($e.Size -ge 256) { 0 } else { $e.Size }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32)
    $bw.Write([uint32]$e.Bytes.Length); $bw.Write([uint32]$offset)
    $offset += $e.Bytes.Length
}
foreach ($e in $entries) { $bw.Write($e.Bytes, 0, $e.Bytes.Length) }
$bw.Flush(); $fs.Close()

"wrote $outIco ({0:N0} bytes, {1} sizes)" -f (Get-Item $outIco).Length, $entries.Count
