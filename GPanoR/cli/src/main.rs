use std::process::ExitCode;
use std::path::Path;

use gpanor_core::{
    canvas_point_to_lens, final_pixel_to_lens, lens_in_source, process_tiff, ProcessOptions,
    TemplateProfile,
};

const USAGE: &str = "GPanoR core CLI\n\nUSAGE:\n  gpanor profile\n  gpanor map-crop <x> <y>       Map a final cropped-output pixel centre to the source\n  gpanor map-canvas <x> <y>     Map a continuous PTO pano-canvas coordinate to the source\n  gpanor run <input.tif> <output.jpg> [--overwrite]\n";

fn main() -> ExitCode {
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
    let report = process_tiff(
        Path::new(input),
        Path::new(output),
        &profile,
        ProcessOptions {
            overwrite,
            ..ProcessOptions::default()
        },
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
    Ok(())
}
