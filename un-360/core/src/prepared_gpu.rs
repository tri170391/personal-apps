//! wgpu EWA backend over immutable prepared source tiles.
//!
//! The GPU job backend evaluates the same EWA LanczosSharp mapping as the
//! CPU reference. It normally uploads the conservative base-level source
//! region for the whole view. If that region is too large for one texture or
//! the 256 MB budget, each output tile instead uploads only its own needed
//! source region. Views that select a prefilter level still fall back to the
//! CPU prepared-source backend.

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::gpu::{GpuAdapterInfo, GpuContext};
use crate::gpano::PanoGeometry;
use crate::imageio::linear_to_srgb8;
use crate::prepared::{PreparedSource, PreparedTileReader};
use crate::prepared_export::{ExportTileJob, OUTPUT_TILE_EDGE};
use crate::render::{TileBackend, TileWorker};
use crate::resample::{
    ewa_lanczos_sharp_weight, needed_source_rect, needed_source_rect_for_output,
    view_uses_prefilter, LinearSource, EWA_LANCZOS_SHARP_SUPPORT,
};
use crate::view::{OutputPlan, Projection, View};

const GPU_MAX_SOURCE_BYTES: u64 = 256 * 1024 * 1024;
const LUT_SEGMENTS: usize = 8192;
const PARAM_BYTES: usize = 144;
static NEXT_GPU_TEST: AtomicU64 = AtomicU64::new(1);

fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    source_view: &wgpu::TextureView,
    lut: &wgpu::Buffer,
    output: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("un360-gpu-ewa"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: lut.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: output.as_entire_binding(),
            },
        ],
    })
}

fn upload_source_region(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    reader: &mut PreparedTileReader,
    geometry: &PanoGeometry,
    region: (usize, usize, usize, usize),
) -> Result<(wgpu::Texture, wgpu::TextureView), String> {
    let (region_x, region_x1, region_y, region_y1) = region;
    let region_w = region_x1 - region_x + 1;
    let region_h = region_y1 - region_y + 1;
    if reader.width() != geometry.crop_w.round() as usize
        || reader.height() != geometry.crop_h.round() as usize
    {
        return Err("prepared source dimensions do not match the GPano crop".into());
    }
    let max_dimension = device.limits().max_texture_dimension_2d as usize;
    if region_w > max_dimension || region_h > max_dimension {
        return Err(format!(
            "GPU source region {region_w}x{region_h} exceeds the {max_dimension}-pixel texture limit"
        ));
    }
    let source_bytes = (region_w as u64)
        .checked_mul(region_h as u64)
        .and_then(|pixels| pixels.checked_mul(16))
        .ok_or_else(|| "GPU source region size overflow".to_string())?;
    if source_bytes > GPU_MAX_SOURCE_BYTES {
        return Err(format!(
            "GPU source region needs {source_bytes} bytes, above the {GPU_MAX_SOURCE_BYTES}-byte budget"
        ));
    }
    let mut pixels = Vec::with_capacity(region_w * region_h * 16);
    for y in region_y..=region_y1 {
        for x in region_x..=region_x1 {
            let pixel = reader.sample(x, y)?;
            for channel in pixel {
                pixels.extend_from_slice(&channel.to_le_bytes());
            }
            pixels.extend_from_slice(&1.0_f32.to_le_bytes());
        }
    }
    let source_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("un360-gpu-source"),
        size: wgpu::Extent3d {
            width: region_w as u32,
            height: region_h as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &source_texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some((region_w * 16) as u32),
            rows_per_image: Some(region_h as u32),
        },
        wgpu::Extent3d {
            width: region_w as u32,
            height: region_h as u32,
            depth_or_array_layers: 1,
        },
    );
    let source_view = source_texture.create_view(&wgpu::TextureViewDescriptor::default());
    drop(pixels);
    Ok((source_texture, source_view))
}


#[derive(Debug, Clone, Default)]
pub(crate) struct GpuBackendDiagnostics {
    pub adapter: Option<GpuAdapterInfo>,
}

pub(crate) type SharedGpuBackendDiagnostics = Arc<Mutex<GpuBackendDiagnostics>>;

