# Protocol decoder roadmap

All entries are open. The ranking estimates how often these protocols come up
on a general embedded bench. It uses logic-analyzer catalogs as a guide.
SiLogic currently decodes UART, I²C, and SPI. [SiLogic decoders](../silogic-capture/src/decode.rs) · [Saleae analyzer catalog](https://www.saleae.com/support/protocol-analyzers/supported-protocols/supported-protocols) · [sigrok decoder catalog](https://sigrok.org/wiki/Protocol_decoders)

## Rust library assessment

**Trial `uiharu` for the complex wire decoders.** HSync uses this Apache-2.0
engine for passive captures. It accepts bit-packed blocks, produces
sample-indexed events, and supports stacking through bounded queues. Its
decoder tests and waveform generators give the trial a starting point. The
published version reviewed is 0.1.0, and minor releases can change the API.
The trial should confirm support in the selected release and measure replay
performance in SiLogic. [Engine API](https://docs.rs/uiharu/latest/uiharu/) · [Decoder catalog](https://docs.rs/uiharu-protocols/latest/uiharu_protocols/) · [HSync integration](https://github.com/HalfSweet/HSync/tree/main/uiharu) · [Release policy](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/releasing.md)

**Use smaller libraries where SiLogic already recovers the bytes.**
`modbus-core` 0.2 has hardware-independent RTU request and response parsers.
Oxide’s `pmbus` has command and value definitions tested in its source tree.
Both have a useful boundary downstream of existing decoders. The main risks
are passive frame classification for Modbus and device-specific value formats
for PMBus. SiLogic can implement small clocked or pulse-width decoders directly
if `uiharu` would be their only new dependency. [Modbus RTU API](https://docs.rs/modbus-core/latest/modbus_core/rtu/index.html) · [Oxide PMBus library](https://github.com/oxidecomputer/pmbus)

The `crc` 3.x catalog and byte-oriented API are reusable for checks such as
1-Wire ROM CRC and SMBus PEC if both need a shared implementation. The wire
decoders still determine which bytes or bits each check covers. [CRC API and algorithms](https://docs.rs/crc/latest/crc/)

## Ranked backlog

| Rank | Protocol | First scope and recommendation |
| --- | --- | --- |
| 1 | Classical CAN / CAN FD | **Trial `uiharu`.** Its passive decoder documents standard and extended IDs, bit stuffing, CRC and ISO CAN FD rate switching. Validate against transceiver RXD captures. `socketcan` consumes controller-decoded frames. `can-dbc` is a candidate for later signal names, scaling, and units. [Wire decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/can.md) · [SocketCAN](https://docs.rs/socketcan/latest/socketcan/) · [DBC parser](https://docs.rs/crate/can-dbc/latest) |
| 2 | SWD | **Trial `uiharu`.** Validate line reset, request, turnaround, ACK, data and parity on SWCLK/SWDIO. `probe-rs` is an established active debug stack and a reference for transfer semantics. [Passive SWD decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/swd.md) · [probe-rs](https://github.com/probe-rs/probe-rs) |
| 3 | USB low/full speed | **Trial `uiharu`.** Start with D+/D− packet recovery at 1.5 and 12 Mbit/s and preserve stuffing, PID and CRC errors. The engine also groups packets into transactions. Packetry is an independent reference for transaction interpretation from captured packets. [USB decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/usb.md) · [Packetry](https://github.com/greatscottgadgets/packetry) · [Cynthion speed guide](https://cynthion.readthedocs.io/en/latest/tutorials/usb_analysis.html) |
| 4 | JTAG | **Use `uiharu` if the trial succeeds.** Start with TAP transitions, reset and IR/DR shifts. SiLogic can implement the TAP state machine and shifts directly as a fallback. `probe-rs` drives a probe and can serve as a reference. [JTAG decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/jtag.md) · [probe-rs](https://github.com/probe-rs/probe-rs) |
| 5 | Modbus RTU | **Stack on SiLogic UART and trial `modbus-core`.** Delimit frames from UART timing and silent intervals. Feed candidate frames to its request and response parsers and preserve ambiguous direction on a single line. `uiharu` also offers a UART-to-RTU stack if adopted. [RTU API](https://docs.rs/modbus-core/latest/modbus_core/rtu/index.html) · [Modbus serial specification](https://www.modbus.org/modbus-specifications) · [uiharu Modbus decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/modbus-rtu.md) |
| 6 | I²S / PCM | **Implement clocked PCM extraction in SiLogic, or use `uiharu` once integrated.** Start with I²S and left/right-justified stereo, using BCLK and word select. `hound` can write WAV from decoded PCM if audio export is added. [I²S decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/i2s.md) · [Hound WAV writer](https://docs.rs/hound/latest/hound/struct.WavWriter.html) |
| 7 | Dual/Quad SPI flash | **Trial `uiharu` for a known flash family.** Validate opcode, address, dummy clocks and data across lane changes with a Winbond-style NOR device. Extend the command tables from device data sheets. `spi-flash` is an active driver with parameter discovery and serves as a reference. [QSPI flash profile](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/qspi-flash.md) · [SPI flash driver](https://docs.rs/spi-flash/latest/spi_flash/) |
| 8 | LIN | **Stack on SiLogic UART.** Use break timing, sync, protected ID, and classic/enhanced checksum. The `lin-bus` 0.4 helpers are reusable if expanded LIN support justifies a dependency. The small parity and checksum routines are reasonable to implement locally. `uiharu` also offers LIN over UART events. [LIN frame helpers](https://docs.rs/lin-bus/latest/lin_bus/) · [uiharu LIN decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/lin.md) |
| 9 | 1-Wire | **Use `uiharu` if integrated.** It covers reset, presence, slots, ROM commands and DS18B20 interpretation. For a native first pass, implement pulse and slot timing and validate ROM CRC before adding device-specific decoding. [1-Wire decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/onewire.md) · [DS18B20 data sheet](https://www.analog.com/en/products/DS18B20.html) |
| 10 | SMBus / PMBus | **Stack on SiLogic I²C and trial Oxide’s `pmbus` for value interpretation.** Keep transaction framing, repeated starts and packet error checking (PEC) in SiLogic. Trial generic and device-specific command/value decoding with captured transactions. The Rust library uses generated device definitions and is MPL-2.0. [Oxide PMBus library and tests](https://github.com/oxidecomputer/pmbus) · [SMBus specifications](https://www.smbus.org/specs/) |
| 11 | WS281x / NeoPixel | **Implement in SiLogic, or use `uiharu` once integrated.** Decode pulse widths and reset gaps with explicit RGB/RGBW profiles. `uiharu` documents WS2812B-class and SK6812 support. [WS281x decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/ws281x.md) |
| 12 | USB-C Power Delivery | **Trial `uiharu`.** Start with CC-line BMC, ordered sets, CRC, message headers and power objects. Confirm the capture front end preserves CC transitions. `usbpd` 3.0 is a device stack with message and PDO parsing that can be evaluated independently for payload interpretation. [CC-line decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/usb-pd.md) · [usbpd message source](https://docs.rs/usbpd/latest/src/usbpd/protocol_layer/message/data/mod.rs.html) |
| 13 | SD / SDIO | **Trial `uiharu` for SPI-mode SD and native SDR SD.** Verify command/response correlation and one- and four-bit native data with per-lane CRC. Its native profile lists SDIO data as a gap. Add SDIO framing when needed and evaluate `sdio` 0.5 for response and register fields. [Native SD profile](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/sd-native.md) · [SD/SDIO response types](https://docs.rs/sdio/latest/sdio/) |
| 14 | MDIO | **Implement in SiLogic, or use `uiharu` once integrated.** Clock Clause 22 and 45 frames from MDC and keep Clause 45 address tracking above frame decode. The passive library already covers both frame formats. [MDIO decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/mdio.md) |
| 15 | Clocked parallel bus | **Implement in SiLogic.** Read selected pins in user-defined bit order on a selected clock edge, with an optional qualifier. The existing capture model supplies edge skipping and packed values. `uiharu` is an alternative if the shared engine is already in use. [Capture API](../silogic-capture/src/capture.rs) · [Parallel decoder](https://github.com/HalfSweet/HSync/blob/main/uiharu/docs/protocols/parallel.md) |

## Implementation order

1. Trial CAN FD and USB low/full speed through the same adapter to `uiharu`.
   Convert bounded blocks from SiLogic’s sample-interleaved layout to the
   engine’s per-channel bit packing. Compare event fields and sample ranges
   against independent fixtures from in-memory and indexed captures. Verify
   sparse pin maps, bad frames, truncated captures, and block boundaries.
   Measure conversion cost, replay throughput and peak memory. Check
   cancellation and time-range decode on a long indexed capture. If the
   adapter fits, use it for CAN, SWD, USB and JTAG. The fallback is native
   Classical CAN and SWD with upstream implementations as references. [LogicBlock layout](https://docs.rs/uiharu/latest/uiharu/) · [SiLogic sample layout](../silogic-capture/AGENTS.md#rules)
2. Add Modbus RTU as the first stack on timestamped UART events. Use typed
   byte, break and error data for this stack and for LIN. Do the equivalent
   with address, data, ACK and transaction boundaries for SMBus/PMBus over
   I²C. Keep event presentation in the existing inspector, search and CSV
   paths. [Headless capture and decoder invariants](../silogic-capture/AGENTS.md)
