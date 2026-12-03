<#
.SYNOPSIS
Renders both pages and writes screenshots of the sizes they really get.

.DESCRIPTION
Builds the preview (see `_preview.ps1`) and captures one picture per shot: the
board in a narrow right-hand tool window and in a wide one, the empty board,
the card context menu, and the detail dialog (an existing task and the new-task
form). Each shot is captured through the DevTools protocol after the viewport is
emulated, because a headless window clamps its own width.

.PARAMETER OutDir
Where the pictures are written; defaults to `<repo>/screenshots`.

.PARAMETER Open
Opens the wide board preview in the default browser when the captures are done.
#>
[CmdletBinding()]
param(
    [string] $OutDir = (Join-Path (Split-Path $PSScriptRoot -Parent) 'screenshots'),
    [switch] $Open
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '_preview.ps1')
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$preview = Initialize-OpenTaskPreview
$browser = Find-OpenTaskBrowser

$shots = @(
    @{ Name = 'board-narrow-dark-zh'; Width = 380; Height = 880; Page = 'board'; Query = 'theme=dark&locale=zh-CN'; Port = 9351 },
    @{ Name = 'board-wide-light-zh'; Width = 1180; Height = 760; Page = 'board'; Query = 'theme=light&locale=zh-CN'; Port = 9352 },
    @{ Name = 'board-wide-dark-en'; Width = 1180; Height = 760; Page = 'board'; Query = 'theme=dark&locale=en'; Port = 9353 },
    @{ Name = 'board-empty-dark-zh'; Width = 380; Height = 880; Page = 'board'; Query = 'theme=dark&locale=zh-CN&empty=1'; Port = 9354 },
    @{ Name = 'board-menu-dark-zh'; Width = 380; Height = 880; Page = 'board'; Query = 'theme=dark&locale=zh-CN'; Port = 9358; Menu = $true },
    @{ Name = 'detail-dark-zh'; Width = 720; Height = 620; Page = 'detail'; Query = 'theme=dark&locale=zh-CN&id=1'; Port = 9355 },
    @{ Name = 'detail-light-en'; Width = 720; Height = 620; Page = 'detail'; Query = 'theme=light&locale=en&id=1'; Port = 9356 },
    @{ Name = 'detail-new-dark-zh'; Width = 720; Height = 620; Page = 'detail'; Query = 'theme=dark&locale=zh-CN&new=1'; Port = 9357 }
)

foreach ($shot in $shots) {
    $target = if ($shot.Page -eq 'detail') { $preview.DetailUrl } else { $preview.BoardUrl }
    $url = "$target`?$($shot.Query)"
    $profile = Join-Path $preview.OutDir "profile-$($shot.Port)"
    $flags = Get-HeadlessFlags
    $process = Start-Process -FilePath $browser -ArgumentList (@($flags) + @(
        "--remote-debugging-port=$($shot.Port)", "--window-size=$($shot.Width),$($shot.Height)", "--user-data-dir=$profile", $url
    )) -PassThru
    try {
        Start-Sleep -Seconds 2
        $png = Join-Path $OutDir "$($shot.Name).png"
        $probeArgs = @($shot.Port, $shot.Width, $shot.Height, $png)
        if ($shot.Menu) { $probeArgs += 'menu' }
        & node (Join-Path $preview.Root 'dev\probe.mjs') @probeArgs | Out-Null
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "measuring $($shot.Name) failed; the picture was not refreshed"
        }
        else {
            Write-Output "wrote $($shot.Name).png ($($shot.Width)x$($shot.Height))"
        }
    }
    finally {
        if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
}

Get-ChildItem $OutDir -Filter '*.png' | Select-Object Name, Length | Format-Table -AutoSize

if ($Open) {
    Start-Process "$($preview.BoardUrl)?theme=dark&locale=zh-CN"
}
