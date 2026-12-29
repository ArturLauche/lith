param(
    [string]$Binary = (Join-Path $PSScriptRoot '../target/release/lith-client.exe'),
    [string]$Output = (Join-Path $PSScriptRoot '../target/lith-windows-x64.zip'),
    [string]$Cache = (Join-Path $PSScriptRoot '../target/ffmpeg-windows')
)

$ErrorActionPreference = 'Stop'
$exe = Get-Item -LiteralPath $Binary
if ($exe.Name -ne 'lith-client.exe' -or $exe.PSIsContainer) {
    throw 'Pass the path to the release lith-client.exe.'
}
# The font is part of the program, so its licence goes along with Lith's own.
$documents = '../README.md', '../LICENSE', '../target/THIRD-PARTY-LICENSES.txt',
    '../crates/client/assets/fonts/OFL.txt' |
    ForEach-Object { (Get-Item -LiteralPath (Join-Path $PSScriptRoot $_)).FullName }
$archive = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if (Test-Path -LiteralPath $archive) {
    throw "Archive already exists: $archive"
}

# FFmpeg for people who do not have it. To change the version, change all four values: GitHub shows
# the checksum beside the file at https://github.com/GyanD/codexffmpeg/releases
$version = '9.1'
$name = "ffmpeg-$version-essentials_build"
$checksum = 'b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd'
$commit = '74e4393595'
$address = "https://github.com/GyanD/codexffmpeg/releases/download/$version/$name.zip"

New-Item -ItemType Directory -Path $Cache -Force | Out-Null
$download = Join-Path $Cache "$name.zip"
if (-not (Test-Path -LiteralPath $download)) {
    $partial = "$download.part"
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $address -OutFile $partial
    Move-Item -LiteralPath $partial -Destination $download
}
# Checked every time, so a damaged or swapped file is never packed.
$actual = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash
if ($actual -ne $checksum) {
    throw "FFmpeg has the wrong checksum: $actual. Delete $download and try again."
}

$staging = Join-Path $Cache "stage-$([guid]::NewGuid())"
$folder = Join-Path $staging 'Lith'
$tools = Join-Path $folder 'ffmpeg'
New-Item -ItemType Directory -Path $tools -Force | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem
$source = [System.IO.Compression.ZipFile]::OpenRead($download)
try {
    foreach ($file in 'bin/ffmpeg.exe', 'bin/ffprobe.exe', 'LICENSE', 'README.txt') {
        $entry = $source.GetEntry("$name/$file")
        if (-not $entry) { throw "FFmpeg's archive has no $file" }
        $target = Join-Path $tools (Split-Path -Leaf $file)
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target)
    }
} finally {
    $source.Dispose()
}
(Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'FFMPEG-NOTICE.txt')).
    Replace('@VERSION@', $version).Replace('@COMMIT@', $commit).
    Replace('@ADDRESS@', $address).Replace('@CHECKSUM@', $checksum) |
    Set-Content -LiteralPath (Join-Path $tools 'NOTICE.txt')

# Everything that Lith asks of FFmpeg, so that a build without it is noticed here.
$ffmpeg = Join-Path $tools 'ffmpeg.exe'
$needs = @{
    encoders = 'libx264', 'aac', 'h264_nvenc'
    decoders = 'h264', 'aac', 'mp3', 'vorbis', 'opus', 'flac', 'png', 'mjpeg', 'webp'
    filters  = 'drawtext', 'showwavespic', 'amix', 'alimiter', 'aresample', 'adelay', 'tpad',
               'concat', 'overlay', 'scale2ref', 'afade'
    muxers   = 'segment', 'mpegts', 'mp4'
    demuxers = 'concat', 'mpegts', 'rawvideo'
    bsfs     = 'setts'
}
foreach ($kind in $needs.Keys) {
    $has = (& $ffmpeg -hide_banner "-$kind") -join "`n"
    if ($LASTEXITCODE -ne 0) { throw "The packaged FFmpeg does not run ($LASTEXITCODE)" }
    foreach ($need in $needs[$kind]) {
        if ($has -notmatch "(?m)(^|[\s,])$([regex]::Escape($need))([\s,]|$)") {
            throw "The packaged FFmpeg has no $need among its $kind"
        }
    }
}

Copy-Item -LiteralPath (@($exe.FullName) + $documents) -Destination $folder
New-Item -ItemType Directory -Path (Split-Path -Parent $archive) -Force | Out-Null
Compress-Archive -LiteralPath $folder -DestinationPath $archive
Remove-Item -LiteralPath $staging -Recurse
Get-Item -LiteralPath $archive
