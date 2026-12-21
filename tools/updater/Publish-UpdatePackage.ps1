<#
.SYNOPSIS
Builds a signed WinIsland update package from a deployment directory.

.DESCRIPTION
Reads every regular file below -DeployDir, writes one deterministic ZIP archive,
builds a schema 1 update manifest with per-file SHA256 hashes and the archive
hash, then asks WinIslandUpdater.exe --sign to create the detached Ed25519
signature over the manifest's exact bytes.

Outputs (all inside -OutputDir, which must be outside the repository):
  manifest.json       update manifest served at the configured manifest URL
  manifest.json.sig   128 lowercase hex Ed25519 signature of manifest.json
  <ArchiveName>       update archive referenced by the manifest

The private key file is only passed by path to WinIslandUpdater.exe; its
contents are never read, copied, printed, or written by this script.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$DeployDir,
    [Parameter(Mandatory = $true)][string]$OutputDir,
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$KeyFile = (Join-Path $env:USERPROFILE '.winisland\keys\updater-signing.key'),
    [string]$UpdaterExe = '',
    [string]$ArchiveName = '',
    [string]$ArchiveUrl = '',
    [string]$PublishedAt = ''
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

function Fail([string]$Message) {
    throw "Publish-UpdatePackage: $Message"
}

function Resolve-FullPath([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) { Fail 'empty path' }
    return [System.IO.Path]::GetFullPath($Path)
}

