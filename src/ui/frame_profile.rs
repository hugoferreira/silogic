use super::*;
use eframe::App as _;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    time::{Duration, Instant},
};

// Count allocations made by the drawing thread, including the egui tessellator.
#[derive(Clone, Copy, Default)]
struct Allocations {
    calls: usize,
    bytes: usize,
}

thread_local! {
    static ALLOCATIONS: Cell<Option<Allocations>> = const { Cell::new(None) };
}

struct CountingAllocator;

impl CountingAllocator {
    fn record(bytes: usize) {
        let _ = ALLOCATIONS.try_with(|counter| {
            if let Some(mut total) = counter.get() {
                total.calls += 1;
                total.bytes += bytes;
                counter.set(Some(total));
            }
        });
    }
}

// SAFETY: Forward allocation operations to System with unchanged layouts and pointers.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::record(layout.size());
        // SAFETY: The caller supplies the layout required by GlobalAlloc::alloc.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::record(layout.size());
        // SAFETY: The caller supplies the layout required by GlobalAlloc::alloc_zeroed.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        Self::record(size);
        // SAFETY: The caller supplies a live System allocation, its layout, and a valid new size.
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: The caller supplies a live System allocation and the layout used to allocate it.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
#[ignore = "profiles full egui layout, drawing, and tessellation"]
fn profile_screen_drawing() {
    use egui::{Event::PointerMoved, RawInput, Rect, ViewportId, pos2};

    let ctx = Context::default();
    let mut app = App::new(&ctx, Some("unused.png".into()), None);
    app.screenshot = None;
    let mut frame = eframe::Frame::_new_kittest();
    let mut time = 0.0;
    let mut draw = |app: &mut App, index: usize, packets_only: bool| {
        time += 1.0 / 120.0;
        let height = if packets_only { 320.0 } else { 816.0 };
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1352.0, height))),
            time: Some(time),
            predicted_dt: 1.0 / 120.0,
            events: vec![PointerMoved(pos2(250.0 + (index % 160) as f32, 290.0))],
            ..Default::default()
        };
        if packets_only {
            input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -40.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
        }
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(2.0);
        let started = Instant::now();
        let mut output = ctx.run_ui(input, |ui| {
            if packets_only {
                app.packets(ui);
            } else {
                app.ui(ui, &mut frame);
            }
        });
        let layout_time = started.elapsed();
        let layout_allocations = ALLOCATIONS.get().unwrap_or_default();
        output.textures_delta.clear();
        let meshes = ctx.tessellate(output.shapes, output.pixels_per_point);
        std::hint::black_box(&meshes);
        (
            layout_time,
            started.elapsed() - layout_time,
            layout_allocations,
        )
    };
    type PrepareFrame = Box<dyn FnMut(&mut App, usize)>;
    let mut profile = |name, app: &mut App, packets_only, mut prepare: PrepareFrame| {
        const FRAMES: usize = 240;
        let mut layout = Vec::with_capacity(FRAMES);
        let mut tess = Vec::with_capacity(FRAMES);
        let mut total = Vec::with_capacity(FRAMES);
        let mut allocs = Allocations::default();
        let mut layout_allocs = Allocations::default();
        for index in 0..FRAMES + 40 {
            prepare(app, index);
            if index >= 40 {
                ALLOCATIONS.set(Some(Allocations::default()));
            }
            let (laid_out, tessellated, layout_allocation) = draw(app, index, packets_only);
            if let Some(frame) = ALLOCATIONS.take() {
                layout.push(laid_out);
                tess.push(tessellated);
                total.push(laid_out + tessellated);
                allocs.calls += frame.calls;
                allocs.bytes += frame.bytes;
                layout_allocs.calls += layout_allocation.calls;
                layout_allocs.bytes += layout_allocation.bytes;
            }
        }
        let p95 = |mut samples: Vec<Duration>| {
            samples.sort_unstable();
            samples[samples.len() * 95 / 100].as_secs_f64() * 1000.0
        };
        println!(
            "{name}: {:.3} ms p95 ({:.3} layout, {:.3} tessellation), {} allocs/frame, {:.1} KiB allocated/frame ({:.1} layout)",
            p95(total),
            p95(layout),
            p95(tess),
            allocs.calls / FRAMES,
            allocs.bytes as f64 / (FRAMES * 1024) as f64,
            layout_allocs.bytes as f64 / (FRAMES * 1024) as f64,
        );
    };

    profile(
        "stationary decoded capture",
        &mut app,
        false,
        Box::new(|_, _| {}),
    );
    profile(
        "panning decoded capture",
        &mut app,
        false,
        Box::new(|app, index| {
            app.nav.view = waveform::View {
                first: (index % 160) as f64 * 100.0,
                span: 24_000.0,
            };
        }),
    );
    let mut noise = 0x2493_8721_u32;
    let samples = (0..500_000)
        .map(|_| {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            noise as u16
        })
        .collect::<Vec<_>>();
    app.capture = Arc::new(Capture::new(
        "Wide digital capture".into(),
        100_000_000,
        (0..16).map(|channel| format!("D{channel}")).collect(),
        samples,
    ));
    app.events.clear();
    app.index_events();
    app.filter_events();
    app.nav = Navigation::new(app.capture.len());
    profile(
        "panning dense 16-channel capture",
        &mut app,
        false,
        Box::new(|app, index| {
            app.nav.view = waveform::View {
                first: (index % 160) as f64 * 997.0,
                span: 123_000.0,
            };
        }),
    );
    app.events = (0..100_000)
        .map(|index| Event {
            start: index * 4,
            end: index * 4 + 1,
            decoder: 0,
            protocol: Protocol::Spi,
            value: format!("0x{:02X}", index % 256),
            detail: "MOSI · MISO 0x00".into(),
            warning: false,
            spi: None,
        })
        .collect();
    app.filter_events();
    profile(
        "scrolling 100,000 packet rows",
        &mut app,
        true,
        Box::new(|_, _| {}),
    );
}
