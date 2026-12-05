# SiLogic UI improvements roadmap

The GitHub Pages screenshots show a recurring problem. The waveform can display the built-in example while the connected device panel shows settings for the next acquisition. Both sets of values look current. SiLogic needs to make it clear what data is on screen, what the next capture will do, and which data a tool is acting on.

This roadmap records the visual audit of the seven screenshots published in `26f261f`. The continuous preview uses synthetic input, the comparison uses a delayed reference, and the device screenshot redacts the serial number. The findings describe the visible states. Check existing menus, tooltips, and shortcuts before changing a workflow.

## 1. Clarify workspace and capture context

[Bench bring-up overview](silogic.png) · [Continuous preview](screenshots/live-preview.webp) · [Linked comparison](screenshots/linked-comparison.webp)

- **The capture source is too quiet.** `Bench bring-up` sits in a dropdown, and `Example capture` appears in small footer text in several views. The bright connection badge can make the example look like live data.
- **Three kinds of rate and channel information compete.** The waveform shows `8 ch · 12 MHz`, while Device shows `16 selected`, `100 MS/s`, and `max 200 MS/s`. The loaded capture, next capture, and hardware ceiling need distinct labels and locations.
- **Connection gets more emphasis than the main action.** `Start capture` is quieter than the green connection badge. The Device card and, in the overview, the footer repeat the same connection state.
- **Panel boundaries compete with content.** Toolbars, panels, cards, rows, and controls use similar dark surfaces and outlines. This adds visual weight while giving weak cues about what belongs together.
- **Secondary text is easy to miss.** Axis labels, metadata, inactive tabs, and footer instructions are small and muted. Live mode dims useful readouts along with controls that are locked.
- **Control styling and color are inconsistent.** `Info` and `Scan USB` look like buttons. `All`, `Clear`, `Analysis layout…`, and `Refresh` resemble plain text. Teal signals connection, active tabs, selection, and trace identity.
- **Space allocation is uneven.** The Inspector has unused space while comparison waveforms are narrow. In the overview, the packet table clips a row at the bottom and gives little indication that more rows are available.

**Acceptance checks.** With the analyzer connected and an example or saved capture open, a user can identify the displayed source, the next capture configuration, and the applicable hardware ceiling at a glance. Check primary actions, value legibility, and panel boundaries at normal and narrow window sizes. Confirm that partial table rows and off-screen content have a clear navigation cue.

**Implemented.** The window names the displayed capture, Device labels the next capture and its bank ceiling, and the main action has primary styling. The sidebar can give its space back to the waveform. Scrollbars remain visible where content overflows. Verified the connected example and a reopened comparison in the native renderer, and checked source and sidebar controls at 900 × 655 in the egui test. The screen profiler measured 0.510 ms stationary, 0.533 ms during decoded pan, and 0.455 ms during dense 16-input pan at p95.

## 2. Make the waveform easier to read and navigate

[Bench bring-up overview](silogic.png) · [Timing markers](screenshots/timing-markers.webp) · [SPI packets](screenshots/spi-packets.webp)

- **The overview is an indistinct activity strip.** The viewport outline stands out, but the nearly identical teal marks make it hard to tell what activity you are navigating toward.
- **Some toolbar icons are ambiguous.** Zoom in and out are recognizable. The four-corner icon and magnifier are less obvious, especially when the adjacent `Measure` control opens `Find and measure`.
- **Time labels lack context.** The toolbar’s `466.667 µs` could mean viewport span, total duration, or selection length. The SPI view clips its rightmost axis tick.
- **Activity bands can be mistaken for actual levels.** At wider zooms, some traces become solid colored blocks with little indication that these summarize transitions.
- **Protocol annotation formatting changes at wide zoom.** Values such as `59`, `48`, and `00` lose the `0x` prefix shown when zoomed in. Crowded annotations shrink to slivers with little visible meaning.
- **Signal identity relies on small labels and color.** Neighboring traces use similar hues. Reuse of the palette for decoder lanes can imply a mapping before the user has checked the labels.
- **Gesture help is far from the plot.** Pan, zoom, and range controls are described at the far right of the footer. `Shift-drag for range` leaves its purpose and relationship to A and B unclear.

**Acceptance checks.** Use the overview to find a specific burst and zoom from a full capture to visible edges. Across zoom levels, the user can distinguish summarized activity from actual levels, identify the radix of visible decoder values, and tell viewport span from capture duration and selected range. Check time labels at both edges of the plot and with 16 channels displayed.

