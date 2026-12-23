plugins {
    id("com.android.application")
}

val appVersion = (findProperty("appVersion") as String?)?.removePrefix("v")
val keystore: String? = System.getenv("ATRIX_KEYSTORE")

android {
    namespace = "dev.atrix.app"
    compileSdk = 34

    defaultConfig {
        applicationId = "dev.atrix.app"
        minSdk = 26
        targetSdk = 34
        versionCode = appVersion
            ?.split(".")
            ?.map { it.toInt() }
            ?.let { (major, minor, patch) -> major * 10000 + minor * 100 + patch }
            ?: 4
        versionName = appVersion ?: "0.4.0"

        ndk {
            abiFilters += (findProperty("abis") as String? ?: "arm64-v8a,x86_64").split(",")
        }

        manifestPlaceholders["nativeLibraryName"] = "atrix_mobile"
    }

    signingConfigs {
        create("atrix") {
            keystore?.let { storeFile = file(it) }
            storePassword = System.getenv("ATRIX_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("ATRIX_KEY_ALIAS")
            keyPassword = System.getenv("ATRIX_KEY_PASSWORD")
        }
    }

    buildTypes {
        debug {
            if (keystore != null) {
                signingConfig = signingConfigs.getByName("atrix")
            }
        }
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
            excludes += setOf("**/libgpui_mobile.so", "**/libiroh.so", "**/libiroh_relay.so")
        }
    }

    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }
}

dependencies {
    implementation("androidx.core:core:1.12.0")
    implementation("androidx.core:core-splashscreen:1.0.1")
    implementation("androidx.biometric:biometric:1.1.0")
    implementation("androidx.media:media:1.7.1")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
}
