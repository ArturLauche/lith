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

$staging = Join-Path $Cache "stage-$([guid]::NewGuid())"
$folder = Join-Path $staging 'Lith'
$tools = Join-Path $folder 'ffmpeg'
New-Item -ItemType Directory -Path $folder -Force | Out-Null
& (Join-Path $PSScriptRoot 'fetch-ffmpeg.ps1') -Destination $tools -Cache $Cache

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
