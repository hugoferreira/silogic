# Dependency adoption measurements

Measurements use the app’s development profile on an Apple M1 Pro with Rust
1.99.0 and macOS 27.2.1. Frame measurements include egui layout and
tessellation. Each run samples 240 frames per workload after 40 warm-up frames.
The table reports the median of three runs’ p95 frame times.

## Shared Logicraft controls

SiLogic now pins a shared Git revision with the neutral palette feature. The
shared crate includes the stable quiet buttons and neutral colors from SiLogic’s
former copy. Logicraft’s default palette retains its existing colors. The
native SiLogic demo screenshot produced by `--screenshot` was byte-identical
at 2704 × 1696 pixels. [Logicraft PR #165](https://github.com/hugoferreira/logicraft/pull/165)

| Workload | Vendored | Shared | Allocations per frame, both |
| --- | ---: | ---: | ---: |
| Stationary decoded capture | 0.506 ms | 0.488 ms | 998 |
| Panning decoded capture | 0.606 ms | 0.513 ms | 944 |
| Panning dense 16-channel capture | 0.470 ms | 0.392 ms | 787 |

Allocated bytes per frame were identical. Timing varied between runs. The
Mach-O code section changed from 12,962,556 to 12,962,300 bytes. SiLogic removed
2,005 lines of vendored Rust and retained the license texts.

Run `cargo test --locked --bin silogic profile_screen_drawing -- --ignored --nocapture`
and `cargo run --locked -- --screenshot /tmp/silogic.png` to repeat.

## Packet CSV

The benchmark decodes a synthetic SPI capture and writes to a buffered sink.
The two-decoder case includes the real temporary-file spool and chronological
merge. Figures are medians of five runs. The app’s development profile
optimizes the CSV crates. Initial unoptimized runs took 153.66 and 328.91 ms.

| Uncapped export | Manual writer | CSV crate |
| --- | ---: | ---: |
| One decoder, 250,000 packets | 74.33 ms | 70.51 ms |
| Two decoders, 500,000 packets | 181.67 ms | 173.25 ms |

Headers, field values, 12-place timestamps, LF line endings, stable ordering,
and cancellation were verified. The writer quotes fields when required by
CSV. Plain values and details may now appear without quotes. The merge still
buffers one encoded row at a time and stages the final export atomically.

Run `cargo test --locked --bin silogic profile_packet_csv -- --ignored --nocapture`.
