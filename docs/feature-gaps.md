# SiLogic feature gaps

This comparison started from SiLogic's initial commit, `10a3773`. The sections below describe the current application after the seven [implementation milestones](#implementation-milestones). PulseView and sigrok-cli cover interactive and scripted acquisition. GTKWave covers waveform inspection and HDL simulation dumps. Saleae Logic 2 provides another reference for capture and analysis workflows.

SiLogic supports SLogic16U3 timer capture, software triggers with pre-trigger history, and continuous recording to indexed files with a live preview. Its viewer provides an overview, zoom history, UART/I²C/SPI annotations, searchable packet rows, signal search, A/B timing measurements, buses, bookmarks, and a linked comparison view. Multi-gigabyte recording and navigation were measured with synthetic replay. Sustained recording at the same rate on the physical analyzer remains unverified. [SiLogic mechanics](../MECHANICS.md)

## Interoperability

SiLogic opens native `.silogic` files and imports digital `.sr` sessions with one device, up to 16 channels, and up to 64 million samples. Save As writes the native format. VCD export covers the full waveform or the A–B interval, so captures open in GTKWave and PulseView. CSV export contains the displayed decoded packets or all matches for the active filters and time range. Raw waveform export to `.sr`, CSV, or packed binary is missing. [SiLogic capture reader](../silogic-capture/src/capture.rs) · [VCD export](../silogic-capture/src/capture/vcd.rs) · [Packet export](../silogic-capture/src/decode/csv.rs) · [PulseView import and export](https://sigrok.org/doc/pulseview/unstable/manual.html#_data_import_export) · [GTKWave formats](https://gtkwave.github.io/gtkwave/index.html)

## Waveform search and measurement

Packet search matches text in decoded events. Signal search covers next and previous edge, multi-input level patterns, and pulses by width. A/B markers snap to a nearby edge, and named bookmarks mark positions in the capture. Measure A–B reports the fraction of the range spent high, rising and falling edge counts, complete pulse widths, and average clock frequency and period. Sequence predicates, such as one pattern followed by another, are missing. [SiLogic waveform and markers](../src/waveform.rs) · [Search and measurement](../silogic-capture/src/capture/timing.rs) · [GTKWave pattern search](https://gtkwave.github.io/gtkwave/ui/menu.html#search) · [PulseView cursors and markers](https://sigrok.org/doc/pulseview/unstable/manual.html#_cursors_and_markers) · [Saleae measurements](https://www.saleae.com/support/logic-software/viewing-and-analyzing-data/measurements-timing-markers)

## Triggering and live capture

Trigger mode supports an edge or level on one input, pulse-width conditions with qualifying levels on other inputs, and a matching SPI word. The trigger position is saved with the capture and shown as a marker with a jump action. Continuous recording shows a live preview of recent signals alongside elapsed time, buffer memory, and disk use. Triggers on UART or I²C results, multi-event triggering, live zoom, and decoding during a recording are missing. [USB triggers](../slogic-usb/src/stream.rs) · [SiLogic capture flow](../src/ui/captures.rs) · [Live preview](../src/device/continuous/preview.rs) · [Saleae capture modes](https://www.saleae.com/support/logic-software/capturing-data/capture-modes)

## Protocol decoding

SiLogic ships three built-in decoders. The packet table holds up to 100,000 events per decoder. Decoding the visible time range or the A–B interval reaches later traffic, and full-capture search and **Export all matches** run beyond the table limit. The [decoder roadmap](protocol-decoder-roadmap.md) ranks the missing protocols and records which Rust libraries can handle them. Other gaps include resumable decoder checkpoints and a plugin and stacking interface. Stacking enables workflows such as UART to Modbus RTU or I²C to DS1307 register operations. [SiLogic decoder implementation](../silogic-capture/src/decode.rs) · [sigrok decoder catalog](https://sigrok.org/wiki/Protocol_decoders) · [PulseView decoder stacking](https://sigrok.org/doc/pulseview/unstable/manual.html#_decoder_stacking)

## Saved analysis

The local history remembers decoder settings for recorded captures. A `.slsession` file packs the capture with decoder mappings, channel aliases and ordering, bus groups with a display radix, bookmarks, A/B markers, and zoom. A second capture opens beside the first, with optional linked time, and a session saves both. [SiLogic history](../src/library.rs) · [Sessions](../src/session.rs) · [PulseView sessions and views](https://sigrok.org/doc/pulseview/unstable/manual.html#_session_saving_restoring) · [GTKWave trace and save-file options](https://gtkwave.github.io/gtkwave/ui/menu.html)

## Hardware and automation

SiLogic supports one digital analyzer model. Broader device coverage and analog or mixed-signal acquisition are gaps relative to sigrok. The SiLogic command line opens a capture or saves a screenshot through the GUI. Headless device discovery, capture, decode, and format conversion are missing. Sipeed documents scripted SLogic16U3 acquisition through its sigrok-cli plugin. [SiLogic command line](../src/main.rs) · [sigrok supported hardware](https://sigrok.org/wiki/Supported_hardware) · [sigrok-cli](https://sigrok.org/wiki/Sigrok-cli) · [Sipeed scripted capture guide](https://github.com/sipeed/sipeed_wiki/blob/main/docs/hardware/en/logic_analyzer/slogic_agent/readme.md)

## Ranked feature gaps

This ranking assumes SiLogic stays focused on debugging physical digital signals with the SLogic16U3. It weighs how often a gap blocks a capture, diagnosis, or handoff. Existing workarounds and implementation scope break close calls. The ranking was made at the baseline commit. Ranks 1–7 are implemented and ranks 8–12 remain open.

| Rank | Gap | Status | Why it sits here |
| --- | --- | --- | --- |
| 1 | **Raw VCD export** | [Milestone 1](#implementation-milestones) | Opens native captures to both GTKWave and PulseView, giving users access to tools SiLogic is still missing. Stream transitions from in-memory and indexed captures, preserve channel names and enabled inputs, and verify timing in both viewers. |
| 2 | **Trigger marker and jump** | [Milestone 2](#implementation-milestones) | Makes triggered captures immediately useful by showing where the event occurred. Carry the index the USB layer already returns through Save As and reopen. |
| 3 | **Waveform search and timing measurements** | [Milestone 3](#implementation-milestones) | Helps find short pulses, timing violations, and bus states in long recordings. Start with next and previous edge, edge snapping, and pulse width. Add multi-channel patterns, period, frequency, duty cycle, and edge counts. |
| 4 | **Decoding beyond the event limit** | [Milestone 4](#implementation-milestones) | Makes long recordings useful when the traffic of interest occurs after the first 100,000 events. Start with decoding and exporting a chosen time range, then support full-recording queries. |
| 5 | **Compound triggers** | [Milestone 5](#implementation-milestones) | Catches faults such as a short reset pulse while chip select is asserted. Add pulse-width and channel-state conditions before protocol-result triggers. |
| 6 | **Saved analysis sessions and bus traces** | [Milestone 6](#implementation-milestones) | Preserves channel aliases, ordering, bus groups and display radix, decoder mappings, named markers, and zoom. This saves setup time when repeating a bench test or handing off a capture. Side-by-side views would help compare runs. |
| 7 | **Live waveform preview** | [Milestone 7](#implementation-milestones) | Lets users verify probe connections and signal activity before stopping a recording. A preview should keep USB acquisition and disk writing responsive. |
| 8 | **More protocols, plugins, and decoder stacking** | [Open](protocol-decoder-roadmap.md) | Opens new debugging workflows and lets device-specific decoders build on UART, SPI, or I²C. |
| 9 | **Headless capture, decode, and conversion** | Open | Enables automated bench tests and repeatable exports. Sipeed's sigrok-cli plugin already provides an alternative for scripted capture on this hardware. |
| 10 | **Additional raw formats** | Open | Adds `.sr` export for sigrok sessions and raw CSV or packed binary for scripts. These extend the interoperability that VCD delivers first. |
| 11 | **More analyzers and mixed-signal capture** | Open | Widens the range of supported benches. Each new device or signal type adds integration and hardware validation work. |
| 12 | **HDL simulation trace import** | Open | Opens a separate simulation workflow with a richer signal model. VCD export already connects physical captures to GTKWave. |

Full HDL trace viewing is a separate milestone. To import VCD or FST faithfully, the viewer would need to represent irregular transition times, hierarchical signal names, vectors, and four-state values including `X` and `Z`. SiLogic's current capture model uses a uniform sample rate and up to 16 two-state digital channels. [SiLogic capture model](../silogic-capture/src/capture.rs) · [GTKWave HDL workflow](https://gtkwave.github.io/gtkwave/index.html)

## Implementation milestones

### 1. Raw VCD export

Use **File → Export waveform as VCD** for the entire capture or **Export A–B as VCD** for the marked interval. Interval export starts at zero with the actual state at A and uses B as the exclusive endpoint. Export runs in the background, walks changes in the selected packed or indexed data, and replaces the destination after a successful write. It uses the coarsest VCD time unit that represents the sample period exactly, with rounding to the nearest picosecond when necessary. Channel labels are made unique and VCD-compatible.

Simulated captures cover sparse inputs, simultaneous transitions, all three packed widths, indexed block boundaries, and corrupted blocks. GTKWave's VCD-to-FST and FST-to-VCD tools preserved the fixture's signals, timing, and final timestamp. The libsigrok 0.5.2 VCD importer also recovered the expected sample rate and all three two-channel samples from the A–B fixture. Export reports progress, preserves an existing destination on cancellation, and rejects timelines beyond the 64-bit timestamp range. [sigrok VCD format](https://sigrok.org/wiki/File_format%3AVcd)

### 2. Trigger marker and jump

Triggered captures show a marker in the waveform and overview. Click the overview marker, choose **Go to trigger** under Capture details, or press **J**. The jump zooms in from an overview and keeps closer zoom levels. **Zero at trigger** shows signed waveform and marker times, and **Set A at trigger** anchors a measurement or export at the exact trigger position. `SILOGIC5` stores the trigger sample position with the existing packed payload. Earlier captures still open, and captures without trigger metadata keep their existing file format.

Replay tests cover the USB trigger index. Capture tests reopen raw and compressed data with a trigger at the beginning, inside the data, and at the end of a 100% pre-trigger capture. They also reject a corrupt index. Trigger configuration and multi-event triggering remain separate from the saved marker.

### 3. Waveform search and timing measurements

Open **Find and measure signals** in the waveform toolbar. Edge navigation works in both directions. A multi-input condition specifies Any, Low, or High per pin, and repeated searches skip the current matching run. A/B markers snap near an edge on the clicked row. Measure A–B reports the fraction of the range spent high, rising and falling edges, complete pulse widths, and average clock frequency and period.

Search skips impossible regions using the waveform summaries and reads exact samples for candidate matches. The first search includes its start position. The clear action restarts search from marker A or the visible range, and cancellation stops indexed and memory searches between candidate regions. **Find pulse by width** searches in either direction for a complete high or low pulse within the specified limits and highlights the interval. A/B statistics count edges in the half-open range and can measure a complete pulse ending exactly at B. Simulated tests cover these boundaries, reverse and multi-input search, and pulses across an indexed block boundary. Sequence predicates remain open.

The headless screen profile measured 0.440 ms p95 for the stationary decoded view, 0.491 ms for a decoded pan, and 0.382 ms for a dense 16-channel pan with the search window closed.

### 4. Long-recording decode and export

The packet toolbar decodes the visible time range or the A/B interval, and can search the entire capture using the packet text and protocol filter. Range decode walks the earlier signal context to preserve protocol framing and only formats events that overlap the range. The table retains its bounded display limit. **Export all matches** streams CSV beyond that limit in timestamp order. Exports with multiple decoders use a temporary file beside the destination and merge with bounded memory. Equal timestamps retain decoder order.

A simulated SPI stream with more than 100,000 words verifies the table limit, a late time range, a unique match beyond the limit, and uncapped streaming. A second replay verifies timestamp ordering and ties across two decoders. Enter in the packet filter runs a full-capture search. The packet menu can cancel a decode or an uncapped export, and both CSV exports replace the destination only after a successful write. Resumable decoder checkpoints remain open.

### 5. Compound triggers

Trigger mode supports high and low pulse widths and an optional set of required levels on other enabled inputs. Widths are rounded inward to whole sample periods. A pulse triggers at its ending edge, where qualifying levels are checked. Enable **Hold through pulse** to require those levels throughout the pulse as well. A maximum of zero leaves the upper bound open.

USB replay covers short, overlong, unqualified, and accepted pulses split across transfers, including the ordering of pre-trigger and post-trigger data. **SPI word** triggers at the last sampling edge of a matching word, with configurable clock mode, bit order, and optional chip select. It uses the same clock-edge and bit-assembly logic as packet decoding. Replay covers a match split across buffers with pre-trigger history filling partway through the word. Physical validation with a driven SPI bus and triggers on UART or I²C results remain open.

### 6. Saved sessions, buses, and comparison

Use **Inspect → Analysis layout** to rename and reorder channels, add a bus with its bit order and display radix, or place a named bookmark. **File → Save analysis session** packs the capture, layout, decoder mappings, A/B markers, and current zoom into one `.slsession` file. Indexed traces reopen directly from the session, and VCD export uses the configured channel aliases. **File → Compare with capture** opens a second waveform with independent navigation.

A simulated indexed recording was reopened after deleting its original file and exported back to the same native bytes. A macOS render confirmed restored channel ordering, aliases, bus values, bookmarks, and timing markers. **Link time** synchronizes panning and zooming across sample rates using each waveform's time origin. Dense bus views continue showing stable values after a burst. Saving an open comparison packs both captures and their views into one session, including the link setting and trigger-relative time. Earlier single-capture sessions still open.

### 7. Live waveform preview

Continuous capture shows about a quarter second of recent signals. **Live preview** switches between the recording view and the previous capture. **Freeze preview** holds the displayed waveform while acquisition continues. Shaded bands show activity inside a display bin. The disk writer reuses its existing waveform summaries, publishes at about 10 Hz, and keeps a bounded 512-bin window. The preview mesh is reused between updates.

Replay tests cover short pulses, wraparound, a partial final block, and rendering at a narrow width. When a disk block would take over 50 ms to fill, the acquisition thread publishes a bounded preview from the first USB transfer. Two four-input 5 MS/s hardware smoke tests produced a first preview in 8–21 ms, compared with 231 ms in the previous review. The 16-input 100 MS/s smoke tests reported 11–12 ms. All recordings saved successfully. A 4 GiB synthetic replay maintained a 400 MB/s feed. Live zoom, continuous decoding, and a sustained maximum-rate test on the physical analyzer remain open.

### 8. Decoder framing and incomplete transfers

UART detects breaks and truncated frames and follows back-to-back frames with
modest transmitter clock drift. I²C decodes acknowledged 10-bit addresses
through a repeated-start read and identifies incomplete or ambiguous bytes.
SPI reports partial words in the packet table, waveform, and CSV. The shared
SPI clock logic requires chip select to stay active across the sampling edge.
Replay covers indexed block boundaries, all four SPI clock modes, sparse pin
mappings, and UART inversion, parity, and stop bits. [Decoder sources and replay tests](../silogic-capture/src/decode/)

The built-in example produced byte-identical packet CSV. On an Apple M1 Pro
with Rust 1.99.0 and the development profile, the median export time for
250,000 SPI packets went from 68.97 to 68.73 ms. At 500,000 packets it went
from 171.56 to 169.08 ms. Both cases used 25 samples per build. Across five
interleaved runs of 240 frames per build, CPU frame p95 while panning the
decoded capture went from 0.554 to 0.537 ms. Drawing and tessellation made
989 allocations per frame in both builds.

Run `cargo test --locked -p silogic-capture profile_packet_csv -- --ignored --nocapture`
and `cargo test --locked --bin silogic profile_screen_drawing -- --ignored --nocapture`.
