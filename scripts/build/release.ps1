# Push a release tag; -Deploy also waits for CI and deploys the VPS.
# Usage: .\scripts\build\release.ps1 [-Version vX.Y.Z] [-DryRun] [-Force] [-Deploy]

param(
    [string]$Version,
    [switch]$Deploy,
    [string]$Server = "178.104.55.19",
    [string]$Domain = "xfchess.com",
    [switch]$SkipBuild,
    [switch]$Force,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$ROOT = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
Set-Location $ROOT

$PUBLIC_REPO = "trilltino/XFChess"
$REMOTE = "origin"

# -- Preflight: repo, branch, clean tree --
$branch = git rev-parse --abbrev-ref HEAD
if ($LASTEXITCODE -ne 0 -or -not $branch) {
    throw "Not in a git repository, or HEAD is detached."
}

$dirty = git status --porcelain
if ($dirty -and $Deploy) {
    Write-Host "ABORT: working tree has uncommitted changes. Commit or stash first:" -ForegroundColor Red
    Write-Host $dirty
    exit 1
}
if ($dirty) {
    Write-Warning "Uncommitted changes will not be included in the release."
}

if ($Deploy -and -not (Get-Command gh -ErrorAction SilentlyContinue)) {
    throw "gh CLI not found on PATH -- required to watch the release.yml run."
}

# -- Determine version (max across origin tags, then bump patch) --
if (-not $Version) {
    Write-Host "No -Version given, fetching tags from $REMOTE to auto-bump patch..." -ForegroundColor Cyan
    git fetch $REMOTE --tags --quiet
    if ($LASTEXITCODE -ne 0) { throw "git fetch $REMOTE --tags failed" }

    $allTags = git tag --list "v*"
    $versions = @($allTags | Where-Object { $_ -match '^v(\d+)\.(\d+)\.(\d+)$' } | ForEach-Object {
        [PSCustomObject]@{
            Tag   = $_
            Major = [int]$Matches[1]
            Minor = [int]$Matches[2]
            Patch = [int]$Matches[3]
        }
    })

    if ($versions.Count -eq 0) {
        $Version = "v0.1.0"
        Write-Host "No existing vX.Y.Z tags found - defaulting to $Version" -ForegroundColor Yellow
    } else {
        $latest = $versions | Sort-Object Major, Minor, Patch | Select-Object -Last 1
        $Version = "v$($latest.Major).$($latest.Minor).$($latest.Patch + 1)"
        Write-Host "Latest tag: $($latest.Tag) -> bumping to $Version" -ForegroundColor Green
    }
} elseif ($Version -notmatch '^v\d+\.\d+\.\d+$') {
    throw "Version must look like vX.Y.Z (got '$Version')"
}

git fetch $REMOTE --quiet
if ($LASTEXITCODE -ne 0) { throw "git fetch $REMOTE failed" }
$remoteTipShort = git rev-parse --short "$REMOTE/main"

Write-Host ""
Write-Host "Branch:   $branch" -ForegroundColor Cyan
Write-Host "Version:  $Version" -ForegroundColor Cyan
Write-Host "Push:     branch + tag $Version -> $REMOTE (currently $remoteTipShort)" -ForegroundColor Cyan
if ($Deploy) {
    Write-Host "Then:     wait for release.yml on $PUBLIC_REPO, then deploy to $Server" -ForegroundColor Cyan
}

Write-Host ""
Write-Host "Diff preview ($REMOTE/main vs HEAD):" -ForegroundColor Cyan
git diff --stat "$REMOTE/main" HEAD

if ($DryRun) {
    Write-Host ""
    Write-Host "-DryRun set - computed plan only, nothing pushed, nothing deployed." -ForegroundColor Yellow
    exit 0
}

if (-not $Force) {
    $action = if ($Deploy) { "push + public release + Hetzner deploy" } else { "push + public release" }
    $confirm = Read-Host "Proceed with ${action}? [y/N]"
    if ($confirm -notmatch '^[Yy]') {
        Write-Host "Aborted." -ForegroundColor Red
        exit 1
    }
}

Write-Host ""
Write-Host "=== Step 1: pushing to $REMOTE and triggering release.yml on $PUBLIC_REPO ===" -ForegroundColor Magenta
git push $REMOTE $branch
if ($LASTEXITCODE -ne 0) { throw "git push $REMOTE $branch failed" }

$tagExists = [bool](git tag --list $Version)
if (-not $tagExists) {
    git tag -a $Version -m "Release $Version"
    if ($LASTEXITCODE -ne 0) { throw "git tag failed" }
}
git push $REMOTE $Version
if ($LASTEXITCODE -ne 0) { throw "git push $REMOTE $Version failed" }
Write-Host "Pushed $branch + $Version to $REMOTE." -ForegroundColor Green

if (-not $Deploy) {
    Write-Host "Watch CI: gh run list --repo $PUBLIC_REPO --workflow=release.yml --limit 5"
    exit 0
}

Write-Host ""
Write-Host "=== Step 2: waiting for release.yml ($Version) on $PUBLIC_REPO ===" -ForegroundColor Magenta
$runId = $null
$findElapsed = 0
while (-not $runId -and $findElapsed -lt 120) {
    Start-Sleep -Seconds 5
    $findElapsed += 5
    $runsJson = gh run list --repo $PUBLIC_REPO --workflow=release.yml --json databaseId,headBranch,status,createdAt --limit 10
    if ($LASTEXITCODE -ne 0) { throw "gh run list failed" }
    $runs = $runsJson | ConvertFrom-Json
    $match = $runs | Where-Object { $_.headBranch -eq $Version } | Select-Object -First 1
    if ($match) { $runId = $match.databaseId }
}
if (-not $runId) {
    throw "Could not find a release.yml run for tag $Version after ${findElapsed}s. Check manually: gh run list --repo $PUBLIC_REPO --workflow=release.yml"
}
Write-Host "Found run $runId. Polling..." -ForegroundColor Cyan

# Allow up to 90 minutes for CI with a cold compilation cache.
$maxWaitSeconds = 5400
$pollInterval = 20
$waitElapsed = 0
# The dApp Store job waits for a reviewer to approve it in GitHub, so the run as a
# whole stays open; wait for every other job instead.
$storeJob = 'android-dapp-store'
$pending = $null
$jobs = @()
do {
    Start-Sleep -Seconds $pollInterval
    $waitElapsed += $pollInterval
    $runJson = gh run view $runId --repo $PUBLIC_REPO --json jobs
    if ($LASTEXITCODE -ne 0) { throw "gh run view failed" }
    $jobs = @(($runJson | ConvertFrom-Json).jobs | Where-Object { $_.name -ne $storeJob })
    $pending = @($jobs | Where-Object { $_.status -ne 'completed' })
    Write-Host "  [$waitElapsed s] $($jobs.Count - $pending.Count)/$($jobs.Count) jobs done" -ForegroundColor DarkGray
} while (($jobs.Count -eq 0 -or $pending.Count -gt 0) -and $waitElapsed -lt $maxWaitSeconds)

if ($jobs.Count -eq 0 -or $pending.Count -gt 0) {
    throw "Timed out after ${waitElapsed}s waiting for run $runId. Check: gh run view $runId --repo $PUBLIC_REPO"
}
$failed = @($jobs | Where-Object { $_.conclusion -notin @('success', 'skipped') })
if ($failed.Count -gt 0) {
    $names = ($failed | ForEach-Object { "$($_.name)=$($_.conclusion)" }) -join ', '
    throw "release.yml run $runId has failed jobs ($names). Not deploying. Logs: gh run view $runId --repo $PUBLIC_REPO --log-failed"
}
Write-Host "release.yml succeeded ($Version, $waitElapsed s)." -ForegroundColor Green
if ($Version -notmatch '-') {
    Write-Host "Approve the dApp Store upload when ready: gh run view $runId --repo $PUBLIC_REPO --web" -ForegroundColor Yellow
}

# Verify release assets even after CI succeeds: attachment jobs can fail independently.
$releaseAssets = gh release view $Version --repo $PUBLIC_REPO --json assets --jq '.assets[].name'
if ($LASTEXITCODE -ne 0) { throw "Could not inspect GitHub Release $Version for expected assets." }
$chromeOsAsset = "XFChess-chromeos-x86_64-$($Version.TrimStart('v')).tar.gz"
if ($releaseAssets -notcontains $chromeOsAsset) {
    throw "GitHub Release $Version is missing the Chrome OS asset '$chromeOsAsset'. Not deploying."
}
Write-Host "Chrome OS release asset verified: $chromeOsAsset" -ForegroundColor Green
$androidAsset = "XFChess-android-arm64-$($Version.TrimStart('v')).apk"
if ($releaseAssets -notcontains $androidAsset) {
    throw "GitHub Release $Version is missing the Android asset '$androidAsset'. Not deploying."
}
Write-Host "Android release asset verified: $androidAsset" -ForegroundColor Green

Write-Host ""
Write-Host "=== Step 3: deploying to Hetzner ($Server) ===" -ForegroundColor Magenta
$deployArgs = @{ Server = $Server; Domain = $Domain }
if ($SkipBuild) { throw "SkipBuild is unsupported for verified VPS releases." }
& "$ROOT\infra\ops\scripts\deploy.ps1" @deployArgs
if ($LASTEXITCODE -ne 0) { throw "deploy.ps1 failed" }

Write-Host ""
Write-Host "=== Release complete: $Version pushed, released publicly, deployed to $Server ===" -ForegroundColor Green
