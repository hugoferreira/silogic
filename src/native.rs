use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use eframe::{AppCreator, EframeWinitApplication, NativeOptions, UserEvent};
#[cfg(target_os = "macos")]
mod display;
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

const MAX_REFRESH_HZ: u64 = 120;
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000u64.div_ceil(MAX_REFRESH_HZ));
#[cfg(target_os = "macos")]
const DISPLAY_RETRY_INTERVAL: Duration = Duration::from_secs(1);

pub fn run(mut options: NativeOptions, create: AppCreator<'_>) -> eframe::Result {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    if let Some(hook) = options.event_loop_builder.take() {
        hook(&mut builder);
    }
    let event_loop = builder.build()?;
    let window = Rc::new(RefCell::new(None));
    let slot = window.clone();
    let inner = eframe::create_native(
        "SiLogic",
        options,
        Box::new(move |context| {
            if let Some(window) = context.winit_window() {
                *slot.borrow_mut() = Some(Arc::downgrade(window));
            }
            create(context)
        }),
        &event_loop,
    );
    let mut app = PacedApp {
        inner,
        window,
        pace: FramePacer::default(),
        #[cfg(target_os = "macos")]
        display: None,
        #[cfg(target_os = "macos")]
        display_proxy: event_loop.create_proxy(),
        #[cfg(target_os = "macos")]
        display_requested: false,
        #[cfg(target_os = "macos")]
        display_frame: false,
        #[cfg(target_os = "macos")]
        display_retry_after: None,
        #[cfg(target_os = "windows")]
        resize: None,
    };
    event_loop.run_app(&mut app)?;
    if app.window.borrow().is_none() {
        return Err(eframe::Error::AppCreation(
            "No analyzer window was created.".into(),
        ));
    }
    Ok(())
}

#[derive(Default)]
struct FramePacer {
    next: Option<Instant>,
    deferred: bool,
}

impl FramePacer {
    fn begin(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|deadline| now < deadline) {
            self.deferred = true;
            return false;
        }
        self.next = Some(now + FRAME_INTERVAL);
        self.deferred = false;
        true
    }

    fn wake_at(&self) -> Option<Instant> {
        self.next.filter(|_| self.deferred)
    }
}

struct PacedApp<'a> {
    inner: EframeWinitApplication<'a>,
    window: Rc<RefCell<Option<Weak<Window>>>>,
    pace: FramePacer,
    #[cfg(target_os = "macos")]
    display: Option<display::DisplayClock>,
    #[cfg(target_os = "macos")]
    display_proxy: winit::event_loop::EventLoopProxy<UserEvent>,
    #[cfg(target_os = "macos")]
    display_requested: bool,
    #[cfg(target_os = "macos")]
    display_frame: bool,
    #[cfg(target_os = "macos")]
    display_retry_after: Option<Instant>,
    #[cfg(target_os = "windows")]
    resize: Option<(WindowId, winit::dpi::PhysicalSize<u32>)>,
}

impl PacedApp<'_> {
    fn window(&self) -> Option<Arc<Window>> {
        self.window.borrow().as_ref().and_then(Weak::upgrade)
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(window) = self.window() {
            self.window_event(event_loop, window.id(), WindowEvent::RedrawRequested);
        }
    }

    #[cfg(target_os = "macos")]
    fn request_display(&mut self, now: Instant) -> bool {
        if self.display_retry_after.is_some_and(|retry| now < retry) {
            return false;
        }
        if self.display_requested {
            return true;
        }
        if self.display.is_none() {
            self.display = self
                .window()
                .and_then(|window| window.current_monitor())
                .and_then(|monitor| {
                    display::DisplayClock::new(&monitor, self.display_proxy.clone())
                });
        }
        self.display_requested = self
            .display
            .as_mut()
            .is_some_and(display::DisplayClock::request);
        if !self.display_requested {
            self.display_retry_after = Some(now + DISPLAY_RETRY_INTERVAL);
        }
        self.display_requested
    }
}

