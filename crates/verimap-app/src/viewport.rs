//! Draws a scan into a texture that the interface shows as an image.
//!
//! The scan has its own texture so that it can use fewer pixels than the
//! screen, which phones need, and so that it is only drawn when something
//! changed.

use std::time::Duration;

use eframe::{
    egui,
    egui_wgpu::{RenderState, wgpu},
};
use glam::{Mat3, UVec2, Vec3};

use crate::{
    camera::Camera,
    order::{Sight, Sorter},
    pick::Splat,
    scan::{Color, Scan, ScanError, Shades},
};

/// Matches the interface's own colors, so no conversion is needed.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Bytes per splat in the shader's `Splat`.
const SPLAT_BYTES: usize = 40;
/// Bytes per splat in the shader's `shades`.
const SHADE_BYTES: usize = 48;
/// Bytes in the shader's `View`.
const VIEW_BYTES: usize = 80;

/// How much work to spend on a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    /// Scan pixels per screen pixel, along each side.
    pub resolution: f32,
    /// Color changes with the viewing direction: 0 for none, up to 3.
    pub shading: u8,
    /// How far each splat is drawn, in standard deviations.
    pub reach: f32,
}

impl Quality {
    /// A good start for this kind of device.
    pub fn for_device() -> Self {
        if cfg!(target_os = "android") {
            Self {
                resolution: 0.75,
                shading: 1,
                reach: 2.5,
            }
        } else {
            Self {
                resolution: 1.0,
                shading: 3,
                reach: 3.0,
            }
        }
    }
}

/// Everything that decides what the picture looks like, except the order.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawn {
    camera: Camera,
    quality: Quality,
    size: UVec2,
}

/// A scan on the graphics chip.
pub struct Viewport {
    pipeline: wgpu::RenderPipeline,
    bindings: wgpu::BindGroup,
    view: wgpu::Buffer,
    order: wgpu::Buffer,
    visible: u32,
    orders: usize,
    sorter: Sorter,
    target: Option<Target>,
    drawn: Option<Drawn>,
}

struct Target {
    view: wgpu::TextureView,
    id: egui::TextureId,
    size: UVec2,
}

