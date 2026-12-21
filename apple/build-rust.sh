#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

if [[ "${PLATFORM_NAME:-iphonesimulator}" == "iphonesimulator" ]]; then
  TARGET="aarch64-apple-ios-sim"
  SDK="iphonesimulator"
else
  TARGET="aarch64-apple-ios"
  SDK="iphoneos"
fi

export SDKROOT="${SDKROOT:-$(xcrun --sdk "$SDK" --show-sdk-path)}"
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-18.0}"

cargo build --release -p vector-ffi --target "$TARGET"

mkdir -p "$ROOT/build"
cp "$ROOT/target/$TARGET/release/libvector_ffi.a" "$ROOT/build/libvector_ffi.a"
