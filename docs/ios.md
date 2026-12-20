# Run a Kardyn game on iOS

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

The simulator advertises indirect command buffers but aborts when Metal tries to allocate one. The export uses a local copy of `wgpu-hal` 31.0.1 to skip that probe on the simulator and use ordinary draws. Physical devices retain the normal Metal capability check.

Open `Kardyn.xcodeproj` in Xcode. Choose a simulator, or select your own team and a unique bundle identifier for a paired iPhone or iPad. Run the game from Xcode. Keep signing local. Run `bash build-ios.sh` again after changing the engine.

## Recover from a game error

If startup or a frame fails, the Swift host stops the display link and releases the game. Tap the restart button to load the entry scene again. Unsaved progress is lost. If the script still fails, the button returns. Switching apps does not restart a failed session.

## Device verification

1. Launch the same platformer on an iPhone or iPad. Record the device, OS, graphics backend, build revision and initial size, scale and safe area.
2. Hold right and jump with a second finger. Release one control at a time. Check that both respond independently. Rotate while holding the controls and confirm that movement stops until a new touch.
3. Background while jumping. Resume after several seconds. Confirm that the game returns at the previous position with no accumulated jump or movement. Check surface recreation in both orientations.
4. Run continuously for at least one minute. Record the five-second windows of presented frames per second, longest frame gap and tick progress in the Xcode console. Retain screen captures separately from build outputs.

## Limits

The 2D path uses a single color pass with sprite alpha blending. 3D requires standard WebGPU capabilities. The Swift host has no audio output yet. The [Android host](android.md) supports stereo playback. A backgrounded game retains state in memory while its process lives. OS process termination starts a new session. Projects contain the scene files and scripts in readable form. Exclude credentials and private data from game assets.