impl Viewport {
    /// Copy a scan to the graphics chip. Slow for large scans, so call it away
    /// from the interface thread. `wake` is called when a better picture can
    /// be drawn.
    pub fn new(
        device: &wgpu::Device,
        scan: &Scan,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, ScanError> {
        let limits = device.limits();
        let largest = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let count = scan.splats.len();
        let needed = count.saturating_mul(SHADE_BYTES);
        if u64::try_from(needed).is_ok_and(|needed| needed > largest) {
            return Err(ScanError::Graphics(format!(
                "it needs {} MB in one piece and the limit is {} MB",
                needed >> 20,
                largest >> 20
            )));
        }

        let splats = filled(
            device,
            "splats",
            scan.splats
                .iter()
                .zip(&scan.colors)
                .map(|(splat, color)| pack_splat(splat, *color)),
        )?;
        let shades = filled(device, "shades", scan.shades.iter().map(pack_shades))?;
        let buffer = |label, size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as wgpu::BufferAddress,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let view = buffer("view", VIEW_BYTES, wgpu::BufferUsages::UNIFORM);
        let order = buffer(
            "order",
            count * size_of::<u32>(),
            wgpu::BufferUsages::VERTEX,
        );
        let pipeline = pipeline(device);
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splats"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[(0, &view), (1, &splats), (2, &shades)].map(|(binding, buffer)| {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }),
        });
        Ok(Self {
            pipeline,
            bindings,
            view,
            order,
            visible: 0,
            orders: 0,
            sorter: Sorter::new(&scan.splats, wake),
            target: None,
            drawn: None,
        })
    }

    /// The scan as seen by `camera`, for an area of `pixels` on the screen.
    /// Draws only when something changed. Waits at most `patience` for the
    /// drawing order that belongs to this camera.
    ///
    /// `None` until the first order is ready.
    pub fn picture(
        &mut self,
        state: &RenderState,
        camera: &Camera,
        quality: Quality,
        pixels: UVec2,
        patience: Duration,
    ) -> Option<egui::TextureId> {
        let limit = state.device.limits().max_texture_dimension_2d;
        let size = (pixels.as_vec2() * quality.resolution)
            .round()
            .as_uvec2()
            .clamp(UVec2::ONE, UVec2::splat(limit));
        let aspect = pixels.x as f32 / pixels.y.max(1) as f32;
        if let Some(order) = self.sorter.update(Sight::new(camera, aspect), patience) {
            state
                .queue
                .write_buffer(&self.order, 0, bytemuck::cast_slice(order));
            self.visible = u32::try_from(order.len()).unwrap_or(u32::MAX);
            self.orders += 1;
            self.drawn = None;
        }
        if self.orders == 0 {
            return None;
        }

        let target = match self.target.take() {
            Some(target) if target.size == size => target,
            old => {
                self.drawn = None;
                Target::new(state, size, old)
            }
        };
        let id = target.id;
        let wanted = Drawn {
            camera: *camera,
            quality,
            size,
        };
        if self.drawn != Some(wanted) {
            self.draw(state, &target, &wanted, aspect);
            self.drawn = Some(wanted);
        }
        self.target = Some(target);
        Some(id)
    }

    /// How many drawing orders have been used so far.
    pub fn orders(&self) -> usize {
        self.orders
    }

    fn draw(&self, state: &RenderState, target: &Target, wanted: &Drawn, aspect: f32) {
        state
            .queue
            .write_buffer(&self.view, 0, &pack_view(wanted, aspect));
        let mut encoder = state
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("scan"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scan"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.set_vertex_buffer(0, self.order.slice(..));
            pass.draw(0..4, 0..self.visible);
        }
        state.queue.submit([encoder.finish()]);
    }
}

impl Target {
    fn new(state: &RenderState, size: UVec2, old: Option<Self>) -> Self {
        let texture = state.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scan"),
            size: wgpu::Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut renderer = state.renderer.write();
        let filter = wgpu::FilterMode::Linear;
        let id = match old {
            Some(old) => {
                renderer.update_egui_texture_from_wgpu_texture(
                    &state.device,
                    &view,
                    filter,
                    old.id,
                );
                old.id
            }
            None => renderer.register_native_texture(&state.device, &view, filter),
        };
        Self { view, id, size }
    }
}

/// Ask for the full buffer sizes of the graphics chip. The default limits are
/// too small for a room.
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("verimap"),
        required_limits: adapter.limits(),
        ..Default::default()
    }
}

fn pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::include_wgsl!("splats.wgsl"));
    let entries = [
        (wgpu::BufferBindingType::Uniform, VIEW_BYTES),
        (
            wgpu::BufferBindingType::Storage { read_only: true },
            SPLAT_BYTES,
        ),
        (
            wgpu::BufferBindingType::Storage { read_only: true },
            size_of::<u32>(),
        ),
    ];
    let mut binding = 0;
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("splats"),
        entries: &entries.map(|(ty, smallest)| {
            let entry = wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(smallest as wgpu::BufferAddress),
                },
                count: None,
            };
            binding += 1;
            entry
        }),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("splats"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("splats"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("corner"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 4,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Uint32],
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fill"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// A buffer with one fixed-size record per item.
fn filled<const BYTES: usize>(
    device: &wgpu::Device,
    label: &'static str,
    records: impl ExactSizeIterator<Item = [u8; BYTES]>,
) -> Result<wgpu::Buffer, ScanError> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (records.len() * BYTES) as wgpu::BufferAddress,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: true,
    });
    buffer
        .get_mapped_range_mut(..)
        .map_err(|error| ScanError::Graphics(error.to_string()))?
        .slice(..)
        .into_chunks::<BYTES>()
        .0
        .write_iter(records);
    buffer.unmap();
    Ok(buffer)
}

