use super::{Annotations, Navigation, View, draw};
use crate::capture::{
    self,
    indexed::{CHUNK_BYTES, Writer, chunk_samples},
};
use eframe::egui;
use slogic_usb::{SampleWidth, Samples};
use std::time::{Duration, Instant};

fn packed_words(count: usize, mut sample: impl FnMut(usize) -> u16) -> Samples {
    let bytes = (0..count)
        .flat_map(|index| sample(index).to_le_bytes())
        .collect();
    Samples::from_packed(SampleWidth::Word, count, bytes).unwrap()
}

fn noise(count: usize) -> Samples {
    let mut state = 0x1234_5678_u32;
    packed_words(count, |_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u16
    })
}

fn percentile(frames: &mut [Duration]) -> f64 {
    frames.sort_unstable();
    frames[(frames.len() * 95 / 100).min(frames.len() - 1)].as_secs_f64() * 1000.0
}

#[test]
#[ignore = "writes a real 4 GiB recording to profile throughput and navigation"]
fn profile_large_recording() {
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&target).unwrap();
    let root = tempfile::tempdir_in(target).unwrap();
    let width = SampleWidth::Word;
    let chunk_size = chunk_samples(width);
    let chunk = noise(chunk_size);
    let pattern = packed_words(chunk_size, |index| ((index / 51) & 0xff) as u16);
    let mut writer = Writer::new(root.path(), width, 100_000_000, u16::MAX).unwrap();
    let started = Instant::now();
    for _ in 0..200 {
        writer.push(&pattern).unwrap();
    }
    let pattern_time = started.elapsed();
    let started = Instant::now();
    for _ in 0..8400 {
        writer.push(&chunk).unwrap();
    }
    let raw_time = started.elapsed();
    let file = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
    let physical_size = file.as_file().metadata().unwrap().len();
    assert!(physical_size > 4 * 1024 * 1024 * 1024);
    let started = Instant::now();
    let capture = capture::open(file.path()).unwrap();
    let open_time = started.elapsed();
    println!(
        "{:.2} GiB on disk, {:.1} ms open, {:.0} MB/s patterned and {:.0} MB/s noisy writes",
        physical_size as f64 / (1u64 << 30) as f64,
        open_time.as_secs_f64() * 1000.0,
        200.0 * CHUNK_BYTES as f64 / (pattern_time.as_secs_f64() * 1e6),
        8400.0 * CHUNK_BYTES as f64 / (raw_time.as_secs_f64() * 1e6),
    );

    let context = egui::Context::default();
    let outer = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 820.0));
    let mut nav = Navigation::new(capture.len());
    let mut frame = |first, span| {
        nav.view = View { first, span };
        let started = Instant::now();
        let mut result = context.run_ui(
            egui::RawInput {
                screen_rect: Some(outer),
                ..Default::default()
            },
            |ui| {
                draw(
                    ui,
                    outer,
                    &capture,
                    &mut nav,
                    Annotations {
                        events: &[],
                        selected: None,
                        longest_event: 0,
                        visible_protocols: &[],
                        alignment: None,
                    },
                );
            },
        );
        result.textures_delta.clear();
        let _meshes = context.tessellate(result.shapes, result.pixels_per_point);
        started.elapsed()
    };
    let _ = frame(0.0, capture.len() as f64);
    for span in [
        capture.len(),
        capture.len() / 4,
        1_950_000,
        930_000,
        10_000,
        4_000,
        800,
    ] {
        let mut times = Vec::new();
        for index in 0..60 {
            let first = (capture.len() - span) * ((index * 23) % 60) / 60;
            times.push(frame(first as f64, span as f64));
        }
        println!(
            "{span} samples visible — CPU frame p95 {:.2} ms",
            percentile(&mut times)
        );
    }
    assert!(capture.read_error().is_none());
}
