//! The activity owns one opaque handle from open to close, on its UI thread.
use super::*;
use jni_sys::{JNIEnv, jclass, jint, jlong, jobject, jstring};
use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle};
use std::{ffi::CStr, ptr::NonNull};

pub struct Window(NonNull<ndk_sys::ANativeWindow>);
impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: Each successful fromSurface acquires one reference.
        unsafe {
            ndk_sys::ANativeWindow_release(self.0.as_ptr());
        }
    }
}

pub(super) fn log_error(error: anyhow::Error) {
    if let Ok(message) = std::ffi::CString::new(format!("{error:#}")) {
        unsafe {
            ndk_sys::__android_log_write(6, c"Kardyn".as_ptr(), message.as_ptr());
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_open(
    env: *mut JNIEnv,
    _: jclass,
    path: jstring,
) -> jlong {
    unsafe {
        let ptr = ((**env).GetStringUTFChars.unwrap())(env, path, std::ptr::null_mut());
        if ptr.is_null() {
            return 0;
        }
        let path_str = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        ((**env).ReleaseStringUTFChars.unwrap())(env, path, ptr);
        match Game::load(Path::new(&path_str)) {
            Ok(game) => Box::into_raw(Box::new(game)) as jlong,
            Err(error) => {
                log_error(error);
                0
            }
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_attach(
    env: *mut JNIEnv,
    _: jclass,
    handle: jlong,
    surface: jobject,
    w: jint,
    h: jint,
    scale: f32,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    gles: jint,
) -> jint {
    let game = unsafe { &mut *(handle as *mut Game) };
    let (Ok(width), Ok(height)) = (u32::try_from(w), u32::try_from(h)) else {
        game.suspend();
        return 0;
    };
    let view = Viewport {
        width,
        height,
        scale,
        insets: [l, t, r, b],
    };
    let candidates = android_backend_candidates(gles != 0, game.retained_backend());
    for &(code, api) in candidates {
        let Some(ptr) = NonNull::new(unsafe { ndk_sys::ANativeWindow_fromSurface(env, surface) })
        else {
            game.suspend();
            return 0;
        };
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(AndroidDisplayHandle::new().into()),
            raw_window_handle: AndroidNdkWindowHandle::new(ptr.cast()).into(),
        };
        match unsafe { game.attach(view, api, target, Window(ptr)) } {
            Ok(()) => return code,
            Err(error) => log_error(error),
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_detach(_: *mut JNIEnv, _: jclass, handle: jlong) {
    unsafe { &mut *(handle as *mut Game) }.suspend();
}
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_step(
    _: *mut JNIEnv,
    _: jclass,
    handle: jlong,
    time: jlong,
) -> jlong {
    unsafe { &mut *(handle as *mut Game) }
        .frame(time as u64)
        .unwrap_or_else(|error| {
            log_error(error);
            -2
        })
}
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_touch(
    _: *mut JNIEnv,
    _: jclass,
    handle: jlong,
    id: jint,
    phase: jint,
    x: f32,
    y: f32,
) {
    event(
        unsafe { &mut *(handle as *mut Game) },
        id as u64,
        phase,
        x,
        y,
    );
}
#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_close(_: *mut JNIEnv, _: jclass, handle: jlong) {
    if handle != 0 {
        drop(unsafe { Box::from_raw(handle as *mut Game) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_contacts(
    _: *mut JNIEnv,
    _: jclass,
    handle: jlong,
) -> jint {
    let (stick, button) = unsafe { &*(handle as *const Game) }.controls.active();
    i32::from(stick) | (i32::from(button) << 1)
}

#[unsafe(no_mangle)]
unsafe extern "system" fn Java_dev_kardyn_Game_mix(
    env: *mut JNIEnv,
    _: jclass,
    handle: jlong,
    buffer: jni_sys::jshortArray,
    frames: jint,
) {
    let mut samples = [0_i16; 8192];
    if !(1..=4096).contains(&frames)
        || buffer.is_null()
        || unsafe { ((**env).GetArrayLength.unwrap())(env, buffer) } < frames * 2
    {
        return;
    }
    let out = &mut samples[..frames as usize * 2];
    unsafe { &mut *(handle as *mut Game) }.mix(out);
    unsafe {
        ((**env).SetShortArrayRegion.unwrap())(env, buffer, 0, frames * 2, out.as_ptr());
    }
}
