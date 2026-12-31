# Vector for Android

Kotlin and Jetpack Compose app. The screens ask the Rust core for a snapshot and send commands back. SQLite stays in the app's private storage on that device. There is no sync.

Phones use tabs: Today, Inbox, Dashboard, Goals, More. Widths of 600dp and up use a side rail.

## Build

Needs JDK 17, the Android SDK (platform 35, build-tools, and an NDK), `cargo-ndk`, and these Rust targets:

```
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
cd android
.\gradlew.bat assembleDebug
```

The Gradle build runs `build-rust.ps1` on Windows, or `build-rust.sh` elsewhere. That script compiles `vector-jni` for arm64 phones and x86_64 emulators and copies `libvector_jni.so` into the APK.

The debug APK is `android/app/build/outputs/apk/debug/app-debug.apk`.

A signed release APK is published on GitHub as
[vector-android.apk](https://github.com/utdady/vector/releases/latest/download/vector-android.apk).
`assembleRelease` signs only when `VECTOR_ANDROID_KEYSTORE`, `VECTOR_ANDROID_KEYSTORE_PASSWORD`, and `VECTOR_ANDROID_KEY_PASSWORD` are set. Keep the keystore outside the repo.
