<#
.SYNOPSIS
Builds the plugin's WebAssembly component into `dist/plugin.wasm`.

.DESCRIPTION
Runs the native tests, then `cargo build --release --target wasm32-wasip2` with
the toolchain that carries that target (Rust `stable` here is 1.81, which has
neither `wasm32-wasip2` nor `edition 2024`), and copies the component to the
path `plugin.toml` names.

The SDK comes from the OpenIDEA tag in `Cargo.toml`, which cargo has cached
after the first build. On a machine without that cache, or without network, pass
`-SdkPath`: the package is then copied to a temporary folder, pointed at that
SDK by path, and built there — the repository's manifest stays untouched.

.PARAMETER Toolchain
The rustup toolchain to use; its name goes to `cargo +<toolchain>`.

.PARAMETER SdkPath
A local `sdk/rust/openidea-plugin` folder to build against when the git
dependency cannot be fetched.

.PARAMETER NoOffline
Allows cargo to reach the network instead of insisting on the local caches.

.PARAMETER SkipTest
Builds without running the tests first.
#>
[CmdletBinding()]
param(
    [string] $Toolchain = '1.96.0',
    [string] $SdkPath = '',
    [switch] $NoOffline,
    [switch] $SkipTest
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) {
    $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (-not (Test-Path $cargo)) { throw 'cargo was not found; install Rust and the wasm32-wasip2 target.' }
}
$offline = @()
if (-not $NoOffline) { $offline = @('--offline') }

function Invoke-Cargo {
    param([string[]] $Arguments, [string] $WorkingDirectory = $root)
    Push-Location $WorkingDirectory
    try {
        & $cargo "+$Toolchain" @Arguments
        if ($LASTEXITCODE -ne 0) { throw "cargo $($Arguments -join ' ') failed with exit code $LASTEXITCODE" }
    }
    finally {
        Pop-Location
    }
}

function Get-CachedSdk {
    $checkouts = Join-Path $env:USERPROFILE '.cargo\git\checkouts'
    if (-not (Test-Path $checkouts)) { return '' }
    foreach ($repo in Get-ChildItem $checkouts -Directory -Filter 'openidea-*') {
        foreach ($revision in Get-ChildItem $repo.FullName -Directory) {
            $candidate = Join-Path $revision.FullName 'sdk\rust\openidea-plugin'
            if (Test-Path $candidate) { return $candidate }
        }
    }
    return ''
}

function Build-WithLocalSdk {
    param([string] $Sdk)
    $staging = Join-Path $env:TEMP ("open-task-build-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    Copy-Item (Join-Path $root 'Cargo.toml'), (Join-Path $root 'src'), (Join-Path $root 'locales') $staging -Recurse -Force
    $manifest = Get-Content (Join-Path $staging 'Cargo.toml') -Raw
    $manifest = $manifest -replace '(?m)^openidea-plugin = \{ git = .*$', "openidea-plugin = { path = `"$Sdk`" }"
    Set-Content (Join-Path $staging 'Cargo.toml') $manifest -Encoding utf8
    Write-Output "building against the SDK at $Sdk (staged in $staging)"
    Invoke-Cargo -Arguments (@('build', '--release', '--target', 'wasm32-wasip2') + $offline) -WorkingDirectory $staging
    return (Join-Path $staging 'target\wasm32-wasip2\release\openidea_plugin_open_task.wasm')
}

Push-Location $root
try {
    if (-not $SkipTest) {
        Write-Output 'cargo test'
        Invoke-Cargo -Arguments (@('test') + $offline)
    }

    $wasm = Join-Path $root 'target\wasm32-wasip2\release\openidea_plugin_open_task.wasm'
    Write-Output "cargo build --release --target wasm32-wasip2 (+$Toolchain)"
    try {
        Invoke-Cargo -Arguments (@('build', '--release', '--target', 'wasm32-wasip2') + $offline)
    }
    catch {
        if (-not $SdkPath) { $SdkPath = Get-CachedSdk }
        if (-not $SdkPath) { throw }
        Write-Output "the git dependency could not be built ($($_.Exception.Message)); falling back to a local SDK"
        $wasm = Build-WithLocalSdk -Sdk $SdkPath
    }

    if (-not (Test-Path $wasm)) { throw "the build produced no component at $wasm" }
    New-Item -ItemType Directory -Force -Path (Join-Path $root 'dist') | Out-Null
    Copy-Item $wasm (Join-Path $root 'dist\plugin.wasm') -Force
    $size = (Get-Item (Join-Path $root 'dist\plugin.wasm')).Length
    Write-Output "dist/plugin.wasm  $size bytes"
    Write-Output 'next: scripts/link.ps1, then Settings › Plugins › Reload in OpenIDEA'
}
finally {
    Pop-Location
}