const SHADER: &str = r#"
struct Params {
    plan_width: f32, plan_height: f32, focal: f32, full_w: f32,
    full_h: f32, crop_w: f32, crop_h: f32, left: f32,
    top: f32, support: f32, region_x: f32, region_y: f32,
    region_w: f32, region_h: f32, source_w: f32, source_h: f32,
    lut_len: f32, projection: u32, wraps: u32, pad0: u32,
    tile_x0: f32, tile_y0: f32, tile_w: f32, tile_h: f32,
    o0: vec4<f32>, o1: vec4<f32>, o2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var source_tex: texture_2d<f32>;
@group(0) @binding(2) var<storage, read> lut: array<f32>;
@group(0) @binding(3) var<storage, read_write> output_values: array<vec4<f32>>;

const PI: f32 = 3.141592653589793;
const SUPPORT: f32 = 3.20302703169921;

fn wrap_coordinate(value: f32, width: f32) -> f32 {
    return value - floor(value / width) * width;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let local_x = i32(id.x);
    let local_y = i32(id.y);
    if (local_x >= i32(p.tile_w) || local_y >= i32(p.tile_h)) {
        return;
    }
    let output_index = local_y * i32(p.tile_w) + local_x;
    let output_x = p.tile_x0 + f32(local_x);
    let output_y = p.tile_y0 + f32(local_y);
    let x = (output_x + 0.5) - p.plan_width * 0.5;
    let y = p.plan_height * 0.5 - (output_y + 0.5);
    let focal = p.focal;
    var dx: f32;
    var dy: f32;
    var dz: f32;
    var ddx_dx: f32;
    var ddy_dx: f32;
    var ddz_dx: f32;
    var ddx_dy: f32;
    var ddy_dy: f32;
    var ddz_dy: f32;
    if (p.projection == 0u) {
        let wx = p.o0.x * x + p.o0.y * y + p.o0.z * focal;
        let wy = p.o1.x * x + p.o1.y * y + p.o1.z * focal;
        let wz = p.o2.x * x + p.o2.y * y + p.o2.z * focal;
        let length = sqrt(wx * wx + wy * wy + wz * wz);
        if (length == 0.0) {
            output_values[output_index] = vec4<f32>(0.0, 0.0, 0.0, 1.0);
            return;
        }
        dx = wx / length;
        dy = wy / length;
        dz = wz / length;
        let dw_dx = vec3<f32>(p.o0.x, p.o1.x, p.o2.x);
        let dw_dy = vec3<f32>(p.o0.y, p.o1.y, p.o2.y);
        let dot_dx = dot(vec3<f32>(dx, dy, dz), dw_dx);
        let dot_dy = dot(vec3<f32>(dx, dy, dz), dw_dy);
        ddx_dx = (dw_dx.x - dx * dot_dx) / length;
        ddy_dx = (dw_dx.y - dy * dot_dx) / length;
        ddz_dx = (dw_dx.z - dz * dot_dx) / length;
        ddx_dy = (dw_dy.x - dx * dot_dy) / length;
        ddy_dy = (dw_dy.y - dy * dot_dy) / length;
        ddz_dy = (dw_dy.z - dz * dot_dy) / length;
    } else if (p.projection == 1u) {
        let longitude = x / focal;
        let latitude = y / focal;
        let sin_lon = sin(longitude);
        let cos_lon = cos(longitude);
        let sin_lat = sin(latitude);
        let cos_lat = cos(latitude);
        let vx = sin_lon * cos_lat;
        let vy = sin_lat;
        let vz = cos_lon * cos_lat;
        dx = p.o0.x * vx + p.o0.y * vy + p.o0.z * vz;
        dy = p.o1.x * vx + p.o1.y * vy + p.o1.z * vz;
        dz = p.o2.x * vx + p.o2.y * vy + p.o2.z * vz;
        let ax = cos_lon * cos_lat / focal;
        let ay = 0.0;
        let az = -sin_lon * cos_lat / focal;
        let bx = -sin_lon * sin_lat / focal;
        let by = cos_lat / focal;
        let bz = -cos_lon * sin_lat / focal;
        ddx_dx = p.o0.x * ax + p.o0.y * ay + p.o0.z * az;
        ddy_dx = p.o1.x * ax + p.o1.y * ay + p.o1.z * az;
        ddz_dx = p.o2.x * ax + p.o2.y * ay + p.o2.z * az;
        ddx_dy = p.o0.x * bx + p.o0.y * by + p.o0.z * bz;
        ddy_dy = p.o1.x * bx + p.o1.y * by + p.o1.z * bz;
        ddz_dy = p.o2.x * bx + p.o2.y * by + p.o2.z * bz;
    } else {
        let focal_squared = focal * focal;
        let radius_squared = x * x + y * y;
        let denominator = 4.0 * focal_squared + radius_squared;
        let inverse = 1.0 / denominator;
        let inverse_squared = inverse * inverse;
        let local_x = 4.0 * focal * x * inverse;
        let local_y = 4.0 * focal * y * inverse;
        let local_z = (4.0 * focal_squared - radius_squared) * inverse;
        dx = p.o0.x * local_x + p.o0.y * local_y + p.o0.z * local_z;
        dy = p.o1.x * local_x + p.o1.y * local_y + p.o1.z * local_z;
        dz = p.o2.x * local_x + p.o2.y * local_y + p.o2.z * local_z;
        let derivative_xx = 4.0 * focal * (4.0 * focal_squared - x * x + y * y) * inverse_squared;
        let derivative_yx = -8.0 * focal * x * y * inverse_squared;
        let derivative_zx = -16.0 * focal_squared * x * inverse_squared;
        let derivative_yy = 4.0 * focal * (4.0 * focal_squared + x * x - y * y) * inverse_squared;
        let derivative_zy = -16.0 * focal_squared * y * inverse_squared;
        ddx_dx = p.o0.x * derivative_xx + p.o0.y * derivative_yx + p.o0.z * derivative_zx;
        ddy_dx = p.o1.x * derivative_xx + p.o1.y * derivative_yx + p.o1.z * derivative_zx;
        ddz_dx = p.o2.x * derivative_xx + p.o2.y * derivative_yx + p.o2.z * derivative_zx;
        ddx_dy = p.o0.x * derivative_yx + p.o0.y * derivative_yy + p.o0.z * derivative_zy;
        ddy_dy = p.o1.x * derivative_yx + p.o1.y * derivative_yy + p.o1.z * derivative_zy;
        ddz_dy = p.o2.x * derivative_yx + p.o2.y * derivative_yy + p.o2.z * derivative_zy;
    }
    var x_full = (atan2(dx, dz) / (2.0 * PI) + 0.5) * p.full_w;
    if (p.wraps == 1u) {
        x_full = wrap_coordinate(x_full, p.full_w);
    }
    var point_x = x_full - p.left;
    if (p.wraps == 1u) {
        if (point_x < 0.0) { point_x = point_x + p.full_w; }
        if (point_x >= p.full_w) { point_x = point_x - p.full_w; }
    }
    let point_y = (0.5 - asin(clamp(dy, -1.0, 1.0)) / PI) * p.full_h - p.top;
    let epsilon = 1e-9 * max(max(p.full_w, p.full_h), 1.0);
    if (point_x < -epsilon || point_x > p.crop_w + epsilon ||
        point_y < -epsilon || point_y > p.crop_h + epsilon) {
        output_values[output_index] = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return;
    }
    let horizontal = dx * dx + dz * dz;
    let vertical = 1.0 - dy * dy;
    if (horizontal < 1e-18 || vertical < 1e-18) {
        output_values[output_index] = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return;
    }
    let dlon_dx = (dz * ddx_dx - dx * ddz_dx) / horizontal;
    let dlon_dy = (dz * ddx_dy - dx * ddz_dy) / horizontal;
    let dlat_dx = ddy_dx / sqrt(vertical);
    let dlat_dy = ddy_dy / sqrt(vertical);
    let pixels_per_radian_x = p.full_w / (2.0 * PI);
    let pixels_per_radian_y = p.full_h / PI;
    let j00 = pixels_per_radian_x * dlon_dx;
    let j01 = pixels_per_radian_x * dlon_dy;
    let j10 = -pixels_per_radian_y * dlat_dx;
    let j11 = -pixels_per_radian_y * dlat_dy;
    let determinant = j00 * j11 - j01 * j10;
    if (abs(determinant) < 1e-18) {
        output_values[output_index] = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return;
    }
    let inverse_det = 1.0 / determinant;
    let extent_x = SUPPORT * sqrt(j00 * j00 + j01 * j01);
    let extent_y = SUPPORT * sqrt(j10 * j10 + j11 * j11);
    let min_source_x = i32(floor(point_x - extent_x - 0.5));
    let max_source_x = i32(ceil(point_x + extent_x - 0.5));
    let min_source_y = i32(floor(point_y - extent_y - 0.5));
    let max_source_y = i32(ceil(point_y + extent_y - 0.5));
    var sum = vec3<f32>(0.0);
    var weight_sum = 0.0;
    for (var source_y = min_source_y; source_y <= max_source_y; source_y = source_y + 1) {
        if (source_y < 0 || source_y >= i32(p.source_h)) { continue; }
        let ey = f32(source_y) + 0.5 - point_y;
        for (var source_x = min_source_x; source_x <= max_source_x; source_x = source_x + 1) {
            var wrapped_x = source_x;
            if (p.wraps == 1u) {
                wrapped_x = i32(wrap_coordinate(f32(source_x), p.source_w));
            } else if (source_x < 0 || source_x >= i32(p.source_w)) {
                continue;
            }
            let ex = f32(source_x) + 0.5 - point_x;
            let u_x = (j11 * ex - j01 * ey) * inverse_det;
            let u_y = (-j10 * ex + j00 * ey) * inverse_det;
            let radius = sqrt(u_x * u_x + u_y * u_y);
            if (radius >= SUPPORT) { continue; }
            let lut_position = radius / SUPPORT * p.lut_len;
            let lut_index = i32(floor(lut_position));
            if (lut_index < 0 || lut_index >= i32(p.lut_len)) { continue; }
            let weight = mix(lut[lut_index], lut[lut_index + 1], lut_position - f32(lut_index));
            if (weight <= 0.0) { continue; }
            let texture_x = wrapped_x - i32(p.region_x);
            let texture_y = source_y - i32(p.region_y);
            if (texture_x < 0 || texture_y < 0 ||
                texture_x >= i32(p.region_w) || texture_y >= i32(p.region_h)) { continue; }
            let sample = textureLoad(source_tex, vec2<i32>(texture_x, texture_y), 0).rgb;
            sum = sum + sample * weight;
            weight_sum = weight_sum + weight;
        }
    }
    var rgb = vec3<f32>(0.0);
    if (weight_sum > 0.0) { rgb = sum / weight_sum; }
    output_values[output_index] = vec4<f32>(rgb, 1.0);
}
"#;

struct GpuExportBackend {
    geometry: Arc<PanoGeometry>,
    view: Arc<View>,
    plan: OutputPlan,
    source: Arc<PreparedSource>,
    region: (usize, usize, usize, usize),
    per_tile: bool,
    diagnostics: Option<SharedGpuBackendDiagnostics>,
}

impl TileBackend<ExportTileJob, Vec<u8>> for GpuExportBackend {
    fn worker_count(&self) -> usize {
        1
    }

