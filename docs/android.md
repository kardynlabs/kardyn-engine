# Run a Kardyn game on Android

Start with [the platformer](../examples/platformer-2d/scene.toml). Move with the lower-left stick and tap A with a second finger to jump. Tap the pause icon at the top right to stop the simulation, then tap Resume to continue. The host keeps your position when you rotate or switch apps while Android keeps the process alive.

## Export and build

From a source checkout, run `cargo build --locked -p kardyn-cli` and use `target/debug/kardyn` for the export command. The export copies a matching Rust workspace and lockfile, the scene and its dependencies into a new or empty directory. The first Gradle build downloads dependencies.

Build on Linux x86-64 or macOS with stable Rust, CMake, libclang, JDK 21, Android SDK platform 37, build tools 37 and NDK 29.0.14206865. Set `ANDROID_HOME` to the SDK directory. If bindgen cannot find the host library, point `LIBCLANG_PATH` to its directory. The generated wrapper pins Gradle 9.8.1. The default target is Android 8 or newer on ARM64.

```sh
rustup target add aarch64-linux-android
kardyn export --android examples/platformer-2d/scene.toml --out out/platformer-android
cd out/platformer-android
./gradlew :app:assembleDebug :app:bundleDebug
```

The debug APK is in `app/build/outputs/apk/debug/app-debug.apk`. The debug app bundle is in `app/build/outputs/bundle/debug/app-debug.aab`. Gradle builds a release-optimized Rust library for each. Override `ANDROID_NDK_HOME` to select another installed NDK. Set a unique application ID for your game with `-PkardynApplicationId=com.example.platformer`. Keep private signing keys outside the export.

The host logs the graphics backend, surface dimensions, physical insets and density under `Kardyn`. On a 2D scene it prefers Vulkan and tries GLES if Vulkan initialization fails. Pass the Boolean launch extra `gles` to exercise GLES directly.

## Script errors and recovery

If a script throws, fails an assertion or exceeds its execution time limit, the Android host stops the session, releases the audio and graphics resources and shows a system dialog. **Restart** creates a fresh simulation from the entry scene. **Exit** closes the activity. Unsaved in-memory state is lost. A broken startup script can fail again on restart. The host never retries automatically.

Use the `Kardyn` tag in Logcat to find the original error. For a normal gameplay event such as losing a life, the game should handle the event itself. The recovery dialog is a fallback for unexpected failures. Headless tests and export validation still report script errors as failures.

## Managed emulator tests

Install the Android 36 Google APIs x86-64 system image and enable hardware virtualization. The Gradle tests run the default and GLES paths on a managed Pixel 6. They verify stereo playback progress, pause and resume, then hold both controls, release one contact, cancel the other and rotate the phone with two new contacts held. They also check that the game stops while paused and continues from the same tick on resume. Five more checks inject invalid TypeScript, startup and update exceptions, a failed assertion and a hook timeout. They verify that the dialog survives a lifecycle change and restarting restores input and audio. These checks assume a 2D scene like the platformer with no menu at startup.

```sh
rustup target add x86_64-linux-android
./gradlew -PkardynAbi=x86_64 -Pandroid.testoptions.manageddevices.emulator.gpu=swiftshader_indirect :app:kardynPixelDebugAndroidTest
```

For an Android 37 Pixel 7, install its x86-64 Google APIs image and replace the Gradle test task with `:app:kardynPhone37DebugAndroidTest`. The `:app:kardynTablet36DebugAndroidTest` task uses the Android 36 Pixel Tablet profile. It resizes the game surface from landscape to portrait inside the app window. It does not force the tablet display to rotate. Inspect both the Vulkan and GLES log entries in the Gradle report before comparing timing.

## Test on hardware

With a single authorized ARM64 Android device connected, run the following in the exported project. Use a disposable application ID. The instrumentation runner installs and removes the test packages.

```sh
./gradlew -PkardynApplicationId=com.example.platformertest :app:connectedDebugAndroidTest
```

Confirm the report shows seven tests executed. A blocked USB install can leave zero results even when Gradle exits successfully. Check the test report under `app/build/reports/androidTests/`. For a hands-on check, build the debug APK separately, play through all three coins and listen for jumps and pickups. Hold two fingers down while rotating. Verify that both inputs release and that audio stops in the background. Emulator frame timings do not predict phone performance.

## Scope

The sample exercises 2D sprites, a camera, text, menus and audio. The stick drives `horizontal` and `vertical`, and A supplies `Space`. A scripted menu takes over the touch surface until it closes. Games that need additional actions or camera gestures need their own bindings. The GLES fallback targets 2D. The 3D path requires a Vulkan adapter with standard WebGPU limits. See [Android runtime](architecture.md#android-runtime) for details.