**Implemented.** The overview shows activity per input and names changing inputs on hover. The plot explains activity shading, labels its visible span, and keeps edge ticks inside the ruler. Decoder lanes identify hexadecimal values and show the complete event on hover. Fit, Find, and gesture help sit alongside the plot. Reviewed the native demo with the analyzer connected and tested endpoint ticks at a 545-point plot width. Decoded stationary and pan render times were 0.481 and 0.537 ms p95. Dense 16-input pan was 0.400 ms p95.

## 3. Make device setup and trigger conditions explicit

[Bench bring-up overview](silogic.png) · [Pulse trigger](screenshots/pulse-trigger.webp)

- **The connector diagram has small, crowded targets.** The hint directs users to click the number, while the socket looks clickable.
- **Pin state is hard to scan.** Selected inputs, available inputs, and non-input pins share a similar treatment. The total count is clear, while verifying the selection pin by pin takes effort.
- **Input selection and hardware bank are easy to conflate.** `8 selected` and `8-ch mode` sit on one line without explaining how the bank is chosen or why it limits the available rate.
- **The trigger is spread across fields.** Understanding the pictured condition requires combining `D7`, `High pulse width`, `500 ns`, `2000 ns`, and the qualifier. There is no single visible summary of what will fire it.
- **An active qualifier is hidden by default.** `Qualifying inputs (1)` indicates a condition exists, but the required input and level stay out of sight. That matters when troubleshooting a trigger that has not fired.
- **Pre-trigger history is expressed only as a percentage.** `25%` and `20 ms` appear independently. The user has to compute the time on each side of the trigger.
- **Longer configurations run off the bottom.** The capture-size summary visible in Timer mode falls below the Trigger viewport, with little indication of more content.
- **The action gives little indication of what happens next.** `Start capture` has the same label for Timer and Trigger, leaving the user to remember whether it records immediately or arms a condition.

**Acceptance checks.** Configure a high pulse on D7 from 500 ns to 2,000 ns with one qualifier and a 20 ms capture at 25% pre-trigger. Before arming, the user can read the complete condition and identify the 5 ms of history and 15 ms after the trigger. Try sparse selections with different highest pins and check that the available rates explain which bank each selection uses. Confirm the capture summary stays discoverable at shorter window heights.

**Implemented.** The pinned summary shows the capture size, trigger condition, active qualifiers, and time before and after the trigger. The primary action distinguishes arming a trigger from starting a recording. The rear connector uses checkmarks for selected sockets, and the setup identifies the highest selected pin and the corresponding hardware bank. The 288-point summary test verifies the D7 pulse with D6 low and the 5 ms/15 ms split. The native render verified the connector and the pinned Timer summary with the analyzer connected.

## 4. Give continuous recording a dedicated status area

[Continuous preview](screenshots/live-preview.webp)

- **Recording status is split across the screen.** `Stop capture` is prominent, while elapsed time, buffer memory, and disk use sit in a small footer at the opposite edge.
- **The preview window and elapsed time are easy to confuse.** The plot ends at `251.658 ms`, which also appears in the footer. The view leaves the preview’s duration and position in the recording implicit.
- **Freeze semantics are easy to miss.** The small `Freeze preview` control gives no nearby explanation that disk recording continues while the waveform is held.
- **Locked setup still consumes the full sidebar.** Dimmed controls occupy much of the right column. The visible recording status offers no destination or stream-health indicator.
- **The preview loses channel and time context.** It shows `D0`–`D15` and endpoint times. Identifying a signal by purpose or estimating when an event occurred requires more work than in the saved view.

**Acceptance checks.** During synthetic replay, verify that live, frozen, and stopped states are distinguishable. While the preview is frozen, show continued recording progress and confirm that samples are still written. Check the preview time window, elapsed time, output destination, and available health indicators from the recording view. Verify behavior with all 16 inputs and exercise the same status transitions on hardware when available.

**Implemented.** Recording has its own sidebar with recorded time, samples written, pending writes, memory, file allocation, and destination. The preview has intermediate time ticks and can reuse names from the previous capture by physical pin. Native renders cover live and frozen 16-input views. The freeze test advances the written sample count while the displayed snapshot stays fixed, then resumes and clears it on stop. The `profile_continuous_pipeline` dev-profile test on Apple M1 Pro sustained 400.0 MB/s before and after over 4 GiB of synthetic replay. The `live_preview_records_on_connected_analyzer` smoke test reopened recordings at 5 MS/s with four inputs and 100 MS/s with 16 inputs. First-preview times were 17 and 9 ms before and 19 and 13 ms after, respectively.

