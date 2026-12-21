pluginManagement { repositories { google(); mavenCentral(); gradlePluginPortal() } }
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories { google(); mavenCentral() }
}
rootProject.name = "GPano-Android"
include(":app")
val prootEngineDir = file("vendor/oonid-pr/android/proot-engine")
if (!prootEngineDir.isDirectory) {
    throw GradleException("Missing oonid/pr proot-engine. Run the gpano-proot-engine GitHub Actions workflow first.")
}
include(":proot-engine")
project(":proot-engine").projectDir = prootEngineDir
