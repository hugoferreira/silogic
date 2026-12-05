# SiLogic mechanics

SiLogic uses an original desktop interface. The reference's arm64 launcher delegates to Electron at `0x100000460` (evidence `ev_7bb8dd3df7ee1db765b021c9aac3f033ab0f5d93feffd946ea340fa77915f5ae`). Its renderer source map identifies the JavaScript navigation code. Protocol behavior comes from the analyzer libraries' arm64 functions. Ghidra failed to start during this investigation, so the native findings below use the built-in ARM64 lifter and nearby setting strings. References are function addresses within the named module.

| Behavior | Value or rule | Source and SiLogic behavior |
| --- | --- | --- |
| Keyboard zoom in and out | View duration × 0.5 or × 2, about the center | Renderer `useInteraction.ts:797–800`. Zoom buttons use the same ratios. |
| Wheel zoom | Base 2, with signed wheel points divided by 120 in the exponent | Renderer `useInteraction.ts:262–282,835–840` and `defaults.ts:22`. SiLogic normalizes egui events to its point coordinates, zooms about the pointer, and adapts the input direction to egui. |
| Physical wheel sensitivity | 0.5× | Renderer `useInteraction.ts:838`. SiLogic identifies line-based wheel events as physical wheel ticks. |
| Fine wheel sensitivity | 0.1× with Shift | Renderer `useInteraction.ts:262`. |
| View-history grouping | 300 ms after the last change | Renderer `useViewHistory.ts:15–19` and `HistoryEntry.ts:21–24,48–63`. SiLogic groups wheel movements, then restores the previous or next time view. |
| UART data sampling | First data bit at 1.5 bit periods from the start edge, remaining data bits 1 period apart | Serial analyzer `0x14b8` and `0x1810`. The clock helper `0x3c50` computes sample rate divided by baud and `0x3c6c` advances by a multiplier. SiLogic checks the start bit and reports parity and framing errors. |
| SPI word decoding | Configurable clock polarity and phase, optional chip select, bit order and word length | SPI analyzer `0x160c` and `0x1868` with settings-string references at `0x45ec` and `0x4608`. SiLogic samples MOSI and MISO on the configured clock edge only while selected. |
| I²C byte decoding | 8 data bits followed by one ACK/NACK bit | I²C analyzer `0x16e8`, which initializes an 8-bit builder and handles acknowledgment separately. SiLogic displays start, repeated start, address and direction, data, ACK/NACK and stop. |
| Digital overview and dense views | Preserve visible activity at subpixel scales | Renderer `stripChartRender/waveform/render.ts` maps view ranges into rendered samples. SiLogic's implementation uses a hierarchy of AND/OR sample summaries so brief transitions are represented per displayed pixel. |

