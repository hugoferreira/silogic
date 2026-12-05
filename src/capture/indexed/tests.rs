use super::*;
use crate::{capture, waveform};
use eframe::egui;
use std::{
    io::SeekFrom,
    time::{Duration, Instant},
};

fn packed(width: SampleWidth, count: usize, mut sample: impl FnMut(usize) -> u16) -> Samples {
    let mut data = Vec::with_capacity(width.byte_len(count));
    match width {
        SampleWidth::Nibble => {
            for index in (0..count).step_by(2) {
                let second = if index + 1 < count {
                    sample(index + 1)
                } else {
                    0
                };
                data.push((sample(index) | (second << 4)) as u8);
            }
        }
        SampleWidth::Byte => data.extend((0..count).map(|index| sample(index) as u8)),
        SampleWidth::Word => data.extend((0..count).flat_map(|index| sample(index).to_le_bytes())),
    }
    Samples::from_packed(width, count, data).unwrap()
}

#[test]
fn preserves_sample_order_and_first_change_across_blocks_for_every_bank() {
    for width in [SampleWidth::Nibble, SampleWidth::Byte, SampleWidth::Word] {
        let root = tempfile::tempdir().unwrap();
        let per_block = chunk_samples(width);
        let sample = |index| u16::from(index >= per_block - 3 && index != per_block + 2) * 5;
        let mut writer = Writer::new(root.path(), width, 20_000_000, 0b0101).unwrap();
        writer.push(&packed(width, per_block, sample)).unwrap();
        writer
            .push(&packed(width, 7, |index| sample(per_block + index)))
            .unwrap();
        let file = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
        let capture = capture::open(file.path()).unwrap();

        assert_eq!(capture.len(), per_block + 7);
        assert_eq!(capture.enabled_channels, 0b0101);
        assert_eq!(capture.rate, 20_000_000);
        for index in per_block - 12..capture.len() {
            assert_eq!(capture.mask(index), sample(index));
        }
        assert_eq!(capture.next_change(0, 1), Some(per_block - 3));
        assert_eq!(capture.next_change(per_block - 2, 4), Some(per_block + 2));
        assert_eq!(capture.next_change(per_block + 2, 4), Some(per_block + 3));
        assert_eq!(capture.next_change(per_block + 6, 4), None);
        assert_eq!(
            capture.next_change_before(per_block - 2, 4, per_block + 2),
            None
        );
        assert_eq!(capture.bucket(per_block - 1, per_block + 2), (5, 0));
        assert_eq!(capture.bucket(per_block + 1, per_block + 4), (0, 5));
        assert_eq!(capture.overview_activity(0, capture.len()), 5);
        assert_eq!(capture.read_error(), None);

        let mut copy = tempfile::Builder::new()
            .suffix(".silogic")
            .tempfile_in(root.path())
            .unwrap();
        capture.save(copy.as_file_mut()).unwrap();
        assert_eq!(
            std::fs::read(file.path()).unwrap(),
            std::fs::read(copy.path()).unwrap()
        );
    }
}

#[test]
fn invalid_sample_payload_reports_corruption_when_visited() {
    let root = tempfile::tempdir().unwrap();
    let mut writer = Writer::new(root.path(), SampleWidth::Word, 100_000_000, u16::MAX).unwrap();
    let source = packed(SampleWidth::Word, 5, |index| 11 * index as u16);
    writer.push(&source).unwrap();
    let mut file = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
    file.seek(SeekFrom::Start(HEADER_BYTES)).unwrap();
    file.write_all(&[42]).unwrap();
    let capture = capture::open(file.path()).unwrap();
    assert_eq!(capture.read_error(), None);
    let error = capture::vcd::write(&capture, 0..capture.len(), &[], io::sink(), None).unwrap_err();
    assert!(error.to_string().contains("checksum"));
    let _ = capture.mask(0);
    assert!(capture.read_error().unwrap().contains("checksum"));
}

