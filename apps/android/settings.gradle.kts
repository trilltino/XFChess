import groovy.json.JsonSlurper

pluginManagement {
    repositories {
        gradlePluginPortal()
        google()
        mavenCentral()
    }
}

// rustls-platform-verifier (reqwest's TLS on Android) calls into a small Kotlin
// component that ships inside its Rust crate as a local Maven repository. Without
// it every HTTPS certificate check fails at runtime. Cargo knows where that crate
// lives, so ask it rather than hard-coding a registry path.
fun rustlsPlatformVerifierMavenDir(): String {
    val metadata = providers.exec {
        workingDir = settingsDir.resolve("../..")
        commandLine(
            "cargo", "metadata", "--format-version", "1",
            "--filter-platform", "aarch64-linux-android",
            "--manifest-path", "apps/xfchess-client/Cargo.toml",
        )
    }.standardOutput.asText.get()
    @Suppress("UNCHECKED_CAST")
    val packages = (JsonSlurper().parseText(metadata) as Map<String, Any>)["packages"] as List<Map<String, Any>>
    val manifest = packages.firstOrNull { it["name"] == "rustls-platform-verifier-android" }
        ?.get("manifest_path") as String?
        ?: throw GradleException("rustls-platform-verifier-android is not in the cargo dependency graph")
    return File(File(manifest).parentFile, "maven").path
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        maven {
            url = uri(rustlsPlatformVerifierMavenDir())
            metadataSources.artifact()
            content { includeGroup("rustls") }
        }
    }
}

rootProject.name = "XFChess"
include(":app")
