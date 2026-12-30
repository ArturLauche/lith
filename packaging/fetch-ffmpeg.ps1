# Put the FFmpeg from ffmpeg.env, with its licences, into a new folder.
param(
    [Parameter(Mandatory)][string]$Destination,
    [string]$Cache = (Join-Path $PSScriptRoot '../target/ffmpeg-windows')
)

$ErrorActionPreference = 'Stop'
$pin = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'ffmpeg.env') |
    Where-Object { $_ -notmatch '^#' } | Out-String | ConvertFrom-StringData
$address = "https://github.com/BtbN/FFmpeg-Builds/releases/download/$($pin.RELEASE)/$($pin.NAME).zip"

# .NET does not know PowerShell's current folder, so it needs full paths.
$Cache = (New-Item -ItemType Directory -Path $Cache -Force).FullName
$download = Join-Path $Cache "$($pin.NAME).zip"
if (-not (Test-Path -LiteralPath $download)) {
    $partial = "$download.part"
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $address -OutFile $partial
    Move-Item -LiteralPath $partial -Destination $download
}
# Checked every time, so a damaged or swapped file is never packed.
$actual = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash
if ($actual -ne $pin.SHA256) {
    throw "FFmpeg has the wrong checksum: $actual. Delete $download and try again."
}

$folder = (New-Item -ItemType Directory -Path $Destination).FullName
Add-Type -AssemblyName System.IO.Compression.FileSystem
$source = [System.IO.Compression.ZipFile]::OpenRead($download)
try {
    # The programs share their libraries. The player and the files for programmers stay out.
    $entries = $source.Entries | Where-Object {
        $_.FullName -match "^$([regex]::Escape($pin.NAME))/(bin/(ffmpeg\.exe|ffprobe\.exe|[a-z]+-\d+\.dll)|LICENSE\.txt)$"
    }
    # Two programs, the seven libraries they share, and the licence.
    if (@($entries).Count -ne 10) { throw "FFmpeg's archive holds other files than expected: $($entries.Name)" }
    foreach ($entry in $entries) {
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $folder $entry.Name))
    }
} finally {
    $source.Dispose()
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'ffmpeg-licenses.txt') -Destination (Join-Path $folder 'LIBRARY-LICENSES.txt')
$notice = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'FFMPEG-NOTICE.txt')
$pin['ADDRESS'] = $address
foreach ($key in $pin.Keys) { $notice = $notice.Replace("@$key@", $pin[$key]) }
Set-Content -LiteralPath (Join-Path $folder 'NOTICE.txt') -Value $notice
