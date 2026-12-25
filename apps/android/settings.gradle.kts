pluginManagement {
    repositories {
        gradlePluginPortal()
        google()
        mavenCentral()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        // The Kotlin half of rustls-platform-verifier; app/build.gradle.kts picks its version.
        // Upstream publishes it only as files on GitHub, which at times refuses downloads, so a
        // copy lives here. When its version in Cargo.lock changes, add the new .aar and .pom from
        // https://github.com/rustls/rustls-platform-verifier/tree/maven-archive/android-release-support/maven
        maven {
            url = uri("maven")
            content { includeGroup("org.rustls") }
        }
    }
}

rootProject.name = "XFChess"
include(":app")
