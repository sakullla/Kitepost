param([Parameter(Mandatory)][string]$OutputDirectory)

$ErrorActionPreference = 'Stop'
$metadata = cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Failed to read Cargo metadata' }
$version = ($metadata.packages | Where-Object name -eq 'kitepost-cli').version
$release = Join-Path $metadata.target_directory 'release'
$target = (rustc -vV | Select-String '^host: (.+)$').Matches.Groups[1].Value
if (!$version -or !$target) { throw 'Missing version or Rust host triple' }

if ($IsWindows) {
    $bundle = 'nsis/*-setup.exe'
    $cli = 'kitepost.exe'
} elseif ($IsMacOS) {
    $bundle = 'dmg/*.dmg'
    $cli = 'kitepost'
} else {
    $bundle = 'deb/*.deb'
    $cli = 'kitepost'
}
$installers = @(Get-ChildItem -File -Path (Join-Path $release "bundle/$bundle"))
if ($installers.Count -ne 1) { throw "Expected exactly one installer matching $bundle" }
$binary = Join-Path $release $cli
if ((& $binary --version) -ne "kitepost $version") { throw 'Unexpected CLI version' }

$out = New-Item -ItemType Directory -Force -Path $OutputDirectory
$suffix = "v$version-$target"
Copy-Item -LiteralPath $installers[0].FullName -Destination "$out/Kitepost-$suffix$($installers[0].Extension)"
if ($IsWindows) {
    Compress-Archive -LiteralPath $binary, LICENSE, THIRD_PARTY.md -DestinationPath "$out/kitepost-cli-$suffix.zip"
} else {
    tar -czf "$out/kitepost-cli-$suffix.tar.gz" LICENSE THIRD_PARTY.md -C $release $cli
    if ($LASTEXITCODE -ne 0) { throw 'CLI archive failed' }
}
