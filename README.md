# SiLogic

SiLogic is a Rust logic analyzer with native Sipeed SLogic16U3 acquisition.
Capture digital signals, measure timing, and decode UART, I²C, and SPI traffic.
The desktop app also opens mixed-signal sigrok sessions and HDL traces.

[Project website](https://hugosereno.com/silogic/)

![SiLogic’s built-in bench example showing eight digital waveforms, UART, I²C, and SPI packets, and the next-capture settings](docs/readme-overview.png)

## Run from source

The locked desktop dependencies require Rust 1.95 or later. You also need Git
and a C toolchain. The build and USB capture were verified on macOS with
Rust 1.99.0 and Xcode.

```sh
git clone https://github.com/hugoferreira/silogic.git
cd silogic
cargo run --locked
```

SiLogic opens with a built-in demo that you can explore without an analyzer.
Scroll over the waveform to zoom, drag to pan, or select a packet to highlight
it. To return to the demo later, choose **History → Open example**.

## Make your first capture

1. Connect the SLogic16U3 over USB. Use a USB 3 port for the highest sample
   rates. Connect the analyzer ground to your circuit ground and a digital input
   to the signal you want to record. The **Device** panel updates when the
   analyzer is connected or disconnected. If automatic USB discovery is
   unavailable, use **Retry USB** in that panel.
2. In **Device**, select the connected input, choose **Timer**, and set the
   **Sample rate** and **Capture duration**. Click **Start capture**.
3. Choose **File → Save capture…** to save a native `.silogic` copy.

To decode your recording, click **Add** under **Protocol decoders** in
**Inspect**, then map the decoder to the recorded channels.

## Capture and analysis

- **Acquire signals.** Use timer capture, triggers with pre-trigger history,
  or continuous recording with a live preview. Triggers cover edges, levels,
  pulse widths, and SPI words.
- **Inspect timing.** Pan and zoom, jump to the trigger, search for edges,
  patterns, or pulses, and measure frequency, duty cycle, and pulse widths
  between A and B.
- **Decode traffic.** Inspect UART, I²C, and SPI annotations on the waveform.
  Decode the visible time range or the A–B interval, or search across an entire
  capture. Incomplete frames and framing warnings also appear in the packet table.
- **Save and compare runs.** Organize channels with aliases, buses, and
  bookmarks. Save the analysis as a session or compare two captures with
  linked time views.

## File formats

| Format | What you can do |
| --- | --- |
| `.silogic` | Open and save native captures. Continuous recordings use an index so large captures can be browsed from disk. |
| `.sr` | Import and export single-device digital sigrok sessions. Mixed-signal and wider digital sessions open in the trace viewer, which supports up to 64 digital inputs, 64 million digital samples per input, and 64 million analog samples across channels. |
| `.slsession` | Save and reopen captures with decoder settings, markers, layout, and view state, including comparisons. |
| `.vcd`, `.fst` | Open HDL traces with hierarchical signal names, vectors, irregular timestamps, and `X`/`Z` values. VCD is also a waveform export format. |
| `.csv` | Export raw samples with time and one column per input, or export decoded packets from the packet table. |
| `.bin` | Export one byte per sample when the highest enabled input is D7 or lower and two little-endian bytes otherwise. Pin bits keep their positions, disabled bits are zero, and sample rate is supplied separately. |

Open a capture or session with **File → Open capture…**, or pass its path
on launch.

```sh
cargo run --locked -- path/to/capture.silogic
```

Use **File → Export waveform** or **Export A–B** for VCD, Sigrok, raw CSV,
or packed binary. The A–B export starts at zero and excludes the sample at B.
During continuous recording, scroll or pinch to zoom and drag to pan. Use
**Scale → Latest samples** for exact recent samples, **Fit preview** for the
rolling summary, and **Freeze preview** to hold either view while recording.

## Command line

The `silogic-cli` package runs without a window. It can inspect saved captures,
convert digital captures, list native devices, and record a fixed sample count.

```sh
cargo run --locked -p silogic-cli -- device list --json
cargo run --locked -p silogic-cli -- capture record --inputs 0,3 --rate-mhz 10 --samples 100000 --output bench.silogic
cargo run --locked -p silogic-cli -- capture convert bench.silogic --format vcd --output bench.vcd
```

Use an installed `sigrok-cli` for compatible additional analyzers and
mixed-signal hardware. Scan first, then supply the driver and channel
selection reported by sigrok. `--sigrok-cli` can select another executable.
Open the resulting `.sr` session in the desktop app.

```sh
cargo run --locked -p silogic-cli -- device scan
cargo run --locked -p silogic-cli -- capture sigrok --driver fx2lafw --rate-hz 1000000 --samples 100000 --output bench.sr
```

Use `--help` on any command. `--json` returns one structured result with
`schema_version: 1` and `ok`. Operation errors return exit status 1 and a
diagnostic on stderr. Invalid arguments return status 2. Commands never
prompt. Supply `--force` to replace an output file after a successful write.

## Development

Always build with `--locked` to use the pinned dependencies. All three checks
must pass locally before a change is done. The project has no CI.

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked
cargo fmt --all --check
```

- Keep comments rare and use them to explain constraints the code cannot show.
- Keep tests in inline `#[cfg(test)]` modules and give tests names that describe
  their behavior in full sentences.
- Write imperative commit subjects that describe the user-visible outcome. Use
  `Trigger captures on matching SPI words` as a model and omit type prefixes.

See the [implementation milestones](docs/feature-gaps.md#implementation-milestones),
[recording and rendering notes](MECHANICS.md), and
[performance measurements](docs/dependency-adoption.md).

## License

SiLogic’s source code and documentation are available under the [MIT License](LICENSE).
The shared Logicraft UI dependency carries its [upstream license notices](licenses/logicraft-ui/NOTICE.md).