#[test]
fn vcd_matches_memory_and_indexed_captures_across_packed_blocks() {
    let root = tempfile::tempdir().unwrap();
    for width in [SampleWidth::Nibble, SampleWidth::Byte, SampleWidth::Word] {
        let rate = 24_000_000;
        let span = chunk_samples(width);
        let mask = 0b0101;
        let value = |i| match i {
            i if i == span - 1 || i == span + 3 => 5,
            i if i == span => 4,
            _ => 2,
        };
        let mut writer = Writer::new(root.path(), width, rate, mask).unwrap();
        writer.push(&packed(width, span, value)).unwrap();
        writer.push(&packed(width, 5, |i| value(span + i))).unwrap();
        let file = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
        let disk = capture::open(file.path()).unwrap();
        let mut memory = capture::Capture::new(
            String::new(),
            rate,
            (0..width as usize).map(|pin| format!("D{pin}")).collect(),
            packed(width, span + 5, value),
        );
        memory.retain_channels(mask).unwrap();
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        capture::vcd::write(&memory, 0..memory.len(), &[], &mut expected, None).unwrap();
        capture::vcd::write(&disk, 0..disk.len(), &[], &mut actual, None).unwrap();
        assert_eq!(actual, expected);
        let actual = String::from_utf8(actual).unwrap();
        assert!(actual.starts_with("$timescale 1 ps $end\n"));
        assert!(actual.contains(&format!("#{}\n0A\n", (span as u64 * 125_000 + 1) / 3)));
        assert_eq!(
            actual.lines().filter(|line| line.starts_with('#')).count(),
            7
        );
        let range = span - 1..span + 4;
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        capture::vcd::write(&memory, range.clone(), &[], &mut expected, None).unwrap();
        capture::vcd::write(&disk, range, &[], &mut actual, None).unwrap();
        assert_eq!(actual, expected);
        assert!(String::from_utf8(actual).unwrap().ends_with("#208333\n"));
    }
}

#[test]
fn indexed_search_and_measurement_find_short_pulses_at_block_edges() {
    let root = tempfile::tempdir().unwrap();
    let width = SampleWidth::Word;
    let span = chunk_samples(width);
    let expected = |index| match index {
        index if index == span - 1 || index == span + 6 => 1,
        index if index == span || index == span + 1 => 3,
        _ => 0,
    };
    let mut writer = Writer::new(root.path(), width, 100_000_000, 3).unwrap();
    writer.push(&packed(width, span, expected)).unwrap();
    writer
        .push(&packed(width, 11, |i| expected(span + i)))
        .unwrap();
    let file = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
    let capture = capture::open(file.path()).unwrap();
    let query = SampleQuery::Equal(3, 3);
    assert_eq!(
        capture.search(0..capture.len(), query, false, &|| false),
        Some(span)
    );
    assert_eq!(
        capture.search(0..capture.len(), query, true, &|| false),
        Some(span + 1)
    );
    assert_eq!(capture.search(0..span, query, true, &|| false), None);
    assert_eq!(
        capture.search(0..capture.len(), query, false, &|| true),
        None
    );
    assert_eq!(capture.previous_edge(span + 1, 1, 0), Some(span - 1));
    let stats = capture::timing::measure(&capture, span - 4..span + 9, 0, || false).unwrap();
    let pulse = capture::timing::PulseSearch {
        pin: 0,
        high: true,
        width: 3..4,
    };
    assert_eq!(
        capture::timing::pulse(&capture, &pulse, 0, false, false, &|| false),
        Some(span - 1..span + 2)
    );
    assert_eq!(
        capture::timing::pulse(&capture, &pulse, capture.len(), true, false, &|| false),
        Some(span - 1..span + 2)
    );
    assert_eq!(stats.high_samples, 4);
    assert_eq!(stats.high_pulse, Some((1, 3)));
    assert_eq!(stats.low_pulse, Some((4, 4)));
    assert_eq!((stats.rising, stats.falling), (2, 2));
}

#[test]
fn a_storage_failure_keeps_the_last_complete_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let width = SampleWidth::Byte;
    let mut writer = Writer::new(root.path(), width, 40_000_000, 0xff).unwrap();
    let chunk = packed(width, chunk_samples(width), |index| (index & 7) as u16);
    writer.push(&chunk).unwrap(); // The first block commits immediately.
    writer.push(&chunk).unwrap();
    let error = io::Error::from(io::ErrorKind::StorageFull);
    let (file, fault) = writer.finish(false, Some(error), |_| {}).unwrap();
    assert_eq!(fault.unwrap().kind(), io::ErrorKind::StorageFull);
    let file = file.unwrap();
    let capture = capture::open(file.path()).unwrap();
    assert!(capture.interrupted());
    assert_eq!(capture.len(), chunk.len());
    assert_eq!(capture.mask(7), 7);
}

fn noise(width: SampleWidth) -> Samples {
    let mut state = 0x1234_5678_u32;
    packed(width, chunk_samples(width), |_| {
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
    let chunk = noise(width);
    let chunk_size = chunk_samples(width);
    let pattern = packed(width, chunk_size, |index| ((index / 51) & 0xff) as u16);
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
    let mut nav = waveform::Navigation::new(capture.len());
    let mut frame = |first, span| {
        nav.view = waveform::View { first, span };
        let started = Instant::now();
        let mut result = context.run_ui(
            egui::RawInput {
                screen_rect: Some(outer),
                ..Default::default()
            },
            |ui| {
                waveform::draw(
                    ui,
                    outer,
                    &capture,
                    &mut nav,
                    waveform::Annotations {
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
