plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val repoRoot = rootProject.projectDir.parentFile

val copyAppAssets by tasks.registering(Copy::class) {
    from(repoRoot.resolve("assets/icon_256.png")) {
        rename { "ic_launcher.png" }
        into("drawable")
    }
    from(repoRoot.resolve("assets/fonts/SpaceGrotesk-wght.ttf")) {
        rename { "space_grotesk.ttf" }
        into("font")
    }
    from(repoRoot.resolve("assets/fonts/Inter-Regular.ttf")) {
        rename { "inter_regular.ttf" }
        into("font")
    }
    from(repoRoot.resolve("assets/fonts/Inter-Medium.ttf")) {
        rename { "inter_medium.ttf" }
        into("font")
    }
    into(layout.projectDirectory.dir("src/main/res"))
}

val copyLicenses by tasks.registering(Copy::class) {
    from(repoRoot.resolve("assets/fonts")) {
        include("OFL-*.txt")
    }
    into(layout.projectDirectory.dir("src/main/assets/licenses"))
}

val buildRust by tasks.registering(Exec::class) {
    workingDir = rootProject.projectDir
    val script = if (System.getProperty("os.name").startsWith("Windows")) {
        listOf("powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "build-rust.ps1")
    } else {
        listOf("bash", "build-rust.sh")
    }
    commandLine(script)
    inputs.dir(repoRoot.resolve("src"))
    inputs.dir(repoRoot.resolve("apple/vector-core"))
    inputs.dir(repoRoot.resolve("apple/vector-ffi"))
    inputs.dir(rootProject.projectDir.resolve("vector-jni"))
    inputs.file(rootProject.projectDir.resolve("Cargo.lock"))
    outputs.dir(layout.projectDirectory.dir("src/main/jniLibs"))
}

tasks.named("preBuild") {
    dependsOn(copyAppAssets, copyLicenses, buildRust)
}

android {
    namespace = "app.vector"
    compileSdk = 35

    defaultConfig {
        applicationId = "app.vector.android"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.22"
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    val releaseStore = System.getenv("VECTOR_ANDROID_KEYSTORE")
    val releaseStorePassword = System.getenv("VECTOR_ANDROID_KEYSTORE_PASSWORD")
    val releaseKeyAlias = System.getenv("VECTOR_ANDROID_KEY_ALIAS") ?: "vector"
    val releaseKeyPassword = System.getenv("VECTOR_ANDROID_KEY_PASSWORD") ?: releaseStorePassword

    signingConfigs {
        if (!releaseStore.isNullOrBlank() && !releaseStorePassword.isNullOrBlank() && !releaseKeyPassword.isNullOrBlank()) {
            create("release") {
                storeFile = file(releaseStore)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfigs.findByName("release")?.let { signingConfig = it }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    debugImplementation("androidx.compose.ui:ui-tooling")
}
