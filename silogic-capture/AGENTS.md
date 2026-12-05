# Headless capture and analysis

`Capture` in [src/capture.rs](src/capture.rs) is backed by `Data::Memory` (packed
samples plus summaries) or `Data::Disk` (an indexed recording). Both carry an
AND/OR summary hierarchy used for drawing and for skipping regions in search.

| File | Contents |
| --- | --- |
| [src/capture.rs](src/capture.rs) | Model, native readers and writers, `.sr` import, demo capture |
| [src/capture/indexed.rs](src/capture/indexed.rs) | `SILOGIC4` continuous recordings: 512 KiB blocks, index pages, checkpoints, 12-block cache |
| [src/capture/indexed/space.rs](src/capture/indexed/space.rs) | Disk allocation reporting |
| [src/capture/timing.rs](src/capture/timing.rs) | Edge, pattern, and pulse search; A–B statistics |
| [src/capture/vcd.rs](src/capture/vcd.rs) | VCD export with progress and cancellation |
| [src/capture/export.rs](src/capture/export.rs) | Shared waveform exporters for VCD, Sigrok, raw CSV, and packed binary |
| [src/trace.rs](src/trace.rs) | HDL, mixed-signal, and wide digital trace import |
| [src/decode.rs](src/decode.rs), [src/decode/](src/decode/) | Decoder settings, packet filtering, UART, I²C, SPI, and streaming packet CSV export |
| [src/file.rs](src/file.rs) | Atomic file replacement and positional reads |

Storage behavior and measurements are described in
[../MECHANICS.md](../MECHANICS.md) under the save-format and "Continuous
acquisition" sections.

See the [protocol decoder roadmap](../docs/protocol-decoder-roadmap.md) for
planned decoders and Rust library candidates.

## Formats

| Magic | Use |
| --- | --- |
| `SILOGIC1`, `SILOGIC2` | Legacy, read-only |
| `SILOGIC3` | Packed capture |
| `SILOGIC4` | Indexed continuous recording |
| `SILOGIC5` | Packed capture with a trigger position |
| `SILOGICS`, `SILOSSN2` | Sessions, in [the desktop app](../src/session.rs) |

## Rules

- Keep capture storage, analysis, and tests independent of the desktop and USB
  crates. Use [silogic-signal](../silogic-signal/src/lib.rs) for packed samples
  and shared SPI primitives.
- **Saved files stay readable.** A layout change needs a new magic and must
  keep every earlier version opening.
- **Headers are `zerocopy` little-endian structs** shared by readers and
  writers, with compile-time size asserts. Keep the asserts.
- **Samples stay packed in wire order**: low nibble first for 4 inputs, one
  byte for 8, a little-endian word for 16. Do not widen them to one `u16` per
  sample on a hot path.
- **Indexed captures are read through the index and block cache.** Never load
  a whole recording into memory. Code that reads samples must work for both
  `Data::Memory` and `Data::Disk`.
- **Background jobs read through `Capture::background_reader`**, which gives an
  indexed capture its own cache.

## Testing

Run `cargo test --locked -p silogic-capture`. Profile packet CSV with
`cargo test --locked -p silogic-capture profile_packet_csv -- --ignored --nocapture`.
For indexed rendering and continuous replay profiles, see the [desktop guide](../src/AGENTS.md).

- Reopen written files and compare samples, for all three sample widths and
  across block boundaries. Indexed tests are in
  [src/capture/indexed/tests.rs](src/capture/indexed/tests.rs).
- Cover legacy versions, corrupt payloads and indexes, and interrupted
  recordings.
- Replay decoder changes against literal bus sequences, including malformed
  timing and scoped reads across indexed blocks. See [UART](src/decode/uart.rs), [I²C](src/decode/i2c.rs), and [SPI](src/decode/spi.rs) tests.
- For a refactor that must not change bytes, compare fixtures emitted before
  and after.
