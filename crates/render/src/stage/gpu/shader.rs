//! The memory bench's second device, spelled on the stage side with the rest of wgpu.

use std::time::Duration;

use super::ready;

/// A second device in the process, opened as `NativeShell`'s shader renderer opens its own at the
/// pinned revision (Direct3D 12 with FXC, low power, its limits and memory hint), with one pipeline drawn
/// once, so the runtime, driver and compiler state the shell's shader Kumo loads is already here.
pub(crate) fn shader_device() -> (wgpu::Device, wgpu::Queue) {
    checked_shader_device(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    })
}

pub(crate) fn assert_committed_shader_allocations() {
    drop(checked_shader_device(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: true,
        ..Default::default()
    }));
}

fn checked_shader_device(
    options: &wgpu::RequestAdapterOptions<'_, '_>,
) -> (wgpu::Device, wgpu::Queue) {
    let (device, queue) = shader_device_on(options, 1 << 20..2 << 20);
    let report = device
        .generate_allocator_report()
        .expect("a DX12 allocator");
    assert_eq!(report.total_reserved_bytes, 0, "no shared shader blocks");
    (device, queue)
}

fn shader_device_on(
    options: &wgpu::RequestAdapterOptions<'_, '_>,
    blocks: std::ops::Range<u64>,
) -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::new(super::instance_descriptor());
    let adapter = ready(instance.request_adapter(options))
        .and_then(Result::ok)
        .expect("an adapter");
    let required_limits = wgpu::Limits {
        max_non_sampler_bindings: 4_096,
        ..wgpu::Limits::downlevel_webgl2_defaults()
    }
    .using_resolution(adapter.limits());
    let (device, queue) = ready(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits,
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: blocks,
        },
        ..wgpu::DeviceDescriptor::default()
    }))
    .and_then(Result::ok)
    .expect("a device");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                return vec4f(vec2f(f32(i & 1u), f32(i >> 1u)) * 4.0 - 1.0, 0.0, 1.0);
            }
            @fragment fn f() -> @location(0) vec4f { return vec4f(1.0, 0.5, 0.0, 1.0); }"
                .into(),
        ),
    });
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(format.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..wgpu::RenderPassDescriptor::default()
        });
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    queue.submit([encoder.finish()]);
    let wait = wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(10)),
    };
    device
        .poll(wait)
        .expect("the shader device's frame finishes");
    (device, queue)
}

pub(crate) fn assert_lost_shader_allocations() {
    let (device, queue) = shader_device_on(
        &wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        },
        4 << 20..64 << 20,
    );
    let allocated = || {
        device
            .generate_allocator_report()
            .expect("a Direct3D 12 allocator")
            .total_allocated_bytes
    };
    let before = allocated();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 65_536,
        usage: wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut watch = super::Watch::new(&device, &queue).expect("a live device");
    let gate = watch.hold(&device);
    queue.write_buffer(&buffer, 0, &[9, 5, 2, 7]);
    queue.submit([]);
    let (done, completion) = std::sync::mpsc::channel();
    queue.on_submitted_work_done(move || {
        done.send(()).expect("the test still receives");
    });
    assert!(watch.mark(), "the live queue accepts the private marker");
    assert_eq!(watch.reached(), Some(false), "the gate holds the copy");
    gate.open();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while watch.reached() == Some(false) && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    // Only the test knows the copy finished: even the old allocator can safely release it.
    assert_eq!(watch.reached(), Some(true), "the copy finished on the GPU");
    let with_copy = allocated();
    assert!(with_copy > before, "the copy owns GPU allocations");
    super::platform::remove(&device);
    drop(queue);
    assert_eq!(
        completion.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected),
        "device loss drops the callback without reporting completion"
    );
    assert_eq!(allocated(), with_copy, "loss is not retirement");
    buffer.destroy();
    assert_eq!(
        allocated(),
        with_copy,
        "destroy transfers the raw allocation"
    );
}
