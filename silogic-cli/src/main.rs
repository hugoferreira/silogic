use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use silogic_capture::capture::{self, Capture, export::Format};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::atomic::AtomicBool,
    time::Duration,
};

const JSON_SCHEMA_VERSION: u32 = 1;

#[derive(Parser)]
#[command(
    version,
    about,
    arg_required_else_help = true,
    after_help = "Examples:\n  silogic-cli capture convert bench.silogic --format vcd --output bench.vcd\n  silogic-cli device list --json\n\nExit status: 0 success, 1 operation failed, 2 invalid arguments. Commands never prompt."
)]
struct Cli {
    /// Print one JSON result on stdout, or a JSON error with a nonzero exit status.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Group,
}

#[derive(Subcommand)]
enum Group {
    /// Discover native SLogic or sigrok devices.
    Device {
        #[command(subcommand)]
        command: Devices,
    },
    /// Read, convert, or record a capture without the desktop app.
    Capture {
        #[command(subcommand)]
        command: Captures,
    },
}

#[derive(Subcommand)]
enum Devices {
    /// List connected SLogic16U3 analyzers.
    List,
    /// Use sigrok-cli to scan hardware, optionally for one driver.
    Scan {
        #[arg(long, default_value = "sigrok-cli")]
        sigrok_cli: PathBuf,
        #[arg(long)]
        driver: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    Silogic,
    Vcd,
    Sr,
    Csv,
    Bin,
}

#[derive(clap::Args)]
struct Destination {
    /// Write to this file.
    #[arg(short, long)]
    output: PathBuf,
    /// Replace an existing destination after the operation succeeds.
    #[arg(long)]
    force: bool,
}

#[derive(Subcommand)]
enum Captures {
    /// Inspect a .silogic, .sr, .vcd, or .fst file.
    Info { input: PathBuf },
    /// Convert a digital .silogic or .sr capture.
    Convert {
        input: PathBuf,
        #[arg(long, value_enum)]
        format: OutputFormat,
        #[command(flatten)]
        destination: Destination,
    },
    /// Record a fixed sample count on an SLogic16U3.
    Record {
        /// USB serial number. Defaults to the only connected analyzer.
        #[arg(long)]
        serial: Option<String>,
        /// Digital pin numbers, separated with commas.
        #[arg(long, value_delimiter = ',', default_value = "0,1,2,3", value_parser = clap::value_parser!(u8).range(0..=(slogic_usb::CHANNELS - 1) as i64))]
        inputs: Vec<u8>,
        /// Sample rate in millions of samples per second.
        #[arg(long)]
        rate_mhz: u64,
        /// Number of samples to record per channel.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=slogic_usb::MAX_SAMPLES as u64))]
        samples: u64,
        /// USB capture timeout in milliseconds.
        #[arg(long, default_value_t = 10_000, value_parser = clap::value_parser!(u64).range(1..))]
        timeout_ms: u64,
        /// Logic switching threshold in volts.
        #[arg(long, default_value_t = 1.5)]
        threshold_volts: f32,
        #[command(flatten)]
        destination: Destination,
    },
    /// Record digital or analog samples with a sigrok-cli driver, writing .sr.
    Sigrok {
        /// Driver and optional connection parameters, as accepted by sigrok-cli.
        #[arg(long)]
        driver: String,
        #[arg(long, default_value = "sigrok-cli")]
        sigrok_cli: PathBuf,
        /// Sample rate in hertz, if configurable on this device.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        rate_hz: Option<u64>,
        /// Channel selection in sigrok-cli syntax. By default keep the driver selection.
        #[arg(long)]
        channels: Option<String>,
        /// Number of samples to request from the driver.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        samples: u64,
        #[command(flatten)]
        destination: Destination,
    },
}

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli.command) {
        Ok((message, value)) => {
            let result = if cli.json {
                writeln!(io::stdout().lock(), "{value}")
            } else {
                writeln!(io::stdout().lock(), "{}", message.trim_end())
            };
            if let Err(error) = result {
                eprintln!("Could not write result: {error}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            if cli.json {
                let error = json!({"schema_version": JSON_SCHEMA_VERSION, "ok": false, "error": "operation_failed", "message": message});
                let _ = writeln!(io::stdout().lock(), "{error}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(command: Group) -> Result<(String, Value)> {
    match command {
        Group::Device {
            command: Devices::List,
        } => list_devices(),
        Group::Device {
            command: Devices::Scan { sigrok_cli, driver },
        } => {
            let mut command = Command::new(&sigrok_cli);
            command.arg("--scan");
            if let Some(driver) = driver {
                command.arg(format!("--driver={driver}"));
            }
            let text = run_sigrok(command)?;
            let message = if text.is_empty() {
                "No sigrok devices found.".into()
            } else {
                text.clone()
            };
            Ok((
                message,
                json!({"schema_version": JSON_SCHEMA_VERSION, "ok": true, "scan": text}),
            ))
        }
        Group::Capture {
            command: Captures::Info { input },
        } => {
            if let Some(trace) = silogic_capture::trace::open(&input)? {
                let lanes: Vec<_> = trace
                    .lanes
                    .iter()
                    .map(|lane| json!({"name": lane.name, "real": lane.real}))
                    .collect();
                return Ok((
                    format!(
                        "{} signals through {}",
                        lanes.len(),
                        trace.label_at(trace.end)
                    ),
                    json!({"schema_version": JSON_SCHEMA_VERSION, "ok": true, "file": input.to_string_lossy(), "end_tick": trace.end, "tick_seconds": trace.tick_seconds, "signals": lanes}),
                ));
            }
            let capture = capture::open(&input)?;
            Ok((
                format!(
                    "{} samples at {} Hz across {} inputs",
                    capture.len(),
                    capture.rate,
                    capture.channel_count()
                ),
                capture_result(&capture, &input),
            ))
        }
        Group::Capture {
            command:
                Captures::Convert {
                    input,
                    format,
                    destination,
                },
        } => {
            let capture = capture::open(&input)?;
            destination.write(|file| {
                let format = match format {
                    OutputFormat::Silogic => return capture.save(file),
                    OutputFormat::Vcd => Format::Vcd,
                    OutputFormat::Sr => Format::Sigrok,
                    OutputFormat::Csv => Format::Csv,
                    OutputFormat::Bin => Format::Binary,
                };
                format
                    .write(&capture, 0..capture.len(), &[], BufWriter::new(file), None)
                    .map_err(|error| error.to_string())
            })?;
            Ok((
                format!("Wrote {}", destination.output.display()),
                capture_result(&capture, &destination.output),
            ))
        }
        Group::Capture {
            command:
                Captures::Record {
                    serial,
                    inputs,
                    rate_mhz,
                    samples,
                    timeout_ms,
                    threshold_volts,
                    destination,
                },
        } => {
            let mask = inputs.into_iter().fold(0u16, |mask, pin| mask | (1 << pin));
            let config = slogic_usb::Config {
                inputs: mask,
                rate_mhz,
                threshold_volts,
                samples: samples as usize,
                trigger: None,
                timeout: Duration::from_millis(timeout_ms),
            };
            let mut result = Value::Null;
            destination.write(|file| {
                let analyzer = select_device(serial.as_deref())?;
                let acquired = analyzer
                    .capture(config, &AtomicBool::new(false), |_| {})
                    .map_err(|error| error.to_string())?;
                let pins = u16::BITS - mask.leading_zeros();
                let names = (0..pins).map(|pin| format!("D{pin}")).collect();
                let mut capture = Capture::new(
                    analyzer.name(),
                    rate_mhz * slogic_usb::HERTZ_PER_MEGAHERTZ,
                    names,
                    acquired.samples,
                );
                capture.retain_channels(mask)?;
                capture.save(file)?;
                result = capture_result(&capture, &destination.output);
                Ok(())
            })?;
            Ok((
                format!(
                    "Recorded {samples} samples to {}",
                    destination.output.display()
                ),
                result,
            ))
        }
        Group::Capture {
            command:
                Captures::Sigrok {
                    driver,
                    sigrok_cli,
                    rate_hz,
                    channels,
                    samples,
                    destination,
                },
        } => {
            let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
            let session = scratch.path().join("capture.sr");
            destination.write(|file| {
                let mut command = Command::new(&sigrok_cli);
                command
                    .arg(format!("--driver={driver}"))
                    .arg(format!("--samples={samples}"))
                    .arg("--output-format=srzip")
                    .arg("-o")
                    .arg(&session);
                if let Some(rate) = rate_hz {
                    command.arg(format!("--config=samplerate={rate}"));
                }
                if let Some(channels) = channels {
                    command.arg(format!("--channels={channels}"));
                }
                run_sigrok(command)?;
                let mut recorded = File::open(&session)
                    .map_err(|error| format!("sigrok-cli did not produce a session: {error}"))?;
                if recorded.metadata().map_err(|e| e.to_string())?.len() == 0 {
                    return Err("sigrok-cli produced an empty session.".into());
                }
                io::copy(&mut recorded, file).map_err(|error| error.to_string())?;
                Ok(())
            })?;
            Ok((
                format!("Wrote {}", destination.output.display()),
                json!({"schema_version": JSON_SCHEMA_VERSION, "ok": true, "file": destination.output.to_string_lossy(), "requested_samples": samples}),
            ))
        }
    }
}

fn capture_result(capture: &Capture, path: &Path) -> Value {
    json!({
        "schema_version": JSON_SCHEMA_VERSION, "ok": true, "file": path.to_string_lossy(),
        "sample_rate_hz": capture.rate, "samples": capture.len(),
        "inputs": capture::channel_indices(capture.enabled_channels).collect::<Vec<_>>(),
        "trigger_sample": capture.trigger_sample, "interrupted": capture.interrupted(),
    })
}

fn list_devices() -> Result<(String, Value)> {
    let devices = slogic_usb::scan().map_err(|error| error.to_string())?;
    let message = if devices.is_empty() {
        "No SLogic16U3 analyzers found.".into()
    } else {
        devices
            .iter()
            .map(|device| device.name())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let entries: Vec<_> = devices.iter().map(|device| {
        let info = device.usb_info();
        json!({"name": device.name(), "serial": info.serial, "usb_speed": info.negotiated_speed})
    }).collect();
    Ok((
        message,
        json!({"schema_version": JSON_SCHEMA_VERSION, "ok": true, "devices": entries}),
    ))
}

fn select_device(serial: Option<&str>) -> Result<slogic_usb::Device> {
    let mut devices = slogic_usb::scan()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|device| serial.is_none_or(|serial| device.usb_info().serial == Some(serial)));
    match (devices.next(), devices.next()) {
        (Some(device), None) => Ok(device),
        (None, _) => Err("No matching SLogic16U3 analyzer. Run `silogic-cli device list`.".into()),
        _ => Err("Multiple analyzers match. Select one by USB serial number.".into()),
    }
}

fn run_sigrok(mut command: Command) -> Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|error| format!("Could not run {program}: {error}"))?;
    let diagnostic = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "{program} exited with {}. {}",
            output.status,
            diagnostic.trim()
        ));
    }
    if !diagnostic.trim().is_empty() {
        eprintln!("{}", diagnostic.trim_end());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl Destination {
    fn write(&self, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
        if !self.force && self.output.symlink_metadata().is_ok() {
            return Err(format!(
                "{} already exists. Use --force to replace it.",
                self.output.display()
            ));
        }
        let parent = self
            .output
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|error| format!("Could not prepare {}: {error}", self.output.display()))?;
        write(temp.as_file_mut())?;
        let result = if self.force {
            temp.persist(&self.output)
        } else {
            temp.persist_noclobber(&self.output)
        };
        result
            .map(|_| ())
            .map_err(|error| format!("Could not publish {}: {error}", self.output.display()))
    }
}
