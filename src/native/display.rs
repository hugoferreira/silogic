use super::{MAX_REFRESH_HZ, UserEvent};
use eframe::egui;
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::{Duration, Instant},
};
use winit::{
    event_loop::EventLoopProxy, monitor::MonitorHandle, platform::macos::MonitorHandleExtMacOS,
};

const IDLE_DELAY: Duration = Duration::from_millis(75);
const CLOCK_TIMEOUT: Duration = Duration::from_millis(150);
type Link = *mut c_void;
type OutputCallback =
    unsafe extern "C" fn(Link, *const c_void, *const c_void, u64, *mut u64, *mut c_void) -> i32;

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVDisplayLinkCreateWithCGDisplay(display: u32, link: *mut Link) -> i32;
    fn CVDisplayLinkSetOutputCallback(
        link: Link,
        callback: OutputCallback,
        data: *mut c_void,
    ) -> i32;
    fn CVDisplayLinkStart(link: Link) -> i32;
    fn CVDisplayLinkStop(link: Link) -> i32;
    fn CVDisplayLinkRelease(link: Link);
}

pub(super) struct DisplayClock {
    link: NonNull<c_void>,
    callback: Box<Callback>,
    pub(super) display_id: u32,
    running: bool,
    deadline: Instant,
}

struct Callback {
    proxy: EventLoopProxy<UserEvent>,
    viewport: egui::ViewportId,
    requested: AtomicBool,
    tick: AtomicU32,
    divisor: u32,
}

impl DisplayClock {
    pub(super) fn new(monitor: &MonitorHandle, proxy: EventLoopProxy<UserEvent>) -> Option<Self> {
        let divisor = u64::from(monitor.refresh_rate_millihertz()?)
            .div_ceil(MAX_REFRESH_HZ * 1000)
            .max(1) as u32;
        let display_id = monitor.native_id();
        let mut raw = ptr::null_mut();
        // SAFETY: The output points to a local, writable CoreVideo reference slot.
        if unsafe { CVDisplayLinkCreateWithCGDisplay(display_id, &mut raw) } != 0 {
            return None;
        }
        let mut clock = Self {
            link: NonNull::new(raw)?,
            callback: Box::new(Callback {
                proxy,
                viewport: egui::ViewportId::from_hash_of(("silogic.display-refresh", display_id)),
                requested: AtomicBool::new(false),
                tick: AtomicU32::new(0),
                divisor,
            }),
            display_id,
            running: false,
            deadline: Instant::now(),
        };
        // SAFETY: The boxed callback data stays valid until the link is stopped and released.
        let result = unsafe {
            CVDisplayLinkSetOutputCallback(
                clock.link.as_ptr(),
                refresh,
                ptr::from_mut(clock.callback.as_mut()).cast(),
            )
        };
        (result == 0).then_some(clock)
    }

    pub(super) fn viewport(&self) -> egui::ViewportId {
        self.callback.viewport
    }

    pub(super) fn request(&mut self) -> bool {
        self.callback.requested.store(true, Ordering::Release);
        if !self.running {
            self.callback.tick.store(0, Ordering::Relaxed);
            // SAFETY: The link and callback are live. Start and stop run on the UI thread.
            self.running = unsafe { CVDisplayLinkStart(self.link.as_ptr()) } == 0;
        }
        self.deadline = Instant::now() + CLOCK_TIMEOUT;
        self.running
    }

    pub(super) fn frame_arrived(&mut self) {
        self.deadline = Instant::now() + IDLE_DELAY;
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.running.then_some(self.deadline)
    }

    pub(super) fn stop(&mut self) {
        self.callback.requested.store(false, Ordering::Release);
        if self.running {
            // SAFETY: This runs on the UI thread, outside the display callback.
            unsafe { CVDisplayLinkStop(self.link.as_ptr()) };
            self.running = false;
        }
    }
}

impl Drop for DisplayClock {
    fn drop(&mut self) {
        self.stop();
        // SAFETY: Create returned one owned reference. The callback data still lives here.
        unsafe { CVDisplayLinkRelease(self.link.as_ptr()) };
    }
}

unsafe extern "C" fn refresh(
    _link: Link,
    _now: *const c_void,
    _output_time: *const c_void,
    _flags_in: u64,
    _flags_out: *mut u64,
    data: *mut c_void,
) -> i32 {
    // SAFETY: The running link owns the right to use this live box, which is shared atomically.
    let callback = unsafe { &*data.cast::<Callback>() };
    let tick = callback.tick.fetch_add(1, Ordering::Relaxed);
    if tick.is_multiple_of(callback.divisor) && callback.requested.swap(false, Ordering::AcqRel) {
        let _ = callback.proxy.send_event(UserEvent::RequestRepaint {
            viewport_id: callback.viewport,
            when: Instant::now(),
            cumulative_pass_nr: 0,
        });
    }
    0
}
