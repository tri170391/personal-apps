plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

val un360KeystoreFile = System.getenv("UN360_KEYSTORE_FILE")

android {
    namespace = "com.aio.un360"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        applicationId = "com.aio.un360"
        // The design targets only the latest stable Android API; v1 has no
        // legacy-OS support. Flutter's target SDK tracks the latest stable
        // Android API at build time, so minSdk follows the same value.
        minSdk = flutter.targetSdkVersion
        targetSdk = flutter.targetSdkVersion
        versionCode = flutter.versionCode
        versionName = flutter.versionName
        ndk {
            abiFilters.clear()
            abiFilters.add("arm64-v8a")
        }
    }

    signingConfigs {
        if (!un360KeystoreFile.isNullOrBlank()) {
            create("release") {
                storeFile = file(un360KeystoreFile)
                storePassword = System.getenv("UN360_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("UN360_KEY_ALIAS")
                keyPassword = System.getenv("UN360_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            signingConfig = if (!un360KeystoreFile.isNullOrBlank()) {
                signingConfigs.getByName("release")
            } else {
                // Local development fallback only; CI supplies the shared
                // release keystore and fails closed if it is missing.
                signingConfigs.getByName("debug")
            }
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}