## 5. Separate search from measurement and expose the result

[Timing markers](screenshots/timing-markers.webp) · [SPI packets](screenshots/spi-packets.webp)

- **The floating tool obscures the Inspector.** `Find and measure` covers the tab strip and capture details, leaving fragments visible behind it.
- **The measurement result sits below three other workflows.** Edge navigation, pattern search, and pulse search come before the A–B result even when measuring is the current task.
- **The measured channel is weakly identified.** The result says `D2`, the waveform says `D2 I²C SCL`, and the range shades every row without emphasizing the measured one.
- **Marker endpoints get lost among annotations.** The small `A` and `B` labels sit in the decoder area. Results show each timestamp but omit the elapsed A–B duration.
- **The range fill competes with the data.** The broad brown tint draws attention across all channels, including unrelated traces.
- **Pattern controls look like removable chips.** `D0 ×` gives little indication of its current state or what the next click does, despite the instruction explaining the Any, Low, and High cycle.
- **Disabled search buttons leave the next step implicit.** `Previous match` and `Next match` are dimmed without explaining which condition needs to be defined.
- **Statistic labels leave the interpretation to the user.** `Clock` includes both frequency and period. `High pulse` and `Low pulse` leave the aggregation unclear. Visually, all the results have roughly the same weight.

**Acceptance checks.** Measure the example’s I²C clock between A and B. Confirm that the measured signal, endpoints, elapsed interval, and meaning of the clock and pulse statistics are explicit. Test edge, pattern, and pulse search separately, including an all-Any pattern and navigation after a match. Keep the corresponding waveform trace readable when a range or result is active.

**Implemented.** Find and Measure have separate docked panels and independent results. Find shows explicit input states and explains why an all-Any pattern cannot run. Measure names the input, lists the endpoints and elapsed time, and distinguishes average period and frequency from complete pulse widths. The ruler carries A and B, and only the measured row is shaded between them. A native render at 900 × 655 and a regression test reproduced the example’s 326.667 µs duration, 50.00% high time, and 61.224 kHz average frequency, including after a separate search result arrived.

## 6. Make packet scope, selection, and export visible

[SPI packets](screenshots/spi-packets.webp) · [Bench bring-up overview](silogic.png)

- **The packet count lacks scope.** `Decoded packets 4` could describe results after filtering, the visible interval, or the full recording.
- **`Decode range` hides the selected interval.** The header gives little clue whether the table is showing the viewport, A–B, or a full-recording search, or whether panning will change the results.
- **Search becomes an unlabeled field once populated.** With `MOSI` entered, there is no persistent label, visible clear action, or cue about which fields matched.
- **Generic columns obscure SPI direction.** The selected row puts `0x9F` in `Value` and `MOSI · MISO 0x00` in `Details`. Identifying both bytes as one clocked word takes interpretation.
- **Words in one transaction look unrelated.** The plot shows the chip-select interval, while the table presents four separate rows with no visible grouping.
- **Packet selection has weak correspondence across views.** A green table highlight and brighter blue annotation mark the selected packet. The trace interval has no shared cursor or equally clear highlight.
- **Decoder cards hide key configuration.** `CLK D3 · Mode 0` leaves MOSI, MISO, chip select, and word size out of view. The card’s checkmark and ellipsis also leave their functions implicit.
- **Export is hard to find from the results.** Filters, search, and range controls are visible. There is no cue for the available export scopes, such as displayed rows and all matches.

**Acceptance checks.** With the SPI filter active, select `0x9F` and verify that the table and plot identify the same word, both directions, and its chip-select grouping. Exercise viewport, A–B, and full-recording queries. Verify that result counts, table limits, and export scope stay clear after changing the filter and panning the waveform.

**Implemented.** The packet controls show filtered and decoded counts, range provenance, and separate Scope and Export CSV menus. SPI rows expose both word directions and the assertion time of the chip select. The selected word uses the same protocol color in the table and on its waveform interval. A 900 × 655 native render and a regression test cover the `0x9F` / `0x00` word, its four-word group, and a fixed decode range during pan. Long-capture tests cover bounded display and uncapped export. On Apple M1 Pro in the dev profile, `profile_screen_drawing` measured 0.351 to 0.370 ms p95 for the 100,000-row table. `profile_packet_csv` medians changed from 70.86 to 74.62 ms for 250,000 records and from 175.05 to 174.03 ms for 500,000 records.

