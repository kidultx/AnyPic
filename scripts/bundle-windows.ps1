#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$BinaryPath = (Join-Path $PSScriptRoot '..\target\x86_64-pc-windows-msvc\release\anypic.exe'),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\dist'),
    [string]$SourceCommit = '',
    [switch]$Smoke
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows) { throw 'Windows packaging requires native Windows and PowerShell 7.' }
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$binary = (Resolve-Path -LiteralPath $BinaryPath).Path

function Write-NewUtf8([string]$Path, [string]$Text) {
    $stream = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $bytes = [Text.UTF8Encoding]::new($false).GetBytes($Text)
        $stream.Write($bytes, 0, $bytes.Length)
    }
    finally { $stream.Dispose() }
}

# Inspect the actual executable, not a name, extension or build environment claim.
$reader = [IO.BinaryReader]::new([IO.File]::OpenRead($binary))
try {
    if ($reader.BaseStream.Length -lt 64 -or $reader.ReadUInt16() -ne 0x5A4D) { throw 'Executable is not MZ/PE.' }
    $reader.BaseStream.Position = 0x3C
    $pe = $reader.ReadInt32()
    if ($pe -lt 64 -or [long]$pe + 94 -gt $reader.BaseStream.Length) { throw 'Invalid PE header offset.' }
    $reader.BaseStream.Position = $pe
    if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw 'Executable is not a Windows x64 PE image.'
    }
    $reader.BaseStream.Position = [long]$pe + 20
    if ($reader.ReadUInt16() -lt 70) { throw 'PE optional header is truncated.' }
    $reader.BaseStream.Position = [long]$pe + 24
    if ($reader.ReadUInt16() -ne 0x20B) { throw 'Executable is not PE32+.' }
    $reader.BaseStream.Position = [long]$pe + 24 + 68
    if ($reader.ReadUInt16() -ne 2) { throw 'Executable is not a release Windows GUI (subsystem 2).' }
}
finally { $reader.Dispose() }

# A portable build must not require separately installed VC runtime DLLs.
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) { throw 'Visual Studio vswhere is unavailable.' }
$installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $installation) { throw 'Cannot locate Visual Studio C++ tools.' }
$toolRoot = Join-Path ($installation | Select-Object -First 1) 'VC\Tools\MSVC'
$dumpbins = @(Get-ChildItem -LiteralPath $toolRoot -Directory | Sort-Object Name -Descending | ForEach-Object {
    Join-Path $_.FullName 'bin\Hostx64\x64\dumpbin.exe'
} | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf })
if ($dumpbins.Count -eq 0) { throw 'Visual Studio dumpbin is unavailable.' }
$imports = (& $dumpbins[0] /nologo /dependents $binary) -join "`n"
if ($LASTEXITCODE -ne 0) { throw 'dumpbin could not inspect executable imports.' }
if ($imports -match '(?im)^\s*(?:VCRUNTIME[\w.-]*|MSVCP[\w.-]*|MSVCRT[\w.-]*|UCRTBASE|CONCRT[\w.-]*|api-ms-win-crt-[\w.-]+)\.dll\s*$') {
    throw "Executable imports a VC runtime DLL; rebuild this target with +crt-static.`n$imports"
}

