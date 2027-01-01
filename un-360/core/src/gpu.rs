//! Shared wgpu device bootstrap for the GPU render backend.
//!
//! Metal is enabled on Apple targets and Vulkan on Android/Linux.  Device
//! creation is explicit so CPU fallback can remain the default when a device
//! cannot be created or the source exceeds GPU limits.

use std::fmt;

/// A GPU device and queue pair used by one render backend.
pub struct GpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: GpuAdapterInfo,
}

/// Compact, display-friendly snapshot of the adapter selected for GPU work.
#[derive(Debug, Clone)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub driver_info: String,
    pub vendor_id: u32,
    pub device_id: u32,
}

/// Why a GPU renderer could not be created.
#[derive(Debug, Clone)]
pub struct GpuInitError(String);

impl fmt::Display for GpuInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GpuInitError {}

impl GpuContext {
    /// Request a high-performance adapter and a default device.
    pub fn new() -> Result<Self, GpuInitError> {
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_without_display_handle(),
        );
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .map_err(|error| GpuInitError(format!("no GPU adapter: {error}")))?;
        let adapter_info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("un360-gpu"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|error| GpuInitError(format!("no GPU device: {error}")))?;
        Ok(Self {
            device,
            queue,
            adapter: GpuAdapterInfo {
                name: adapter_info.name,
                backend: format!("{:?}", adapter_info.backend),
                device_type: format!("{:?}", adapter_info.device_type),
                driver: adapter_info.driver,
                driver_info: adapter_info.driver_info,
                vendor_id: adapter_info.vendor,
                device_id: adapter_info.device,
            },
        })
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn adapter(&self) -> &GpuAdapterInfo {
        &self.adapter
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const TEST_SHADER: &str = r#"
@group(0) @binding(0) var<storage, read> input_values: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_values: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if (index < arrayLength(&input_values)) {
        output_values[index] = input_values[index] + 1u;
    }
}
"#;

    #[test]
    fn gpu_compute_round_trip_when_an_adapter_is_available() {
        let Ok(context) = GpuContext::new() else {
            // Headless CI runners may not expose a Metal/Vulkan adapter.
            return;
        };
        let device = context.device();
        let queue = context.queue();
        let values: Vec<u32> = (0..64).collect();
        let bytes: Vec<u8> = values.iter().flat_map(|value| value.to_le_bytes()).collect();
        let input = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu-test-input"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&input, 0, &bytes);
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu-test-output"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu-test-staging"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("un360-gpu-test"),
            source: wgpu::ShaderSource::Wgsl(TEST_SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("un360-gpu-test"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind_group_layout = pipeline.get_bind_group_layout(0);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("un360-gpu-test"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("un360-gpu-test"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("un360-gpu-test"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes.len() as u64);
        queue.submit(Some(encoder.finish()));
        let slice = staging.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("GPU wait failed");
        receiver.recv().expect("GPU map callback missing").expect("GPU map failed");
        let result: Vec<u32> = slice
            .get_mapped_range()
            .expect("GPU buffer mapping is not readable")
            .chunks_exact(4)
            .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("four bytes")))
            .collect();
        staging.unmap();
        let expected: Vec<u32> = values.iter().map(|value| value + 1).collect();
        assert_eq!(result, expected);
    }
}
