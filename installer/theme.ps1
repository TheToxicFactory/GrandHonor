param([Parameter(Mandatory)][string]$OutputDirectory)
# Draws the setup and uninstaller artwork in the Windows 11 look: a quiet column that runs from
# a lifted tone into the wizard's own background (#F3F3F3 light, #202020 dark, the Mica base
# tones set in GrandHonor.iss), the GrandHonor mark (Assets\mark.ps1) on a soft shadow, the
# name in Segoe UI Semibold and one line in Segoe UI.

. (Join-Path $PSScriptRoot '..\Assets\mark.ps1')
$null = New-Item -ItemType Directory -Path $OutputDirectory -Force

function Get-Family([string[]]$Names) {
    $installed = [Drawing.Text.InstalledFontCollection]::new()
    try {
        foreach ($name in $Names) {
            $family = $installed.Families | Where-Object Name -eq $name | Select-Object -First 1
            if ($family) { return [Drawing.FontFamily]::new($family.Name) }
        }
    } finally { $installed.Dispose() }
    return [Drawing.FontFamily]::GenericSansSerif
}

function New-Canvas([int]$W, [int]$H, [bool]$Dark, [bool]$Gradient) {
    $b = [Drawing.Bitmap]::new($W, $H, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($b)
    $g.SmoothingMode = 'AntiAlias'; $g.TextRenderingHint = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
    $base = [Drawing.ColorTranslator]::FromHtml($(if ($Dark) { '#202020' } else { '#F3F3F3' }))
    $g.Clear($base)
    if ($Gradient) {
        $lift = [Drawing.ColorTranslator]::FromHtml($(if ($Dark) { '#2C2C2C' } else { '#FFFFFF' }))
        $brush = [Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.Rectangle]::new(0, 0, $W, $H), $lift, $base, 90.0)
        $g.FillRectangle($brush, 0, 0, $W, $H); $brush.Dispose()
    }
    return $b, $g
}

function Draw-Shadow([Drawing.Graphics]$G, [single]$X, [single]$Y, [single]$W, [bool]$Dark) {
    # A soft contact shadow: stacked, widening squircles at falling opacity.
    $peak = if ($Dark) { 26 } else { 14 }
    for ($i = 8; $i -ge 1; $i--) {
        $grow = $i * 2.2
        $p = New-Squircle ($X - $grow / 2) ($Y + $W * 0.06 - $grow / 2 + $i) ($W + $grow)
        $b = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb([int]($peak * (9 - $i) / 8), 0, 0, 0))
        $G.FillPath($b, $p); $b.Dispose(); $p.Dispose()
    }
}

function Draw-Hero([string]$Name, [bool]$Dark) {
    $W = 240; $H = 510
    $b, $g = New-Canvas $W $H $Dark $true
    # Windows 11 text colours: primary and secondary on each theme.
    $text = [Drawing.ColorTranslator]::FromHtml($(if ($Dark) { '#FFFFFF' } else { '#1B1B1B' }))
    $muted = [Drawing.ColorTranslator]::FromHtml($(if ($Dark) { '#C5C5C5' } else { '#5F5F5F' }))
    $mark = [single]104; $mx = ($W - $mark) / 2; $my = [single]142
    Draw-Shadow $g $mx $my $mark $Dark
    Draw-Mark $g $mx $my $mark
    $center = [Drawing.StringFormat]::new(); $center.Alignment = 'Center'
    $titleFamily = Get-Family 'Segoe UI Semibold', 'Segoe UI'
    $textFamily = Get-Family 'Segoe UI'
    $title = [Drawing.Font]::new($titleFamily, 17, [Drawing.FontStyle]::Regular, [Drawing.GraphicsUnit]::Point)
    $small = [Drawing.Font]::new($textFamily, 8.5, [Drawing.FontStyle]::Regular, [Drawing.GraphicsUnit]::Point)
    $tb = [Drawing.SolidBrush]::new($text); $mb = [Drawing.SolidBrush]::new($muted)
    try {
        $g.DrawString('GrandHonor', $title, $tb, [Drawing.RectangleF]::new(0, $my + $mark + 26, $W, 34), $center)
        $g.DrawString('for HONOR MagicBook', $small, $mb, [Drawing.RectangleF]::new(0, $my + $mark + 62, $W, 20), $center)
        $g.DrawString('Free and open source', $small, $mb, [Drawing.RectangleF]::new(0, $H - 52, $W, 20), $center)
        $b.Save((Join-Path $OutputDirectory $Name), [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $tb.Dispose(); $mb.Dispose(); $title.Dispose(); $small.Dispose(); $center.Dispose(); $g.Dispose(); $b.Dispose()
        $titleFamily.Dispose(); $textFamily.Dispose()
    }
}

function Draw-Small([string]$Name, [bool]$Dark) {
    $b, $g = New-Canvas 72 72 $Dark $false
    try {
        Draw-Mark $g 8 8 56
        $b.Save((Join-Path $OutputDirectory $Name), [Drawing.Imaging.ImageFormat]::Png)
    } finally { $g.Dispose(); $b.Dispose() }
}

Draw-Hero 'hero-light.png' $false
Draw-Hero 'hero-dark.png' $true
Draw-Small 'mark-light.png' $false
Draw-Small 'mark-dark.png' $true
