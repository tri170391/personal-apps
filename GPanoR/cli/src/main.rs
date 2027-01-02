use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use gpanor_core::{
    canvas_point_to_lens, final_pixel_to_lens, lens_in_source, process_batch,
    process_tiff_with_cancel,
    BatchEvent, BatchOptions, BatchStatus, ProcessOptions, RenderBackend, TemplateProfile,
};

const USAGE: &str = "GPanoR core CLI\n\nUSAGE:\n  gpanor profile\n  gpanor map-crop <x> <y>       Map a final cropped-output pixel centre to the source\n  gpanor map-canvas <x> <y>     Map a continuous PTO pano-canvas coordinate to the source\n  gpanor run <input.tif> <output.jpg> [--overwrite]\n  gpanor batch <output_dir> <input.tif>... [--manifest <file>] [--overwrite] [--no-skip-existing] [--jobs N]\n";

static CANCELLED: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    let _ = ctrlc::set_handler(|| {
        CANCELLED.store(true, Ordering::SeqCst);
        eprintln!("gpanor: cancellation requested; finishing the current file atomically");
    });
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("gpanor: {message}");
            eprintln!();
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let profile = TemplateProfile::template_v0();
    match args.as_slice() {
        [cmd] if cmd == "profile" => {
            print_profile(&profile);
            Ok(())
        }
        [cmd, x, y] if cmd == "map-crop" => {
            let x: u32 = x.parse().map_err(|_| format!("invalid x: {x}"))?;
            let y: u32 = y.parse().map_err(|_| format!("invalid y: {y}"))?;
            match final_pixel_to_lens(&profile, x, y) {
                Some(p) => {
                    println!("source_u={:.6} source_v={:.6} inside_source={}", p.u, p.v, lens_in_source(&profile, &p));
                    Ok(())
                }
                None => Err(format!("pixel {x},{y} is outside the cropped output")),
            }
        }
        [cmd, x, y] if cmd == "map-canvas" => {
            let x: f64 = x.parse().map_err(|_| format!("invalid x: {x}"))?;
            let y: f64 = y.parse().map_err(|_| format!("invalid y: {y}"))?;
            match canvas_point_to_lens(&profile, x, y) {
                Some(p) => {
                    println!("source_u={:.6} source_v={:.6} inside_source={}", p.u, p.v, lens_in_source(&profile, &p));
                    Ok(())
                }
                None => Err("point has no source mapping".to_string()),
            }
        }
        [cmd, input, output] if cmd == "run" => run_file(input, output, false),
        [cmd, input, output, flag] if cmd == "run" && flag == "--overwrite" => {
            run_file(input, output, true)
        }
        [cmd, rest @ ..] if cmd == "batch" => run_batch(rest),
        [cmd] if cmd == "--help" || cmd == "-h" || cmd == "help" => {
            print!("{USAGE}");
            Ok(())
        }
        _ => Err("missing or unknown command".to_string()),
    }
}

fn print_profile(profile: &TemplateProfile) {
    let g = profile.gpano_fields();
    println!("profile={}", profile.name);
    println!("source.width={}", profile.source.width);
    println!("source.height={}", profile.source.height);
    println!("source.hfov_deg={}", profile.source.hfov_deg);
    println!("source.focal_px={:.9}", profile.source_focal_px());
    println!("output.canvas_width={}", profile.output.canvas_width);
    println!("output.canvas_height={}", profile.output.canvas_height);
    println!("output.hfov_deg={}", profile.output.hfov_deg);
    println!("output.vfov_deg={:.12}", profile.output_vfov_deg());
    println!("output.crop_left={}", profile.output.crop_left);
    println!("output.crop_right={}", profile.output.crop_right);
    println!("output.crop_top={}", profile.output.crop_top);
    println!("output.crop_bottom={}", profile.output.crop_bottom);
    println!("output.width={}", profile.cropped_width());
    println!("output.height={}", profile.cropped_height());
    println!("gpano.projection_type={}", g.projection_type);
    println!("gpano.use_panorama_viewer={}", g.use_panorama_viewer);
    println!("gpano.full_pano_width_pixels={}", g.full_pano_width_pixels);
    println!("gpano.full_pano_height_pixels={}", g.full_pano_height_pixels);
    println!("gpano.cropped_area_image_width_pixels={}", g.cropped_area_image_width_pixels);
    println!("gpano.cropped_area_image_height_pixels={}", g.cropped_area_image_height_pixels);
    println!("gpano.cropped_area_left_pixels={}", g.cropped_area_left_pixels);
    println!("gpano.cropped_area_top_pixels={}", g.cropped_area_top_pixels);
}

