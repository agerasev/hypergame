//! Interior light scattering in horosphere volumes.
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use wgame::glam::{DVec3, Vec3};
use wgpu::util::DeviceExt;

use crate::{pose::Pose, world::horosphere::PreparedHorosphere};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FogVolume {
    axis_height: [f32; 4],
    emission_density: [f32; 4],
    start_distance: f32,
    transition_width: f32,
    _padding: [f32; 2],
}

pub(crate) struct FogUpload {
    source: wgpu::Buffer,
    destination: wgpu::Buffer,
}

impl FogUpload {
    pub(crate) fn count(&self) -> u32 {
        (self.source.size() / size_of::<FogVolume>() as u64) as u32
    }

    pub(crate) fn upload(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.copy_buffer_to_buffer(&self.source, 0, &self.destination, 0, self.source.size());
    }
}

pub(crate) struct FogVolumes {
    pub(crate) buffer: wgpu::Buffer,
    device: wgpu::Device,
}

impl FogVolumes {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Camera-relative horosphere fog volumes"),
            size: device.limits().max_uniform_buffer_binding_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            device: device.clone(),
        }
    }

    pub(crate) fn capacity(&self) -> u64 {
        self.buffer.size() / size_of::<FogVolume>() as u64
    }

    pub(crate) fn prepare(
        &self,
        view: Pose,
        shells: &[PreparedHorosphere],
    ) -> Result<Option<FogUpload>> {
        let mut volumes = Vec::new();
        for prepared in shells {
            let shell = prepared.shape();
            if shell.fog.density == 0.0 || shell.interior_distance.is_none() {
                continue;
            }
            // A future null vector gives the ideal direction and inverse chart
            // height at the camera. The smooth horoball tangent to the facet
            // centers stays inside every geodesic face, including at a doorway.
            let relative = view.chain(&shell.pose)?;
            let [_, x, y, z] = relative.apply_vector([1.0, 0.0, 0.0, 1.0]);
            let axis = DVec3::new(x, y, z);
            let scale = axis.length();
            if !shell.interior_visible(scale.recip()) {
                continue;
            }
            let height = (1.0 / (scale * shell.facet_radius())) as f32;
            ensure!(
                height.is_finite() && height > 0.0,
                "fog volume exceeds shader range"
            );
            volumes.push(FogVolume {
                axis_height: (axis / scale).as_vec3().extend(height).to_array(),
                emission_density: Vec3::from_array(prepared.interior_emission)
                    .extend(shell.fog.density)
                    .to_array(),
                start_distance: shell.fog.start_distance,
                transition_width: shell.fog.transition_width,
                _padding: [0.; 2],
            });
        }
        if volumes.is_empty() {
            return Ok(None);
        }
        ensure!(
            volumes.len() as u64 <= self.capacity(),
            "fog volumes exceed the GPU uniform buffer limit"
        );
        let source = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Horosphere fog frame"),
                contents: bytemuck::cast_slice(&volumes),
                usage: wgpu::BufferUsages::COPY_SRC,
            });
        Ok(Some(FogUpload {
            source,
            destination: self.buffer.clone(),
        }))
    }
}
