plugins {
    id("com.android.application")
}

android {
    namespace = "dev.atrix.app"
    compileSdk = 34

    defaultConfig {
        applicationId = "dev.atrix.app"
        minSdk = 26
        targetSdk = 34
        versionCode = 2
        versionName = "0.2.0"

        ndk {
            abiFilters += (findProperty("abis") as String? ?: "arm64-v8a,x86_64").split(",")
        }

        manifestPlaceholders["nativeLibraryName"] = "atrix_mobile"
    }

    buildTypes {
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
