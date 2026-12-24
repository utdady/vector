#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  ANDROID_NDK_HOME="$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 -type d | sort | tail -n 1)"
  export ANDROID_NDK_HOME
fi
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  echo "Android NDK is not installed under $ANDROID_HOME/ndk" >&2
  exit 1
fi

cd "$ROOT"
cargo ndk -t arm64-v8a -t x86_64 -o "$ROOT/app/src/main/jniLibs" build --release --locked
