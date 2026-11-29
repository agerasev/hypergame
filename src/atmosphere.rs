//! Camera-relative data shared by the sky and every opaque surface.
mod sprites;
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
pub(crate) use sprites::SLICES as SPRITE_SLICES;
use wgame::{
    glam::{DVec3, Vec3, Vec4},
    shapes::material::MaterialBinding,
};
use wgpu::util::DeviceExt;

use crate::{
    fog::FogVolumes,
    pose::Pose,
    world::{InfinitePlane, MAX_SUNS, Sun, SunDetail},
};

#[derive(Clone, Copy)]
pub(crate) struct Atmosphere {
    pub(crate) ground: Pose,
    /// Altitude in curvature-radius units.
    pub(crate) height: f64,
    pub(crate) background: [f32; 3],
}

pub(crate) struct AirBindings {
    pub(crate) layout: wgpu::BindGroupLayout,
    device: wgpu::Device,
    atmosphere: Option<Atmosphere>,
    /// Only Suns with a nonzero contribution to scattering are uploaded.
    sources: Vec<AirSource>,
    sprites: sprites::Atlas,
    surface_details: Vec<Option<SunDetail>>,
    pub(crate) fog: FogVolumes,
}

struct AirSource {
    pose: Pose,
    color: Vec3,
    sprite: Option<(SunDetail, usize)>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AirSprite {
    axis: [f32; 4],
    up: [f32; 4],
    tint: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AirSun {
    plane: [f32; 4],
    scattering: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct AirFrame {
    earth: [f32; 4],
    sinh_height: f32,
    count: u32,
    fog_count: u32,
    sprite_count: u32,
    suns: [AirSun; MAX_SUNS],
    surface_weights: [f32; 4],
    sprite_min_cos: [f32; 4],
    sprites: [AirSprite; MAX_SUNS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FrameUniform {
    air: AirFrame,
    tile_real: [f32; 4],
    tile_imag: [f32; 4],
}

pub(crate) fn frame_uniform(air: AirFrame, [real, imag]: [Vec4; 2]) -> FrameUniform {
    FrameUniform {
        air,
        tile_real: real.to_array(),
        tile_imag: imag.to_array(),
    }
}

impl AirBindings {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atmosphere: Option<Atmosphere>,
        suns: &[Sun],
    ) -> Result<Self> {
        ensure!(
            suns.len() <= MAX_SUNS,
            "too many Suns for the atmospheric shader"
        );
        let mut sources = Vec::new();
        let mut heights = Vec::new();
        if let Some(atmosphere) = atmosphere {
            ensure!(
                atmosphere.height > 0.0 && (atmosphere.height.sinh() as f32).is_finite(),
                "invalid atmospheric layer height"
            );
            let world_to_ground = atmosphere.ground.inverse()?;
            for sun in suns {
                ensure!(
                    sun.scattering_radiance
                        .iter()
                        .all(|&v| v.is_finite() && v >= 0.0),
                    "invalid solar scattering radiance"
                );
                let scattering = Vec3::from_array(sun.scattering_radiance);
                if scattering == Vec3::ZERO {
                    continue;
                }
                let normal = world_to_ground
                    .chain(&sun.pose)?
                    .apply_vector(InfinitePlane::NORMAL);
                ensure!(
                    normal[3].abs() > atmosphere.height.cosh()
                        && normal[3].is_sign_positive() == normal[0].is_sign_positive(),
                    "each scattering Sun must lie above the entire atmospheric layer"
                );
                let sprite = sun.detail.map(|detail| {
                    let layer = heights.len();
                    heights.push(detail.altitude);
                    (detail, layer)
                });
                sources.push(AirSource {
                    pose: sun.pose,
                    color: scattering,
                    sprite,
                });
            }
        }
        let sprites = sprites::Atlas::new(
            device,
            queue,
            &heights,
            atmosphere.map_or(1., |air| air.height),
        );
        let fog = FogVolumes::new(device);
        let uniform = |binding, visibility, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Camera-relative frame"),
            entries: &[
                uniform(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    size_of::<FrameUniform>() as u64,
                ),
                uniform(1, wgpu::ShaderStages::FRAGMENT, fog.buffer.size()),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        Ok(Self {
            device: device.clone(),
            layout,
            atmosphere,
            sources,
            sprites,
            surface_details: suns
                .iter()
                .filter(|s| s.surface_radiance != [0.; 3])
                .map(|s| s.detail)
                .collect(),
            fog,
        })
    }

    pub(crate) fn sky_background(&self) -> Option<Vec3> {
        self.atmosphere.map(|air| Vec3::from_array(air.background))
    }

    pub(crate) fn words(&self, view: Pose, fog_count: u32) -> Result<AirFrame> {
        let mut frame = AirFrame::zeroed();
        frame.fog_count = fog_count;
        for (weight, detail) in frame.surface_weights.iter_mut().zip(&self.surface_details) {
            *weight = detail.map_or(Ok(1.), |d| d.near_weight(view))?;
        }
        if let Some(atmosphere) = self.atmosphere {
            let plane = |pose| -> Result<[f32; 4]> {
                let [w, x, y, z] = view.chain(pose)?.apply_vector(InfinitePlane::NORMAL);
                let plane = Vec4::new(x as f32, y as f32, z as f32, -w as f32);
                ensure!(
                    plane.is_finite(),
                    "atmospheric plane exceeds shader coordinate range"
                );
                Ok(plane.to_array())
            };
            frame.earth = plane(&atmosphere.ground)?;
            frame.sinh_height = atmosphere.height.sinh() as f32;
            for source in &self.sources {
                let mut weight = 1.;
                if let Some((detail, layer)) = source.sprite {
                    weight = detail.near_weight(view)?;
                    if weight < 1. {
                        let relative = view.chain(&detail.noon)?;
                        let spatial = |[_, x, y, z]: [f64; 4]| DVec3::new(x, y, z);
                        let center = spatial(relative.apply_vector([1., 0., 0., 0.]));
                        let radius = center.length();
                        let axis = center / radius;
                        let vertical = spatial(relative.apply_vector(InfinitePlane::NORMAL));
                        let up = (vertical - axis * vertical.dot(axis)).normalize();
                        let extent = ((sprites::WIDTH - 1) as f64)
                            .hypot((sprites::HEIGHT - 1) as f64 * atmosphere.height.sinh());
                        frame.sprite_min_cos[frame.sprite_count as usize] =
                            (radius / radius.hypot(extent)) as f32;
                        frame.sprites[frame.sprite_count as usize] = AirSprite {
                            axis: axis.as_vec3().extend(radius as f32).to_array(),
                            up: up
                                .as_vec3()
                                .extend((layer * sprites::SLICES) as f32)
                                .to_array(),
                            tint: (source.color * ((1. - weight) * self.sprites.scales[layer]))
                                .extend((1. / (radius.hypot(1.) + radius)) as f32)
                                .to_array(),
                        };
                        frame.sprite_count += 1;
                    }
                }
                if weight > 0. {
                    frame.suns[frame.count as usize] = AirSun {
                        plane: plane(&source.pose)?,
                        scattering: (source.color * weight).extend(0.).to_array(),
                    };
                    frame.count += 1;
                }
            }
        }
        Ok(frame)
    }

    pub(crate) fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub(crate) fn binding(&self, air: &AirFrame) -> MaterialBinding {
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Camera-relative atmosphere"),
                contents: bytemuck::bytes_of(&frame_uniform(*air, [Vec4::X, Vec4::ZERO])),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        self.bind_buffer(&buffer)
    }

    pub(crate) fn tile_binding(&self) -> (wgpu::Buffer, MaterialBinding) {
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Camera-relative ground tile"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let binding = self.bind_buffer(&buffer);
        (buffer, binding)
    }

    fn bind_buffer(&self, buffer: &wgpu::Buffer) -> MaterialBinding {
        MaterialBinding::Uniforms(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Camera-relative frame"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.fog.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.sprites.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sprites.sampler),
                },
            ],
        }))
    }
}
