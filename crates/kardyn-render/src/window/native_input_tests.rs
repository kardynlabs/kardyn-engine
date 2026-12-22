//! Opt-in X11 transport smoke test. Input is injected only into a dedicated Xvfb server.
use super::*;
use std::process::Command;
use winit::platform::x11::EventLoopBuilderExtX11;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[test]
#[ignore = "requires a dedicated Xvfb DISPLAY and xdotool"]
fn text_input_isolated_x11_keyboard_transport() {
    let display = std::env::var("KARDYN_ISOLATED_X11_DISPLAY")
        .expect("set KARDYN_ISOLATED_X11_DISPLAY to a dedicated Xvfb display");
    assert_eq!(std::env::var("DISPLAY").unwrap(), display);
    assert!(display.starts_with(':'));
    struct Probe {
        window: Option<Window>,
        native: NativeTextInput,
        scheduler: FixedStepScheduler,
        accepted: String,
        deadline: Instant,
        proxy: winit::event_loop::EventLoopProxy<()>,
        injection: Option<std::thread::JoinHandle<()>>,
        completed: bool,
    }
    impl ApplicationHandler<()> for Probe {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let window = event_loop
                .create_window(
                    Window::default_attributes().with_title("Kardyn isolated input probe"),
                )
                .unwrap();
            window.set_ime_allowed(true);
            let RawWindowHandle::Xlib(handle) = window.window_handle().unwrap().as_raw() else {
                panic!("isolated probe requires an Xlib window");
            };
            let id = handle.window.to_string();
            let proxy = self.proxy.clone();
            self.injection = Some(std::thread::spawn(move || {
                for args in [
                    vec!["windowfocus", "--sync", id.as_str()],
                    vec!["type", "--clearmodifiers", "--delay", "30", "aa"],
                    vec!["key", "ctrl+r"],
                ] {
                    assert!(
                        Command::new("xdotool")
                            .args(args)
                            .status()
                            .unwrap()
                            .success()
                    );
                }
                std::thread::sleep(Duration::from_millis(200));
                proxy.send_event(()).unwrap();
            }));
            self.window = Some(window);
        }
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
            match event {
                WindowEvent::ModifiersChanged(modifiers) => {
                    self.native.modifiers = modifiers.state()
                }
                WindowEvent::Ime(ime) => self.native.ime(&mut self.scheduler, ime),
                WindowEvent::KeyboardInput {
                    event,
                    is_synthetic: false,
                    ..
                } => {
                    self.native
                        .key_text(&mut self.scheduler, event.state, event.text.as_deref());
                }
                _ => {}
            }
            self.accepted
                .push_str(&std::mem::take(&mut self.scheduler.pending_text));
        }
        fn user_event(&mut self, event_loop: &ActiveEventLoop, _: ()) {
            self.completed = true;
            event_loop.exit();
        }
        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            if Instant::now() >= self.deadline {
                event_loop.exit();
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(self.deadline));
            }
        }
    }
    let event_loop = EventLoop::<()>::with_user_event()
        .with_x11()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut probe = Probe {
        window: None,
        native: NativeTextInput::default(),
        scheduler: FixedStepScheduler::new(1. / 60.),
        accepted: String::new(),
        deadline: Instant::now() + Duration::from_secs(5),
        proxy: event_loop.create_proxy(),
        injection: None,
        completed: false,
    };
    event_loop.run_app(&mut probe).unwrap();
    assert!(probe.completed, "isolated input injection timed out");
    probe.injection.take().unwrap().join().unwrap();
    assert_eq!(probe.accepted, "aa");
}