    fn create_worker(&self) -> Result<Box<dyn TileWorker<ExportTileJob, Vec<u8>>>, String> {
        let mut reader = self.source.open_reader().map_err(|error| error.to_string())?;
        let levels = reader.prefilter_levels();
        if view_uses_prefilter(&self.geometry, &self.view, &self.plan, &levels, &|| false)
            .map_err(|error| error.to_string())?
        {
            return Err("the view selects a prefilter level".into());
        }
        if self.per_tile {
            let worker = PerTileGpuExportWorker::new(
                Arc::clone(&self.geometry),
                Arc::clone(&self.view),
                self.plan,
                reader,
                self.diagnostics.as_ref(),
            )?;
            return Ok(Box::new(worker));
        }
        let worker = GpuExportWorker::new(
            Arc::clone(&self.geometry),
            Arc::clone(&self.view),
            self.plan,
            &mut reader,
            self.region,
            OUTPUT_TILE_EDGE,
            OUTPUT_TILE_EDGE,
            self.diagnostics.as_ref(),
        )?;
        Ok(Box::new(worker))
    }
}

pub(crate) fn create_gpu_backend(
    geometry: &PanoGeometry,
    view: &View,
    plan: OutputPlan,
    source: Arc<PreparedSource>,
    cancelled: &dyn Fn() -> bool,
    diagnostics: Option<SharedGpuBackendDiagnostics>,
) -> Result<Box<dyn TileBackend<ExportTileJob, Vec<u8>>>, String> {
    create_gpu_backend_with_limit(
        geometry,
        view,
        plan,
        source,
        cancelled,
        diagnostics,
        GPU_MAX_SOURCE_BYTES,
    )
}

fn create_gpu_backend_with_limit(
    geometry: &PanoGeometry,
    view: &View,
    plan: OutputPlan,
    source: Arc<PreparedSource>,
    cancelled: &dyn Fn() -> bool,
    diagnostics: Option<SharedGpuBackendDiagnostics>,
    whole_region_byte_limit: u64,
) -> Result<Box<dyn TileBackend<ExportTileJob, Vec<u8>>>, String> {
    let region = needed_source_rect(geometry, view, &plan, &[], OUTPUT_TILE_EDGE, cancelled)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "the view has no source region".to_string())?;
    let width = region.1 - region.0 + 1;
    let height = region.3 - region.2 + 1;
    let bytes = (width as u64)
        .checked_mul(height as u64)
        .and_then(|pixels| pixels.checked_mul(16))
        .ok_or_else(|| "GPU source region size overflow".to_string())?;
    Ok(Box::new(GpuExportBackend {
        geometry: Arc::new(geometry.clone()),
        view: Arc::new(view.clone()),
        plan,
        source,
        region,
        per_tile: bytes > whole_region_byte_limit,
        diagnostics,
    }))
}

