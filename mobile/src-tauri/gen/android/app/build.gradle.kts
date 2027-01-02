import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

/** `ORG_GRADLE_PROJECT_dureDemo=true` builds the demo app beside the real one: its own id and label. */
val dureDemo = project.findProperty("dureDemo")?.toString() == "true"

/** What Tauri's `identifier` says, and the ID of the previews on GitHub since 0.1.4. */
val previewId = "dev.hebbian.ide.mobile"

/** `ORG_GRADLE_PROJECT_durePreview=true` builds the preview for GitHub: it installs over the earlier one, beside Google Play's app. */
val durePreview = project.findProperty("durePreview")?.toString() == "true"

android {
    compileSdk = 36
    namespace = "dev.hebbian.ide.mobile"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        manifestPlaceholders["appLabel"] = if (dureDemo) "Dure Demo" else "@string/app_name"
        // The app's permanent ID on Google Play. The namespace above, the Kotlin
        // package and Tauri's `identifier` stay as they are: Tauri names the
        // JNI functions after `identifier`, and they must match the namespace.
        applicationId = when {
            dureDemo -> "dev.hebbian.dure.demo"
            durePreview -> previewId
            else -> "dev.hebbian.dure"
        }
        minSdk = 24
        targetSdk = 36
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            isMinifyEnabled = true
            proguardFiles(
                *fileTree(".") { include("**/*.pro") }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
        }
    }
    kotlinOptions {
        jvmTarget = "1.8"
    }
    buildFeatures {
        buildConfig = true
    }
}

androidComponents {
    // `tauri android dev` installs the debug app and opens it by Tauri's `identifier`.
    onVariants(selector().withBuildType("debug")) { variant ->
        if (!dureDemo) variant.applicationId.set(previewId)
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    // The pairing scanner (QrScannerPlugin.kt): the camera through CameraX, and
    // the QR code read on the device by ZXing, with no Google service (#2869).
    val camerax = "1.5.1"
    implementation("androidx.camera:camera-core:$camerax")
    implementation("androidx.camera:camera-camera2:$camerax")
    implementation("androidx.camera:camera-lifecycle:$camerax")
    implementation("androidx.camera:camera-view:$camerax")
    implementation("com.google.zxing:core:3.6.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = "tauri.build.gradle.kts")