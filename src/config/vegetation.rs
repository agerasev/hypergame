use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::world::Material;

use super::validate_rgb;

/// Capsule dimensions at full growth, in curvature radii. Omitted dimensions
/// are measured on the named OBJ part before applying the species height.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PlantCollider {
    pub enabled: bool,
    pub height: Option<f64>,
    pub radius: Option<f64>,
    pub mesh_part: Option<String>,
    pub base_fraction: f64,
}

impl Default for PlantCollider {
    fn default() -> Self {
        Self {
            enabled: true,
            height: None,
            radius: None,
            mesh_part: None,
            base_fraction: 0.01,
        }
    }
}

impl PlantCollider {
    fn validate(&self) -> Result<()> {
        ensure!(
            (0.0..=1.0).contains(&self.base_fraction),
            "base_fraction must be in [0, 1]"
        );
        ensure!(
            self.mesh_part.as_ref().is_none_or(|name| !name.is_empty()),
            "mesh_part must name an OBJ part"
        );
        for (name, value) in [("height", self.height), ("radius", self.radius)] {
            ensure!(
                value.is_none_or(positive),
                "{name} must be finite and positive"
            );
        }
        if let (Some(height), Some(radius)) = (self.height, self.radius) {
            ensure!(
                radius <= 0.5 * height,
                "radius must be at most half the collider height"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Vegetation {
    pub seed: u64,
    pub model_dir: Option<PathBuf>,
    pub deciduous: Deciduous,
    pub pine: Pine,
    pub grass: Grass,
    pub dead_tree: Option<NativePlant>,
    pub cactus: Option<NativePlant>,
    pub silver_fan: Option<NativePlant>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativePlant {
    #[serde(default)]
    pub collider: PlantCollider,
    pub height: f64,
    pub colors: BTreeMap<String, [f32; 3]>,
    pub material: Material,
    pub ecology: Ecology,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ecology {
    pub night_density: f64,
    pub night_size: [f64; 2],
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BiomeProfile {
    pub peak_density: f64,
    pub peak_size: [f64; 2],
    pub peak_radius: f64,
    pub half_width: f64,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SunVegetation {
    pub deciduous: Option<BiomeProfile>,
    pub pine: Option<BiomeProfile>,
    pub grass: Option<BiomeProfile>,
    pub dead_tree: Option<BiomeProfile>,
    pub cactus: Option<BiomeProfile>,
    pub silver_fan: Option<BiomeProfile>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Species {
    Deciduous,
    Pine,
    Grass,
    DeadTree,
    Cactus,
    SilverFan,
}

impl Species {
    pub const ALL: [Self; 6] = [
        Self::Deciduous,
        Self::Pine,
        Self::Grass,
        Self::DeadTree,
        Self::Cactus,
        Self::SilverFan,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Deciduous => "deciduous",
            Self::Pine => "pine",
            Self::Grass => "grass",
            Self::DeadTree => "dead_tree",
            Self::Cactus => "cactus",
            Self::SilverFan => "silver_fan",
        }
    }

    pub fn stream_offset(self, population: usize) -> u64 {
        // Keep the original three species' night and Sun streams stable across asset migrations.
        let salt = match self {
            Self::Deciduous => 0,
            Self::Pine => 1,
            Self::Grass => 2,
            Self::DeadTree => 1 << 32,
            Self::Cactus => (1 << 32) + 1,
            Self::SilverFan => (1 << 32) + 2,
        };
        salt + 3 * population as u64
    }

    pub fn profile(self, settings: &SunVegetation) -> Option<BiomeProfile> {
        match self {
            Self::Deciduous => settings.deciduous,
            Self::Pine => settings.pine,
            Self::Grass => settings.grass,
            Self::DeadTree => settings.dead_tree,
            Self::Cactus => settings.cactus,
            Self::SilverFan => settings.silver_fan,
        }
    }

    pub fn ecology(self, settings: &Vegetation) -> Option<Ecology> {
        match self {
            Self::Deciduous => Some(settings.deciduous.ecology),
            Self::Pine => Some(settings.pine.ecology),
            Self::Grass => Some(settings.grass.ecology),
            Self::DeadTree => Some(settings.dead_tree.as_ref()?.ecology),
            Self::Cactus => Some(settings.cactus.as_ref()?.ecology),
            Self::SilverFan => Some(settings.silver_fan.as_ref()?.ecology),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Deciduous {
    #[serde(default)]
    pub collider: PlantCollider,
    pub height: f64,
    pub bark: [f32; 3],
    pub foliage: [f32; 3],
    pub material: Material,
    pub ecology: Ecology,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PineFoliage {
    pub lower: [f32; 3],
    pub middle: [f32; 3],
    pub upper: [f32; 3],
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pine {
    #[serde(default)]
    pub collider: PlantCollider,
    pub height: f64,
    pub bark: [f32; 3],
    #[serde(deserialize_with = "super::named_colors")]
    pub foliage: PineFoliage,
    pub material: Material,
    pub ecology: Ecology,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BladeColors {
    pub root: [f32; 3],
    pub middle: [f32; 3],
    pub tip: [f32; 3],
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grass {
    #[serde(default)]
    pub collider: PlantCollider,
    pub blades: u16,
    pub blade_height: [f64; 2],
    pub blade_width: f64,
    pub spread_radius: f64,
    #[serde(deserialize_with = "super::named_colors")]
    pub colors: BladeColors,
    pub material: Material,
    pub ecology: Ecology,
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn valid_size_range([low, high]: [f64; 2]) -> bool {
    0.0 <= low && low <= high && high <= 1.0
}

fn valid_density(density: f64) -> bool {
    (0.0..=f64::from(u32::MAX)).contains(&(density * std::f64::consts::FRAC_PI_2))
}

impl Ecology {
    fn validate(self) -> Result<()> {
        ensure!(
            valid_density(self.night_density),
            "night_density must give a finite, nonnegative count that fits a pentagon"
        );
        ensure!(
            valid_size_range(self.night_size),
            "night_size must be an ordered interval in [0, 1]"
        );
        Ok(())
    }
}

impl BiomeProfile {
    fn validate(self) -> Result<()> {
        ensure!(
            valid_density(self.peak_density),
            "peak_density must give a finite, nonnegative count that fits a pentagon"
        );
        ensure!(
            valid_size_range(self.peak_size),
            "peak_size must be an ordered interval in [0, 1]"
        );
        ensure!(
            self.peak_radius.is_finite() && self.peak_radius >= 0.0,
            "peak_radius must be finite and nonnegative"
        );
        ensure!(
            positive(self.half_width),
            "half_width must be finite and positive"
        );
        Ok(())
    }
}

impl SunVegetation {
    pub(crate) fn validate(&self) -> Result<()> {
        for species in Species::ALL {
            if let Some(profile) = species.profile(self) {
                profile.validate().context(species.name())?;
            }
        }
        Ok(())
    }
}

impl Vegetation {
    pub(crate) fn validate(&self) -> Result<()> {
        for (name, plant) in [
            ("dead_tree", &self.dead_tree),
            ("cactus", &self.cactus),
            ("silver_fan", &self.silver_fan),
        ] {
            if let Some(plant) = plant {
                plant
                    .collider
                    .validate()
                    .with_context(|| format!("{name}.collider"))?;
                ensure!(
                    positive(plant.height),
                    "{name}.height must be finite and positive"
                );
                ensure!(!plant.colors.is_empty(), "{name}.colors needs a named part");
                for (part, color) in &plant.colors {
                    validate_rgb(*color).with_context(|| format!("{name}.colors.{part}"))?;
                }
                plant
                    .material
                    .validate()
                    .with_context(|| format!("{name}.material"))?;
                plant
                    .ecology
                    .validate()
                    .with_context(|| format!("{name}.ecology"))?;
            }
        }
        for (name, collider) in [
            ("deciduous", &self.deciduous.collider),
            ("pine", &self.pine.collider),
            ("grass", &self.grass.collider),
        ] {
            collider
                .validate()
                .with_context(|| format!("{name}.collider"))?;
        }
        for (name, value) in [
            ("deciduous.height", self.deciduous.height),
            ("pine.height", self.pine.height),
            ("grass.blade_width", self.grass.blade_width),
            ("grass.spread_radius", self.grass.spread_radius),
        ] {
            ensure!(positive(value), "{name} must be finite and positive");
        }

        for (name, material, ecology) in [
            (
                "deciduous",
                &self.deciduous.material,
                self.deciduous.ecology,
            ),
            ("pine", &self.pine.material, self.pine.ecology),
            ("grass", &self.grass.material, self.grass.ecology),
        ] {
            material
                .validate()
                .with_context(|| format!("{name}.material"))?;
            ecology
                .validate()
                .with_context(|| format!("{name}.ecology"))?;
        }
        validate_rgb(self.deciduous.bark).context("deciduous.bark")?;
        validate_rgb(self.deciduous.foliage).context("deciduous.foliage")?;
        validate_rgb(self.pine.bark).context("pine.bark")?;
        validate_rgb(self.pine.foliage.lower).context("pine.foliage.lower")?;
        validate_rgb(self.pine.foliage.middle).context("pine.foliage.middle")?;
        validate_rgb(self.pine.foliage.upper).context("pine.foliage.upper")?;
        let [short, tall] = self.grass.blade_height;
        ensure!(
            positive(short) && positive(tall) && short <= tall,
            "grass.blade_height must be an ordered positive finite interval"
        );
        ensure!(self.grass.blades > 0, "grass.blades must be positive");
        validate_rgb(self.grass.colors.root).context("grass.colors.root")?;
        validate_rgb(self.grass.colors.middle).context("grass.colors.middle")?;
        validate_rgb(self.grass.colors.tip).context("grass.colors.tip")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biome_profiles_validate_size_ranges_and_shared_radius_and_width() -> Result<()> {
        let mut biome = BiomeProfile {
            peak_density: 2.0,
            peak_radius: 1.0,
            half_width: 0.5,
            peak_size: [0.6, 0.6],
        };
        biome.validate()?;
        for range in [[0.7, 0.3], [-0.1, 0.5], [0.0, 1.1], [0.0, f64::NAN]] {
            biome.peak_size = range;
            assert!(biome.validate().is_err());
            assert!(
                Ecology {
                    night_density: 0.0,
                    night_size: range
                }
                .validate()
                .is_err()
            );
        }
        biome.peak_size = [0.0, 1.0];
        for (radius, width) in [
            (-0.1, 1.0),
            (f64::INFINITY, 1.0),
            (1.0, 0.0),
            (1.0, f64::NAN),
        ] {
            biome.peak_radius = radius;
            biome.half_width = width;
            assert!(biome.validate().is_err());
        }
        Ok(())
    }
}
