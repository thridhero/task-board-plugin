<#
Shared by the dev scripts in this folder: builds a preview of `web/` in a
temporary folder, with the stand-in frame bridge (`dev/preview.js`) and the
language catalogs inlined into both pages, and finds a browser to run it.
Nothing here is part of the plugin package.
#>

function Initialize-OpenTaskPreview {
    [CmdletBinding()]
    param([string] $OutDir = (Join-Path $env:TEMP 'open-task-preview'))

    $root = Split-Path $PSScriptRoot -Parent
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    Copy-Item (Join-Path $root 'web\*') $OutDir -Force
    Copy-Item (Join-Path $root 'dev\preview.js') (Join-Path $OutDir 'preview.js') -Force

    # `file://` pages cannot fetch, so the catalogs come in as a script.
    $en = Get-Content (Join-Path $root 'locales\en.json') -Raw
    $zh = Get-Content (Join-Path $root 'locales\zh-CN.json') -Raw
    Set-Content (Join-Path $OutDir 'catalog.js') "window.__EN__=$en;window.__ZH__=$zh;" -Encoding utf8

    # The stand-in bridge has to be in place before the page's own script runs.
    foreach ($page in @('index.html', 'detail.html')) {
        $path = Join-Path $OutDir $page
        $html = Get-Content $path -Raw
        if ($html -match 'preview\.js') { continue }
        foreach ($script in @('app.js', 'detail.js')) {
            $html = $html.Replace(
                "<script src=`"./$script`" defer></script>",
                "<script src=`"./catalog.js`"></script><script src=`"./preview.js`"></script><script src=`"./$script`" defer></script>"
            )
        }
        Set-Content $path $html -Encoding utf8
    }

    $base = "file:///$($OutDir.Replace('\', '/'))"
    return @{
        Root = $root
        OutDir = $OutDir
        BoardUrl = "$base/index.html"
        DetailUrl = "$base/detail.html"
    }
}

function Find-OpenTaskBrowser {
    $found = @(
        'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe',
        'C:\Program Files\Microsoft\Edge\Application\msedge.exe',
        'C:\Program Files\Google\Chrome\Application\chrome.exe',
        'C:\Program Files (x86)\Google\Chrome\Application\chrome.exe'
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $found) { throw 'No Edge or Chrome found to render the page.' }
    return $found
}

# Headless flags shared by the dev scripts: no first-run tabs (they would be
# picked as "the page" instead of the preview).
function Get-HeadlessFlags {
    return @(
        '--headless=new',
        '--disable-gpu',
        '--hide-scrollbars',
        '--no-first-run',
        '--no-default-browser-check',
        '--disable-features=msEdgeFirstRunExperience'
    )
}
