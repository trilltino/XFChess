# Writes apps/website/public/.well-known/assetlinks.json, which tells Android and wallet apps
# that https://xfchess.com and the XFChess app belong together. Wallets that check the
# connecting app's identity (Mobile Wallet Adapter) read this file.
#
# Run it once the release signing key exists, commit the file, then deploy the website and
# its nginx config (infra/ops/nginx/routes.conf):
#
#   android-assetlinks.ps1 -Apk path\to\XFChess-android-arm64-<ver>.apk
#       reads the certificate from a release APK (for example the one CI attached to a release)
#   android-assetlinks.ps1 -Keystore path\to\release.jks -Alias xfchess
#       reads it from the keystore; keytool asks for the keystore password
#   android-assetlinks.ps1 -Fingerprint AB:CD:...
#       uses a SHA-256 fingerprint you already have
#
# A debug APK is refused: its certificate is the machine's debug key, not the store key.
param(
    [string]$Apk,
    [string]$Keystore,
    [string]$Alias,
    [string]$Fingerprint
)
$ErrorActionPreference = 'Stop'

$Root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$Package = 'com.trilltino.xfchess'
$Output = Join-Path $Root 'apps\website\public\.well-known\assetlinks.json'
if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = 'C:\Android' }

function Format-Fingerprint([string]$Hex) {
    $clean = ($Hex -replace '[^0-9A-Fa-f]', '').ToUpperInvariant()
    if ($clean.Length -ne 64) { throw "Expected a SHA-256 fingerprint (64 hex digits), got '$Hex'" }
    return (($clean -split '(..)' | Where-Object { $_ }) -join ':')
}

if ($Apk) {
    $buildTools = Get-ChildItem (Join-Path $env:ANDROID_HOME 'build-tools') -Directory |
        Sort-Object { [version]($_.Name -replace '[^0-9.]', '') } -Descending | Select-Object -First 1
    if (-not $buildTools) { throw "No Android build-tools under $env:ANDROID_HOME" }
    $apksigner = Join-Path $buildTools.FullName 'apksigner.bat'
    $certs = & $apksigner verify --print-certs $Apk
    if ($LASTEXITCODE -ne 0) { throw "apksigner could not verify $Apk" }
    if ($certs -match 'CN=Android Debug') { throw "$Apk is signed with the debug key; use a release APK" }
    $line = $certs | Where-Object { $_ -match 'certificate SHA-256 digest:\s*([0-9a-fA-F]{64})' } | Select-Object -First 1
    if (-not $line) { throw "apksigner printed no SHA-256 certificate digest for $Apk" }
    $null = $line -match 'certificate SHA-256 digest:\s*([0-9a-fA-F]{64})'
    $Fingerprint = $Matches[1]
} elseif ($Keystore) {
    if (-not $Alias) { throw '-Keystore needs -Alias' }
    $listing = & keytool -list -v -keystore $Keystore -alias $Alias
    if ($LASTEXITCODE -ne 0) { throw "keytool could not read alias '$Alias' from $Keystore" }
    $line = $listing | Where-Object { $_ -match 'SHA256:\s*([0-9A-Fa-f:]{95})' } | Select-Object -First 1
    if (-not $line) { throw "keytool printed no SHA256 fingerprint for '$Alias'" }
    $null = $line -match 'SHA256:\s*([0-9A-Fa-f:]{95})'
    $Fingerprint = $Matches[1]
} elseif (-not $Fingerprint) {
    throw 'Give -Apk, -Keystore with -Alias, or -Fingerprint'
}

$formatted = Format-Fingerprint $Fingerprint
$json = @"
[
  {
    "relation": ["delegate_permission/common.handle_all_urls"],
    "target": {
      "namespace": "android_app",
      "package_name": "$Package",
      "sha256_cert_fingerprints": ["$formatted"]
    }
  }
]
"@
New-Item -ItemType Directory -Force -Path (Split-Path $Output) | Out-Null
# UTF-8 without a byte-order mark: some verifiers reject the BOM PowerShell 5.1 adds.
[IO.File]::WriteAllText($Output, $json + "`n", (New-Object System.Text.UTF8Encoding $false))
Write-Host "Wrote $Output for $Package ($formatted)"
Write-Host 'Deploy the website, then check https://xfchess.com/.well-known/assetlinks.json serves it.'
