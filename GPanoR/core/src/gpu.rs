//! GPU-default EWA remap using wgpu. The compute shader performs the fisheye
//! canvas-to-source mapping, finite-difference Jacobian, EWA filtering and the
//! sRGB/dither encode. The CPU remains the reference and fallback.

use std::fmt;
use std::sync::mpsc;

use wgpu::util::DeviceExt;

use crate::colour::LinearImage;
use crate::profile::TemplateProfile;
use crate::render::{ewa_lanczos_sharp_weight, Rgb8Image, EWA_LANCZOS_SHARP_SUPPORT};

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
/// can hold the source/output buffers. Software adapters are not used here.
pub fn render_gpu_ewa(
    profile: &TemplateProfile,
    source: &LinearImage,
) -> std::result::Result<Rgb8Image, GpuError> {
    render_gpu_ewa_with_options(profile, source, false, false)
}

#[cfg(test)]
pub(crate) fn render_gpu_ewa_for_test(
    profile: &TemplateProfile,
    source: &LinearImage,
) -> std::result::Result<Rgb8Image, GpuError> {
    render_gpu_ewa_with_options(profile, source, true, true)
}

fn render_gpu_ewa_with_options(
    profile: &TemplateProfile,
    source: &LinearImage,
    allow_software: bool,
    force_fallback_adapter: bool,
) -> std::result::Result<Rgb8Image, GpuError> {
    if source.width != profile.source.width || source.height != profile.source.height {
        return Err(GpuError::Failed(format!(
            "source dimensions {}x{} do not match profile {}x{}",
            source.width, source.height, profile.source.width, profile.source.height
        )));
    }
    let out_w = profile.cropped_width();
    let out_h = profile.cropped_height();
    let source_width = profile.source.width as f32;
    let source_height = profile.source.height as f32;
    let output_width = out_w as f32;
    let output_height = out_h as f32;
    let source_bytes = source.pixels.len() as u64 * 12;
    let output_bytes = u64::from(out_w) * u64::from(out_h) * 4;
    let lut_bytes = EWA_LUT_SIZE as u64 * 4;
    let params_bytes = 64u64;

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
    if source_bytes > limits.max_buffer_size
        || source_bytes > limits.max_storage_buffer_binding_size
        || output_bytes > limits.max_buffer_size
        || output_bytes > limits.max_storage_buffer_binding_size
        || lut_bytes > limits.max_buffer_size
        || params_bytes > limits.max_buffer_size
    {
        return Err(GpuError::Unavailable(format!(
            "GPU buffers exceed device limits (source {source_bytes} bytes, output {output_bytes} bytes; max buffer {} bytes, max storage binding {} bytes)",
            limits.max_buffer_size, limits.max_storage_buffer_binding_size
        )));
    }
    let workgroups_x = out_w.div_ceil(8);
    let workgroups_y = out_h.div_ceil(8);
    if workgroups_x > limits.max_compute_workgroups_per_dimension
        || workgroups_y > limits.max_compute_workgroups_per_dimension
    {
        return Err(GpuError::Unavailable(
            "output dispatch exceeds max_compute_workgroups_per_dimension".into(),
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
    let params: [[f32; 4]; 4] = [
        [source_width, source_height, output_width, output_height],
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
            0.0,
            0.0,
        ],
    ];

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

    let source_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("GPanoR linear source"),
        contents: bytemuck::cast_slice(&source.pixels),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("GPanoR sRGB output"),
        size: output_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let lut_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("GPanoR EWA weight LUT"),
        contents: bytemuck::cast_slice(&lut),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    });
    let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("GPanoR render parameters"),
        contents: bytemuck::cast_slice(&params),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("GPanoR output readback"),
        size: output_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("GPanoR EWA bind group"),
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
        ],
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("GPanoR EWA encoder"),
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("GPanoR EWA pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(workgroups_x, workgroups_y, 1);
    }
    encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, output_bytes);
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
        .map_err(|error| GpuError::Failed(format!("GPU output map failed: {error}")))?;
    let view = slice
        .get_mapped_range()
        .map_err(|error| GpuError::Failed(format!("GPU mapped view failed: {error}")))?;
    let pixel_count = (out_w as usize) * (out_h as usize);
    let mut pixels = Vec::with_capacity(pixel_count);
    for chunk in view.chunks_exact(4) {
        let bytes: [u8; 4] = chunk.try_into().expect("chunks_exact(4) gives 4 bytes");
        pixels.push([bytes[0], bytes[1], bytes[2]]);
    }
    drop(view);
    staging_buffer.unmap();
    Ok(Rgb8Image {
        width: out_w,
        height: out_h,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn test_pattern(width: u32, height: u32) -> LinearImage {
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let u = x as f32 / (width - 1) as f32;
                let v = y as f32 / (height - 1) as f32;
                // Smooth, scene-like content. A pixel-periodic pattern would expose
                // the near-zero EWA weight sums (signed lobes) as numerical noise;
                // parity is about geometry and filtering for ordinary image content.
                pixels.push([
                    u * u,
                    v,
                    0.5 + 0.25 * (u * std::f32::consts::TAU).sin() * (v * std::f32::consts::TAU).cos(),
                ]);
            }
        }
        LinearImage {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn gpu_ewa_matches_cpu_reference() {
        let profile = small_profile();
        let source = test_pattern(64, 48);
        let cpu = render_cpu_ewa(&profile, &source).unwrap();
        let gpu = match render_gpu_ewa_for_test(&profile, &source) {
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
}
