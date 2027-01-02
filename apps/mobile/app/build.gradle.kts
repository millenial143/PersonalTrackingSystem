plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.kotlin.kapt")
}

android {
    namespace = "dev.pts.mobile"
    compileSdk = 36
    buildToolsVersion = "35.0.0"
    ndkVersion = "28.2.13676358"
    defaultConfig {
        // Stable installation identity preserves Room, recordings and Android Keystore on upgrade.
        applicationId = "dev.ltt.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = 3
        versionName = "0.9.0"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        externalNativeBuild { cmake { arguments += "-DLAME_SOURCE_DIR=${providers.environmentVariable("PTS_LAME_SOURCE_DIR").orElse(providers.environmentVariable("LTT_LAME_SOURCE_DIR")).getOrElse("")}" } }
    }
    signingConfigs.getByName("debug") { storeFile = rootProject.file("debug.keystore") }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures { compose = true; buildConfig = true }
    externalNativeBuild { cmake { path = file("src/main/cpp/CMakeLists.txt"); version = "3.22.1" } }
    sourceSets {
        val testsDir = rootProject.file(providers.gradleProperty("ptsAndroidTestsDir").getOrElse("../../tests/android"))
        getByName("test").java.setSrcDirs(listOf(testsDir.resolve("test/java")))
        getByName("androidTest").java.setSrcDirs(listOf(testsDir.resolve("androidTest/java")))
    }
}
kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.04.01"))
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.room:room-runtime:2.8.3")
    implementation("androidx.room:room-ktx:2.8.3")
    kapt("androidx.room:room-compiler:2.8.3")
    implementation("androidx.work:work-runtime-ktx:2.10.1")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation(platform("androidx.compose:compose-bom:2025.04.01"))
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
