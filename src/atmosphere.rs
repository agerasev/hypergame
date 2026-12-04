//! Camera-relative data shared by the sky and every opaque surface.
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use wgame::{
    glam::{DVec3, Vec3, Vec4},
    shapes::material::MaterialBinding,
};
use wgpu::util::DeviceExt;

use crate::{
    fog::FogVolumes,
    pose::Pose,
    world::{GlowRect, InfinitePlane, MAX_SUNS, SunLight},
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
    pub(crate) fog: FogVolumes,
}

struct AirSource {
    pose: Pose,
    color: Vec3,
    rect: Option<GlowRect>,
}

pub(crate) struct GlowPatch {
    pub vertices: wgpu::Buffer,
    pub air: wgpu::BindGroup,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AirSun {
    axis_scale: [f32; 4],
    scattering: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct AirFrame {
    earth: [f32; 4],
    sinh_height: f32,
    count: u32,
    fog_count: u32,
    tile_scale: f32,
    suns: [AirSun; MAX_SUNS],
    surface_enabled: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FrameUniform {
    air: AirFrame,
    tile_real: [f32; 4],
    tile_imag: [f32; 4],
}

pub(crate) fn frame_uniform(
    mut air: AirFrame,
    ([real, imag], scale): ([Vec4; 2], f32),
) -> FrameUniform {
    air.tile_scale = scale;
    FrameUniform {
        air,
        tile_real: real.to_array(),
        tile_imag: imag.to_array(),
    }
}

/// Bound the apparent disks of two balls at noon, one per rectangle axis.
/// A tangent ray to a ball of radius r satisfies sin(angle) = sinh(r)/sinh(d).
fn rectangle_corners(noon: Pose, half_size: [f64; 2]) -> Result<Option<[[f32; 3]; 4]>> {
    let spatial = |[_, x, y, z]: [f64; 4]| DVec3::new(x, y, z);
    let center = spatial(noon.apply_vector([1., 0., 0., 0.]));
    let sinh_d = center.length();
    let sinh_r = half_size.map(f64::sinh);
    if sinh_d <= sinh_r[0].max(sinh_r[1]) {
        // From inside either ball the glow can extend behind the eye.
        return Ok(None);
    }
    let axis = center / sinh_d;
    let normal = spatial(noon.apply_vector(InfinitePlane::NORMAL));
    let right = normal.cross(axis).normalize();
    let up = axis.cross(right);
    let [w, h] = sinh_r.map(|s| {
        // tan(angle), factoring 1 - sin²(angle) near a hemisphere.
        s / ((sinh_d - s).sqrt() * (sinh_d + s).sqrt())
    });
    let corners = [[-w, -h], [w, -h], [-w, h], [w, h]]
        .map(|[x, y]| (axis + x * right + y * up).as_vec3().to_array());
    ensure!(
        corners.iter().flatten().all(|p| p.is_finite()),
        "solar rectangle exceeds camera range"
    );
    Ok(Some(corners))
}

impl AirBindings {
    pub(crate) fn new(
        device: &wgpu::Device,
        atmosphere: Option<Atmosphere>,
        suns: &[SunLight],
        can_blend_glow: bool,
    ) -> Result<Self> {
        ensure!(
            suns.len() <= MAX_SUNS,
            "too many Suns for the atmospheric shader"
        );
        let mut sources = Vec::new();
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
                sources.push(AirSource {
                    pose: sun.pose,
                    color: scattering,
                    rect: sun.glow_rect.filter(|_| can_blend_glow),
                });
            }
        }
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
            ],
        });
        Ok(Self {
            device: device.clone(),
            layout,
            atmosphere,
            sources,
            fog,
        })
    }

    pub(crate) fn sky_background(&self) -> Option<Vec3> {
        self.atmosphere.map(|air| Vec3::from_array(air.background))
    }

    pub(crate) fn uses_rectangles(&self) -> bool {
        self.sources.iter().any(|source| source.rect.is_some())
    }

    pub(crate) fn words(
        &self,
        view: Pose,
        fog_count: u32,
        surface_enabled: [u32; 4],
    ) -> Result<(AirFrame, Vec<GlowPatch>)> {
        let mut frame = AirFrame {
            fog_count,
            surface_enabled,
            ..AirFrame::zeroed()
        };
        let mut patches = Vec::new();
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
                let [w, x, y, z] = view
                    .chain(&source.pose)?
                    .apply_vector(InfinitePlane::NORMAL);
                let scale = 1.0 / w.hypot(1.0);
                let axis = (w.signum() * DVec3::new(x, y, z).normalize()).as_vec3();
                ensure!(axis.is_finite(), "invalid atmospheric Sun direction");
                // 1 - tanh(|d|), rationalized before converting to f32.
                let cap = scale * scale / (1.0 + w.abs() * scale);
                let sun = AirSun {
                    axis_scale: axis.extend(scale as f32).to_array(),
                    scattering: source.color.extend(cap as f32).to_array(),
                };
                if let Some(rect) = source.rect
                    && let Some(noon) = rect.distant_noon(view)?
                    && let Some(corners) = rectangle_corners(noon, rect.half_size)?
                {
                    let mut patch_air = AirFrame { count: 1, ..frame };
                    patch_air.suns[0] = sun;
                    let vertices =
                        self.device
                            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("Solar glow rectangle"),
                                contents: bytemuck::cast_slice(&corners),
                                usage: wgpu::BufferUsages::VERTEX,
                            });
                    patches.push(GlowPatch {
                        vertices,
                        air: self.binding(&patch_air),
                    });
                    continue;
                }
                frame.suns[frame.count as usize] = sun;
                frame.count += 1;
            }
        }
        Ok((frame, patches))
    }

    pub(crate) fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub(crate) fn binding(&self, air: &AirFrame) -> wgpu::BindGroup {
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Camera-relative atmosphere"),
                contents: bytemuck::bytes_of(&frame_uniform(*air, ([Vec4::X, Vec4::ZERO], 1.0))),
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
        let binding = MaterialBinding::Uniforms(self.bind_buffer(&buffer));
        (buffer, binding)
    }

    fn bind_buffer(&self, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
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
            ],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glow_edges_are_tangent_at_the_configured_radii() -> Result<()> {
        let half_size = [4.0, 2.5];
        for distance in [4.01, 6.0, 9.0] {
            let eye = Pose::at_ground([distance, 0.0])?.move_local(
                [0.0, 0.0, 0.3],
                [0.2, 0.5, 0.4],
                1.0,
            )?;
            let noon = eye.inverse()?;
            let [_, x, y, z] = noon.apply_vector([1., 0., 0., 0.]);
            let center = DVec3::new(x, y, z);
            let [bottom_left, bottom_right, top_left, _] = rectangle_corners(noon, half_size)?
                .unwrap()
                .map(|corner| Vec3::from_array(corner).as_dvec3());
            for (middle, radius) in [
                (bottom_left + top_left, half_size[0]),
                (bottom_left + bottom_right, half_size[1]),
            ] {
                let perpendicular_distance = center.cross(middle.normalize()).length().asinh();
                assert!((perpendicular_distance - radius).abs() < 5e-5);
            }
        }
        let noon = Pose::at_ground([3., 0.])?;
        for size in [[4., 1.], [1., 4.]] {
            assert!(rectangle_corners(noon, size)?.is_none());
        }
        Ok(())
    }
}
