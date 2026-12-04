//! Instanced surface materials and their object-local solar planes.
use anyhow::{Result, ensure};
use wgame::{
    glam::Vec3,
    shader::Attribute,
    shapes::{
        Polygon,
        material::{MaterialBinding, MaterialMesh, MeshShader},
        prelude::ShapeFill,
    },
};
use wgpu::util::DeviceExt;

use super::{Instance, Pose, Shader, plane_foot, projective_pair};
use crate::{
    config::AmbientLight,
    world::{InfinitePlane, MAX_SUNS, Material, Object, SunLight},
};

pub(super) fn instance_capacity(device: &wgpu::Device) -> u64 {
    let stride = wgame::shapes::shader::InstanceData::<Instance>::bindings().size();
    (device.limits().max_buffer_size / stride).min(SURFACES_PER_BATCH as u64)
}

// Wgame's stock instance layout leaves five vertex attribute locations. Keep
// each object's f64-prepared light planes in a batch uniform and index it with
// one attribute. 16 KiB is available even under Wgame's downlevel limits.
pub(super) type PlaneRecord = [[f32; 4]; MAX_SUNS];
type LightParameters = [[f32; 4]; 1 + 2 * MAX_SUNS];

pub(super) fn material_words(material: Material) -> [[f32; 4]; 4] {
    [
        material.ambient,
        material.reflection,
        material.transmission,
        material.emission,
    ]
    .map(|[r, g, b]| [r, g, b, 0.0])
}

pub(super) fn plane_record(view: Pose, suns: impl Iterator<Item = Pose>) -> Result<PlaneRecord> {
    let mut record = [[0.0; 4]; MAX_SUNS];
    for (plane, sun) in record.iter_mut().zip(suns) {
        let [w, x, y, z] = view.chain(&sun)?.apply_vector(InfinitePlane::NORMAL);
        *plane = [x as f32, y as f32, z as f32, w as f32];
        ensure!(
            plane.iter().all(|v| v.is_finite()),
            "Sun plane exceeds shader coordinate range"
        );
    }
    Ok(record)
}

pub(super) const SURFACES_PER_BATCH: usize = (16 * 1024) / size_of::<PlaneRecord>();
const PLANE_BUFFER_SIZE: u64 = (SURFACES_PER_BATCH * size_of::<PlaneRecord>()) as u64;

pub(super) struct SurfaceLights {
    suns: Vec<SunLight>,
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) horosphere_layout: wgpu::BindGroupLayout,
    parameters: wgpu::Buffer,
    pub(super) unlit: MaterialBinding,
}

impl SurfaceLights {
    pub(super) fn new(
        device: &wgpu::Device,
        suns: &[SunLight],
        ambient: AmbientLight,
    ) -> Result<Self> {
        let mut words = LightParameters::default();
        let suns: Vec<_> = suns
            .iter()
            .copied()
            .filter(|s| s.surface_radiance != [0.0; 3])
            .collect();
        for (i, sun) in suns.iter().enumerate() {
            words[1 + 2 * i] = Vec3::from_array(sun.surface_radiance)
                .extend(sun.ambient.response_factor)
                .to_array();
            words[2 + 2 * i] = Vec3::from_array(sun.ambient.color)
                .extend(sun.ambient.response_exponent)
                .to_array();
        }
        words[0] = Vec3::from_array(ambient.night)
            .extend(suns.len() as f32)
            .to_array();
        ensure!(
            words.iter().flatten().all(|&x| x.is_finite() && x >= 0.0),
            "invalid surface lighting parameters"
        );
        let layout = Self::layout_for(
            device,
            "Surface lighting",
            wgpu::ShaderStages::VERTEX,
            PLANE_BUFFER_SIZE,
        );
        let horosphere_layout = Self::layout_for(
            device,
            "Horosphere lighting",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            size_of::<super::horospheres::ShellUniform>() as u64,
        );
        let parameters = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Surface light radiances"),
            contents: bytemuck::cast_slice(&words),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let unlit = Self::bind(device, &layout, &parameters, &[])?;
        Ok(Self {
            suns,
            layout,
            horosphere_layout,
            parameters,
            unlit,
        })
    }

    pub(super) fn poses(&self) -> impl ExactSizeIterator<Item = Pose> + Clone {
        self.suns.iter().map(|sun| sun.pose)
    }

    pub(super) fn enabled(&self, view: Pose) -> Result<[u32; 4]> {
        let mut enabled = [0; 4];
        for (slot, sun) in enabled.iter_mut().zip(&self.suns) {
            *slot = u32::from(match sun.glow_rect {
                Some(rect) => rect.distant_noon(view)?.is_none(),
                None => true,
            });
        }
        Ok(enabled)
    }