fn wait_until(event_loop: &ActiveEventLoop, deadline: Instant) {
    match event_loop.control_flow() {
        ControlFlow::Wait => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
        ControlFlow::WaitUntil(earlier) if deadline < earlier => {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        }
        _ => {}
    }
}

impl ApplicationHandler<UserEvent> for PacedApp<'_> {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        self.inner.new_events(event_loop, cause);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // Glow can paint synchronously on startup and while resizing on Windows.
        #[cfg(target_os = "windows")]
        self.pace.begin(Instant::now());
        self.inner.resumed(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        #[cfg(target_os = "macos")]
        if matches!(
            event,
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            use winit::platform::macos::MonitorHandleExtMacOS;
            let monitor_id = self
                .window()
                .and_then(|window| window.current_monitor())
                .map(|monitor| monitor.native_id());
            if self
                .display
                .as_ref()
                .is_some_and(|clock| Some(clock.display_id) != monitor_id)
            {
                self.display = None;
                self.display_requested = false;
                self.display_retry_after = None;
            }
        }
        #[cfg(target_os = "windows")]
        if let WindowEvent::Resized(size) = &event {
            if size.width > 0 && size.height > 0 {
                if !self.pace.begin(Instant::now()) {
                    self.resize = Some((id, *size));
                    return;
                }
            }
            self.resize = None;
        }

        if matches!(event, WindowEvent::RedrawRequested) {
            let now = Instant::now();
            #[cfg(target_os = "macos")]
            let display_frame = std::mem::take(&mut self.display_frame);
            #[cfg(not(target_os = "macos"))]
            let display_frame = false;
            #[cfg(target_os = "macos")]
            if !display_frame && self.request_display(now) {
                return;
            }
            if display_frame {
                self.pace.next = Some(now + FRAME_INTERVAL);
                self.pace.deferred = false;
            } else if !self.pace.begin(now) {
                return;
            }
            #[cfg(target_os = "windows")]
            if let Some((window, size)) = self.resize.take() {
                self.inner
                    .window_event(event_loop, window, WindowEvent::Resized(size));
                return;
            }
        }

        self.inner.window_event(event_loop, id, event);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        #[cfg(target_os = "macos")]
        {
            let UserEvent::RequestRepaint { viewport_id, .. } = &event;
            if let Some(clock) = &mut self.display
                && clock.viewport() == *viewport_id
            {
                if std::mem::take(&mut self.display_requested) {
                    clock.frame_arrived();
                    self.display_frame = true;
                    self.redraw(event_loop);
                }
                return;
            }
        }
        self.inner.user_event(event_loop, event);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, device: DeviceId, event: DeviceEvent) {
        self.inner.device_event(event_loop, device, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.about_to_wait(event_loop);
        let now = Instant::now();
        #[cfg(target_os = "macos")]
        if let Some(clock) = &mut self.display
            && let Some(deadline) = clock.deadline()
        {
            if now < deadline {
                wait_until(event_loop, deadline);
            } else {
                clock.stop();
                if std::mem::take(&mut self.display_requested) {
                    self.display_retry_after = Some(now + DISPLAY_RETRY_INTERVAL);
                    self.redraw(event_loop);
                }
            }
        }
        if let Some(deadline) = self.pace.wake_at() {
            if now >= deadline {
                self.pace.deferred = false;
                self.redraw(event_loop);
            } else {
                wait_until(event_loop, deadline);
            }
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.inner.memory_warning(event_loop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_redraws_and_sleeps_when_idle() {
        let mut pacer = FramePacer::default();
        let start = Instant::now();
        assert!(pacer.begin(start));
        assert_eq!(pacer.wake_at(), None);
        for micros in [1, 2_000, 8_333] {
            assert!(!pacer.begin(start + Duration::from_micros(micros)));
            assert_eq!(pacer.wake_at(), Some(start + FRAME_INTERVAL));
        }
        assert!(pacer.begin(start + FRAME_INTERVAL));
        assert_eq!(pacer.wake_at(), None);
        let late = start + Duration::from_secs(5);
        assert!(pacer.begin(late));
        assert!(!pacer.begin(late));
        assert_eq!(pacer.wake_at(), Some(late + FRAME_INTERVAL));
    }
}