UART looks for an early start edge after the last stop-bit center when the
line is active at the nominal frame boundary. A continuous active interval of
at least one configured frame is reported as a break. A capture that ends after
a confirmed start but before the last stop-bit sample reports a truncated frame.
[UART timing](https://onlinedocs.microchip.com/oxy/GUID-A9964E93-D46C-42E6-98D2-4ED783ABB2CE-en-US-2/GUID-01CFD686-A5C5-47BC-8B5B-5802C49307B6.html) · [Break behavior](https://onlinedocs.microchip.com/oxy/GUID-3AFF556D-77AD-488F-9A04-CD7AAB8F7DBC-en-US-1/GUID-014F890B-24F1-454F-90D7-8AA73E6A71CD.html)

I²C carries an acknowledged 10-bit address across a matching repeated-start
read and clears it on STOP or a different address. A START or STOP during
SCL high consumes its setup rise, so a STOP after eight complete clocks does
not invent a ninth ACK clock. A captured SDA transition simultaneous with
an SCL rise is reported as ambiguous, and decoding resumes on the next START.
[NXP I²C specification, sections 3.1.3–3.1.11](https://www.nxp.com/docs/en/user-guide/UM10204.pdf)

SPI samples only while chip select remains active across the sampling edge.
This rule also applies to software SPI word triggers. If chip select ends or
the capture stops partway through a word, the decoder reports the received bit
count and leaves the MOSI and MISO values blank.
[SPI timing reference](https://support.microchip.com/s/article/Debugging-SPI-problems-in-PIC32-devices) · [Shared clock logic](silogic-signal/src/spi.rs)

SiLogic groups crowded transitions separately for each channel. A run of four or more marks spaced about two display points apart or closer forms a shaded activity band. Adjacent columns with unresolved changes also form a band. Readable steps and isolated short pulses remain visible, and zooming in reveals individual edges as their spacing increases.

The volume limits here are SiLogic choices. Timer and Trigger captures are bounded to 64 million samples, decoder output to 100,000 packets per decoder, and view history to 100 entries. The generated example is separate from acquired recordings.

The `slogic-usb` Rust crate discovers the SLogic16U3 at USB VID `0x359f` and PID `0x3031`, claims interface 0, and queues bulk reads on IN endpoint `0x82`. When macOS or Linux leaves the analyzer unconfigured, the crate selects the configuration that advertises the capture endpoint before claiming it. The attached analyzer reproduced the missing-interface error at configuration 0 and advertised the capture interface in configuration 1. The crate selects the 4-, 8-, or 16-channel bank covering the highest selected physical input and programs the bank, sample rate, shared threshold, and normal capture mode via the AUX mailbox. Rates follow the bank, host, and negotiated USB speed. The threshold DAC code is the nearest integer to `V × 1024 / (3.33 × 2)`.

Each acquisition skips the four-byte device prefix and keeps the wire data packed as low-nibble-first samples in 4-channel mode, bytes in 8-channel mode, or little-endian words in 16-channel mode. Timer capture copies whole blocks, and software triggers keep their pre-trigger history in a packed ring. The waveform index combines samples directly from the packed data. The sample payload uses 0.5, 1, or 2 bytes per sample, respectively. The attached analyzer returned the requested counts for timer captures in all three channel modes before the packing change, including 2,000,000 samples at 100 MS/s in 16-channel mode. Tests exercise the updated stream with simulated USB transfers.

Timer and Trigger saves use the `SILOGIC3` header, or `SILOGIC5` when the capture has a trigger position, which is stored with the packed payload. SiLogic samples evenly spaced regions of a finished capture to decide whether a checksummed, lossless Zstandard frame will save space. Captures that are mostly noise can be written as packed bytes with a CRC32 checksum. SiLogic can still open the older `SILOGIC1` and `SILOGIC2` files and import `.sr` files. Compression runs after acquisition and trades CPU time for fewer bytes written.

On this Mac, an optimized replay of eight million synthetic samples per mode reduced the patterned test files from 16.0 MB to 0.29, 0.59, and 1.17 MB for 4, 8, and 16 inputs. The 16-input noise test used 16.0 MB and added five format and checksum bytes relative to the previous file. Every sample was compared after reopening these files. For the 4-input replay, the median time to collect the simulated USB buffers fell from 2.25 ms to 0.07 ms across three runs. This measures sample processing in memory. Sustained USB throughput on a physical analyzer remains unverified for this change.

The normal desktop build optimizes the sample-packing and native Zstandard code. The save path reuses the compressibility probe's codec and output buffer when writing the frame. Eight synthetic fixtures produced byte-identical files before and after the change. On this Mac, the median of seven warmed saves of a patterned 16 MB payload fell from 73 ms to 14 ms in the normal build, with the same 1,173,202-byte file.

### Drawing and frame pacing

The macOS window coalesces repaint requests and services them on display refreshes. On a display above 120 Hz it uses a whole-number refresh interval that keeps the redraw rate at or below 120 Hz. The display clock stops after a short idle period. Systems without a working display clock use the software limiter with an 8,333,334 ns minimum interval between redraw starts.

The waveform reuses the last view's stroke mesh and the capture overview mesh, and keeps one reusable array of column summaries. Dense summaries are aligned to sample time and slide across the viewport during a pan. Moving vertical edges keep their fractional screen positions and a one-pixel antialiased fringe. Panning, changing capture, resizing, scrolling channels, and changing the display scale refresh affected geometry.

On this Mac, the full-window egui profile measured 240 frames per case at 1,352 × 816 points and 2× display scale, after warming the caches. Times include widget layout, drawing, and tessellation. Allocation volume measures bytes requested from the Rust allocator per frame.

| View | 95th percentile time before → after | Allocation per frame before → after |
| --- | --- | --- |
| Pointer moving over a stationary decoded trace | 0.617 → 0.423 ms | 2,027 → 1,779 KiB |
| Panning a decoded trace | 0.643 → 0.504 ms | 1,718 → 1,495 KiB |
| Panning a dense 16-channel trace | 0.520 → 0.435 ms | 1,307 → 1,114 KiB |

The first native check measured the software cap with vertical sync disabled. It did not replay interaction or measure the timing of completed zoom and pan frames. The follow-up replay fed wheel zoom and horizontal pan events into the native app with vertical sync enabled on this 120 Hz display. Across three replays per build with 300 measured frame intervals each, gaps over 12.5 ms fell from 60 to 48. The zoom median was 9.97 → 8.37 ms and the pan median was 9.40 → 8.52 ms. This measures completion of native redraws through buffer swap. Reproduce the headless egui profile with `cargo test --locked --offline profile_screen_drawing -- --ignored --nocapture`.

### Continuous acquisition

Continuous mode starts the regular USB sample stream and runs until Stop or a recording fault. Six USB reads stay queued while a separate writer consumes a 32 MiB pool of reusable packed buffers. The acquisition thread copies samples into the pool without waiting for disk I/O. If the writer falls behind, acquisition stops and the file is marked interrupted. Stop flushes the queued blocks and the final partial block. Closing the window during acquisition requests Stop and waits for the save.

The footer updates the continuous recording counters about ten times per second through setup, recording, and saving. Buffer memory includes allocated USB transfers, the reusable sample pool, and the writer's compression and index workspace. Disk is the filesystem's allocation for the current recording and temporary recovery reserve. The tooltip gives exact bytes, the logical recording file size, and the packed sample bytes waiting to be written. When allocation is unavailable, the footer labels the logical file size directly.

Continuous recordings use `SILOGIC4`. Each block holds up to 512 KiB of packed samples, with a CRC and a choice of independent Zstandard compression or the original packed bytes. Compressed index pages are written to the same file, with an initial checkpoint after the first block and subsequent checkpoints every 64 MiB of packed input. If a write fails, the writer tries to seal and save the last complete checkpoint. The application opens external indexed captures in place and copies the file in bounded chunks for Save As.

Opening a recording reads the index pages. Their summaries describe blocks of 1,024 samples and feed a hierarchy for wide pans and zooms. At coarse scales a pixel can include activity from a neighboring partial summary. Zooming in and using cursors or decoders reads exact samples from a bounded cache of up to 12 blocks. Decoders share the index and have their own cache, and changing the capture or decoder settings ends outdated decoding jobs.

The normal build replayed 4 GiB of synthetic packed input at 400 MB/s on this Mac and sealed the file 9 ms after the final input block. A separate 4.10 GiB file containing compressed signal patterns and raw noise opened in 3.9 ms with a warm filesystem cache. Across seven zoom levels and 60 renderings per level, the 95th percentile CPU time for drawing and tessellating the waveform ranged from 1.65 to 4.86 ms. The larger peak resident set of the two test processes was 61 MiB. In the first normal-build run, noisy writes reached 251 MB/s and the replay exceeded its buffers. Optimizing the checksum code as well as egui and its drawing code brought recording and navigation within the measured targets. These tests replay packed USB data in software and leave sustained recording on a physical analyzer unverified.

Reproduce the measurements with `cargo test --locked --offline --bin silogic profile_large_recording -- --ignored --nocapture` and `cargo test --locked --offline --bin silogic profile_continuous_pipeline -- --ignored --nocapture` from the Cargo project. Each test temporarily writes about 4.1 GiB.

### October 2026 firmware review

The supplied `LA_15K_U3_V3-202610230557.bin` is 471,156 bytes and has SHA-256 `7bb7e239fd1aaa2895099095c18bfcf6d187a660f0b704834b10054070998bd6`. Its first 36 bytes match both images in the earlier physical flash backup, including `de de de de` at offset `0x18` and `a5 db` at `0x22`. From `0x24` onward its size is a multiple of 16 and some aligned blocks repeat many times. Craft Anything's scan recognized no executable or compression region. Together with Sipeed's factory description of encrypted gateware, the byte patterns indicate an encrypted FPGA configuration image. The exact build's register map and optional capabilities remain unverified. Craft Anything evidence `ev_8541ab942516b0361a2afe0b6af44e511365dbe36fdebf32a8e9c3e7fed36691`.

| Behavior | How the Rust connection uses it | Evidence |
| --- | --- | --- |
| AUX acknowledgment at `0x000c` | Requires ready bit 16, the requested selector in the low byte, and an adequate logical byte count in bits 15:9. Reads and writes are still four bytes wide. Verification compares the data bytes, and configuration accesses only `0x0010` and `0x0014`. | SLogicWeb protocol notes report measured lengths of 2, 8, 2 and 1 bytes for the four acquisition selectors. |
| Clock and capture control | A new AUX selector 2 request verifies that the rate took effect. The clock search uses slots 0 and 1, with a divider of at most 255. Start and stop are checked at `0x0004` and retried when the value does not take. | SLogicWeb protocol and hardware notes §§8.9, 8.11, 8.13. The eight-bit divider and control readback were measured on another U3 unit. |
| Capture status at `0x0008` | Only writes bit 1 to clear a prior FIFO overflow. The crate rejects a finished capture if overflow or internal error is reported. A clear ready bit is accepted, and a stalled optional status read leaves capture available. | SLogicWeb hardware notes §8.4 and register status decoder. |
| Optional hardware sample limit | AUX selector `0x04` is described as a hardware stop limit. Available measurements of the unit and offset cover the 32U3. SiLogic continues counting samples in the host on the 16U3. | SLogicWeb hardware notes §8.9. |
| Later diagnostics | **Device → Info** reads die temperature at `0x0048` and debug state at `0x004c` while the analyzer is idle. On firmware that reports diagnostics, the panel also shows readback at `0x0018`, `0x001c` and `0x0020`. The diagnostics path uses read-only USB transfers. | SLogicWeb SLogic16U3 protocol notes and 2026-11-13 measurement on build `202610300413`. |

SiLogic checks the temperature validity bit and samples the conversion counter
twice, 60 ms apart, before displaying the signed quarter-degree reading. A
valid sample with a stationary counter appears as **No new reading**.
On the connected unit with USB device revision `0.02`, all five diagnostic
registers read zero across the probe, while the AUX register returned
`0x00010205`. The Info panel shows **Unavailable** for its temperature.

- [SLogic16U3 product documentation](https://wiki.sipeed.com/hardware/en/logic_analyzer/slogic16u3/Introduction.html)
- [Sipeed USB register protocol and sample packing](https://github.com/sipeed/SLogic/blob/main/build/docs/slogic-protocol.md)
- [SLogic16U3 sample-rate table](https://github.com/sipeed/libsigrok/blob/slogic-dev/src/hardware/sipeed-slogic-analyzer/slogic/slogic16u3.c)
- [Sipeed SLogicWeb register notes](https://github.com/sipeed/SLogicWeb/blob/dadc41a7293c5f4ae6b59f657f20cb41e9005139/docs/PROTOCOL-SLOGIC16U3.md)
- [Sipeed SLogicWeb device measurements](https://github.com/sipeed/SLogicWeb/blob/dadc41a7293c5f4ae6b59f657f20cb41e9005139/src/device/NOTES.md)