    pub(super) fn layout_for(
        device: &wgpu::Device,
        label: &str,
        visibility: wgpu::ShaderStages,
        size: u64,
    ) -> wgpu::BindGroupLayout {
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
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[
                uniform(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    size_of::<LightParameters>() as u64,
                ),
                uniform(1, visibility, size),
            ],
        })
    }

    pub(super) fn bind_planes(
        &self,
        device: &wgpu::Device,
        records: &[PlaneRecord],
    ) -> Result<MaterialBinding> {
        Self::bind(device, &self.layout, &self.parameters, records)
    }

    fn bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        parameters: &wgpu::Buffer,
        records: &[PlaneRecord],
    ) -> Result<MaterialBinding> {
        let planes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Object-local Sun planes"),
            size: PLANE_BUFFER_SIZE,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: !records.is_empty(),
        });
        if !records.is_empty() {
            let source = bytemuck::cast_slice(records);
            planes
                .slice(..source.len() as u64)
                .get_mapped_range_mut()?
                .copy_from_slice(source);
            planes.unmap();
        }
        Ok(Self::binding(device, layout, parameters, &planes))
    }

    pub(super) fn bind_uniform(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &str,
        uniform: &impl bytemuck::Pod,
    ) -> MaterialBinding {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        Self::binding(device, layout, &self.parameters, &buffer)
    }

    fn binding(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        parameters: &wgpu::Buffer,
        surface: &wgpu::Buffer,
    ) -> MaterialBinding {
        MaterialBinding::Uniforms(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Surface lighting"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: parameters.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: surface.as_entire_binding(),
                },
            ],
        }))
    }
}

/// A surface in its (possibly recentered) drawing chart. The relative pose
/// positions its vertices; the parent pose brings lights into the same chart.
struct Surface<'a> {
    polygon: &'a Polygon,
    relative: Pose,
    local_to_parent: Pose,
    material: Material,
}

impl Shader {
    pub(super) fn mesh_batch(
        &self,
        objects: &[Object<Polygon>],
        view: Pose,
        suns: impl ExactSizeIterator<Item = Pose> + Clone,
        pipeline: &MeshShader<Instance>,
        air: &MaterialBinding,
    ) -> Result<Vec<MaterialMesh<Instance>>> {
        self.batch(
            objects.iter().map(|object| {
                Ok(Surface {
                    polygon: &object.shape,
                    relative: view.chain(&object.pose)?,
                    local_to_parent: object.pose,
                    material: object.material,
                })
            }),
            suns,
            pipeline,
            air,
        )
    }

    pub(super) fn plane_batch(
        &self,
        objects: &[Object<InfinitePlane>],
        view: Pose,
        suns: impl ExactSizeIterator<Item = Pose> + Clone,
        pipeline: &MeshShader<Instance>,
        air: &MaterialBinding,
    ) -> Result<Vec<MaterialMesh<Instance>>> {
        self.batch(
            objects.iter().map(|object| {
                let relative = view.chain(&object.pose)?;
                // Center the quad at the eye's foot for global planes, or the
                // tile center's foot when baking an immutable ground tile.
                let foot = plane_foot(relative)?;
                Ok(Surface {
                    polygon: &self.plane_quad,
                    relative: relative.chain(&foot)?,
                    local_to_parent: object.pose.chain(&foot)?,
                    material: object.material,
                })
            }),
            suns,
            pipeline,
            air,
        )
    }

    fn batch<'a>(
        &self,
        surfaces: impl Iterator<Item = Result<Surface<'a>>>,
        suns: impl ExactSizeIterator<Item = Pose> + Clone,
        pipeline: &MeshShader<Instance>,
        air: &MaterialBinding,
    ) -> Result<Vec<MaterialMesh<Instance>>> {
        let mut records = Vec::new();
        let mut instances = Vec::new();
        for surface in surfaces {
            let surface = surface?;
            let material = surface.material;
            material.validate()?;
            let mut light_index = 0;
            if suns.len() > 0
                && (material.reflection != [0.0; 3]
                    || material.transmission != [0.0; 3]
                    || material.ambient != [0.0; 3])
            {
                light_index = records.len();
                records.push(plane_record(
                    surface.local_to_parent.inverse()?,
                    suns.clone(),
                )?);
            }
            let ([real, imag], scale) = projective_pair(surface.relative)?;
            let attributes = Instance {
                real,
                imag,
                ambient_index: Vec3::from_array(material.ambient).extend(light_index as f32),
                reflection_scale: Vec3::from_array(material.reflection).extend(scale),
                transmission: Vec3::from_array(material.transmission),
            };
            instances.push((
                surface.polygon,
                Vec3::from_array(material.emission),
                attributes,
            ));
        }
        let lights = if records.is_empty() {
            self.light.unlit.clone()
        } else {
            self.light.bind_planes(self.air.device(), &records)?
        };
        instances
            .into_iter()
            .map(|(polygon, emission, attributes)| {
                let material = pipeline.material(vec![lights.clone(), air.clone()], attributes)?;
                Ok(polygon.fill_color(emission).with_material(&material))
            })
            .collect()
    }
}
