# Android build, emulator and device helpers. The justfile's android-* recipes call this.
#
#   android.ps1 check                      cargo check the game library for arm64 and x86_64
#   android.ps1 build  -Abi arm64|x86_64 [-Release]
#                                          cross-compile libxfchess_app.so into jniLibs
#   android.ps1 apk    -Abi ... [-Release] build the library, then assemble the APK
#   android.ps1 install -Abi ...           build the library, install the debug APK, start it
#   android.ps1 log                        follow the running game's logcat
#   android.ps1 emulator-setup             install the emulator + Android 15 x86_64 image, create AVD "xfchess"
#   android.ps1 emulator                   start AVD "xfchess" with host GPU acceleration
#   android.ps1 mock-wallet                build + install Solana Mobile's mock MWA wallet (fakewallet)
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('check', 'build', 'apk', 'install', 'log', 'emulator-setup', 'emulator', 'mock-wallet')]
    [string]$Action,
    [ValidateSet('arm64', 'x86_64')]
    [string]$Abi = 'arm64',
    [switch]$Release
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$AndroidDir = Join-Path $Root 'apps\android'
$JniLibs = Join-Path $AndroidDir 'app\src\main\jniLibs'
$Package = 'com.trilltino.xfchess'
$NdkVersion = '27.2.12479018'
$Avd = 'xfchess'
$SystemImage = 'system-images;android-35;google_apis_playstore;x86_64'

if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = 'C:\Android' }
if (-not $env:ANDROID_NDK_HOME) { $env:ANDROID_NDK_HOME = Join-Path $env:ANDROID_HOME "ndk\$NdkVersion" }
$Adb = Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe'
$Emulator = Join-Path $env:ANDROID_HOME 'emulator\emulator.exe'
$CmdlineBin = Join-Path $env:ANDROID_HOME 'cmdline-tools\latest\bin'

function Invoke-Checked([string]$File, [string[]]$Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$File $($Arguments -join ' ') failed with exit code $LASTEXITCODE" }
}

function Get-AbiInfo([string]$Name) {
    switch ($Name) {
        'arm64'  { return @{ Ndk = 'arm64-v8a'; Rust = 'aarch64-linux-android' } }
        'x86_64' { return @{ Ndk = 'x86_64'; Rust = 'x86_64-linux-android' } }
    }
}

function Build-GameLibrary([string]$Name, [bool]$IsRelease) {
    $info = Get-AbiInfo $Name
    if ($Name -eq 'arm64') {
        # Stockfish publishes an ARMv8 Android binary only; x86_64 emulator builds
        # run without the computer opponent.
        Invoke-Checked 'powershell' @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'prepare_stockfish_android.ps1'))
    }
    $cargoArgs = @('ndk', '-t', $info.Ndk, '-P', '31', '-o', $JniLibs, 'build', '--lib', '-p', 'xfchess', '--features', 'solana')
    if ($IsRelease) { $cargoArgs += '--release' }
    Push-Location $Root
    try { Invoke-Checked 'cargo' $cargoArgs } finally { Pop-Location }
    # cargo-ndk copies every cdylib in the graph; only the game and Stockfish belong in the APK.
    Get-ChildItem -LiteralPath (Join-Path $JniLibs $info.Ndk) -Filter *.so |
        Where-Object { $_.Name -notin @('libxfchess_app.so', 'libstockfish.so') } |
        Remove-Item -Force
}

function Invoke-Gradle([string[]]$Tasks) {
    Push-Location $AndroidDir
    try { Invoke-Checked (Join-Path $AndroidDir 'gradlew.bat') ($Tasks + @('--console=plain')) } finally { Pop-Location }
}

switch ($Action) {
    'check' {
        Push-Location $Root
        try {
            foreach ($target in @('arm64-v8a', 'x86_64')) {
                Invoke-Checked 'cargo' @('ndk', '-t', $target, '-P', '31', 'check', '--lib', '-p', 'xfchess', '--features', 'solana')
            }
        } finally { Pop-Location }
    }
    'build' { Build-GameLibrary $Abi $Release.IsPresent }
    'apk' {
        Build-GameLibrary $Abi $Release.IsPresent
        if ($Release) { Invoke-Gradle @('assembleRelease') } else { Invoke-Gradle @('assembleDebug') }
    }
    'install' {
        Build-GameLibrary $Abi $false
        Invoke-Gradle @('installDebug')
        Invoke-Checked $Adb @('shell', 'am', 'start', '-n', "$Package/.MainActivity")
    }
    'log' {
        $processId = (& $Adb shell pidof -s $Package | Out-String).Trim()
        if (-not $processId) { throw "$Package is not running on the connected device." }
        & $Adb logcat -v time --pid $processId
    }
    'emulator-setup' {
        $sdkmanager = Join-Path $CmdlineBin 'sdkmanager.bat'
        $avdmanager = Join-Path $CmdlineBin 'avdmanager.bat'
        if (-not (Test-Path $sdkmanager)) { throw "sdkmanager not found under $CmdlineBin" }
        Invoke-Checked $sdkmanager @('--install', 'emulator', 'platform-tools', $SystemImage)
        $existing = & (Join-Path $env:ANDROID_HOME 'emulator\emulator.exe') -list-avds
        if ($existing -notcontains $Avd) {
            # pixel_5 (1080x2340) is the closest profile to Seeker (1080x2400) that
            # older command-line tools know. avdmanager asks whether to create a
            # custom hardware profile; answer no.
            'no' | & $avdmanager create avd -n $Avd -k $SystemImage -d pixel_5
            if ($LASTEXITCODE -ne 0) { throw 'avdmanager create avd failed' }
        }
        # Behave like a phone: no hardware keyboard, so the on-screen keyboard
        # appears (that is the path Seeker uses), and enough memory for the game.
        $config = Join-Path $env:USERPROFILE ".android\avd\$Avd.avd\config.ini"
        if (Test-Path $config) {
            $wanted = @{ 'hw.keyboard' = 'no'; 'hw.ramSize' = '4096'; 'hw.gpu.enabled' = 'yes' }
            $lines = Get-Content $config | Where-Object { $wanted.Keys -notcontains ($_ -split '=', 2)[0].Trim() }
            $lines += $wanted.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }
            Set-Content -Path $config -Value $lines -Encoding ascii
        }
        Write-Output 'Hardware acceleration check (needs Windows Hypervisor Platform turned on):'
        & $Emulator -accel-check
    }
    'emulator' {
        Start-Process -FilePath $Emulator -ArgumentList @('-avd', $Avd, '-gpu', 'host')
        Write-Output "Starting emulator $Avd. Wait for the home screen, then run: just android-emu"
    }
    'mock-wallet' {
        # Built under target/ so the checkout stays out of git.
        $tools = Join-Path $Root 'target\android-tools'
        $repo = Join-Path $tools 'mock-mwa-wallet'
        New-Item -ItemType Directory -Force -Path $tools | Out-Null
        if (-not (Test-Path $repo)) {
            Invoke-Checked 'git' @('clone', '--depth', '1', 'https://github.com/solana-mobile/mock-mwa-wallet.git', $repo)
        }
        Push-Location (Join-Path $repo 'android')
        try { Invoke-Checked '.\gradlew.bat' @(':fakewallet:installDebug', '--console=plain') } finally { Pop-Location }
    }
}
