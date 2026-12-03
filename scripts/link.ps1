<#
.SYNOPSIS
Links this folder into OpenIDEA so the IDE reads the plugin from here.

.DESCRIPTION
Writes the package path into `links.json` in the IDE's plugins directory
(`$OPENIDEA_PLUGINS_DIR`, default `<app-data>/ai.l0ng.openidea/plugins`), which
is what `openidea-plugin link` does. Linked plugins are read from the folder
itself, so the edit loop is `scripts/build.ps1` and then Settings › Plugins ›
Reload.

Existing links are left alone; run again with `-Remove` to unlink.
#>
[CmdletBinding()]
param(
    [string] $PluginDir = (Split-Path $PSScriptRoot -Parent),
    [string] $PluginsDir = '',
    [switch] $Remove
)

$ErrorActionPreference = 'Stop'

if (-not $PluginsDir) {
    if ($env:OPENIDEA_PLUGINS_DIR) {
        $PluginsDir = $env:OPENIDEA_PLUGINS_DIR
    }
    else {
        $PluginsDir = Join-Path $env:APPDATA 'ai.l0ng.openidea\plugins'
    }
}
if (-not (Test-Path $PluginsDir)) { throw "the IDE's plugins folder was not found at $PluginsDir; is OpenIDEA installed for this user?" }

$target = [System.IO.Path]::GetFullPath($PluginDir).TrimEnd('\')
if (-not $Remove) {
    if (-not (Test-Path (Join-Path $target 'plugin.toml'))) { throw "$target has no plugin.toml" }
    if (-not (Test-Path (Join-Path $target 'dist\plugin.wasm'))) {
        Write-Output 'note: dist/plugin.wasm is missing; run scripts/build.ps1 first or the IDE will report the plugin as broken'
    }
}

$file = Join-Path $PluginsDir 'links.json'
$links = @()
if (Test-Path $file) {
    $parsed = Get-Content $file -Raw | ConvertFrom-Json
    if ($parsed -and $parsed.paths) { $links = @($parsed.paths) }
}
# Windows paths only: the IDE compares them case-sensitively, so keep the real one.
$links = @($links | Where-Object { $_ -and ([System.IO.Path]::GetFullPath($_).TrimEnd('\') -ne $target) })
if (-not $Remove) { $links += $target }

$payload = [ordered]@{ paths = $links }
$json = $payload | ConvertTo-Json -Depth 4
$temporary = "$file.tmp"
Set-Content $temporary $json -Encoding utf8
Move-Item $temporary $file -Force

if ($Remove) {
    Write-Output "unlinked $target"
}
else {
    Write-Output "linked $target"
}
Write-Output "wrote $file"
Write-Output 'open Settings › Plugins in OpenIDEA and press Reload'
