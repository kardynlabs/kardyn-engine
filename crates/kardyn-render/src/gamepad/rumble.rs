//! A single-slot mailbox keeps device I/O off the simulation thread.
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Pulse {
    magnitude: u16,
    millis: u16,
}

impl Pulse {
    fn new(strength: f32, seconds: f32) -> Option<Self> {
        if !strength.is_finite() || !seconds.is_finite() || strength < 0. || seconds < 0. {
            return None;
        }
        Some(Self {
            magnitude: (strength.min(1.) * u16::MAX as f32).round() as u16,
            millis: (seconds.min(5.) * 1000.).ceil() as u16,
        })
    }
}

trait Output {
    fn start(&mut self, pulse: Pulse) -> bool;
    fn stop(&mut self);
}

#[derive(Debug)]
pub(super) struct Worker {
    latest: Arc<AtomicU32>,
    wake: Option<SyncSender<()>>,
    #[cfg(target_os = "windows")]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    pub fn connect(index: usize) -> Option<Self> {
        let (wake, rx) = mpsc::sync_channel(1);
        let latest = Arc::new(AtomicU32::new(0));
        let mailbox = latest.clone();
        let thread = std::thread::Builder::new()
            .name("gamepad-rumble".into())
            .spawn(move || {
                if let Some(device) = Device::open(index) {
                    serve(device, mailbox, rx);
                }
            })
            .ok()?;
        #[cfg(not(target_os = "windows"))]
        let _ = thread;
        Some(Self {
            latest,
            wake: Some(wake),
            #[cfg(target_os = "windows")]
            thread: Some(thread),
        })
    }

    pub fn send(&self, strength: f32, seconds: f32) {
        if let Some(pulse) = Pulse::new(strength, seconds) {
            // Bit 31 marks a pending request, including explicit cancellation.
            self.latest.store(
                1 << 31 | (u32::from(pulse.millis) << 16) | u32::from(pulse.magnitude),
                Ordering::Release,
            );
            if let Some(wake) = &self.wake {
                let _ = wake.try_send(());
            }
        }
    }
}

// XInput effects have no kernel-managed duration. Wait for the worker's final
// stop before its controller slot can be reused by a newly connected worker.
#[cfg(target_os = "windows")]
impl Drop for Worker {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut output: impl Output, latest: Arc<AtomicU32>, rx: Receiver<()>) {
    let mut deadline: Option<Instant> = None;
    loop {
        if let Some(end) = deadline {
            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    output.stop();
                    deadline = None;
                    continue;
                }
                Ok(()) => {}
            }
        } else if rx.recv().is_err() {
            break;
        }
        let bits = latest.swap(0, Ordering::AcqRel);
        if bits == 0 {
            continue;
        }
        if deadline.take().is_some() {
            output.stop();
        }
        let pulse = Pulse {
            magnitude: bits as u16,
            millis: ((bits >> 16) & 0x7fff) as u16,
        };
        if pulse.magnitude > 0 && pulse.millis > 0 && output.start(pulse) {
            deadline = Some(Instant::now() + Duration::from_millis(pulse.millis.into()));
        }
    }
    if deadline.is_some() {
        output.stop();
    }
}

#[cfg(target_os = "linux")]
struct Device {
    file: std::fs::File,
    effect_id: i16,
}

#[cfg(target_os = "linux")]
impl Device {
    fn open(index: usize) -> Option<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        // Only try event nodes belonging to the same physical input device as jsN.
        let siblings = std::fs::read_dir(format!("/sys/class/input/js{index}/device")).ok()?;
        for entry in siblings.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !name
                .strip_prefix("event")
                .is_some_and(|id| id.parse::<u32>().is_ok())
            {
                continue;
            }
            if let Ok(file) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(std::path::Path::new("/dev/input").join(name))
            {
                return Some(Self {
                    file,
                    effect_id: -1,
                });
            }
        }
        None
    }

    fn play(&self, value: i32) -> bool {
        use std::os::fd::AsRawFd;
        // SAFETY: input_event is an integer C record. The kernel reads one
        // initialized event synchronously and does not retain its address.
        unsafe {
            let mut event: libc::input_event = std::mem::zeroed();
            event.type_ = 0x15; // EV_FF
            event.code = self.effect_id as u16;
            event.value = value;
            let size = std::mem::size_of_val(&event);
            libc::write(
                self.file.as_raw_fd(),
                std::ptr::from_ref(&event).cast(),
                size,
            ) == size as isize
        }
    }
}

