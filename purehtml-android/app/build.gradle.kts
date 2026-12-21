plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Reuse the repository's shared Android release signing identity; the workflow
// supplies these environment variables from GitHub Actions secrets.
val releaseStoreFile = System.getenv("PUREHTML_KEYSTORE_FILE")
val releaseStorePassword = System.getenv("PUREHTML_KEYSTORE_PASSWORD")
val releaseKeyAlias = System.getenv("PUREHTML_KEY_ALIAS")
val releaseKeyPassword = System.getenv("PUREHTML_KEY_PASSWORD")
val hasReleaseSigning = !releaseStoreFile.isNullOrBlank() &&
    !releaseStorePassword.isNullOrBlank() && !releaseKeyAlias.isNullOrBlank() &&
    !releaseKeyPassword.isNullOrBlank()

android {
    namespace = "com.local.purehtml"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.local.purehtml"
        minSdk = 24
        targetSdk = 35
        versionCode = 3
        versionName = "1.0"
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseStoreFile!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.activity:activity-ktx:1.9.2")
}
