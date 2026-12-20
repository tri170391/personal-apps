pluginManagement { repositories { google(); mavenCentral(); gradlePluginPortal() } }
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories { google(); mavenCentral() }
}
rootProject.name = "AIO-GPano"
include(":app")
val prootEngineDir = file("vendor/oonid-pr/android/proot-engine")
if (!prootEngineDir.isDirectory) {
    throw GradleException("Missing oonid/pr proot-engine. Run .\\build-runtime.ps1 -WslDistro Ubuntu first.")
}
include(":proot-engine")
project(":proot-engine").projectDir = prootEngineDir
