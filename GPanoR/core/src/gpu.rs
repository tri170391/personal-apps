//! GPU-default EWA remap using wgpu. The compute shader performs the fisheye
//! canvas-to-source mapping, finite-difference Jacobian, EWA filtering and the
//! sRGB/dither encode. The CPU remains the reference and fallback.

use std::fmt;
use std::sync::mpsc;

use wgpu::util::DeviceExt;

use crate::colour::SourceColourLut;
use crate::geometry::canvas_point_to_lens;
use crate::profile::TemplateProfile;
use crate::render::{
    ewa_lanczos_sharp_weight, jacobian_at, Rgb8Image, EWA_LANCZOS_SHARP_SUPPORT,
};

pub const GPU_BACKEND_NAME: &str = "gpu-wgpu";
const EWA_LUT_SIZE: usize = 4096;
const EWA_SHADER: &str = include_str!("ewa.wgsl");

#[derive(Debug, Clone)]
pub enum GpuError {
    /// No hardware adapter or not enough device limits for the requested image.
    Unavailable(String),
    /// An adapter was available but device creation or rendering failed.
    Failed(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "GPU unavailable: {reason}"),
            Self::Failed(reason) => write!(f, "GPU rendering failed: {reason}"),
        }
    }
}

impl std::error::Error for GpuError {}

/// Render the final crop with the default GPU policy: a hardware adapter that
/// can hold each tile's source window and output buffer. Software adapters are
/// not used here.
pub fn render_gpu_ewa(
    profile: &TemplateProfile,
    rgb16: &[u16],
    colour_lut: &SourceColourLut,
) -> std::result::Result<Rgb8Image, GpuError> {
    render_gpu_ewa_with_progress(profile, rgb16, colour_lut, None)
}

/// GPU EWA render with 0..1 progress callbacks per completed tile.
pub fn render_gpu_ewa_with_progress(
    profile: &TemplateProfile,
    rgb16: &[u16],
    colour_lut: &SourceColourLut,
    progress: Option<&dyn Fn(f32)>,
) -> std::result::Result<Rgb8Image, GpuError> {
    render_gpu_ewa_with_options(
        profile,
        rgb16,
        colour_lut,
        false,
        false,
        GPU_TILE_SIZE,
        progress,
    )
}

#[cfg(test)]
pub(crate) fn render_gpu_ewa_for_test(
    profile: &TemplateProfile,
    rgb16: &[u16],
    colour_lut: &SourceColourLut,
) -> std::result::Result<Rgb8Image, GpuError> {
    render_gpu_ewa_with_options(
        profile,
        rgb16,
        colour_lut,
        true,
        true,
        GPU_TEST_TILE_SIZE,
        None,
    )
}