function Test-IsInside([string]$Child, [string]$Parent) {
    $parentPrefix = $Parent.TrimEnd('\') + '\'
    return $Child.Equals($Parent.TrimEnd('\'), [System.StringComparison]::OrdinalIgnoreCase) -or
        $Child.StartsWith($parentPrefix, [System.StringComparison]::OrdinalIgnoreCase)
}

function Test-IsSafeRelativePath([string]$Relative) {
    if ([string]::IsNullOrEmpty($Relative) -or $Relative.Length -gt 240) { return $false }
    if ($Relative.StartsWith('/') -or $Relative.EndsWith('/')) { return $false }
    if ($Relative.Contains('\') -or $Relative.Contains(':')) { return $false }
    $components = $Relative.Split('/')
    if ($components.Count -gt 8) { return $false }
    foreach ($component in $components) {
        if ($component.Length -eq 0 -or $component -eq '.' -or $component -eq '..') { return $false }
        if ($component.StartsWith(' ') -or $component.EndsWith('.') -or $component.EndsWith(' ')) { return $false }
        if ($component -match '[\x00-\x1f<>:"|?*]') { return $false }
        $stem = ($component.Split('.')[0]).ToUpperInvariant()
        if ($stem -in @('CON', 'PRN', 'AUX', 'NUL')) { return $false }
        if ($stem -match '^(COM|LPT)[1-9]$') { return $false }
    }
    return $true
}

# --- Validate parameters and locations -------------------------------------------------

if ($Version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
    Fail 'Version must be a strict numeric version such as 1.2.0'
}

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$deployFull = Resolve-FullPath $DeployDir
$outputFull = Resolve-FullPath $OutputDir
if (-not (Test-Path -LiteralPath $deployFull -PathType Container)) { Fail 'DeployDir does not exist' }
if (Test-IsInside $outputFull $repoRoot) { Fail 'OutputDir must be outside the repository' }
if ((Test-IsInside $outputFull $deployFull) -or (Test-IsInside $deployFull $outputFull)) {
    Fail 'OutputDir and DeployDir must not contain each other'
}
if (-not (Test-Path -LiteralPath $KeyFile -PathType Leaf)) { Fail 'signing key file not found (pass -KeyFile)' }
$keyFull = Resolve-FullPath $KeyFile
if ($UpdaterExe -eq '') { $UpdaterExe = Join-Path $repoRoot 'target\release\WinIslandUpdater.exe' }
$updaterFull = Resolve-FullPath $UpdaterExe
if (-not (Test-Path -LiteralPath $updaterFull -PathType Leaf)) { Fail 'WinIslandUpdater.exe build not found (pass -UpdaterExe or build release)' }

if ($ArchiveName -eq '') { $ArchiveName = "WinIsland-$Version-update.zip" }
if ($ArchiveName -ne [System.IO.Path]::GetFileName($ArchiveName) -or $ArchiveName -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$') {
    Fail 'ArchiveName must be a plain file name'
}
if ($ArchiveUrl -eq '') { $ArchiveUrl = $ArchiveName }
$isAbsoluteArchive = $ArchiveUrl -match '^[A-Za-z][A-Za-z0-9+.-]*://'
if ($isAbsoluteArchive) {
    if ($ArchiveUrl -notmatch '^https://[^/@\s]+/[^\s]*$') { Fail 'ArchiveUrl must be an https URL without userinfo' }
} elseif ($ArchiveUrl.StartsWith('/') -or $ArchiveUrl -notmatch '^[A-Za-z0-9._/-]+$' -or ($ArchiveUrl -split '/') -contains '..') {
    Fail 'ArchiveUrl must be a plain relative path or an https URL'
}
if ($PublishedAt -eq '') { $PublishedAt = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ') }
if ($PublishedAt -notmatch '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$') { Fail 'PublishedAt must look like 2026-12-20T00:00:00Z' }

# --- Collect and validate deployment files ----------------------------------------------

$files = New-Object System.Collections.ArrayList
$deployEntries = Get-ChildItem -LiteralPath $deployFull -Recurse -Force
foreach ($entry in $deployEntries) {
    if (($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        Fail "DeployDir contains a reparse point: $($entry.Name)"
    }
    if (-not $entry.PSIsContainer) {
        [void]$files.Add($entry)
    }
}

$fileRows = New-Object System.Collections.ArrayList
$deployPrefixLength = $deployFull.TrimEnd('\').Length + 1
$seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

foreach ($file in $files) {
    $relative = $file.FullName.Substring($deployPrefixLength).Replace('\', '/')
    if (-not (Test-IsSafeRelativePath $relative)) { Fail "Unsafe or unsupported file name in DeployDir: $relative" }
    if ($relative.StartsWith('.wi-tmp-') -or $relative -match '^WinIslandUpdater\.exe\.(old|rollback)-') {
        Fail "DeployDir contains updater runtime leftovers: $relative"
    }
    if (-not $seen.Add($relative)) { Fail "Duplicate file name (case-insensitive): $relative" }
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $size = [long]$file.Length
    [void]$fileRows.Add([ordered]@{ path = $relative; size = $size; sha256 = $hash })
}
if ($fileRows.Count -eq 0) { Fail 'DeployDir contains no files' }
if ($fileRows.Count -gt 4096) { Fail 'DeployDir contains more than 4096 files' }
foreach ($required in @('WinIsland.exe', 'WinIslandUpdater.exe')) {
    if (-not ($fileRows | Where-Object { $_.path -eq $required })) { Fail "DeployDir is missing $required at its root" }
}
# Stable, culture-independent ordering of manifest and ZIP entries.
$sortedRows = @($fileRows | Sort-Object -Property @{ Expression = { $_.path } } -CaseSensitive)

if (-not (Test-Path -LiteralPath $outputFull -PathType Container)) {
    New-Item -ItemType Directory -Path $outputFull -Force | Out-Null
}
$stageName = ".publish-tmp-$PID-$([Guid]::NewGuid().ToString('N').Substring(0, 8))"
$stageDir = Join-Path $outputFull $stageName
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

try {
    # --- Build the archive (regular file entries only, fixed timestamps) ---------------
    $stageZip = Join-Path $stageDir $ArchiveName
    $zipStream = [System.IO.File]::Open($stageZip, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
    try {
        $archive = New-Object System.IO.Compression.ZipArchive($zipStream, [System.IO.Compression.ZipArchiveMode]::Create, $true)
        try {
            $fixedTime = [DateTimeOffset]::new(2020, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
            foreach ($row in $sortedRows) {
                $sourcePath = Join-Path $deployFull ($row.path.Replace('/', '\'))
                $entry = $archive.CreateEntry($row.path, [System.IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime = $fixedTime
                $entryStream = $entry.Open()
                try {
                    $inputStream = [System.IO.File]::OpenRead($sourcePath)
                    try {
                        $inputStream.CopyTo($entryStream)
                    } finally {
                        $inputStream.Dispose()
                    }
                } finally {
                    $entryStream.Dispose()
                }
            }
        } finally {
            $archive.Dispose()
        }
    } finally {
        $zipStream.Dispose()
    }
    $stageZipInfo = Get-Item -LiteralPath $stageZip
    $zipSha = (Get-FileHash -LiteralPath $stageZip -Algorithm SHA256).Hash.ToLowerInvariant()
    $zipSize = [long]$stageZipInfo.Length

    # --- Manifest: every file plus the archive hash; then sign the exact bytes ---------
    $manifestObject = [ordered]@{
        schema       = 1
        channel      = 'stable'
        version      = $Version
        published_at = $PublishedAt
        archive      = [ordered]@{ url = $ArchiveUrl; size = $zipSize; sha256 = $zipSha }
        files        = @($sortedRows)
    }
    $manifestJson = $manifestObject | ConvertTo-Json -Depth 8 -Compress
    $stageManifest = Join-Path $stageDir 'manifest.json'
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($stageManifest, $manifestJson, $utf8NoBom)
    $manifestHash = (Get-FileHash -LiteralPath $stageManifest -Algorithm SHA256).Hash.ToLowerInvariant()

    $stageSig = Join-Path $stageDir 'manifest.json.sig'
    # WinIslandUpdater.exe is a GUI-subsystem binary; Start-Process -Wait gives a
    # reliable exit code in both Windows PowerShell 5.1 and PowerShell 7.
    $quote = { param($value) if ($value -match '[\s"]') { '"' + ($value -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' } else { $value } }
    $signArgs = @('--sign', (& $quote $stageManifest), '--key-file', (& $quote $keyFull), '--output', (& $quote $stageSig)) -join ' '
    $signProcess = Start-Process -FilePath $updaterFull -ArgumentList $signArgs -Wait -PassThru -NoNewWindow
    if ($signProcess.ExitCode -ne 0) { Fail "signing failed (exit code $($signProcess.ExitCode))" }
    if (-not (Test-Path -LiteralPath $stageSig -PathType Leaf)) { Fail 'signing produced no signature file' }
    $signatureText = [System.IO.File]::ReadAllText($stageSig, [System.Text.Encoding]::ASCII)
    if ($signatureText -notmatch '^[0-9a-f]{128}$') { Fail 'signature file is not 128 lowercase hex characters' }

    # --- Publish all three outputs only after everything succeeded --------------------
    $finalZip = Join-Path $outputFull $ArchiveName
    $finalManifest = Join-Path $outputFull 'manifest.json'
    $finalSig = Join-Path $outputFull 'manifest.json.sig'
    Move-Item -LiteralPath $stageZip -Destination $finalZip -Force
    Move-Item -LiteralPath $stageManifest -Destination $finalManifest -Force
    Move-Item -LiteralPath $stageSig -Destination $finalSig -Force
} finally {
    if (Test-Path -LiteralPath $stageDir) { Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue }
}

Write-Output "Published WinIsland $Version"
Write-Output "  archive : $finalZip"
Write-Output "            $zipSize bytes, sha256 $zipSha"
Write-Output "  manifest: $finalManifest"
Write-Output "            sha256 $manifestHash"
Write-Output "  signature: $finalSig"
Write-Output "  files   : $($sortedRows.Count)"
