param(
    [string]$Binary = (Join-Path $PSScriptRoot '../target/release/lith-client.exe'),
    [string]$Output = (Join-Path $PSScriptRoot '../target/lith-windows-x64.zip')
)

$ErrorActionPreference = 'Stop'
$exe = Get-Item -LiteralPath $Binary
if ($exe.Name -ne 'lith-client.exe' -or $exe.PSIsContainer) {
    throw 'Pass the path to the release lith-client.exe.'
}
# The font is part of the program, so its licence goes along with Lith's own.
$documents = '../README.md', '../LICENSE', '../crates/client/assets/fonts/OFL.txt' |
    ForEach-Object { (Get-Item -LiteralPath (Join-Path $PSScriptRoot $_)).FullName }
$archive = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if (Test-Path -LiteralPath $archive) {
    throw "Archive already exists: $archive"
}
New-Item -ItemType Directory -Path (Split-Path -Parent $archive) -Force | Out-Null
Compress-Archive -LiteralPath (@($exe.FullName) + $documents) -DestinationPath $archive
Get-Item -LiteralPath $archive