fn run_file(input: &str, output: &str, overwrite: bool) -> Result<(), String> {
    let profile = TemplateProfile::template_v0();
    let report = process_tiff_with_cancel(
        Path::new(input),
        Path::new(output),
        &profile,
        ProcessOptions {
            overwrite,
            ..ProcessOptions::default()
        },
        Some(&CANCELLED),
    )
    .map_err(|e| e.to_string())?;
    println!(
        "output={} width={} height={} backend={} bytes={}",
        report.output.display(),
        report.width,
        report.height,
        report.backend,
        report.bytes
    );
    if let Some(reason) = report.fallback_reason {
        println!("fallback_reason={reason}");
    }
    Ok(())
}

fn run_batch(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("batch requires an output directory".into());
    }
    let output_dir = PathBuf::from(&args[0]);
    let mut manifest_path = None;
    let mut skip_existing = true;
    let mut overwrite = false;
    let mut parallelism = 1usize;
    let mut inputs = Vec::new();
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--overwrite" => {
                overwrite = true;
                skip_existing = false;
            }
            "--no-skip-existing" => skip_existing = false,
            "--jobs" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--jobs requires a value".to_string())?;
                parallelism = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --jobs value: {value}"))?;
                if parallelism == 0 {
                    return Err("--jobs must be at least 1".into());
                }
            }
            "--manifest" => {
                index += 1;
                let path = args
                    .get(index)
                    .ok_or_else(|| "--manifest requires a path".to_string())?;
                manifest_path = Some(PathBuf::from(path));
            }
            value if value.starts_with("--") => {
                return Err(format!("unknown batch option: {value}"));
            }
            value => inputs.push(PathBuf::from(value)),
        }
        index += 1;
    }
    if inputs.is_empty() {
        return Err("batch requires at least one input TIFF".into());
    }

    let profile = TemplateProfile::template_v0();
    let options = BatchOptions {
        output_dir,
        manifest_path,
        skip_existing,
        overwrite,
        backend: RenderBackend::Auto,
        parallelism,
    };
    let mut on_event = |event: BatchEvent| match event {
        BatchEvent::Started {
            index,
            total,
            input,
            output,
        } => println!(
            "[{}/{}] start {} -> {}",
            index + 1,
            total,
            input.display(),
            output.display()
        ),
        BatchEvent::Progress { .. } => {},
        BatchEvent::Finished {
            index,
            total,
            entry,
        } => match entry.status {
            BatchStatus::Success => println!(
                "[{}/{}] success {} ({} ms) -> {}",
                index + 1,
                total,
                entry.input,
                entry.duration_ms,
                entry.output
            ),
            BatchStatus::SkippedExisting => println!(
                "[{}/{}] skipped existing {}",
                index + 1,
                total,
                entry.input
            ),
            BatchStatus::Failed => eprintln!(
                "[{}/{}] failed {}: {}",
                index + 1,
                total,
                entry.input,
                entry.error.as_deref().unwrap_or("unknown error")
            ),
            BatchStatus::Cancelled => println!(
                "[{}/{}] cancelled {}",
                index + 1,
                total,
                entry.input
            ),
        },
    };
    let outcome = process_batch(
        &inputs,
        &profile,
        &options,
        &mut on_event,
        &|| CANCELLED.load(Ordering::SeqCst),
    )
    .map_err(|error| error.to_string())?;
    println!(
        "batch total={} succeeded={} skipped_existing={} failed={} cancelled={}",
        outcome.manifest.summary.total,
        outcome.manifest.summary.succeeded,
        outcome.manifest.summary.skipped_existing,
        outcome.manifest.summary.failed,
        outcome.manifest.summary.cancelled
    );
    println!("manifest={}", outcome.manifest_path.display());
    Ok(())
}
