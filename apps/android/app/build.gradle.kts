// android-activity's native glue is compiled into libxfchess_app.so; linking the
// GameActivity prefab as well would add a second, incompatible copy.
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Release signing comes from the environment (CI secrets). Without it a release
// build is produced unsigned, which is fine locally and rejected by the store.
val releaseKeystore: String? = System.getenv("XFCHESS_KEYSTORE_PATH")?.takeIf { it.isNotBlank() }

// Privy ("Continue with Google") ids from the Privy dashboard: the app id is the same
// one the desktop wallet uses, the client id belongs to the Android app client. Both
// are public identifiers. Without them the build simply offers no Google sign-in.
fun buildSetting(env: String, property: String): String =
    System.getenv(env)?.takeIf { it.isNotBlank() }
        ?: providers.gradleProperty(property).orNull?.takeIf { it.isNotBlank() }
        ?: ""
val privyAppId = buildSetting("XFCHESS_PRIVY_APP_ID", "xfchess.privyAppId")
val privyClientId = buildSetting("XFCHESS_PRIVY_CLIENT_ID", "xfchess.privyClientId")

android {
    namespace = "com.trilltino.xfchess"
    // Match the NDK r27c toolchain cargo-ndk builds with.
    ndkVersion = "27.2.12479018"
    // 36 for the manifest's assetsPaths; behaviour follows targetSdk.
    compileSdk = 36

    defaultConfig {
        applicationId = "com.trilltino.xfchess"
        // Match cargo-ndk API 31 and GameActivity's minimum; lower sysroots lack aaudio.
        minSdk = 31
        targetSdk = 35
        // Release CI passes the tag version (e.g. 0.3.0); versionCode must rise
        // with every store release, so derive it as major*10000 + minor*100 + patch.
        // Pre-release tags (0.3.0-rc1) share the final release's versionCode, so CI
        // never sends them to the store.
        val release = System.getenv("XFCHESS_RELEASE_VERSION")?.removePrefix("v")
        val parts = release?.substringBefore('-')?.split('.')?.mapNotNull { it.toIntOrNull() }
        versionName = release ?: "0.1.0"
        versionCode = if (parts != null && parts.size == 3) {
            parts[0] * 10000 + parts[1] * 100 + parts[2]
        } else {
            1
        }

        buildConfigField("String", "PRIVY_APP_ID", "\"$privyAppId\"")
        buildConfigField("String", "PRIVY_CLIENT_ID", "\"$privyClientId\"")
    }

    buildFeatures {
        buildConfig = true
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("XFCHESS_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("XFCHESS_KEY_ALIAS")
                keyPassword = System.getenv("XFCHESS_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (releaseKeystore != null) {
                signingConfig = signingConfigs.getByName("release")
            }
            // The dApp Store requires arm64-v8a; phones are arm64 only.
            ndk { abiFilters += "arm64-v8a" }
        }
        debug {
            // x86_64 lets the game run natively on the PC emulator.
            ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        }
    }

    packaging {
        resources {
            // jspecify and bouncycastle (via Privy) both ship this OSGi manifest.
            excludes += "META-INF/versions/9/OSGI-INF/MANIFEST.MF"
        }
        jniLibs {
            // Legacy packaging extracts executable libraries to nativeLibraryDir,
            // where Android allows Stockfish to run as a child process.
            useLegacyPackaging = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    // The default jniLibs source set already includes the cargo output.
    sourceSets {
        getByName("main") {
            // Reference shared assets relative to the Gradle module directory.
            assets.directories.add("../../xfchess-client/assets")
        }
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

androidComponents {
    onVariants { variant ->
        variant.androidResources.ignoreAssetsPatterns.add("stockfish.exe")
    }
}

// Android Studio only packages libxfchess_app.so; on its own it would keep installing an old
// game after the Rust code changed. So a Build or Run from Android Studio first builds the
// library for the selected device (cargo returns quickly when nothing changed). Command-line
// and CI builds make the library themselves; -Pxfchess.buildNative=true/false overrides both.
val onWindows = System.getProperty("os.name").startsWith("Windows")
val fromStudio = providers.gradleProperty("android.injected.invoked.from.ide").map { it == "true" }.orElse(false)
val buildNative =
    onWindows && providers.gradleProperty("xfchess.buildNative").map { it == "true" }.orElse(fromStudio).get()
if (buildNative) {
    val deviceAbi = providers.gradleProperty("android.injected.build.abi").orNull?.substringBefore(',')
    val repoRoot = rootDir.resolve("../..").canonicalFile
    val buildGameLibrary = tasks.register<Exec>("buildGameLibrary") {
        group = "build"
        description = "Builds libxfchess_app.so from the current Rust sources."
        workingDir = repoRoot
        commandLine(
            "powershell", "-NoProfile", "-ExecutionPolicy", "Bypass",
            "-File", repoRoot.resolve("scripts/build/android.ps1").path,
            "build", "-Abi", if (deviceAbi == "x86_64") "x86_64" else "arm64", "-Release",
        )
    }
    // Only packaging needs it, so a project sync or a unit test does not start a Rust build.
    tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }
        .configureEach { dependsOn(buildGameLibrary) }
}

// An APK without the game library installs fine and then dies in
// System.loadLibrary. Refuse to build one. Pass -Pxfchess.allowMissingNative=true
// to compile only the Kotlin side (CI's Gradle check does this).
val jniLibsDir = layout.projectDirectory.dir("src/main/jniLibs")
val allowMissingNative = providers.gradleProperty("xfchess.allowMissingNative").map { it == "true" }.orElse(buildNative)
tasks.named("preBuild") {
    val dir = jniLibsDir.asFile
    val allow = allowMissingNative
    doFirst {
        val found = dir.listFiles()?.any { it.resolve("libxfchess_app.so").isFile } == true
        if (!found && !allow.get()) {
            throw GradleException(
                "libxfchess_app.so is missing from ${dir.path}. Build it first " +
                    "(just android-emu / just android-phone / just build-android)."
            )
        }
    }
}

// rustls-platform-verifier (the HTTP client's certificate check on Android) needs the Kotlin
// component of the same version, or every HTTPS request fails. Cargo.lock names that version.
// Solana's QUIC client also pulls in an older verifier we never use, so take the newest entry
// (Cargo.lock lists versions in ascending order). Before 0.2.0 the component reports valid
// Let's Encrypt certificates, ours included, as revoked.
val rustlsVerifierVersion: String =
    Regex("name = \"rustls-platform-verifier-android\"\\s+version = \"([^\"]+)\"")
        .findAll(providers.fileContents(layout.projectDirectory.file("../../../Cargo.lock")).asText.get())
        .lastOrNull()?.groupValues?.get(1)
        ?: throw GradleException("rustls-platform-verifier-android is not in Cargo.lock")

dependencies {
    implementation("androidx.appcompat:appcompat:1.7.0")
    // Keep the games-activity version compatible with android-activity native glue.
    implementation("androidx.games:games-activity:4.4.0")
    implementation("com.solanamobile:mobile-wallet-adapter-clientlib-ktx:2.0.3")
    implementation("com.solanamobile:web3-solana:0.2.5")
    implementation("com.solanamobile:rpc-core:0.2.7")
    implementation("io.github.funkatronics:multimult:0.2.3")
    // Kotlin half of rustls-platform-verifier; the repository is declared in settings.gradle.kts.
    implementation("org.rustls:rustls-platform-verifier:$rustlsVerifierVersion")
    // Privy embedded wallets ("Continue with Google").
    implementation("io.privy:privy-core:0.20.1")

    testImplementation("junit:junit:4.13.2")
}
