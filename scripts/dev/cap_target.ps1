# Keeps target/ under a size cap. Cargo never deletes old build output by itself.
#
#   cap_target.ps1              clean up if target/ is over the cap
#   cap_target.ps1 -DryRun      only report the size and what would go
#   cap_target.ps1 -Install     run it every day at 13:00 (or at the next chance if the PC was off)
#   cap_target.ps1 -Uninstall   remove the daily run
#
# Over the cap, the incremental caches go first. If that is not enough, all build output
# goes. target/deploy (program keypair and .so fixtures) and loose files are always kept.
# Nothing is deleted while cargo or rustc is running.
param(
    [double]$MaxGB = 30,
    [int]$WaitMinutes = 0,
    [string]$Target = (Join-Path $PSScriptRoot '..\..\target'),
    [switch]$DryRun,
    [switch]$Install,
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
$taskName = 'XFChess target cap'
$keep = @('deploy')
$trashPrefix = '.cap-trash-'

if ($Uninstall) {
    Unregister-ScheduledTask -TaskName $taskName -Confirm:$false
    Write-Host "Removed the daily task '$taskName'."
    exit 0
}
if ($Install) {
    # conhost --headless keeps a console window from flashing up every day.
    $limit = $MaxGB.ToString([Globalization.CultureInfo]::InvariantCulture)
    $arguments = "--headless powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$PSCommandPath`" -MaxGB $limit -WaitMinutes 180"
    $action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\conhost.exe" -Argument $arguments
    $trigger = New-ScheduledTaskTrigger -Daily -At '13:00'
    $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Hours 4)
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Settings $settings -Force `
        -Description "Deletes XFChess build output when target/ passes $limit GB. Keeps target/deploy." | Out-Null
    Write-Host "Installed the daily task '$taskName' (cap $limit GB)."
    exit 0
}

if (-not (Test-Path -LiteralPath $Target)) { Write-Host 'No target folder; nothing to do.'; exit 0 }
$Target = (Resolve-Path -LiteralPath $Target).Path
$logFile = Join-Path $Target 'cap_target.log'

function Write-Log([string]$Message) {
    $line = '{0:yyyy-MM-dd HH:mm:ss} {1}' -f (Get-Date), $Message
    Write-Host $line
    if (-not $DryRun) {
        $old = @(if (Test-Path -LiteralPath $logFile) { Get-Content -LiteralPath $logFile -Tail 199 })
        Set-Content -LiteralPath $logFile -Value ($old + $line) -Encoding UTF8
    }
}
function Get-SizeGB([string]$Path) {
    $bytes = 0L
    foreach ($file in [IO.Directory]::EnumerateFiles($Path, '*', 'AllDirectories')) {
        try { $bytes += ([IO.FileInfo]$file).Length } catch { } # deleted since it was listed
    }
    $bytes / 1GB
}
function Test-Building { [bool](Get-Process -Name cargo, rustc -ErrorAction SilentlyContinue) }

# Renaming first is the safety catch: Windows refuses it while any file inside is open, and a
# build that starts afterwards gets a fresh folder instead of a half-deleted one.
function Remove-Output([IO.DirectoryInfo[]]$Folders) {
    foreach ($folder in $Folders) {
        if ($DryRun) { Write-Log "would delete $($folder.FullName)"; continue }
        if (Test-Building) { Write-Log 'A build started; stopping here.'; return }
        $trash = Join-Path $Target ($trashPrefix + [guid]::NewGuid().ToString('N'))
        try { [IO.Directory]::Move($folder.FullName, $trash) }
        catch { Write-Log "In use, skipped: $($folder.FullName)"; continue }
        Remove-Trash $trash
    }
}
function Remove-Trash([string]$Path) {
    & cmd.exe /d /c "rd /s /q `"\\?\$Path`"" | Out-Null
    if (Test-Path -LiteralPath $Path) { Write-Log "Not fully deleted, will retry next run: $Path" }
}

try {
    # Refuse to touch anything that is not a real Cargo output folder.
    if (-not (Test-Path -LiteralPath (Join-Path $Target 'CACHEDIR.TAG'))) { throw "$Target has no CACHEDIR.TAG, so it is not a Cargo target folder." }
    if ((Get-Item -LiteralPath $Target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$Target is a link." }

    if (-not $DryRun) {
        Get-ChildItem -LiteralPath $Target -Directory -Force -Filter "$trashPrefix*" | ForEach-Object { Remove-Trash $_.FullName }
    }

    $before = Get-SizeGB $Target
    if ($before -le $MaxGB) { Write-Log ('OK: {0:N1} GB, cap {1} GB.' -f $before, $MaxGB); exit 0 }

    $deadline = (Get-Date).AddMinutes($WaitMinutes)
    while (-not $DryRun -and (Test-Building)) {
        if ((Get-Date) -ge $deadline) { Write-Log ('Over the cap ({0:N1} GB) but a build is running; skipped.' -f $before); exit 0 }
        Start-Sleep -Seconds 30
    }

    $output = @(Get-ChildItem -LiteralPath $Target -Directory -Force |
        Where-Object { $_.Name -notin $keep -and -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) })
    # target/<profile>/incremental and target/<triple>/<profile>/incremental
    $incremental = @($output | ForEach-Object { Get-ChildItem -LiteralPath $_.FullName -Directory -Force -Recurse -Depth 1 } |
        Where-Object { $_.Name -eq 'incremental' })
    $incrementalGB = 0
    foreach ($folder in $incremental) { $incrementalGB += Get-SizeGB $folder.FullName }

    if ($before - $incrementalGB -le $MaxGB) { Remove-Output $incremental } else { Remove-Output $output }

    if (-not $DryRun) { Write-Log ('Cleaned: {0:N1} GB -> {1:N1} GB, cap {2} GB.' -f $before, (Get-SizeGB $Target), $MaxGB) }
    exit 0
}
catch {
    Write-Host "cap_target failed: $_"
    if (Test-Path -LiteralPath (Join-Path $Target 'CACHEDIR.TAG')) { Write-Log "Failed: $_" }
    exit 1
}
