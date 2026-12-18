plugins {
    id("com.android.application") version "8.9.2"
    id("org.jetbrains.kotlin.android") version "2.0.21"
    id("org.jetbrains.kotlin.plugin.compose") version "2.0.21"
}

val engineLibraries = rootProject.file("../target/android-jni")
val engineAbis = listOf("armeabi-v7a", "arm64-v8a").filter { abi ->
    engineLibraries.resolve("$abi/libstream4fun_android.so").isFile
}

android {
    namespace = "app.stream4fun.tv"
    compileSdk = 35

    defaultConfig {
        applicationId = "app.stream4fun.tv"
        minSdk = 23
        targetSdk = 35
        versionCode = 6
        versionName = "0.4.2"
        ndk.abiFilters.addAll(engineAbis)
        resValue("string", "default_server_address", providers.gradleProperty("stream4funServerAddress").orElse("").get())
    }

    buildFeatures {
        compose = true
    }

    sourceSets.getByName("main").jniLibs.srcDir(engineLibraries)

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

tasks.matching { it.name == "preBuild" }.configureEach {
    doFirst {
        check(engineAbis.isNotEmpty()) {
            "Compile o motor do Stream4Fun com android-tv/build-engine.ps1 antes de gerar o APK."
        }
    }
}

kotlin {
    jvmToolchain(17)
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.05.01"))
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.tv:tv-material:1.0.1")
    implementation("androidx.media3:media3-exoplayer:1.7.1")
    implementation("androidx.media3:media3-exoplayer-hls:1.7.1")
    implementation("androidx.media3:media3-datasource-okhttp:1.7.1")
    implementation("androidx.media3:media3-ui:1.7.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    testImplementation("junit:junit:4.13.2")
}
