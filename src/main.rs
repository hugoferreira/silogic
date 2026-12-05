mod acquisition;
mod device;
mod library;
mod native;
mod session;
mod ui;
mod waveform;

use eframe::egui;
use silogic_capture::{capture, decode};
use std::path::PathBuf;

fn main() -> std::process::ExitCode {
    let mut input = None;
    let mut screenshot = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--screenshot") if screenshot.is_none() => {
                let Some(file) = args.next() else {
                    eprintln!("--screenshot requires a PNG file path");
                    return std::process::ExitCode::from(2);
                };
                screenshot = Some(PathBuf::from(file));
            }
            Some("--help" | "-h") => {
                println!(
                    "SiLogic digital analyzer\nUsage: silogic [capture.silogic|capture.sr|trace.vcd|trace.fst|analysis.slsession] [--screenshot file.png]"
                );
                return std::process::ExitCode::SUCCESS;
            }
            Some(value) if value.starts_with('-') => {
                eprintln!("Unknown option: {value}");
                return std::process::ExitCode::from(2);
            }
            _ if input.is_none() => input = Some(PathBuf::from(arg)),
            _ => {
                eprintln!("Choose a single capture to open.");
                return std::process::ExitCode::from(2);
            }
        }
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/silogic-icon.png"))
        .expect("The embedded SiLogic icon must be a valid PNG");
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("SiLogic")
        .with_icon(icon)
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([900.0, 655.0]);
    #[cfg(target_os = "macos")]
    {
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false);
    }
    #[cfg(not(target_os = "macos"))]
    {
        viewport = viewport.with_decorations(false);
    }
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        #[cfg(target_os = "macos")]
        event_loop_builder: screenshot.as_ref().map(|_| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            Box::new(|builder: &mut winit::event_loop::EventLoopBuilder<_>| {
                builder.with_activate_ignoring_other_apps(false);
            }) as eframe::EventLoopBuilderHook
        }),
        ..Default::default()
    };
    let exported = screenshot.clone();
    let result = native::run(
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new_window(cc, screenshot, input)))),
    );
    if let Err(error) = result {
        eprintln!("{error}");
        return std::process::ExitCode::FAILURE;
    }
    if let Some(path) = exported
        && !path.is_file()
    {
        eprintln!("Could not save screenshot to {}", path.display());
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
