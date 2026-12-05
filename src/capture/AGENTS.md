# Capture model and file formats

`Capture` in [../capture.rs](../capture.rs) is backed by `Data::Memory` (packed
samples plus summaries) or `Data::Disk` (an indexed recording). Both carry an
AND/OR summary hierarchy used for drawing and for skipping regions in search.

| File | Contents |
| --- | --- |
| [../capture.rs](../capture.rs) | Model, native readers and writers, `.sr` import, demo capture |
| [indexed.rs](indexed.rs) | `SILOGIC4` continuous recordings: 512 KiB blocks, index pages, checkpoints, 12-block cache |
| [indexed/space.rs](indexed/space.rs) | Disk allocation reporting |
| [timing.rs](timing.rs) | Edge, pattern, and pulse search; A–B statistics |
| [vcd.rs](vcd.rs) | VCD export with progress and cancellation |

Storage behavior and measurements are described in
[../../MECHANICS.md](../../MECHANICS.md) under the save-format and "Continuous
acquisition" sections.

## Formats

| Magic | Use |
| --- | --- |
| `SILOGIC1`, `SILOGIC2` | Legacy, read-only |
| `SILOGIC3` | Packed capture |
| `SILOGIC4` | Indexed continuous recording |
| `SILOGIC5` | Packed capture with a trigger position |
| `SILOGICS`, `SILOSSN2` | Sessions, in [../session.rs](../session.rs) |

## Rules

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

- Reopen written files and compare samples, for all three sample widths and
  across block boundaries. Indexed tests are in
  [indexed/tests.rs](indexed/tests.rs).
- Cover legacy versions, corrupt payloads and indexes, and interrupted
  recordings.
- For a refactor that must not change bytes, compare fixtures emitted before
  and after.