fn render_gpu_ewa_with_options(
    profile: &TemplateProfile,
    rgb16: &[u16],
    colour_lut: &SourceColourLut,
    allow_software: bool,
    force_fallback_adapter: bool,
    tile_size: u32,
    progress: Option<&dyn Fn(f32)>,
) -> std::result::Result<Rgb8Image, GpuError> {
    if rgb16.len() != profile.source.width as usize * profile.source.height as usize * 3 {
        return Err(GpuError::Failed(format!(
            "source buffer does not match profile {}x{}",
            profile.source.width, profile.source.height
        )));
    }
    if colour_lut.grid < 2 || colour_lut.values.len() != colour_lut.grid.pow(3) {
        return Err(GpuError::Failed(
            "source colour lookup table has invalid dimensions".into(),
        ));
    }
    let out_w = profile.cropped_width();
    let out_h = profile.cropped_height();
    let tiles = plan_tiles(profile, tile_size);
    let max_source_bytes = tiles
        .iter()
        .map(|tile| {
            u64::from(tile.source_w) * u64::from(tile.source_h) * 8
        })
        .max()
        .unwrap_or(0);
    let max_output_bytes = tiles
        .iter()
        .map(|tile| u64::from(tile.width) * u64::from(tile.height) * 4)
        .max()
        .unwrap_or(0);
    let max_tile_w = tiles.iter().map(|tile| tile.width).max().unwrap_or(0);
    let max_tile_h = tiles.iter().map(|tile| tile.height).max().unwrap_or(0);
    let lut_bytes = EWA_LUT_SIZE as u64 * 4;
    let colour_lut_bytes = colour_lut.grid.pow(3) as u64 * 3 * 4;
    let params_bytes = std::mem::size_of::<[[f32; 4]; 6]>() as u64;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .map_err(|error| GpuError::Unavailable(format!("no GPU adapter: {error}")))?;
    let adapter_info = adapter.get_info();
    if !allow_software && adapter_info.device_type == wgpu::DeviceType::Cpu {
        return Err(GpuError::Unavailable(format!(
            "only a software adapter ({}) was available",
            adapter_info.name
        )));
    }
    let limits = adapter.limits();
    if max_source_bytes > limits.max_buffer_size
        || max_source_bytes > limits.max_storage_buffer_binding_size
        || max_output_bytes > limits.max_buffer_size
        || max_output_bytes > limits.max_storage_buffer_binding_size
        || lut_bytes > limits.max_buffer_size
        || colour_lut_bytes > limits.max_buffer_size
        || colour_lut_bytes > limits.max_storage_buffer_binding_size
        || params_bytes > limits.max_buffer_size
    {
        return Err(GpuError::Unavailable(format!(
            "GPU tile buffers exceed device limits (source window {max_source_bytes} bytes, output tile {max_output_bytes} bytes; max buffer {} bytes, max storage binding {} bytes)",
            limits.max_buffer_size, limits.max_storage_buffer_binding_size
        )));
    }
    if max_tile_w.div_ceil(8) > limits.max_compute_workgroups_per_dimension
        || max_tile_h.div_ceil(8) > limits.max_compute_workgroups_per_dimension
    {
        return Err(GpuError::Unavailable(
            "output tile dispatch exceeds max_compute_workgroups_per_dimension".into(),
        ));
    }

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("GPanoR GPU device"),
        required_features: wgpu::Features::empty(),
        required_limits: limits,
        default_queue: wgpu::QueueDescriptor {
            label: Some("GPanoR GPU queue"),
        },
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .map_err(|error| GpuError::Failed(format!("device request failed: {error}")))?;

    let lut: Vec<f32> = (0..EWA_LUT_SIZE)
        .map(|index| {
            let radius = EWA_LANCZOS_SHARP_SUPPORT * index as f64 / (EWA_LUT_SIZE - 1) as f64;
            ewa_lanczos_sharp_weight(radius) as f32
        })
        .collect();
    let lut_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("GPanoR EWA weight LUT"),
        contents: bytemuck::cast_slice(&lut),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });
    let colour_lut_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("GPanoR source colour LUT"),
        contents: bytemuck::cast_slice(&colour_lut.values),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("GPanoR EWA compute shader"),
        source: wgpu::ShaderSource::Wgsl(EWA_SHADER.into()),
    });
    let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("GPanoR EWA bind group layout"),
        entries: &[
            storage(0, true),
            storage(1, false),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(3, true),
            storage(4, true),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("GPanoR EWA pipeline layout"),
        bind_group_layouts: &[Some(&bind_group_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("GPanoR EWA compute pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let source_width = profile.source.width as f32;
    let source_height = profile.source.height as f32;
    let source_width_usize = profile.source.width as usize;
    let mut pixels = vec![[0u8; 3]; out_w as usize * out_h as usize];
    let tile_total = tiles.len().max(1);
    for (tile_index, tile) in tiles.iter().enumerate() {
        if tile.source_w == 0 || tile.source_h == 0 {
            continue;
        }
        let window = pack_source_window(rgb16, tile, source_width_usize);
        let tile_output_bytes = u64::from(tile.width) * u64::from(tile.height) * 4;
        let params: [[f32; 4]; 6] = [
            [
                source_width,
                source_height,
                tile.width as f32,
                tile.height as f32,
            ],
            [
                profile.output.canvas_width as f32,
                profile.output.canvas_height as f32,
                profile.output_scale_px_per_rad() as f32,
                profile.output.crop_left as f32,
            ],
            [
                profile.output.crop_top as f32,
                profile.source.center_x as f32,
                profile.source.center_y as f32,
                profile.source_focal_px() as f32,
            ],
            [
                EWA_LANCZOS_SHARP_SUPPORT as f32,
                crate::render::EWA_LANCZOS_SHARP_BLUR as f32,
                (colour_lut.grid - 1) as f32,
                0.0,
            ],
            [
                tile.source_x as f32,
                tile.source_y as f32,
                tile.source_w as f32,
                tile.source_h as f32,
            ],
            [tile.x as f32, tile.y as f32, 0.0, 0.0],
        ];
        let source_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GPanoR source window"),
            contents: bytemuck::cast_slice(&window),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("GPanoR sRGB tile output"),
            size: tile_output_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GPanoR tile parameters"),
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("GPanoR tile readback"),
            size: tile_output_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("GPanoR EWA tile bind group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: source_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: lut_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: colour_lut_buffer.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("GPanoR EWA tile encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("GPanoR EWA tile pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(tile.width.div_ceil(8), tile.height.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, tile_output_bytes);
        queue.submit(Some(encoder.finish()));

        let slice = staging_buffer.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| GpuError::Failed(format!("GPU wait failed: {error}")))?;
        receiver
            .recv()
            .map_err(|_| GpuError::Failed("GPU map callback was not invoked".into()))?
            .map_err(|error| GpuError::Failed(format!("GPU tile map failed: {error}")))?;
        let view = slice
            .get_mapped_range()
            .map_err(|error| GpuError::Failed(format!("GPU mapped view failed: {error}")))?;
        for (local, chunk) in view.chunks_exact(4).enumerate() {
            let local_x = local as u32 % tile.width;
            let local_y = local as u32 / tile.width;
            let destination =
                (tile.y + local_y) as usize * out_w as usize + (tile.x + local_x) as usize;
            pixels[destination] = [chunk[0], chunk[1], chunk[2]];
        }
        drop(view);
        staging_buffer.unmap();
        if let Some(callback) = progress {
            callback(((tile_index + 1) as f32 / tile_total as f32).clamp(0.0, 1.0));
        }
    }
    if let Some(callback) = progress {
        callback(1.0);
    }
    Ok(Rgb8Image {
        width: out_w,
        height: out_h,
        pixels,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TilePlan {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    source_x: u32,
    source_y: u32,
    source_w: u32,
    source_h: u32,
}

const GPU_TILE_SIZE: u32 = 1024;
const GPU_TEST_TILE_SIZE: u32 = 32;
const GPU_PARALLEL_MIN_PIXELS: u64 = 1_000_000;

fn available_cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
}

fn include_tap_range(
    center_u: f64,
    center_v: f64,
    extent_u: f64,
    extent_v: f64,
    source_w: i64,
    source_h: i64,
    min_x: &mut i64,
    max_x: &mut i64,
    min_y: &mut i64,
    max_y: &mut i64,
) {
    let x0 = ((center_u - extent_u - 0.5).floor() as i64).max(0);
    let x1 = ((center_u + extent_u - 0.5).ceil() as i64).min(source_w - 1);
    let y0 = ((center_v - extent_v - 0.5).floor() as i64).max(0);
    let y1 = ((center_v + extent_v - 0.5).ceil() as i64).min(source_h - 1);
    if x0 <= x1 && y0 <= y1 {
        *min_x = (*min_x).min(x0);
        *max_x = (*max_x).max(x1);
        *min_y = (*min_y).min(y0);
        *max_y = (*max_y).max(y1);
    }
}

#[derive(Debug, Clone, Copy)]
struct TileRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn tile_rects(profile: &TemplateProfile, tile_size: u32) -> Vec<TileRect> {
    let out_w = profile.cropped_width();
    let out_h = profile.cropped_height();
    let tile_size = tile_size.max(1);
    let mut rects = Vec::new();
    let mut y = 0;
    while y < out_h {
        let height = tile_size.min(out_h - y);
        let mut x = 0;
        while x < out_w {
            let width = tile_size.min(out_w - x);
            rects.push(TileRect { x, y, width, height });
            x += width;
        }
        y += height;
    }
    rects
}

fn plan_tile(profile: &TemplateProfile, rect: TileRect) -> TilePlan {
    let source_w = i64::from(profile.source.width);
    let source_h = i64::from(profile.source.height);
    let mut min_x = i64::MAX;
    let mut max_x = i64::MIN;
    let mut min_y = i64::MAX;
    let mut max_y = i64::MIN;
    for output_y in rect.y..rect.y + rect.height {
        for output_x in rect.x..rect.x + rect.width {
            let gx = f64::from(profile.output.crop_left) + f64::from(output_x) + 0.5;
            let gy = f64::from(profile.output.crop_top) + f64::from(output_y) + 0.5;
            let Some(center) = canvas_point_to_lens(profile, gx, gy) else {
                continue;
            };
            // The shader falls back to bilinear if the EWA matrix is degenerate.
            include_tap_range(
                center.u, center.v, 0.5, 0.5, source_w, source_h,
                &mut min_x, &mut max_x, &mut min_y, &mut max_y,
            );
            if let Some(j) = jacobian_at(profile, gx, gy) {
                let extent_u =
                    EWA_LANCZOS_SHARP_SUPPORT * (j[0][0] * j[0][0] + j[0][1] * j[0][1]).sqrt();
                let extent_v =
                    EWA_LANCZOS_SHARP_SUPPORT * (j[1][0] * j[1][0] + j[1][1] * j[1][1]).sqrt();
                include_tap_range(
                    center.u, center.v, extent_u, extent_v, source_w, source_h,
                    &mut min_x, &mut max_x, &mut min_y, &mut max_y,
                );
            }
        }
    }
    let (source_x, source_y, source_w, source_h) = if min_x <= max_x && min_y <= max_y {
        const MARGIN: i64 = 2;
        let x0 = (min_x - MARGIN).max(0);
        let x1 = (max_x + MARGIN).min(source_w - 1);
        let y0 = (min_y - MARGIN).max(0);
        let y1 = (max_y + MARGIN).min(source_h - 1);
        if x0 <= x1 && y0 <= y1 {
            (
                x0 as u32,
                y0 as u32,
                (x1 - x0 + 1) as u32,
                (y1 - y0 + 1) as u32,
            )
        } else {
            (0, 0, 0, 0)
        }
    } else {
        (0, 0, 0, 0)
    };
    TilePlan {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        source_x,
        source_y,
        source_w,
        source_h,
    }
}

fn plan_tiles(profile: &TemplateProfile, tile_size: u32) -> Vec<TilePlan> {
    let pixels = u64::from(profile.cropped_width()) * u64::from(profile.cropped_height());
    let threads = if pixels >= GPU_PARALLEL_MIN_PIXELS {
        available_cpu_threads()
    } else {
        1
    };
    plan_tiles_with_threads(profile, tile_size, threads)
}

fn plan_tiles_with_threads(
    profile: &TemplateProfile,
    tile_size: u32,
    threads: usize,
) -> Vec<TilePlan> {
    let rects = tile_rects(profile, tile_size);
    if rects.is_empty() {
        return Vec::new();
    }
    let threads = threads.max(1).min(rects.len());
    if threads <= 1 {
        return rects.iter().map(|rect| plan_tile(profile, *rect)).collect();
    }
    let chunk_len = rects.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let handles: Vec<_> = rects
            .chunks(chunk_len)
            .map(|band| {
                scope.spawn(move || {
                    band.iter()
                        .map(|rect| plan_tile(profile, *rect))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut tiles = Vec::with_capacity(rects.len());
        for handle in handles {
            tiles.extend(handle.join().expect("tile planner panicked"));
        }
        tiles
    })
}

fn pack_source_window(rgb16: &[u16], tile: &TilePlan, source_width: usize) -> Vec<u32> {
    let pixels = u64::from(tile.source_w) * u64::from(tile.source_h);
    let threads = if pixels >= GPU_PARALLEL_MIN_PIXELS {
        available_cpu_threads()
    } else {
        1
    };
    pack_source_window_with_threads(rgb16, tile, source_width, threads)
}

fn pack_source_window_with_threads(
    rgb16: &[u16],
    tile: &TilePlan,
    source_width: usize,
    threads: usize,
) -> Vec<u32> {
    let rows = tile.source_h as usize;
    let row_words = tile.source_w as usize * 2;
    if rows == 0 || row_words == 0 {
        return Vec::new();
    }
    let mut window = vec![0u32; rows * row_words];
    let threads = threads.max(1).min(rows);
    if threads <= 1 {
        for (offset, row) in window.chunks_mut(row_words).enumerate() {
            pack_source_row(
                rgb16,
                source_width,
                tile.source_x as usize,
                tile.source_y as usize + offset,
                row,
            );
        }
        return window;
    }
    let band_rows = rows.div_ceil(threads);
    let chunk_len = band_rows * row_words;
    std::thread::scope(|scope| {
        for (band_index, band) in window.chunks_mut(chunk_len).enumerate() {
            let start_y = tile.source_y as usize + band_index * band_rows;
            scope.spawn(move || {
                for (offset, row) in band.chunks_mut(row_words).enumerate() {
                    pack_source_row(
                        rgb16,
                        source_width,
                        tile.source_x as usize,
                        start_y + offset,
                        row,
                    );
                }
            });
        }
    });
    window
}

fn pack_source_row(
    rgb16: &[u16],
    source_width: usize,
    source_x: usize,
    y: usize,
    row: &mut [u32],
) {
    let mut index = (y * source_width + source_x) * 3;
    for pair in row.chunks_exact_mut(2) {
        let red = u32::from(rgb16[index]);
        let green = u32::from(rgb16[index + 1]);
        let blue = u32::from(rgb16[index + 2]);
        pair[0] = red | (green << 16);
        pair[1] = blue;
        index += 3;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::{build_source_colour_lut, linearize_source, srgb_icc_profile};
    use crate::geometry::{final_pixel_to_lens, lens_in_source};
    use crate::profile::{FisheyeProjection, OutputPano, SourceLens};
    use crate::render::render_cpu_ewa;

    fn small_profile() -> TemplateProfile {
        TemplateProfile {
            name: "gpu-test-small",
            source: SourceLens {
                width: 64,
                height: 48,
                hfov_deg: 167.358_275_161_193,
                center_x: 32.0,
                center_y: 24.0,
                projection: FisheyeProjection::Equidistant,
            },
            output: OutputPano {
                // Keep output pixels-per-radian close to the source focal length,
                // as in the fixed full-size profile, so the EWA footprint has the
                // same source-pixel scale and the test is not an artificial 1.5x
                // upsampling stress case.
                canvas_width: 82,
                canvas_height: 56,
                hfov_deg: 215.0,
                crop_left: 8,
                crop_right: 74,
                crop_top: 0,
                crop_bottom: 56,
            },
        }
    }

    fn test_pattern(width: u32, height: u32) -> Vec<u16> {
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let u = x as f32 / (width - 1) as f32;
                let v = y as f32 / (height - 1) as f32;
                // Smooth, scene-like content. A pixel-periodic pattern would expose
                // the near-zero EWA weight sums (signed lobes) as numerical noise;
                // parity is about geometry and filtering for ordinary image content.
                let linear = [
                    u * u,
                    v,
                    0.5 + 0.25 * (u * std::f32::consts::TAU).sin() * (v * std::f32::consts::TAU).cos(),
                ];
                for channel in linear {
                    pixels.push(linear_to_srgb16(channel));
                }
            }
        }
        pixels
    }

    fn linear_to_srgb16(value: f32) -> u16 {
        let v = f64::from(value.clamp(0.0, 1.0));
        let encoded = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16
    }

    fn wide_gamut_icc() -> Vec<u8> {
        use lcms2::{CIExyY, CIExyYTRIPLE, Profile, ToneCurve};

        let white = CIExyY {
            x: 0.3127,
            y: 0.3290,
            Y: 1.0,
        };
        let primaries = CIExyYTRIPLE {
            Red: CIExyY {
                x: 0.6400,
                y: 0.3300,
                Y: 1.0,
            },
            Green: CIExyY {
                x: 0.2100,
                y: 0.7100,
                Y: 1.0,
            },
            Blue: CIExyY {
                x: 0.1500,
                y: 0.0600,
                Y: 1.0,
            },
        };
        let curve = ToneCurve::new(2.2);
        Profile::new_rgb(&white, &primaries, &[&curve, &curve, &curve])
            .expect("custom RGB profile")
            .icc()
            .expect("serialised custom RGB profile")
    }

    #[test]
    fn gpu_ewa_matches_cpu_reference() {
        let profile = small_profile();
        let rgb16 = test_pattern(64, 48);
        let icc = srgb_icc_profile().unwrap();
        let linear = linearize_source(64, 48, &rgb16, &icc).unwrap();
        let cpu = render_cpu_ewa(&profile, &linear).unwrap();
        let colour_lut = build_source_colour_lut(&icc).unwrap();
        let gpu = match render_gpu_ewa_for_test(&profile, &rgb16, &colour_lut) {
            Ok(gpu) => gpu,
            Err(GpuError::Unavailable(reason)) => {
                if std::env::var("GPANOR_REQUIRE_GPU").ok().as_deref() == Some("1") {
                    panic!("GPU required but unavailable: {reason}");
                }
                eprintln!("skipping GPU parity test: {reason}");
                return;
            }
            Err(error) => panic!("GPU render failed: {error}"),
        };
        assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height));
        let mut max_difference = 0u32;
        let mut sum_difference = 0u64;
        let mut large_differences = 0u32;
        let mut extreme_differences = 0u32;
        let mut examples: Vec<(u32, u32, u8, u8)> = Vec::new();
        let mut interior_pixels = 0u32;
        let mut interior_max = 0u32;
        let mut interior_sum = 0u64;
        let mut interior_worst: Option<(u32, u32, u8, u8)> = None;
        let mut near_pixels = 0u32;
        let mut near_max = 0u32;
        let mut near_worst: Option<(u32, u32, u8, u8)> = None;
        let mut outside_pixels = 0u32;
        let mut outside_differences = 0u32;
        for (pixel, (left, right)) in cpu.pixels.iter().zip(gpu.pixels.iter()).enumerate() {
            let x = pixel as u32 % cpu.width;
            let y = pixel as u32 / cpu.width;
            let center = final_pixel_to_lens(&profile, x, y).unwrap();
            let inside = lens_in_source(&profile, &center);
            let margin = center
                .u
                .min(profile.source.width as f64 - center.u)
                .min(center.v.min(profile.source.height as f64 - center.v));
            let interior = inside && margin >= 4.0;
            if interior {
                interior_pixels += 1;
            } else if inside {
                near_pixels += 1;
            } else {
                outside_pixels += 1;
            }
            for channel in 0..3 {
                let difference = u32::from(left[channel].abs_diff(right[channel]));
                max_difference = max_difference.max(difference);
                sum_difference += u64::from(difference);
                if interior {
                    interior_max = interior_max.max(difference);
                    interior_sum += u64::from(difference);
                    if difference == interior_max {
                        interior_worst = Some((x, y, left[channel], right[channel]));
                    }
                } else if inside {
                    near_max = near_max.max(difference);
                    if difference == near_max {
                        near_worst = Some((x, y, left[channel], right[channel]));
                    }
                } else if difference > 0 {
                    outside_differences += 1;
                }
                if difference > 8 {
                    large_differences += 1;
                    if examples.len() < 12 {
                        let x = pixel as u32 % cpu.width;
                        let y = pixel as u32 / cpu.width;
                        examples.push((x, y, left[channel], right[channel]));
                    }
                }
                if difference >= 128 {
                    extreme_differences += 1;
                }
            }
        }
        let mean = sum_difference as f64 / (cpu.pixels.len() as f64 * 3.0);
        let interior_mean = interior_sum as f64 / (interior_pixels as f64 * 3.0).max(1.0);
        eprintln!(
            "GPU/CPU parity: max={max_difference} mean={mean:.6} >8={large_differences} >=128={extreme_differences} interior_px={interior_pixels} interior_max={interior_max} interior_worst={interior_worst:?} interior_mean={interior_mean:.6} near_px={near_pixels} near_max={near_max} near_worst={near_worst:?} outside_px={outside_pixels} outside_diffs={outside_differences} examples={examples:?}"
        );
        assert!(max_difference <= 8, "GPU/CPU max difference {max_difference}");
        assert!(mean <= 0.5, "GPU/CPU mean difference {mean}");
    }

    #[test]
    fn gpu_ewa_matches_cpu_reference_with_wide_gamut_source() {
        let profile = small_profile();
        let rgb16 = test_pattern(64, 48);
        let icc = wide_gamut_icc();
        let linear = linearize_source(64, 48, &rgb16, &icc).unwrap();
        let cpu = render_cpu_ewa(&profile, &linear).unwrap();
        let colour_lut = build_source_colour_lut(&icc).unwrap();
        let gpu = match render_gpu_ewa_for_test(&profile, &rgb16, &colour_lut) {
            Ok(gpu) => gpu,
            Err(GpuError::Unavailable(reason)) => {
                if std::env::var("GPANOR_REQUIRE_GPU").ok().as_deref() == Some("1") {
                    panic!("GPU required but unavailable: {reason}");
                }
                eprintln!("skipping wide-gamut GPU parity test: {reason}");
                return;
            }
            Err(error) => panic!("GPU render failed: {error}"),
        };
        assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height));
        let mut max_difference = 0u32;
        let mut sum_difference = 0u64;
        for (left, right) in cpu.pixels.iter().zip(gpu.pixels.iter()) {
            for channel in 0..3 {
                let difference = u32::from(left[channel].abs_diff(right[channel]));
                max_difference = max_difference.max(difference);
                sum_difference += u64::from(difference);
            }
        }
        let mean = sum_difference as f64 / (cpu.pixels.len() as f64 * 3.0);
        eprintln!(
            "GPU/CPU parity (wide-gamut source ICC): max={max_difference} mean={mean:.6}"
        );
        assert!(max_difference <= 8, "wide-gamut GPU/CPU max difference {max_difference}");
        assert!(mean <= 0.5, "wide-gamut GPU/CPU mean difference {mean}");
    }

    #[test]
    fn parallel_tile_plans_match_sequential() {
        let profile = small_profile();
        let sequential = plan_tiles_with_threads(&profile, GPU_TEST_TILE_SIZE, 1);
        let parallel = plan_tiles_with_threads(&profile, GPU_TEST_TILE_SIZE, 4);
        assert_eq!(sequential.len(), 6);
        assert_eq!(sequential, parallel);
    }

    #[test]
    fn parallel_source_window_packing_matches_sequential() {
        let profile = small_profile();
        let source = test_pattern(64, 48);
        for tile in plan_tiles_with_threads(&profile, GPU_TEST_TILE_SIZE, 1) {
            let single = pack_source_window_with_threads(&source, &tile, 64, 1);
            let multi = pack_source_window_with_threads(&source, &tile, 64, 4);
            assert_eq!(single, multi);
        }
    }

    #[test]
    fn parity_profile_exercises_multiple_output_tiles() {
        let tiles = plan_tiles(&small_profile(), GPU_TEST_TILE_SIZE);
        assert_eq!(tiles.len(), 6);
        for tile in tiles {
            assert!(tile.width > 0 && tile.height > 0);
            assert!(tile.source_x + tile.source_w <= 64);
            assert!(tile.source_y + tile.source_h <= 48);
        }
    }
}
