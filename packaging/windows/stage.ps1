<#
.SYNOPSIS
Collects everything Framelet needs on Windows in one folder (ADR-0041).

.DESCRIPTION
Copies the program, the GStreamer plugins listed in plugins.txt, every library
these files load, the Visual C++ runtime, and the licence texts. A library
that is neither copied nor part of Windows is an error, so an incomplete
package cannot be built.

The folder is the input of the installer. Unpacked somewhere else it is for
tests only: plugins must be in a place only administrators can write to.
#>
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$GStreamer,
    # Folder Microsoft.VC*.CRT of the Visual C++ redistributable files.
    [Parameter(Mandatory)][string]$VisualCRuntime,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Names of the libraries a program or library loads, also when delayed.
function Get-ImportedLibrary([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $u16 = { param($at) [BitConverter]::ToUInt16($bytes, $at) }
    $u32 = { param($at) [BitConverter]::ToUInt32($bytes, $at) }
    $header = & $u32 0x3C
    if ((& $u32 $header) -ne 0x4550) { throw "$Path is not a Windows program" }
    $sectionCount = & $u16 ($header + 6)
    $optional = $header + 24
    if ((& $u16 $optional) -ne 0x20B) { throw "$Path is not a 64-bit program" }
    $sections = $optional + (& $u16 ($header + 20))
    $toOffset = {
        param($address)
        for ($i = 0; $i -lt $sectionCount; $i++) {
            $section = $sections + 40 * $i
            $start = & $u32 ($section + 12)
            if ($address -ge $start -and $address -lt $start + (& $u32 ($section + 16))) {
                return $address - $start + (& $u32 ($section + 20))
            }
        }
        throw "${Path}: address $address is in no section"
    }
    # Directory number, size of an entry, place of the name in it.
    foreach ($table in @(@(1, 20, 12), @(13, 32, 4))) {
        $address = & $u32 ($optional + 112 + 8 * $table[0])
        if ($address -eq 0) { continue }
        $entry = & $toOffset $address
        while (($name = & $u32 ($entry + $table[2])) -ne 0) {
            $at = & $toOffset $name
            $end = [Array]::IndexOf($bytes, [byte]0, [int]$at)
            [Text.Encoding]::ASCII.GetString($bytes, $at, $end - $at)
            $entry += $table[1]
        }
    }
}

if (Test-Path $Output) { throw "$Output exists already; choose a new folder" }
$plugins = Join-Path $Output 'gstreamer-1.0'
New-Item -ItemType Directory $plugins | Out-Null
Copy-Item $Executable (Join-Path $Output 'framelet.exe')

$waiting = [Collections.Generic.Queue[string]]::new()
$waiting.Enqueue((Join-Path $Output 'framelet.exe'))
foreach ($line in Get-Content (Join-Path $PSScriptRoot 'plugins.txt')) {
    $name = ($line -replace '#.*').Trim()
    if (-not $name) { continue }
    $file = Join-Path $plugins "gst$name.dll"
    Copy-Item (Join-Path $GStreamer "lib\gstreamer-1.0\gst$name.dll") $file
    $waiting.Enqueue($file)
}

$system = Join-Path $env:SystemRoot 'System32'
$seen = @{}
$missing = @()
while ($waiting.Count) {
    $file = $waiting.Dequeue()
    foreach ($library in Get-ImportedLibrary $file) {
        $key = $library.ToLowerInvariant()
        if ($seen.ContainsKey($key)) { continue }
        $seen[$key] = $true
        $target = Join-Path $Output $library
        # The runtime is often installed too, but not on every computer; so it
        # is looked for before the folder of Windows.
        $source = @((Join-Path $GStreamer 'bin'), $VisualCRuntime) |
            ForEach-Object { Join-Path $_ $library } | Where-Object { Test-Path $_ } | Select-Object -First 1
        if ($source) {
            Copy-Item $source $target
            $waiting.Enqueue($target)
        }
        elseif ($key -notlike 'api-ms-win-*' -and $key -notlike 'ext-ms-*' -and -not (Test-Path (Join-Path $system $library))) {
            $missing += "$library (loaded by $(Split-Path -Leaf $file))"
        }
    }
}
if ($missing) { throw "libraries not found: $($missing -join ', ')" }

$root = Split-Path (Split-Path $PSScriptRoot)
$licences = Join-Path $Output 'licences'
New-Item -ItemType Directory $licences | Out-Null
Copy-Item (Join-Path $root 'LICENSE-MIT'), (Join-Path $root 'LICENSE-APACHE'), (Join-Path $PSScriptRoot 'NOTICE.txt') $licences
# All texts of the GStreamer distribution: they cover more than the files
# shipped, but none of those is left out.
Copy-Item (Join-Path $GStreamer 'share\licenses') (Join-Path $licences 'gstreamer') -Recurse

$files = Get-ChildItem $Output -Recurse -File
'{0} files, {1:n1} MB' -f $files.Count, (($files | Measure-Object Length -Sum).Sum / 1MB)
Get-ChildItem $Output -Filter *.dll | ForEach-Object Name
