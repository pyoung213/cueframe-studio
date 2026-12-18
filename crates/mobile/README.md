# Touch editor prototype

These are native host sources, without signing identities or generated IDE projects.
Open a copy of a small desktop project.json with a scene and a clip over one second.
Choose that scene, trim 0.1 seconds from the start and check the draft summary.
Discard, repeat and export to a new document. Put the exported file under the name
project.json in a **duplicate** of the original project directory so media resolves.
Reopen on desktop and compare the clip start, source offset and linked tracks.
Try a newer schema and verify that the current draft survives. No media or audio
engine runs on mobile. Export before leaving the app as drafts live in memory.

## iOS 17 or newer

From the repository root, with the arm64 iOS Rust target installed, run:

```sh
cargo build -p cueframe-mobile --target aarch64-apple-ios
xcrun --sdk iphoneos swiftc -parse-as-library -target arm64-apple-ios17.0 \
  -import-objc-header crates/mobile/cueframe.h crates/mobile/ios/Cueframe.swift \
  target/aarch64-apple-ios/debug/libcueframe_mobile.a -o /tmp/cue-ios
```

This checks linking only. For installation, use an iOS app target with Cueframe.swift
as the entry point, cueframe.h as the bridging header and the archive above linked.
Use a device provisioning profile and run the round-trip check.

## Android arm64, API 33 or newer

Use a Java Android application with namespace studio.cueframe, minimum SDK 33,
and the supplied android/app/src/main tree. Set NDK_BIN to the NDK LLVM toolchain
bin directory for the build host. With the aarch64-linux-android Rust target installed,
build the shared library from the repository root before packaging the app.

```sh
export CC_aarch64_linux_android="$NDK_BIN/aarch64-linux-android33-clang"
cargo build -p cueframe-mobile --target aarch64-linux-android
dest=crates/mobile/android/app/src/main/jniLibs/arm64-v8a
mkdir -p "$dest"
"$NDK_BIN/aarch64-linux-android33-clang++" -std=c++17 -shared -fPIC \
  crates/mobile/android/bridge.cpp target/aarch64-linux-android/debug/libcueframe_mobile.a \
  -ldl -llog -lm -o "$dest/libcueframe.so"
```

The host JVM bridge test does not validate the Android activity or document provider.
Run the same round-trip check on an Android device before enabling distribution.