#[cfg(target_os = "linux")]
impl Output for Device {
    fn start(&mut self, pulse: Pulse) -> bool {
        use std::os::fd::AsRawFd;
        // SAFETY: ff_effect is a C record with a zero-valid union. libc exposes
        // the union as aligned storage. EVIOCSFF fills in the allocated ID.
        unsafe {
            let mut effect: libc::ff_effect = std::mem::zeroed();
            effect.type_ = 0x50; // FF_RUMBLE
            effect.id = -1;
            effect.replay.length = pulse.millis;
            effect
                .u
                .as_mut_ptr()
                .cast::<libc::ff_rumble_effect>()
                .write(libc::ff_rumble_effect {
                    strong_magnitude: pulse.magnitude,
                    weak_magnitude: pulse.magnitude,
                });
            if libc::ioctl(
                self.file.as_raw_fd(),
                linux_raw_sys::ioctl::EVIOCSFF as _,
                &mut effect,
            ) < 0
            {
                return false;
            }
            self.effect_id = effect.id;
        }
        if self.play(1) {
            return true;
        }
        self.stop();
        false
    }

    fn stop(&mut self) {
        use std::os::fd::AsRawFd;
        if self.effect_id >= 0 {
            self.play(0);
            // SAFETY: EVIOCRMFF takes a scalar effect ID previously returned by this fd.
            unsafe {
                libc::ioctl(
                    self.file.as_raw_fd(),
                    linux_raw_sys::ioctl::EVIOCRMFF as _,
                    i32::from(self.effect_id),
                );
            }
            self.effect_id = -1;
        }
    }
}

#[cfg(target_os = "windows")]
struct Device {
    index: u32,
}

#[cfg(target_os = "windows")]
impl Device {
    fn open(index: usize) -> Option<Self> {
        (index < 4).then_some(Self {
            index: index as u32,
        })
    }
}

#[cfg(target_os = "windows")]
impl Output for Device {
    fn start(&mut self, pulse: Pulse) -> bool {
        super::xinput::set_rumble(self.index, pulse.magnitude)
    }

    fn stop(&mut self) {
        super::xinput::set_rumble(self.index, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(mpsc::Sender<Option<Pulse>>);
    impl Output for Fake {
        fn start(&mut self, pulse: Pulse) -> bool {
            self.0.send(Some(pulse)).is_ok()
        }
        fn stop(&mut self) {
            self.0.send(None).unwrap();
        }
    }

    #[test]
    fn validates_replaces_expires_and_cleans_up_on_disconnect() {
        assert!(Pulse::new(f32::NAN, 1.).is_none());
        assert!(Pulse::new(1., -1.).is_none());
        assert!(Pulse::new(1., f32::INFINITY).is_none());
        assert_eq!(
            Pulse::new(2., 7.),
            Some(Pulse {
                magnitude: u16::MAX,
                millis: 5000
            })
        );
        let (tx, events) = mpsc::channel();
        let (wake, rx) = mpsc::sync_channel(1);
        let latest = Arc::new(AtomicU32::new(0));
        let worker = Worker {
            wake: Some(wake),
            latest: latest.clone(),
            #[cfg(target_os = "windows")]
            thread: None,
        };
        worker.send(0.3, 0.2);
        worker.send(1., 5.);
        let join = std::thread::spawn(move || serve(Fake(tx), latest, rx));
        let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next(), Pulse::new(1., 5.));
        worker.send(0.5, 0.01);
        assert_eq!(next(), None);
        assert_eq!(next(), Pulse::new(0.5, 0.01));
        assert_eq!(next(), None);
        worker.send(0.8, 5.);
        assert_eq!(next(), Pulse::new(0.8, 5.));
        worker.send(0., 0.);
        assert_eq!(next(), None);
        worker.send(1., 5.);
        assert_eq!(next(), Pulse::new(1., 5.));
        drop(worker);
        join.join().unwrap();
        assert_eq!(next(), None);
    }
}
