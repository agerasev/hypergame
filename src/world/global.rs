use super::scene::SceneObject;
use anyhow::Result;

use super::{InfinitePlane, Material, Object, ecology::Biome, horosphere::PreparedHorosphere};
use crate::{
    atmosphere::Atmosphere,
    config::{self, AmbientLight, Config},
    pose::Pose,
};

pub(crate) const MAX_SUNS: usize = 3;

#[derive(Clone, Copy)]
pub(crate) struct GlowRect {
    pub noon: Pose,
    pub switch_distance: f64,
    pub half_size: [f64; 2],
}

impl GlowRect {
    /// Return noon in the eye frame when the observer's foot on Earth reaches the cutoff.
    pub(crate) fn distant_noon(self, view: Pose) -> Result<Option<Pose>> {
        let noon = view.chain(&self.noon)?;
        let [_, x, y, z] = noon.inverse()?.apply_vector([1., 0., 0., 0.]);
        let ground_distance = (x.hypot(y) / z.hypot(1.)).asinh();
        Ok((ground_distance >= self.switch_distance).then_some(noon))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SunLight {
    pub glow_rect: Option<GlowRect>,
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
                glow_rect: source.glow_switch_distance.map(|switch_distance| GlowRect {
                    noon,
                    switch_distance,
                    half_size: source.glow_rect_half_size,
                }),
                surface_radiance: source.surface_radiance,
                scattering_radiance: source.scattering_radiance,
                ambient: source.ambient,
            },
            disk_radiance: source.disk_radiance,
            biome: Biome::new(noon, source.night_radius, source.vegetation)?,
        })
    }

    pub(super) fn disk(&self) -> Object<InfinitePlane> {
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
    /// Free objects and groups use the world frame.
    pub objects: Vec<Box<dyn SceneObject>>,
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
            objects: Vec::new(),
            atmosphere: Atmosphere {
                ground: earth.pose,
                height: config.atmosphere.height,
                background: config.atmosphere.background,
            },
            ambient: config.ambient,
        })
    }

    pub(crate) fn lights(&self) -> Vec<SunLight> {
        self.suns.iter().map(|sun| sun.light).collect()
    }
}
