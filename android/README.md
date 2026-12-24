# Vector for Android

Kotlin and Jetpack Compose app. The screens ask the Rust core for a snapshot and send commands back. SQLite stays in the app's private storage on that device. There is no sync.

Phones use tabs: Today, Inbox, Dashboard, Goals, More. Widths of 600dp and up use a side rail.

## Build

Needs JDK 17, the Android SDK (platform 35, build-tools, and an NDK), `cargo-ndk`, and these Rust targets:

```
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk --locked
cd android
.\gradlew.bat assembleDebug
```

The Gradle build runs `build-rust.ps1` on Windows, or `build-rust.sh` elsewhere. That script compiles `vector-jni` for arm64 phones and x86_64 emulators and copies `libvector_jni.so` into the APK.

The debug APK is `android/app/build/outputs/apk/debug/app-debug.apk`.
