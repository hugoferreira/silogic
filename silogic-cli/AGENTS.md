# Headless command line

Keep this package independent of the desktop app and use the shared
[capture and export](../silogic-capture/AGENTS.md) and
[USB acquisition](../slogic-usb/AGENTS.md) crates.

See the [command-line examples](../README.md#command-line) for the public
contract. Verify changes against the compiled binary, including help, exit
status, JSON stdout, and preservation of existing output files on failure.
