use anyhow::Result;
use wgame::shapes::Polygon;

use super::{InfinitePlane, Material, Object, ecology::Biome, horosphere::PreparedHorosphere};
use crate::{
    atmosphere::Atmosphere,
    config::{self, AmbientLight, Config},
    pose::Pose,
};

pub(crate) const MAX_SUNS: usize = 3;

#[derive(Clone, Copy)]
pub(crate) struct SunDetail {
    pub noon: Pose,
    pub altitude: f64,
    pub range: [f64; 2],
}

impl SunDetail {
    pub(crate) fn near_weight(self, view: Pose) -> Result<f32> {
        let [_, x, y, z] = view
            .chain(&self.noon)?
            .inverse()?
            .apply_vector([1., 0., 0., 0.]);
        let distance = (x.hypot(y) / z.hypot(1.)).asinh();
        let [start, end] = self.range;
        let t = ((distance - start) / (end - start)).clamp(0., 1.);
        Ok((1. - t * t * (3. - 2. * t)) as f32)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SunLight {
    pub(crate) detail: Option<SunDetail>,
    pub pose: Pose,
    pub surface_radiance: [f32; 3],
    pub scattering_radiance: [f32; 3],
    pub ambient: crate::config::SunAmbient,
}

pub(crate) struct Sun {
    pub light: SunLight,
    pub disk_radiance: [f32; 3],
    pub(super) biome: Biome,
}

impl Sun {
    fn new(source: &config::Sun) -> Result<Self> {
        let noon = Pose::at_ground(source.ground_offset)?;
        let pose = noon.move_local([0.0, 0.0, source.distance], [0.0; 3], 1.0)?;
        Ok(Self {
            light: SunLight {
                pose,
                detail: source.detail_range.map(|range| SunDetail {
                    noon,
                    altitude: source.distance,
                    range,
                }),
                surface_radiance: source.surface_radiance,
                scattering_radiance: source.scattering_radiance,
                ambient: source.ambient,
            },
            disk_radiance: source.disk_radiance,
            biome: Biome::new(noon, source.night_radius, source.vegetation)?,
        })
    }

    fn disk(&self) -> Object<InfinitePlane> {
        Object {
            shape: InfinitePlane,
            pose: self.light.pose,
            material: Material::emissive(self.disk_radiance),
        }
    }
}

pub(crate) struct Global {
    pub earth: Object<InfinitePlane>,
    pub suns: Vec<Sun>,
    pub horospheres: Vec<PreparedHorosphere>,
    /// Free meshes are placed in world coordinates.
    pub meshes: Vec<Object<Polygon>>,
    pub atmosphere: Atmosphere,
    pub ambient: AmbientLight,
}

impl Global {
    pub(super) fn new(config: &Config) -> Result<Self> {
        let earth = Object {
            shape: InfinitePlane,
            pose: Pose::identity(),
            material: config.earth.material,
        };
        Ok(Self {
            earth,
            suns: config.suns.iter().map(Sun::new).collect::<Result<_>>()?,
            horospheres: config
                .horospheres
                .iter()
                .map(|shell| Ok(shell.object()?.prepare()))
                .collect::<Result<_>>()?,
            meshes: Vec::new(),
            atmosphere: Atmosphere {
                ground: earth.pose,
                height: config.atmosphere.height,
                background: config.atmosphere.background,
            },
            ambient: config.ambient,
        })
    }

    pub(crate) fn planes(&self) -> impl Iterator<Item = Object<InfinitePlane>> + '_ {
        std::iter::once(self.earth).chain(self.suns.iter().map(Sun::disk))
    }

    pub(crate) fn lights(&self) -> Vec<SunLight> {
        self.suns.iter().map(|sun| sun.light).collect()
    }
}
