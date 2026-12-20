//! The UIKit host serializes all calls and retains its layer until detach.
use super::*;
use std::ffi::{CStr, c_char, c_void};

#[unsafe(no_mangle)]
unsafe extern "C" fn kardyn_open(path: *const c_char) -> *mut Game {
    let Ok(path) = unsafe { CStr::from_ptr(path) }.to_str() else {
        return std::ptr::null_mut();
    };
    match Game::load(Path::new(path)) {
        Ok(game) => Box::into_raw(Box::new(game)),
        Err(error) => {
            eprintln!("{error:#}");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn kardyn_attach(
    game: &mut Game,
    layer: *mut c_void,
    width: u32,
    height: u32,
    scale: f32,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
) -> bool {
    let viewport = Viewport {
        width,
        height,
        scale,
        insets: [l, t, r, b],
    };
    let target = wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer);
    match unsafe { game.attach(viewport, wgpu::Backends::METAL, target) } {
        Ok(()) => true,
        Err(error) => {
            eprintln!("{error:#}");
            false
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn kardyn_touch(game: &mut Game, id: u64, phase: i32, x: f32, y: f32) {
    event(game, id, phase, x, y);
}
#[unsafe(no_mangle)]
extern "C" fn kardyn_detach(game: &mut Game) {
    game.suspend();
}
#[unsafe(no_mangle)]
extern "C" fn kardyn_step(game: &mut Game, time: u64) -> i64 {
    game.frame(time).unwrap_or_else(|error| {
        eprintln!("{error:#}");
        -2
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn kardyn_close(game: *mut Game) {
    drop(unsafe { Box::from_raw(game) });
}