Push-Location -LiteralPath $repo
try {
    $metadataText = & cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $metadata = ($metadataText -join "`n") | ConvertFrom-Json
    $packages = @($metadata.packages | Where-Object { $_.name -eq 'anypic' })
    if ($packages.Count -ne 1) { throw 'Could not identify the AnyPic package version.' }
    $version = [string]$packages[0].version
    if ($version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') { throw 'Package version cannot form a safe archive name.' }
    if ([string]::IsNullOrEmpty($SourceCommit)) {
        $SourceCommit = & git rev-parse HEAD
        if ($LASTEXITCODE -ne 0) { throw 'Cannot read the source commit.' }
    }
    if ($SourceCommit -notmatch '^(?:[0-9a-fA-F]{40}|[0-9a-fA-F]{64})$') { throw 'Invalid source commit.' }
    $rustVersion = & rustc --version
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read the Rust version.' }
}
finally { Pop-Location }

$output = [IO.Path]::GetFullPath($OutputDirectory)
if ((Test-Path -LiteralPath $output) -and -not (Test-Path -LiteralPath $output -PathType Container)) {
    throw 'Output path is not a directory.'
}
[void][IO.Directory]::CreateDirectory($output)
$archiveName = "AnyPic-$version-Windows-x86_64.zip"
$archivePath = Join-Path $output $archiveName
$checksumPath = Join-Path $output 'SHA256SUMS-Windows-x86_64.txt'
$infoPath = Join-Path $output 'BUILD-INFO-Windows-x86_64.txt'
foreach ($path in @($archivePath, $checksumPath, $infoPath)) {
    if (Test-Path -LiteralPath $path) { throw "Refusing to overwrite existing output: $path" }
}
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('anypic-windows-package-' + [Guid]::NewGuid().ToString('N'))
if (Test-Path -LiteralPath $scratch) { throw 'Package scratch directory already exists.' }
[void][IO.Directory]::CreateDirectory($scratch)
try {
    $stage = Join-Path $scratch 'stage'
    $expanded = Join-Path $scratch 'expanded'
    [void][IO.Directory]::CreateDirectory($stage)
    [void][IO.Directory]::CreateDirectory($expanded)
    Copy-Item -LiteralPath $binary -Destination (Join-Path $stage 'AnyPic.exe')
    Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination (Join-Path $stage 'LICENSE')
    Copy-Item -LiteralPath (Join-Path $repo 'docs\WINDOWS.md') -Destination (Join-Path $stage 'README.md')
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $archivePath, [IO.Compression.CompressionLevel]::Optimal, $false)
    $zip = [IO.Compression.ZipFile]::OpenRead($archivePath)
    try {
        $names = @($zip.Entries | ForEach-Object { $_.FullName } | Sort-Object)
        $expected = @('AnyPic.exe', 'LICENSE', 'README.md') | Sort-Object
        if (@(Compare-Object $expected $names -CaseSensitive).Count -ne 0) {
            throw "Unexpected ZIP entries: $($names -join ', ')"
        }
    }
    finally { $zip.Dispose() }
    [IO.Compression.ZipFile]::ExtractToDirectory($archivePath, $expanded)
    foreach ($name in @('AnyPic.exe', 'LICENSE', 'README.md')) {
        $before = (Get-FileHash -LiteralPath (Join-Path $stage $name) -Algorithm SHA256).Hash
        $after = (Get-FileHash -LiteralPath (Join-Path $expanded $name) -Algorithm SHA256).Hash
        if ($before -ne $after) { throw "Extracted file differs: $name" }
    }
    $smokeResult = 'NOT RUN: packaging only; no GUI/capture/clipboard acceptance.'
    if ($Smoke) {
        $results = @(& (Join-Path $PSScriptRoot 'smoke-windows.ps1') -ExecutablePath (Join-Path $expanded 'AnyPic.exe'))
        if ($results.Count -ne 1 -or $results[0] -notmatch '^(PASSED|SKIPPED):') {
            throw 'Smoke test did not report a single explicit terminal status.'
        }
        $smokeResult = [string]$results[0]
    }
    $hash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-NewUtf8 $checksumPath "$hash  $archiveName`n"
    $runner = if ($env:RUNNER_OS) { $env:RUNNER_OS } else { 'Windows local build' }
    $info = @"
AnyPic version: $version
Source commit: $SourceCommit
Architecture: x86_64-pc-windows-msvc
Runner: $runner
$rustVersion
PE: AMD64 / PE32+ / Windows GUI subsystem
CRT: no VC runtime DLL imports; target built with static CRT
Signing: unsigned; CI development build, not a formal release or installer.
Checks: formatting/tests/strict Clippy are separate CI steps; packaging checks PE, runtime imports, ZIP entries and extracted-file hashes.
Startup smoke: $smokeResult
Actual screen capture, clipboard, DPI alignment and Windows 10/11 installation acceptance are not performed by this packaging script.
"@
    Write-NewUtf8 $infoPath ($info + "`n")
    if ($env:GITHUB_STEP_SUMMARY) {
        @"
## AnyPic $version · Windows x64

Download $archiveName, SHA256SUMS-Windows-x86_64.txt and BUILD-INFO-Windows-x86_64.txt from this run's artifacts.

Unsigned portable development build; not a formal GitHub Release or installer.

Startup smoke: $smokeResult
"@ | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8
    }
    Write-Host "Verified Windows package: $archivePath"
    Write-Host "SHA-256: $hash"
    Write-Host "Startup smoke: $smokeResult"
}
finally {
    # Only this invocation's uniquely named staging/extraction directory is removed.
    # Existing dist contents and all source inputs remain untouched.
    Remove-Item -LiteralPath $scratch -Recurse -Force
}
