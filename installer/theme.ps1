param([Parameter(Mandatory)][string]$OutputDirectory)
# A single transparent mark for setup and removal. Inno paints the native theme behind it.
. (Join-Path $PSScriptRoot '..\Assets\mark.ps1')
$null = New-Item -ItemType Directory -Path $OutputDirectory -Force
$bitmap = [Drawing.Bitmap]::new(96, 96, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
$graphics = [Drawing.Graphics]::FromImage($bitmap)
try {
    $graphics.SmoothingMode = 'AntiAlias'
    $graphics.PixelOffsetMode = 'HighQuality'
    Draw-Mark $graphics 4 4 88
    $bitmap.Save((Join-Path $OutputDirectory 'mark.png'), [Drawing.Imaging.ImageFormat]::Png)
} finally {
    $graphics.Dispose()
    $bitmap.Dispose()
}