struct GpuExportWorker {
    geometry: Arc<PanoGeometry>,
    view: Arc<View>,
    plan: OutputPlan,
    context: GpuContext,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    lut: wgpu::Buffer,
    source_view: wgpu::TextureView,
    _source_texture: wgpu::Texture,
    region: (usize, usize, usize, usize),
    output: wgpu::Buffer,
    staging: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    max_tile_bytes: u64,
}

impl GpuExportWorker {
    fn new(
        geometry: Arc<PanoGeometry>,
        view: Arc<View>,
        plan: OutputPlan,
        reader: &mut crate::prepared::PreparedTileReader,
        region: (usize, usize, usize, usize),
        max_tile_width: usize,
        max_tile_height: usize,
        diagnostics: Option<&SharedGpuBackendDiagnostics>,
    ) -> Result<Self, String> {
        let context = GpuContext::new().map_err(|error| error.to_string())?;
        if let Some(diagnostics) = diagnostics {
            if let Ok(mut guard) = diagnostics.lock() {
                guard.adapter = Some(context.adapter().clone());
            }
        }
        let device = context.device();
        let queue = context.queue();
        let (source_texture, source_view) =
            upload_source_region(device, queue, reader, &geometry, region)?;
        let mut lut_values = Vec::with_capacity(LUT_SEGMENTS + 1);
        for index in 0..=LUT_SEGMENTS {
            let radius = EWA_LANCZOS_SHARP_SUPPORT * index as f64 / LUT_SEGMENTS as f64;
            lut_values.push(ewa_lanczos_sharp_weight(radius) as f32);
        }
        let mut lut_bytes = Vec::with_capacity(lut_values.len() * 4);
        for value in lut_values {
            lut_bytes.extend_from_slice(&value.to_le_bytes());
        }
        let lut = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("un360-gpu-ewa-lut"),
            size: lut_bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&lut, 0, &lut_bytes);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("un360-gpu-params"),
            size: PARAM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("un360-gpu-ewa"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("un360-gpu-ewa"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        let max_tile_bytes = (max_tile_width.max(1) as u64)
            .checked_mul(max_tile_height.max(1) as u64)
            .and_then(|pixels| pixels.checked_mul(16))
            .ok_or_else(|| "GPU tile buffer size overflow".to_string())?;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("un360-gpu-output"),
            size: max_tile_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("un360-gpu-staging"),
            size: max_tile_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = make_bind_group(
            device,
            &layout,
            &params,
            &source_view,
            &lut,
            &output,
        );
        Ok(Self {
            geometry,
            view,
            plan,
            context,
            pipeline,
            layout,
            params,
            lut,
            source_view,
            _source_texture: source_texture,
            region,
            output,
            staging,
            bind_group,
            max_tile_bytes,
        })
    }

    /// Replace the uploaded source region for a new output tile. The device,
    /// pipeline, LUT, output/staging buffers and parameter buffer stay alive;
    /// only the source texture and its bind group are rebuilt.
    fn replace_source_region(
        &mut self,
        reader: &mut PreparedTileReader,
        region: (usize, usize, usize, usize),
    ) -> Result<(), String> {
        let (source_texture, source_view) = {
            let device = self.context.device();
            let queue = self.context.queue();
            upload_source_region(device, queue, reader, &self.geometry, region)?
        };
        self._source_texture = source_texture;
        self.source_view = source_view;
        self.region = region;
        let device = self.context.device();
        self.bind_group = make_bind_group(
            device,
            &self.layout,
            &self.params,
            &self.source_view,
            &self.lut,
            &self.output,
        );
        Ok(())
    }

    fn params_bytes(&self, job: &ExportTileJob) -> Vec<u8> {
        let orientation = self.view.orientation.to_mat3();
        let projection = match self.view.projection {
            Projection::Rectilinear => 0u32,
            Projection::Cylindrical => 1u32,
            Projection::Stereographic => 2u32,
        };
        let mut bytes = Vec::with_capacity(PARAM_BYTES);
        push_f32(&mut bytes, self.plan.width as f32);
        push_f32(&mut bytes, self.plan.height as f32);
        push_f32(&mut bytes, self.plan.focal_px as f32);
        push_f32(&mut bytes, self.geometry.full_w as f32);
        push_f32(&mut bytes, self.geometry.full_h as f32);
        push_f32(&mut bytes, self.geometry.crop_w as f32);
        push_f32(&mut bytes, self.geometry.crop_h as f32);
        push_f32(&mut bytes, self.geometry.left as f32);
        push_f32(&mut bytes, self.geometry.top as f32);
        push_f32(&mut bytes, EWA_LANCZOS_SHARP_SUPPORT as f32);
        push_f32(&mut bytes, self.region.0 as f32);
        push_f32(&mut bytes, self.region.2 as f32);
        push_f32(&mut bytes, (self.region.1 - self.region.0 + 1) as f32);
        push_f32(&mut bytes, (self.region.3 - self.region.2 + 1) as f32);
        push_f32(&mut bytes, self.geometry.source_w as f32);
        push_f32(&mut bytes, self.geometry.source_h as f32);
        push_f32(&mut bytes, LUT_SEGMENTS as f32);
        bytes.extend_from_slice(&projection.to_le_bytes());
        bytes.extend_from_slice(&(self.geometry.wraps_longitude as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        push_f32(&mut bytes, job.x0 as f32);
        push_f32(&mut bytes, job.y0 as f32);
        push_f32(&mut bytes, (job.x1 - job.x0) as f32);
        push_f32(&mut bytes, (job.y1 - job.y0) as f32);
        for row in orientation {
            bytes.extend_from_slice(&(row[0] as f32).to_le_bytes());
            bytes.extend_from_slice(&(row[1] as f32).to_le_bytes());
            bytes.extend_from_slice(&(row[2] as f32).to_le_bytes());
            bytes.extend_from_slice(&0.0_f32.to_le_bytes());
        }
        debug_assert_eq!(bytes.len(), PARAM_BYTES);
        bytes
    }

    fn render_tile(
        &self,
        job: &ExportTileJob,
        output: &wgpu::Buffer,
        staging: &wgpu::Buffer,
        bind_group: &wgpu::BindGroup,
        output_size: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        let device = self.context.device();
        let queue = self.context.queue();
        let tile_width = job.x1 - job.x0;
        let tile_height = job.y1 - job.y0;
        let params = self.params_bytes(job);
        queue.write_buffer(&self.params, 0, &params);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("un360-gpu-ewa"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("un360-gpu-ewa"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.dispatch_workgroups(
                (tile_width as u32).div_ceil(8),
                (tile_height as u32).div_ceil(8),
                1,
            );
        }
        encoder.copy_buffer_to_buffer(output, 0, staging, 0, output_size);
        queue.submit(Some(encoder.finish()));
        let slice = staging.slice(..output_size);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| error.to_string())?;
        receiver
            .recv()
            .map_err(|_| "GPU map callback missing".to_string())?
            .map_err(|error| error.to_string())?;
        if cancelled() {
            staging.unmap();
            return Err("cancelled".into());
        }
        let mapped = slice
            .get_mapped_range()
            .map_err(|error| error.to_string())?;
        let mut rgb = Vec::with_capacity(tile_width * tile_height * 3);
        for pixel in mapped.chunks_exact(16) {
            let red = f32::from_le_bytes(pixel[0..4].try_into().expect("four bytes"));
            let green = f32::from_le_bytes(pixel[4..8].try_into().expect("four bytes"));
            let blue = f32::from_le_bytes(pixel[8..12].try_into().expect("four bytes"));
            rgb.push(linear_to_srgb8(red));
            rgb.push(linear_to_srgb8(green));
            rgb.push(linear_to_srgb8(blue));
        }
        drop(mapped);
        staging.unmap();
        Ok(rgb)
    }
}

fn push_f32(bytes: &mut Vec<u8>, value: f32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

impl TileWorker<ExportTileJob, Vec<u8>> for GpuExportWorker {
    fn render(
        &mut self,
        job: &ExportTileJob,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        if cancelled() {
            return Err("cancelled".into());
        }
        progress(0.0);
        let device = self.context.device();
        let tile_width = job.x1 - job.x0;
        let tile_height = job.y1 - job.y0;
        let output_size = (tile_width as u64)
            .checked_mul(tile_height as u64)
            .and_then(|pixels| pixels.checked_mul(16))
            .ok_or_else(|| "GPU output tile size overflow".to_string())?;
        let rgb = if output_size <= self.max_tile_bytes {
            self.render_tile(
                job,
                &self.output,
                &self.staging,
                &self.bind_group,
                output_size,
                cancelled,
            )?
        } else {
            let output = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("un360-gpu-output-oversize"),
                size: output_size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("un360-gpu-staging-oversize"),
                size: output_size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = make_bind_group(
                device,
                &self.layout,
                &self.params,
                &self.source_view,
                &self.lut,
                &output,
            );
            self.render_tile(job, &output, &staging, &bind_group, output_size, cancelled)?
        };
        progress(1.0);
        Ok(rgb)
    }
}

/// GPU export worker that uploads only the source region needed by the
/// current output tile. Large views can therefore use the GPU even when their
/// combined source region would exceed a single texture or the 256 MB budget.
struct PerTileGpuExportWorker {
    geometry: Arc<PanoGeometry>,
    view: Arc<View>,
    plan: OutputPlan,
    reader: PreparedTileReader,
    worker: GpuExportWorker,
}

impl PerTileGpuExportWorker {
    fn new(
        geometry: Arc<PanoGeometry>,
        view: Arc<View>,
        plan: OutputPlan,
        mut reader: PreparedTileReader,
        diagnostics: Option<&SharedGpuBackendDiagnostics>,
    ) -> Result<Self, String> {
        let worker = GpuExportWorker::new(
            Arc::clone(&geometry),
            Arc::clone(&view),
            plan,
            &mut reader,
            (0, 0, 0, 0),
            OUTPUT_TILE_EDGE,
            OUTPUT_TILE_EDGE,
            diagnostics,
        )?;
        Ok(Self {
            geometry,
            view,
            plan,
            reader,
            worker,
        })
    }
}

impl TileWorker<ExportTileJob, Vec<u8>> for PerTileGpuExportWorker {
    fn render(
        &mut self,
        job: &ExportTileJob,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        if cancelled() {
            return Err("cancelled".into());
        }
        let region = needed_source_rect_for_output(
            &self.geometry,
            &self.view,
            &self.plan,
            &[],
            OUTPUT_TILE_EDGE,
            job.x0,
            job.x1,
            job.y0,
            job.y1,
            cancelled,
        )
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "output tile has no source region".to_string())?;
        self.worker.replace_source_region(&mut self.reader, region)?;
        self.worker.render(job, progress, cancelled)
    }
}


/// Persistent GPU worker for preview frames.
///
/// The preview proxy is uploaded once, in full, instead of recomputing and
/// re-uploading a view-dependent source region for every frame.  Frame changes
/// only refresh the view/plan parameters, so the device, pipeline, LUT,
/// source texture, buffers and bind group stay alive for the editing session.
pub(crate) struct PreviewGpuWorker {
    worker: GpuExportWorker,
}

impl PreviewGpuWorker {
    pub(crate) fn new_full_source(
        geometry: Arc<PanoGeometry>,
        view: &View,
        plan: OutputPlan,
        reader: &mut crate::prepared::PreparedTileReader,
        max_tile_width: usize,
        max_tile_height: usize,
    ) -> Result<Self, String> {
        let source_w = geometry.source_w as usize;
        let source_h = geometry.source_h as usize;
        if source_w == 0 || source_h == 0 {
            return Err("the preview source has no pixels".into());
        }
        let region = (0, source_w - 1, 0, source_h - 1);
        let worker = GpuExportWorker::new(
            geometry,
            Arc::new(view.clone()),
            plan,
            reader,
            region,
            max_tile_width,
            max_tile_height,
            None,
        )?;
        Ok(Self { worker })
    }

    pub(crate) fn set_frame(&mut self, view: &View, plan: OutputPlan) {
        self.worker.view = Arc::new(view.clone());
        self.worker.plan = plan;
    }

    pub(crate) fn adapter(&self) -> &GpuAdapterInfo {
        self.worker.context.adapter()
    }

    pub(crate) fn render_job(
        &mut self,
        job: &ExportTileJob,
        progress: &mut dyn FnMut(f32),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, String> {
        self.worker.render(job, progress, cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpano::{Pose, ValidationState};
    use crate::imageio::{encode_jpeg_v1, linear_to_srgb8};
    use crate::render::render_tiles;
    use crate::resample::{render_ewa_region_with_source_progress, LinearImage};
    use crate::view::{Aspect, Projection};

    fn geometry_for(width: u32, height: u32) -> PanoGeometry {
        PanoGeometry {
            full_w: width as f64,
            full_h: height as f64,
            crop_w: width as f64,
            crop_h: height as f64,
            left: 0.0,
            top: 0.0,
            source_w: width,
            source_h: height,
            wraps_longitude: true,
            exif_orientation: 1,
            pose: Pose::default(),
            use_panorama_viewer: Some(true),
            warnings: Vec::new(),
            state: ValidationState::Ok,
        }
    }

    #[test]
    fn gpu_ewa_shader_parses_and_validates() {
        let module = naga::front::wgsl::parse_str(SHADER).expect("WGSL must parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("WGSL must validate");
    }

    #[test]
    fn gpu_ewa_tile_matches_cpu_when_an_adapter_is_available() {
        if GpuContext::new().is_err() {
            return;
        }
        let width = 320usize;
        let height = 160usize;
        let mut image = LinearImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                image.pixels[y * width + x] = [
                    (x as f32 + 1.0) / width as f32,
                    (y as f32 + 1.0) / height as f32,
                    ((x + y) % 17) as f32 / 17.0,
                ];
            }
        }
        let jpeg = encode_jpeg_v1(&image).unwrap();
        let geometry = geometry_for(width as u32, height as u32);
        let view = View::from_euler(0.0, 0.0, 0.0, 50.0_f64.to_radians(), Aspect::R16x9);
        let plan = geometry.plan_output(&view).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "un360-gpu-parity-{}-{}",
            std::process::id(),
            NEXT_GPU_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let source = Arc::new(PreparedSource::from_jpeg(&geometry, &jpeg, &directory).unwrap());
        let job = ExportTileJob {
            x0: 0,
            x1: plan.width as usize,
            y0: 0,
            y1: plan.height as usize,
        };
        let backend =
            create_gpu_backend(&geometry, &view, plan, Arc::clone(&source), &|| false, None)
                .unwrap();
        let mut gpu_rgb = Vec::new();
        render_tiles(
            backend.as_ref(),
            std::slice::from_ref(&job),
            &mut |_| {},
            &mut |_job, rgb| {
                gpu_rgb = rgb;
                Ok(())
            },
            &|| false,
        )
        .unwrap();

        let mut reader = source.open_reader().unwrap();
        let mut cpu_rgb = Vec::new();
        let mut sink = |_output_y: usize, row: &[[f32; 3]]| {
            for pixel in row {
                cpu_rgb.push(linear_to_srgb8(pixel[0]));
                cpu_rgb.push(linear_to_srgb8(pixel[1]));
                cpu_rgb.push(linear_to_srgb8(pixel[2]));
            }
        };
        render_ewa_region_with_source_progress(
            &geometry,
            &view,
            &plan,
            &mut reader,
            0,
            plan.width as usize,
            0,
            plan.height as usize,
            &mut sink,
            &mut |_| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(gpu_rgb.len(), cpu_rgb.len());
        let total_difference: usize = gpu_rgb
            .iter()
            .zip(&cpu_rgb)
            .map(|(gpu, cpu)| gpu.abs_diff(*cpu) as usize)
            .sum();
        let maximum_difference = gpu_rgb
            .iter()
            .zip(&cpu_rgb)
            .map(|(gpu, cpu)| gpu.abs_diff(*cpu))
            .max()
            .unwrap_or(0);
        let _ = std::fs::remove_dir_all(&directory);
        assert!(
            maximum_difference <= 2 && total_difference * 2 < gpu_rgb.len(),
            "GPU EWA differs from CPU EWA: max {maximum_difference}, total {total_difference} over {} bytes",
            gpu_rgb.len()
        );
    }

    #[test]
    fn gpu_ewa_multi_tile_matches_single_job_when_an_adapter_is_available() {
        if GpuContext::new().is_err() {
            return;
        }
        let width = 2048usize;
        let height = 1024usize;
        let mut rgb8 = vec![0u8; width * height * 3];
        for y in 0..height {
            for x in 0..width {
                let index = (y * width + x) * 3;
                rgb8[index] = (x * 255 / (width - 1)) as u8;
                rgb8[index + 1] = (y * 255 / (height - 1)) as u8;
                rgb8[index + 2] = (((x / 64 + y / 64) % 2) * 200 + 20) as u8;
            }
        }
        let geometry = geometry_for(width as u32, height as u32);
        let view = View::from_euler(
            0.0,
            0.0,
            0.0,
            std::f64::consts::PI,
            Aspect::R16x9,
        )
        .with_projection(Projection::Cylindrical);
        let plan = geometry.plan_output(&view).unwrap();
        assert!(
            plan.height > 512,
            "fixture must span more than one output tile row"
        );
        let directory = std::env::temp_dir().join(format!(
            "un360-gpu-multi-tile-{}-{}",
            std::process::id(),
            NEXT_GPU_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let source = PreparedSource::from_srgb_rgb(&geometry, &rgb8, &directory).unwrap();
        let mut jobs = Vec::new();
        for y0 in (0..plan.height as usize).step_by(512) {
            for x0 in (0..plan.width as usize).step_by(512) {
                jobs.push(ExportTileJob {
                    x0,
                    x1: (x0 + 512).min(plan.width as usize),
                    y0,
                    y1: (y0 + 512).min(plan.height as usize),
                });
            }
        }
        let backend =
            create_gpu_backend_with_limit(
                &geometry,
                &view,
                plan,
                Arc::clone(&source),
                &|| false,
                None,
                1,
            )
                .unwrap();
        let mut gpu_rgb = vec![0u8; plan.width as usize * plan.height as usize * 3];
        let gpu_width = plan.width as usize;
        render_tiles(
            backend.as_ref(),
            &jobs,
            &mut |_| {},
            &mut |job, rgb| {
                let row_bytes = (job.x1 - job.x0) * 3;
                for row in 0..(job.y1 - job.y0) {
                    let destination = ((job.y0 + row) * gpu_width + job.x0) * 3;
                    let source = row * row_bytes;
                    gpu_rgb[destination..destination + row_bytes]
                        .copy_from_slice(&rgb[source..source + row_bytes]);
                }
                Ok(())
            },
            &|| false,
        )
        .unwrap();

        let reference_job = ExportTileJob {
            x0: 0,
            x1: plan.width as usize,
            y0: 0,
            y1: plan.height as usize,
        };
        let reference_backend =
            create_gpu_backend(&geometry, &view, plan, Arc::clone(&source), &|| false, None)
                .unwrap();
        let mut reference_rgb = vec![0u8; plan.width as usize * plan.height as usize * 3];
        render_tiles(
            reference_backend.as_ref(),
            std::slice::from_ref(&reference_job),
            &mut |_| {},
            &mut |_job, rgb| {
                reference_rgb.copy_from_slice(&rgb);
                Ok(())
            },
            &|| false,
        )
        .unwrap();
        let total_difference: usize = gpu_rgb
            .iter()
            .zip(&reference_rgb)
            .map(|(gpu, reference)| gpu.abs_diff(*reference) as usize)
            .sum();
        let maximum_difference = gpu_rgb
            .iter()
            .zip(&reference_rgb)
            .map(|(gpu, reference)| gpu.abs_diff(*reference))
            .max()
            .unwrap_or(0);
        let _ = std::fs::remove_dir_all(&directory);
        assert!(
            maximum_difference <= 2 && total_difference * 2 < gpu_rgb.len(),
            "multi-tile GPU EWA differs from a single-job GPU render: max {maximum_difference}, total {total_difference} over {} bytes",
            gpu_rgb.len()
        );
    }
}
