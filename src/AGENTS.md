# App crate (`silogic`)

egui/eframe desktop binary. The entry point and command line are in
[main.rs](main.rs).

## Run

```sh
cargo run --locked                                  # opens the built-in demo capture
cargo run --locked -- path/to/capture.silogic       # also .sr and .slsession
cargo run --locked -- --screenshot shots/out.png    # render the demo to a PNG and exit
```

`--screenshot` skips the user's library and history. `/shots/` is gitignored.

## Modules

| Module | Contents |
| --- | --- |
| [capture](capture.rs) | Capture model and file formats. See [capture/AGENTS.md](capture/AGENTS.md). |
| [decode](decode.rs), [decode/csv](decode/csv.rs) | UART, I²C, SPI decoders; streaming packet export and merge |
| [device](device.rs), [device/continuous](device/continuous.rs) | Capture settings, timer and trigger recording; USB → buffer pool → writer pipeline and live preview |
| [session](session.rs) | `.slsession` files: layout, buses, bookmarks, paired comparisons |
| [library](library.rs) | History and settings in `library.json` in the per-OS app-data folder |
| [waveform](waveform.rs) | Waveform drawing, navigation, view history, mesh reuse |
| [native](native.rs) | winit event loop with a 120 Hz frame pacer; [native/display](native/display.rs) is the macOS CVDisplayLink binding |
| [ui](ui.rs) | `App` state and panels, one file per panel under [ui/](ui/) |
| [acquisition](acquisition.rs) | Device setup panel and pinout widget |

## Rules

- **The UI thread does no blocking work.** File I/O, USB, decoding, search, and
  export run on background threads and report through the `Message` enum in
  [ui.rs](ui.rs). Long jobs take a cancellation flag.
- **User files are replaced atomically** with `library::write_atomic`, so a
  failed or cancelled write leaves the existing file intact.
- **Decoders and triggers share logic.** SPI clock-edge and bit assembly live
  in `slogic_usb::spi` and are used by both.
- **`unsafe` is confined** to [native/display.rs](native/display.rs),
  [capture/indexed/space.rs](capture/indexed/space.rs) (Windows), and the test
  allocator in [ui/frame_profile.rs](ui/frame_profile.rs).
- **Platform code is `cfg`-gated** for macOS, Linux, and Windows. Only macOS is
  built and tested locally, so keep the other branches compiling by inspection.
- **Colors and widgets come from `silogic_controls`.** See
  [../controls/AGENTS.md](../controls/AGENTS.md).

## Testing

- UI layout is tested headlessly: build `App::new` on a default
  `egui::Context`, run a frame with `ctx.run_ui`, and assert on the output
  shapes. Examples are at the end of [ui.rs](ui.rs).
- Decoder and export tests replay simulated captures, including streams past
  the 100,000-event table limit.

Ignored tests run only on request, with
`cargo test --locked --bin silogic <name> -- --ignored --nocapture`:

| Test | Cost |
| --- | --- |
| `profile_screen_drawing` | egui frame time and allocation profile |
| `profile_packet_csv` | CSV export profile |
| `profile_large_recording` | writes about 4.1 GiB |
| `profile_continuous_pipeline` | writes about 4.1 GiB |
| `live_preview_records_on_connected_analyzer` | needs a connected SLogic16U3 |

## Performance

A change to `waveform`, `capture/indexed`, `device/continuous`, or `decode/csv`
that could affect speed or allocation needs a before/after run of the matching
profile test. [../docs/AGENTS.md](../docs/AGENTS.md) says where to record it.
The dev profile optimizes hot crates per package in
[../Cargo.toml](../Cargo.toml); a new dependency on a hot path needs its own
`[profile.dev.package.*]` entry.