## 7. Align the two sides of a comparison

[Linked comparison](screenshots/linked-comparison.webp)

- **Capture labeling is asymmetric.** The right header reads `Reference Delayed reference`, and the left lacks a matching primary header. Only one sample rate is visible, so it can be mistaken for a shared rate.
- **Corresponding signals sit at different heights.** The reference header and the primary decoder lanes shift the plots relative to each other. It takes repeated label checks to compare matching channels.
- **`Link time` is underspecified.** The visible control doesn’t distinguish synchronized pan and zoom from a shared origin or an applied timing offset. There is no visible offset or cross-capture delta.
- **Bookmark text overlaps the data.** `Chip select` crosses a decoder annotation in the primary pane and a waveform trace in the reference pane. Decoder annotations only appear on the primary side.
- **Dense bus values become a wall of tiny boxes.** The `SPI bus` burst offers little readable information about stable values or transitions at the comparison zoom.
- **Inspector and close actions have ambiguous scope.** One set of capture details and decoder controls looks global across both panes. The unlabeled close icon gets its meaning from position alone.

**Acceptance checks.** Compare the demo and delayed reference at different sample rates. Keep each capture’s title, sample rate, timeline origin, and Inspector scope identifiable with linking both on and off. Verify corresponding channel positions, visible bookmark labels, and stable bus values around dense bursts. Check that saved sessions reopen with the expected comparison state.

**Implemented.** Both panes show the capture title, sample rate, and time origin. The reference shows the view-start difference and labels its link control for pan and zoom. Physical inputs share a row order, with explicit gaps for uncaptured pins. Bookmarks have a ruler lane and dense bus transitions use activity shading between readable values. Reference annotations use saved decoders or compatible primary mappings and are decoded in the background. Opening a comparison initially hides the packet table to give the waveforms room. A native render reopened the linked 12 and 6 MS/s session, and tests cover unequal rates, trigger-relative origins, sparse pins, and saved-session restoration.

## 8. Clarify USB and firmware diagnostics

[Device information](screenshots/device-info.webp) · [Bench bring-up overview](silogic.png)

- **The `5 Gb/s` badge is unlabeled.** The dialog leaves users to distinguish negotiated link speed, USB specification, and signal sampling rate.
- **All sampling ceilings have equal emphasis.** The 4-, 8-, and 16-input limits are visible, but none is associated with the bank currently selected for capture.
- **USB identifiers take up much of the dialog.** Vendor/product ID, USB specification, and device revision have a large footprint. The visible UI provides little clue how to copy identifiers for a support report.
- **`Unavailable` leaves the diagnosis open.** The die-temperature row does not distinguish unsupported firmware, a failed read, or a reading that could become available after refreshing.
- **Refresh has weak affordance and feedback.** It looks like header text. The visible dialog gives no read time or indication of which information refreshes.
- **Product naming and units vary.** The dialog uses `SLogic16 U3` and the main app uses `SLogic16U3`. Setup and capture details alternate between `MS/s` and `MHz` for sample rates.

**Acceptance checks.** With a connected analyzer, distinguish the negotiated link, the active bank’s ceiling, and the configured rate. Verify diagnostics in available, unavailable, and read-failure states, including visible refresh feedback. Check consistent product naming and sampling units while preserving exact USB descriptor values where they are shown.

**Implemented.** Device Info labels the negotiated USB speed, identifies the active bank and configured rate, and highlights the applicable ceiling. USB identifiers are expandable and copyable, including the exact product descriptor. The model and sample-rate units are consistent throughout the app. Diagnostics show read progress, last attempt, and separate responses for unavailable temperature, a stalled conversion, and read failure. Verified those states with fixtures and checked the connected analyzer at 5 Gb/s. Its firmware returned no temperature reading.

## Verify each milestone

Recreate the relevant screenshot states before and after the change. Exercise the workflow in the app at normal and narrow window sizes, including keyboard focus and the transitions the still images cannot show. Use the same capture, sample rates, and display size when comparing render or recording performance. For changes in the acquisition path, verify the saved data and check preview latency and recording throughput against the existing measurements. [Feature milestones](feature-gaps.md#implementation-milestones) · [Performance measurements](dependency-adoption.md)

The final macOS verification covered native renders from the default size down to 900 × 655. Workspace tests cover focused command activation, forward and reverse navigation for all three search modes, and linked and independent 6 MS/s reference views. The waveform help menu keeps the visible span and capture and marker durations available at narrow widths.
