//! Draw distant solar glow into the linear scene color, using the opaque scene depth.
use std::cell::RefCell;

use wgame::gfx::{Camera, Context, DEPTH_FORMAT, Graphics, Target, types::color};
use wgpu::{BlendComponent, BlendFactor, TextureFormat, TextureUsages};

use crate::atmosphere::GlowPatch;

pub(super) const LINEAR_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

pub(super) struct GlowRenderer {
    graphics: Graphics,
    patch_pipeline: wgpu::RenderPipeline,
    present_pipeline: wgpu::RenderPipeline,
    depth_layout: wgpu::BindGroupLayout,
    present_layout: wgpu::BindGroupLayout,
    buffers: RefCell<Option<Buffers>>,
}

struct Buffers {
    size: (u32, u32),
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    patch_depth: wgpu::BindGroup,
    present: wgpu::BindGroup,
}

impl GlowRenderer {
    pub(super) fn new(
        graphics: &Graphics,
        output: TextureFormat,
        air: &wgpu::BindGroupLayout,
        medium_source: &str,
    ) -> Self {
        let device = graphics.device();
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Solar rectangle scene depth"),
            entries: &[texture(0, wgpu::TextureSampleType::Depth)],
        });
        let present_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Linear scene color and depth"),
            entries: &[
                texture(0, wgpu::TextureSampleType::Float { filterable: false }),
                texture(1, wgpu::TextureSampleType::Depth),
            ],
        });
        let source = format!("{medium_source}\n{}", include_str!("glow.wgsl"));
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Analytic solar rectangle"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Solar rectangle"),
            bind_group_layouts: &[
                Some(graphics.camera_bind_group_layout()),
                Some(&depth_layout),
                None,
                Some(air),
            ],
            immediate_size: 0,
        });
        let add = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let patch_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Add solar rectangle"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("patch_vertex"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("patch_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: LINEAR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: add,
                        alpha: BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Present illuminated scene"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("srgb.wgsl"),
                    "\n",
                    include_str!("present.wgsl")
                )
                .into(),
            ),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Present scene"),
            bind_group_layouts: &[
                Some(graphics.camera_bind_group_layout()),
                Some(&present_layout),
            ],
            immediate_size: 0,
        });
        let present_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Present linear scene and restore depth"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("screen_vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("present"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("encode_display", f64::from(!output.is_srgb()))],
                    ..Default::default()
                },
                targets: &[Some(output.into())],
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
        });
        Self {
            graphics: graphics.clone(),
            patch_pipeline,
            present_pipeline,
            depth_layout,
            present_layout,
            buffers: Default::default(),
        }
    }

    fn buffers(&self, size: (u32, u32)) -> Buffers {
        let device = self.graphics.device();
        let attachment = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let color = attachment("Linear scene color", LINEAR_FORMAT);
        let depth = attachment("Sampleable scene depth", DEPTH_FORMAT);
        let patch_depth = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Solar rectangle depth"),
            layout: &self.depth_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth),
            }],
        });
        let present = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Present scene"),
            layout: &self.present_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
            ],
        });
        Buffers {
            size,
            color,
            depth,
            patch_depth,
            present,
        }
    }

    pub(super) fn draw<T: Target>(
        &self,
        target: &mut T,
        camera: &Camera,
        patches: &[GlowPatch],
        scene: impl FnOnce(&mut SceneTarget<'_>),
    ) {
        let size = target.size();
        let mut buffers = self.buffers.borrow_mut();
        if buffers.as_ref().is_none_or(|b| b.size != size) {
            *buffers = Some(self.buffers(size));
        }
        let buffers = buffers.as_ref().unwrap();
        let mut offscreen = SceneTarget {
            graphics: &self.graphics,
            buffers,
            encoder: target.encoder(),
        };
        offscreen.clear(color::BLACK);
        scene(&mut offscreen);
        let camera = camera.bind_group();
        if !patches.is_empty() {
            let mut pass = target
                .encoder()
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Distant solar rectangles"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &buffers.color,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            pass.set_pipeline(&self.patch_pipeline);
            pass.set_bind_group(0, &camera, &[]);
            pass.set_bind_group(1, &buffers.patch_depth, &[]);
            for patch in patches {
                pass.set_bind_group(3, &patch.air, &[]);
                pass.set_vertex_buffer(0, patch.vertices.slice(..));
                pass.draw(0..4, 0..1);
            }
        }
        let color = target.view().clone();
        let depth = target.depth_view().clone();
        let (x, y) = target.origin();
        let mut pass = target
            .encoder()
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Present scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
        pass.set_viewport(x as f32, y as f32, size.0 as f32, size.1 as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, size.0, size.1);
        pass.set_pipeline(&self.present_pipeline);
        pass.set_bind_group(0, &camera, &[]);
        pass.set_bind_group(1, &buffers.present, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(super) struct SceneTarget<'a> {
    graphics: &'a Graphics,
    buffers: &'a Buffers,
    encoder: &'a mut wgpu::CommandEncoder,
}

impl Target for SceneTarget<'_> {
    fn state(&self) -> &Graphics {
        self.graphics
    }
    fn view(&self) -> &wgpu::TextureView {
        &self.buffers.color
    }
    fn depth_view(&self) -> &wgpu::TextureView {
        &self.buffers.depth
    }
    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        self.encoder
    }
}
