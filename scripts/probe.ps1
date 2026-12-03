<#
.SYNOPSIS
Measures one of the plugin's pages in a real browser and prints the numbers.

.DESCRIPTION
Starts a headless Edge/Chrome with its DevTools port open on a preview of
`web/` (with the stand-in bridge from `dev/preview.js`), then runs
`dev/probe.mjs` against it: layout sizes, overflow, the strings on screen and
the colours the theme produced. This is how the layout is verified without a
human (or a model) looking at a picture.

.PARAMETER Page
`board` (`index.html`, the tool-window view) or `detail` (`detail.html`, the
dialog's page).

.PARAMETER Width, Height
The emulated viewport; small widths exercise the board's stacked layout.

.PARAMETER Query
Anything after `?` of the page URL, such as `theme=light&locale=en`.

.PARAMETER Screenshot
Where to write a PNG of the emulated viewport, if one is wanted.

.PARAMETER Menu
Opens the first card's context menu before measuring, so the pop-up's size,
labels and position are in the report and the screenshot.
#>
[CmdletBinding()]
param(
    [ValidateSet('board', 'detail')]
    [string] $Page = 'board',
    [int] $Width = 380,
    [int] $Height = 880,
    [string] $Query = '',
    [int] $Port = 9333,
    [string] $Screenshot = '',
    [switch] $Menu
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_preview.ps1')
$preview = Initialize-OpenTaskPreview
$browser = Find-OpenTaskBrowser

$target = if ($Page -eq 'detail') { $preview.DetailUrl } else { $preview.BoardUrl }
$url = if ($Query) { "$target`?$Query" } else { $target }
$profile = Join-Path $preview.OutDir "profile-$Port"
$flags = Get-HeadlessFlags
$process = Start-Process -FilePath $browser -ArgumentList (@($flags) + @(
    "--remote-debugging-port=$Port", "--window-size=$Width,$Height", "--user-data-dir=$profile", $url
)) -PassThru
try {
    Start-Sleep -Seconds 2
    $probeArgs = @($Port, $Width, $Height, $Screenshot)
    if ($Menu) { $probeArgs += 'menu' }
    & node (Join-Path $preview.Root 'dev\probe.mjs') @probeArgs
}
finally {
    if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
}
