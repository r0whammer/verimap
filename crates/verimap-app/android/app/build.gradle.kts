plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.r0whammer.verimap"
    compileSdk = 37
    buildToolsVersion = "37.0.0"

    defaultConfig {
        applicationId = "io.github.r0whammer.verimap"
        minSdk = 30
        // From 35 on, the app must keep clear of the system bars itself.
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += "arm64-v8a" }
    }
}

dependencies {
    // Must match the version that the android-activity crate supports.
    implementation("androidx.games:games-activity:4.4.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
}
