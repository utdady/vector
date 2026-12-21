# Vector for iPhone, iPad and iPhone Duo

SwiftUI app. The screens ask the Rust core for a snapshot and send commands back. SQLite stays inside the app sandbox on that device. There is no sync.

Compact width (iPhone, and iPhone Duo closed) uses tabs: Today, Inbox, Dashboard, Goals, More. Regular width (iPad, and iPhone Duo open) uses a sidebar.

## Build

Needs Xcode 27.1 or later for iPhone Duo, the iOS simulator runtime, and these Rust targets:

```
rustup target add aarch64-apple-ios-sim aarch64-apple-ios
brew install xcodegen   # only to regenerate the Xcode project
cd apple
xcodegen
xcodebuild -project Vector.xcodeproj -scheme Vector -destination 'platform=iOS Simulator,name=iPhone 18 Pro' build
```

The Xcode build runs `build-rust.sh`, which compiles `vector-ffi` and copies `libvector_ffi.a` into `apple/build`.

iPhone Duo needs its own iOS 27.2 simulator runtime (build `24B91016s`), separate from the runtime other iPhones use:

```
xcodebuild -downloadPlatform iOS -buildVersion 24B91016s
xcrun simctl create "iPhone Duo" com.apple.CoreSimulator.SimDeviceType.iPhone-Duo com.apple.CoreSimulator.SimRuntime.iOS-27-2-iPhone19-4
```

Open and fold the Duo in Device Hub from Xcode 27.1 or later.
