<#
.SYNOPSIS
Runs one page's own interactions in a real browser and prints what it sent.

.DESCRIPTION
Builds the preview (see `_preview.ps1`), launches a headless browser with its
DevTools port, then drives either page:
`board` (new task, a card's dialog request, the card context menu with its
details / edit / send-to-agent / delete confirmation dialog and Shift+F10, a drag
between columns and a reorder inside one, the filter, clear done) or `detail` (autosave, a ticked
checkbox, a link, an `@` file completion, Escape flushing a pending edit, send,
delete in two clicks, and creating a task on a new form).
The Rust tests cover the plugin; this covers the pages.

.PARAMETER Query
Anything after `?` of the page URL, such as `theme=dark&locale=zh-CN&new=1`.
#>
[CmdletBinding()]
param(
    [ValidateSet('board', 'detail')]
    [string] $Page = 'board',
    [int] $Width = 380,
    [int] $Height = 880,
    [string] $Query = '',
    [int] $Port = 9340
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_preview.ps1')
$preview = Initialize-OpenTaskPreview
$browser = Find-OpenTaskBrowser

$target = if ($Page -eq 'detail') { $preview.DetailUrl } else { $preview.BoardUrl }
$url = if ($Query) { "$target`?$Query" } else { $target }
$script = if ($Page -eq 'detail') { 'interact-detail.mjs' } else { 'interact.mjs' }
$profile = Join-Path $preview.OutDir "profile-interact-$Port"
$flags = Get-HeadlessFlags
$process = Start-Process -FilePath $browser -ArgumentList (@($flags) + @(
    "--remote-debugging-port=$Port", "--window-size=$Width,$Height", "--user-data-dir=$profile", $url
)) -PassThru
try {
    Start-Sleep -Seconds 2
    & node (Join-Path $preview.Root "dev\$script") $Port
}
finally {
    if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
}