fn pack_splat(splat: &Splat, color: Color) -> [u8; SPLAT_BYTES] {
    let [x, y, z] = splat.position.to_array();
    let axes = Mat3::from_quat(splat.rotation) * Mat3::from_diagonal(splat.scale);
    let shape = axes * axes.transpose();
    let (a, b, c) = (shape.x_axis, shape.y_axis, shape.z_axis);
    let color = f32::from_bits(u32::from_le_bytes(color));
    to_bytes([x, y, z, color, a.x, a.y, a.z, b.y, b.z, c.z])
}

fn pack_shades(shades: &Shades) -> [u8; SHADE_BYTES] {
    let mut bytes = [0; SHADE_BYTES];
    for (byte, value) in bytes.iter_mut().zip(shades.as_flattened()) {
        *byte = value.cast_unsigned();
    }
    bytes
}

fn pack_view(wanted: &Drawn, aspect: f32) -> [u8; VIEW_BYTES] {
    let camera = &wanted.camera;
    let size = wanted.size.as_vec2();
    let (right, up, forward) = camera.axes();
    let focal = size.y * 0.5 / camera.half_view(aspect).y;
    let shading = f32::from_bits(u32::from(wanted.quality.shading));
    let row = |axis: Vec3, last: f32| axis.extend(last).to_array();
    to_bytes([
        row(camera.position, focal),
        row(right, camera.near()),
        row(up, wanted.quality.reach),
        row(forward, shading),
        [size.x, size.y, 0.0, 0.0],
    ])
}

fn to_bytes<T: bytemuck::NoUninit, const BYTES: usize>(values: T) -> [u8; BYTES] {
    bytemuck::must_cast(values)
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    #[test]
    fn a_splat_becomes_its_position_color_and_covariance() {
        let splat = Splat {
            position: Vec3::new(1.0, 2.0, 3.0),
            // A quarter turn swaps the x and y axes.
            rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            scale: Vec3::new(2.0, 1.0, 0.5),
            opacity: 1.0,
        };
        let bytes = pack_splat(&splat, [1, 2, 3, 4]);
        let values: [f32; 10] = bytemuck::must_cast(bytes);
        assert_eq!(values[..3], [1.0, 2.0, 3.0]);
        assert_eq!(bytes[12..16], [1, 2, 3, 4]);
        for (value, expected) in values[4..].iter().zip([1.0, 0.0, 0.0, 4.0, 0.0, 0.25]) {
            assert!((value - expected).abs() < 1e-5, "{values:?}");
        }
    }

    #[test]
    fn shades_keep_their_sign_and_order() {
        let mut shades = [[0; 3]; 15];
        shades[1] = [-127, 5, -1];
        let bytes = pack_shades(&shades);
        assert_eq!(bytes[..7], [0, 0, 0, 129, 5, 255, 0]);
    }

    #[test]
    fn the_shader_agrees_with_the_camera() {
        let camera = Camera::looking_at(Vec3::ONE, Vec3::new(3.0, 2.0, 4.0), Vec3::NEG_Y, 5.0);
        let wanted = Drawn {
            camera,
            quality: Quality::for_device(),
            size: UVec2::new(400, 200),
        };
        let values: [f32; 20] = bytemuck::must_cast(pack_view(&wanted, 2.0));
        // The same steps as in `splats.wgsl`.
        let point = Vec3::new(2.5, 2.2, 3.0);
        let row = |at: usize| Vec3::from_slice(&values[at..at + 3]);
        let offset = point - row(0);
        let depth = offset.dot(row(12));
        let across = offset.dot(row(4)) / depth * values[3] * 2.0 / values[16];
        let upward = offset.dot(row(8)) / depth * values[3] * 2.0 / values[17];
        let seen = camera.project(point, 2.0).unwrap();
        assert!(((across + 1.0) * 0.5 - seen.x).abs() < 1e-5);
        assert!(((1.0 - upward) * 0.5 - seen.y).abs() < 1e-5);
    }
}
