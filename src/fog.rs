//! Interior light scattering in horosphere volumes.
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use wgame::glam::Vec3;
use wgpu::util::DeviceExt;

use crate::world::horosphere::HorosphereView;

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

    pub(crate) fn prepare(&self, shells: &[HorosphereView<'_>]) -> Result<Option<FogUpload>> {
        let mut volumes = Vec::new();
        for shell in shells {
            let fog = shell.shape.fog;
            if fog.density == 0.0 || !shell.interior_in_range {
                continue;
            }
            // Fog begins at the smooth horoball tangent to the facet centers.
            let height = (shell.chart_eye.z / shell.shape.facet_radius()) as f32;
            ensure!(
                shell.axis.is_finite() && height.is_finite() && height > 0.0,
                "fog volume exceeds shader range"
            );
            volumes.push(FogVolume {
                axis_height: shell.axis.as_vec3().extend(height).to_array(),
                emission_density: Vec3::from_array(shell.interior_emission)
                    .extend(fog.density)
                    .to_array(),
                start_distance: fog.start_distance,
                transition_width: fog.transition_width,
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
