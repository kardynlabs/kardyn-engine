# Native mobile games

Use the same scene for both exports. The sample below runs the platformer with the same atlas, coin prefab, TypeScript modules and Box2D simulation on both platforms. Use a new or empty output directory. The CLI bundles a matching Rust workspace and lockfile, so a release installation can generate the projects without a repository checkout. The first build needs network access for dependencies.

The lower-left stick supplies `horizontal` and `vertical`. The A button supplies `Space`. Hold the stick to run and tap A with another finger to jump. Both controls scale with display density and move inside the safe area. Gameplay receives the same fixed-tick input as desktop and replay. See the [runtime boundary](architecture.md#mobile-runtime).

## Android

Build on Linux x86-64 or macOS with stable Rust, CMake, libclang, JDK 21, Android SDK platform 37, build tools 37 and NDK 29.0.14206865. Set `ANDROID_HOME` to the SDK directory. If bindgen cannot find the host library, point `LIBCLANG_PATH` to its directory. The generated wrapper pins Gradle 9.8.1. The default target is Android 8 or newer on ARM64.

```sh
rustup target add aarch64-linux-android
kardyn export --android examples/platformer-2d/scene.toml --out out/platformer-android
cd out/platformer-android
./gradlew :app:assembleDebug :app:bundleDebug
```

The debug APK is in `app/build/outputs/apk/debug/app-debug.apk`. The debug app bundle is in `app/build/outputs/bundle/debug/app-debug.aab`. Gradle builds a release-optimized Rust library for each. Override `ANDROID_NDK_HOME` to select another installed NDK. Use a unique application ID for your own game. Keep private signing keys outside the export.

The host logs the graphics backend, surface dimensions, physical insets and density under `Kardyn`. On a 2D scene it prefers Vulkan and tries GLES if Vulkan initialization fails. Pass the Boolean launch extra `gles` to exercise GLES directly.

### Managed emulator tests

Install the Android 36 Google APIs x86-64 system image and enable hardware virtualization. The Gradle tests run the default and GLES paths on a managed Pixel 6. They inject two simultaneous contacts, cancel them, rotate the view, pause the activity and check that the same simulation resumes. Use a 2D scene for this test.

```sh
rustup target add x86_64-linux-android
./gradlew -PkardynAbi=x86_64 -Pandroid.testoptions.manageddevices.emulator.gpu=swiftshader_indirect :app:kardynPixelDebugAndroidTest
```

## iOS

Use Apple silicon, Xcode with iOS and simulator SDKs, stable Rust, Python 3 and CMake. The host targets iOS 16 and later. On macOS the export builds the XCFramework. On another system, move the exported directory to a Mac and run `bash build-ios.sh` there after installing the targets.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
kardyn export --ios examples/platformer-2d/scene.toml --out out/platformer-ios
cd out/platformer-ios
xcodebuild -project Kardyn.xcodeproj -scheme Kardyn -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath build/xcode CODE_SIGNING_ALLOWED=NO build
```

From a source checkout, run the simulator check on a Metal-capable Mac from the repository root after the build.

```sh
python3 scripts/check-ios-simulator.py \
  out/platformer-ios/build/xcode/Build/Products/Debug-iphonesimulator/Kardyn.app \
  out/ios-evidence
```

The check creates a disposable iPhone simulator, launches the game and waits for ticks to advance across two five-second frame samples on one Metal surface. It saves the console log and a screenshot, then removes that simulator. A CI warning about missing Metal leaves this check pending.

The build produces `KardynMobile.xcframework` with ARM64 device and simulator libraries. The pinned Jolt wrapper supports Apple's C++ runtime but omits iOS from its target registry. The build registers both targets in a project-local copy and regenerates bindings for each SDK. The original Cargo cache and exported lockfile stay untouched.

Open `Kardyn.xcodeproj` in Xcode. Choose a simulator, or select your own team and a unique bundle identifier for a paired iPhone or iPad. Run the game from Xcode. Keep signing local. Run `bash build-ios.sh` again after changing the engine.

## Device verification

1. Launch the same platformer on each physical device. Record the device, OS, graphics backend, build revision and initial size, scale and safe area.
2. Hold right and jump with a second finger. Release one control at a time. Check that both respond independently. Rotate while holding the controls and confirm that movement stops until a new touch.
3. Background while jumping. Resume after several seconds. Confirm that the game returns at the previous position with no accumulated jump or movement. Check surface recreation in both orientations.
4. Run continuously for at least one minute. Record the five-second windows of presented frames per second, longest frame gap and tick progress in the Android or Xcode console. Retain screen captures separately from build outputs.

## Limits

The 2D path uses a single color pass with sprite alpha blending. 3D requires standard WebGPU capabilities. The current hosts drain simulation sound events without playing audio. A backgrounded game retains state in memory while its process lives. OS process termination starts a new session. Projects contain the scene files and scripts in readable form. Exclude credentials and private data from game assets.
