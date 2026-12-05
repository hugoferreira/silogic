# Dependency adoption measurements

Measurements use the app’s development profile on an Apple M1 Pro with Rust
1.99.0 and macOS 27.2.1. Frame measurements include egui layout and
tessellation. Each run samples 240 frames per workload after 40 warm-up frames.
The shared-controls table reports the median of three runs’ p95 frame times.

## Headless CLI and trace import

`clap` supplies the command tree and argument validation in `silogic-cli`.
`wellen` reads VCD and FST into the trace viewer, which is separate from
recording, indexing, and native waveform rendering. The headless capture crate
builds without GUI or USB dependencies. Both HDL formats were exercised
through the CLI, and the desktop rendered an FST made with GTKWave's
`vcd2fst`. [Command-line contract](../README.md#command-line) · [Wellen documentation](https://docs.rs/wellen/0.25.6/wellen/)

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

Run `cargo test --locked -p silogic-capture profile_packet_csv -- --ignored --nocapture`.

## Virtual packet table

`egui_extras` owns fixed headers, row virtualization, selection highlighting,
and scrolling to a filtered row. Each packet is one interactive cell with four
independently clipped text columns. Four interactive cells per row raised
scrolling allocations from 348 to 832 per frame in the first implementation.
The final table reuses repeated labels within a frame and clips text only
when it reaches a column boundary.

| Workload | Previous p95 | Table p95 | Allocations per frame, previous → table |
| --- | ---: | ---: | ---: |
| Stationary decoded capture | 0.478 ms | 0.478 ms | 998 → 993 |
| Panning decoded capture | 0.516 ms | 0.531 ms | 944 → 939 |
| Panning dense 16-channel capture | 0.386 ms | 0.402 ms | 787 → 804 |
| Scrolling 100,000 packet rows | 0.347 ms | 0.347 ms | 348 → 360 |

These medians use five interleaved runs of each build. Scrolling allocated
226.9 → 237.0 KiB per frame. Panning times varied across runs and the measured
median increases were 15–16 µs. The focused UI test jumps to a far-away
filtered packet, checks that the header stays fixed, clicks the row, and
checks the waveform view.

## Native capture and session layouts

Native capture prefixes, indexed recording headers and pages, and session
prefixes now share typed little-endian layouts between readers and writers.
Compile-time checks enforce the existing header sizes and one-byte alignment.
File extents, compression bounds, CRC checks, sample widths, trigger metadata,
and interrupted-recording validation still apply.

Six fixtures emitted before and after the change matched byte for byte.
They cover uncompressed packed, compressed, and triggered native captures,
an interrupted two-page indexed recording, and single and paired sessions.
Both builds opened all six fixtures. The existing tests also exercise legacy
native versions, invalid metadata, corrupt payloads, and embedded extents.

| Indexed recording workload | Byte offsets | Typed headers |
| --- | ---: | ---: |
| Open 4.10 GiB | 6.6 ms | 6.5 ms |
| Write patterned data | 6,673 MB/s | 6,939 MB/s |
| Write noisy data | 2,699 MB/s | 3,110 MB/s |
| Pan with 563,609,600 samples visible, p95 | 2.50 ms | 2.51 ms |
| Pan with 4,000 samples visible, p95 | 2.36 ms | 2.37 ms |

The indexed timings are medians of three interleaved runs. Write throughput
varied between runs. Across all seven pan scales, the largest median p95
increase was 0.04 ms.

Five runs per build of the 4 GiB continuous replay sustained 400.0 MB/s and
saved all samples. Median time to finalize increased from 11 to 13 ms,
with ranges of 7–19 ms and 11–20 ms respectively.

Run `cargo test --locked --bin silogic profile_large_recording -- --ignored --nocapture`
and `cargo test --locked --bin silogic profile_continuous_pipeline -- --ignored --nocapture`.

## Final verification

The four milestones removed 1,635 tracked Rust lines overall, including new
tests and profiling code. The development executable’s Mach-O code section
grew by 45,248 bytes (0.35%) across the four changes.

Formatting, strict Clippy, and all 75 workspace tests passed on macOS.
The tests included live SLogic16U3 captures at 5 MS/s with four inputs and
100 MS/s with all 16 inputs.

## Headless capture and analysis

`silogic-capture` owns capture storage, timing, decoders, and exports. It shares
packed samples and SPI primitives with `slogic-usb` through the dependency-free
`silogic-signal` crate. The standalone capture test graph has 41 dependencies
on macOS and Linux and 40 on Windows. It excludes the desktop and USB stacks.

Compared with `e6e0434` on an Apple M1 Pro running macOS 27.2.1 and Rust 1.99.0
using the workspace development profiles. Both builds reopened each other's
raw, compressed, triggered, and interrupted indexed captures plus single and
paired sessions. All six files and the demo's CSV and VCD exports matched
byte for byte.

| Workload | Before | After |
| --- | ---: | ---: |
| One decoder, 250,000 packets | 70.75 ms | 69.19 ms |
| Two decoders, 500,000 packets | 174.55 ms | 170.42 ms |
| Decoded capture pan, CPU frame p95 | 0.547 ms | 0.535 ms |
| Dense 16-channel pan, CPU frame p95 | 0.428 ms | 0.435 ms |
| Open 4.10 GiB indexed file | 6.3 ms | 6.5 ms |
| Write noisy indexed blocks | 3,178 MB/s | 3,046 MB/s |
| Pan indexed capture with 563,609,600 samples visible, CPU frame p95 | 2.50 ms | 2.43 ms |
| Continuous replay feed rate | 400.0 MB/s | 400.0 MB/s |
| Continuous replay file finalization | 13 ms | 13 ms |

Figures are medians from interleaved runs per build. CSV uses 25 samples per
workload and the screen profile uses five sets of 240 frames after warm-up.
Frame allocations matched across all four screen workloads. Indexed and
continuous recording each use three runs per build. Noisy write throughput
ranged from 2,721 to 3,189 MB/s before and from 3,026 to 3,119 MB/s after.
The continuous replay saved all 4 GiB of synthetic input on every run.

Run `cargo test --locked -p silogic-capture profile_packet_csv -- --ignored --nocapture`.
Run `profile_screen_drawing`, `profile_large_recording`, and
`profile_continuous_pipeline` with `cargo test --locked --bin silogic <name> -- --ignored --nocapture`.

### Shared file I/O and decoder validation

The file helpers serve capture readers, CSV spooling, and atomic settings and
export writes. Indexed readers and writers share the same rate and input-mask
validation. Four native capture fixtures and the demo's CSV and VCD exports
matched the pre-cleanup bytes.

Interleaved development-profile runs on the same Apple M1 Pro measured packet
CSV medians of 69.32 to 68.48 ms for 250,000 packets and 171.34 to 170.61 ms for
500,000 packets, with 15 samples per workload per build. Across six indexed
runs per build, median open time for 4.10 GiB was 6.4 ms in both builds. At
563,609,600 visible samples, median CPU frame p95 was 2.46 to 2.57 ms, with
overlapping run ranges. This measures drawing and tessellation. Each of the
three 4 GiB synthetic recording replays per build saved every sample at
400.0 MB/s.
