# `slogic-usb`

USB acquisition for the SLogic16U3 over `nusb`. The crate owns capture
settings, the register protocol, the transfer queue, and sample
reconstruction. It has no filesystem access and no UI; keep it that way.

| File | Contents |
| --- | --- |
| [src/lib.rs](src/lib.rs) | Device discovery, `Config`, `Trigger`, `capture` and `stream` entry points, `Error` |
| [src/protocol.rs](src/protocol.rs) | Register and AUX mailbox protocol behind the `RegisterIo` trait |
| [src/stream.rs](src/stream.rs) | Transfer planning, sample decoding, software triggers with pre-trigger history |
| [silogic-signal samples](../silogic-signal/src/samples.rs) | Packed sample storage in wire order |
| [src/spi.rs](src/spi.rs) | SPI trigger validation and word matching using the [shared SPI primitives](../silogic-signal/src/spi.rs) |
| [src/diagnostics.rs](src/diagnostics.rs) | Optional read-only firmware diagnostics |

Device behavior, register meanings, and their sources are in
[../MECHANICS.md](../MECHANICS.md): the acquisition paragraphs and "October
2026 firmware review". Constants are indexed in
[../mechanics.json](../mechanics.json).

## Rules

- **Every register access has a source.** Do not add or change a register
  read or write without a cited Sipeed document or a measurement, recorded in
  `MECHANICS.md`.
- **Constants are tracked.** Add or update the `mechanics.json` entry when
  changing a protocol constant.
- **Samples stay packed in wire order.** Pin numbers keep their original bits.
- **Optional registers may stall.** Older firmware does not implement the
  diagnostics; a stalled optional read must leave capture available.
- **Captures are cancellable.** Callers pass an `AtomicBool`; check it in
  every wait loop.

## Testing

- Replay simulated transfers and register operations through `RegisterIo`.
  No test in this crate needs hardware.
- Split trigger conditions and sample words across transfer boundaries, for
  all three banks.
- State what was verified on a physical analyzer and what was only replayed.
  Sustained maximum-rate recording on hardware is unverified.
