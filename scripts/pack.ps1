<#
.SYNOPSIS
Packs the plugin into an unsigned `.oiplugin` archive.

.DESCRIPTION
A plugin package is a zip with `plugin.toml` at its root, the component, and
everything the manifest references. Signing it needs a publisher key
(`openidea-plugin pack --key …`); this produces the same layout unsigned, which
the IDE installs from disk after warning that the package is not signed.

Run `scripts/build.ps1` first so `dist/plugin.wasm` is current.
#>
[CmdletBinding()]
param(
    [string] $OutFile = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$manifest = Get-Content (Join-Path $root 'plugin.toml') -Raw
$id = ([regex]::Match($manifest, '(?m)^id = "([^"]+)"')).Groups[1].Value
$version = ([regex]::Match($manifest, '(?m)^version = "([^"]+)"')).Groups[1].Value
if (-not $id -or -not $version) { throw 'plugin.toml has no id or version' }
if (-not (Test-Path (Join-Path $root 'dist\plugin.wasm'))) { throw 'dist/plugin.wasm is missing; run scripts/build.ps1 first' }
if (-not $OutFile) { $OutFile = Join-Path $root "dist\$id-$version.oiplugin" }

$staging = Join-Path $env:TEMP ("open-task-pack-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force -Path $staging | Out-Null
foreach ($entry in @('plugin.toml', 'settings.json', 'dist', 'web', 'icons', 'locales', 'LICENSE', 'README.md')) {
    $path = Join-Path $root $entry
    if (Test-Path $path) {
        if ((Get-Item $path).PSIsContainer) { Copy-Item $path $staging -Recurse -Force }
        else { Copy-Item $path $staging -Force }
    }
}
# `dist` also holds the packages built earlier; a package never contains one.
Get-ChildItem $staging -Recurse -File -Include '*.oiplugin', '*.sources' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

Add-Type -AssemblyName System.IO.Compression.FileSystem
if (Test-Path $OutFile) { Remove-Item $OutFile -Force }
[System.IO.Compression.ZipFile]::CreateFromDirectory($staging, $OutFile, 'Optimal', $false)
Remove-Item $staging -Recurse -Force

$size = (Get-Item $OutFile).Length
Write-Output "$OutFile  $size bytes"
Write-Output 'install with Settings › Plugins › Install Plugin from .oiplugin File… (unsigned packages show a warning)'
