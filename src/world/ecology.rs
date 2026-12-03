use std::f64::consts::{FRAC_PI_2, TAU};

use anyhow::Result;

use crate::{
    config::vegetation::{BiomeProfile, Ecology, SunVegetation},
    pose::Pose,
};

use super::{
    RootSampler, Samples,
    ground_cells::{PLANT_SECTORS, circumradius},
};
pub(crate) use crate::config::vegetation::Species;

const ORIGIN: [f64; 4] = [1.0, 0.0, 0.0, 0.0];

#[derive(Clone, Copy)]
pub(super) struct Biome {
    // Maps points from the sampling frame to a ground frame centered at noon.
    to_noon: Pose,
    night_radius: f64,
    vegetation: SunVegetation,
}

impl Biome {
    pub(super) fn new(noon: Pose, night_radius: f64, vegetation: SunVegetation) -> Result<Self> {
        Ok(Self {
            to_noon: noon.inverse()?,
            night_radius,
            vegetation,
        })
    }

    fn radius(&self, root: [f64; 4]) -> f64 {
        let [_, x, y, _] = self.to_noon.apply_vector(root);
        x.hypot(y).asinh()
    }

    fn sample(
        &self,
        profile: BiomeProfile,
        night_size: [f64; 2],
        sampler: &RootSampler,
        samples: &mut Samples,
        plant: &mut impl FnMut(Pose, f64, f64) -> Result<()>,
    ) -> Result<()> {
        // A single random rounding offset allocates samples by sector mass.
        // Each sector gets its expected count and their sum rounds only once.
        let mut carry = samples.next();
        for sector in PLANT_SECTORS.iter() {
            // All ground radii in this sector are within sector.radius of
            // its center's ground radius, including when a ring crosses it.
            let offset = (self.radius(sector.center) - profile.peak_radius).abs();
            let upper = profile.weight((offset - sector.radius).max(0.0));
            let sites = carry + sector.area * (profile.peak_density * upper);
            carry = sites.fract();
            for _ in 0..sites.floor() as u32 {
                let root = sampler.sector_root(sector, samples)?;
                let weight =
                    profile.weight(self.radius(root.apply_vector(ORIGIN)) - profile.peak_radius);
                if samples.next() * upper < weight {
                    let [lo, hi] = std::array::from_fn(|i| {
                        (1.0 - weight) * night_size[i] + weight * profile.peak_size[i]
                    });
                    plant(root, lo + (hi - lo) * samples.next(), TAU * samples.next())?;
                }
            }
        }
        Ok(())
    }
}

pub(crate) struct Biomes {
    biomes: Vec<Biome>,
}

impl Biomes {
    /// Compose the Suns' biome frames with this tile once before sampling roots.
    pub(super) fn in_frame<'a>(suns: impl Iterator<Item = &'a Biome>, tile: Pose) -> Result<Self> {
        let biomes = suns
            .map(|biome| {
                Ok(Biome {
                    to_noon: biome.to_noon.chain(&tile)?,
                    ..*biome
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { biomes })
    }

    fn sample_night(
        &self,
        floor: Ecology,
        sampler: &RootSampler,
        night: &mut Samples,
        plant: &mut impl FnMut(Pose, f64, f64) -> Result<()>,
    ) -> Result<()> {
        let tile_radius = circumradius();
        if floor.night_density == 0.0
            || self
                .biomes
                .iter()
                .any(|sun| sun.radius(ORIGIN) + tile_radius <= sun.night_radius)
        {
            return Ok(());
        }
        for _ in 0..night.site_count(floor.night_density * FRAC_PI_2) {
            let root = sampler.local_root(night)?;
            let size = night.next();
            let yaw = TAU * night.next();
            let point = root.apply_vector(ORIGIN);
            if self
                .biomes
                .iter()
                .all(|sun| sun.radius(point) >= sun.night_radius)
            {
                let [lo, hi] = floor.night_size;
                plant(root, lo + (hi - lo) * size, yaw)?;
            }
        }
        Ok(())
    }

    pub fn sample_species(
        &self,
        tile_seed: u64,
        species: Species,
        floor: Ecology,
        sampler: &RootSampler,
        mut plant: impl FnMut(Pose, f64, f64) -> Result<()>,
    ) -> Result<()> {
        // A distinct stream for each (species, population) keeps placement
        // reproducible when another population changes its density.
        let stream =
            |population: usize| Samples(tile_seed.wrapping_add(species.stream_offset(population)));
        self.sample_night(floor, sampler, &mut stream(0), &mut plant)?;
        for (index, sun) in self.biomes.iter().enumerate() {
            let Some(profile) = species.profile(&sun.vegetation) else {
                continue;
            };
            if profile.peak_density == 0.0 {
                continue;
            }
            let mut samples = stream(index + 1);
            sun.sample(profile, floor.night_size, sampler, &mut samples, &mut plant)?;
        }
        Ok(())
    }
}

impl BiomeProfile {
    fn weight(self, offset_from_peak: f64) -> f64 {
        (-(offset_from_peak / self.half_width).powi(2)).exp2()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::TileId;
    use ccgeom::{Geometry3, Hyperboloid3};

    const EMPTY: SunVegetation = SunVegetation {
        deciduous: None,
        pine: None,
        grass: None,
        dead_tree: None,
        cactus: None,
        silver_fan: None,
    };
    const RING: BiomeProfile = BiomeProfile {
        peak_density: 40.0,
        peak_radius: 0.28,
        half_width: 0.055,
        peak_size: [1.0; 2],
    };
    const NIGHT: Ecology = Ecology {
        night_density: 0.0,
        night_size: [0.2; 2],
    };

    fn biomes(suns: impl IntoIterator<Item = (Pose, f64, SunVegetation)>) -> Result<Biomes> {
        Ok(Biomes {
            biomes: suns
                .into_iter()
                .map(|(noon, radius, vegetation)| Biome::new(noon, radius, vegetation))
                .collect::<Result<_>>()?,
        })
    }

    fn pines(profile: BiomeProfile) -> SunVegetation {
        SunVegetation {
            pine: Some(profile),
            ..EMPTY
        }
    }

    fn plants(biomes: &Biomes, seed: u64, night: Ecology) -> Result<Vec<([f64; 4], f64, f64)>> {
        let mut plants = Vec::new();
        biomes.sample_species(
            seed,
            Species::Pine,
            night,
            &RootSampler::new(),
            |root, size, yaw| {
                plants.push((root.apply_vector(ORIGIN), size, yaw));
                Ok(())
            },
        )?;
        Ok(plants)
    }

    #[test]
    fn sparse_night_population_survives_and_only_roots_inside_a_sun_disk_are_removed() -> Result<()>
    {
        let origin = Pose::identity();
        let empty = biomes([])?;
        let noon = Pose::from_isometry(Hyperboloid3::shift_x(0.4))?;
        let to_noon = noon.inverse()?;
        let masked = biomes([(origin, 0.32, EMPTY), (noon, 0.25, EMPTY)])?;
        let night = Ecology {
            night_density: 0.25 / FRAC_PI_2,
            ..NIGHT
        };
        let mut total = 0;
        let mut outside = 0;
        for seed in 0..4096 {
            let all = plants(&empty, seed, night)?;
            assert!(all.len() <= 1);
            total += all.len();
            let kept: Vec<_> = all
                .into_iter()
                .filter(|(root, _, _)| {
                    root[0] >= 0.32_f64.cosh() && to_noon.apply_vector(*root)[0] >= 0.25_f64.cosh()
                })
                .collect();
            assert_eq!(plants(&masked, seed, night)?, kept);
            outside += kept.len();
        }
        assert!((950..1100).contains(&total), "{total}");
        assert!(outside > 0 && outside < total);
        Ok(())
    }

    #[test]
    fn each_sun_adds_its_own_population_even_at_the_same_noon() -> Result<()> {
        let noon = Pose::identity();
        let profile = BiomeProfile {
            peak_density: 12.0 / FRAC_PI_2,
            half_width: 1e20,
            ..RING
        };
        let sun = (noon, 1.0, pines(profile));
        let one = biomes([sun])?;
        let two = biomes([sun, sun])?;
        let no_density = biomes([(
            noon,
            0.0,
            pines(BiomeProfile {
                peak_density: 0.0,
                ..profile
            }),
        )])?;
        assert!(plants(&no_density, 7, NIGHT)?.is_empty());
        let id = TileId::default().neighbor(2);
        let tile = id.upright_frame()?;
        let seed = id.seed(0);
        let first = plants(&Biomes::in_frame(one.biomes.iter(), tile)?, seed, NIGHT)?;
        let both = plants(&Biomes::in_frame(two.biomes.iter(), tile)?, seed, NIGHT)?;
        assert_eq!(first.len(), 12);
        assert_eq!(both.len(), 24);
        assert_eq!(&both[..12], first);
        assert!(both[12..].iter().all(|plant| !first.contains(plant)));
        assert_eq!(
            plants(&Biomes::in_frame(two.biomes.iter(), tile)?, seed, NIGHT)?,
            both
        );
        Ok(())
    }

    #[test]
    fn a_distant_sun_skips_root_draws_even_for_dense_forests() -> Result<()> {
        let sun = Biome {
            to_noon: Pose::from_isometry(Hyperboloid3::shift_x(20.0))?,
            night_radius: 3.0,
            vegetation: pines(RING),
        };
        let mut samples = Samples(7);
        sun.sample(
            BiomeProfile {
                peak_density: 1e8,
                ..RING
            },
            NIGHT.night_size,
            &RootSampler::new(),
            &mut samples,
            &mut |_, _, _| panic!("a Gaussian this far away has zero representable mass"),
        )?;
        let mut expected = Samples(7);
        expected.next(); // Only the rounding offset is drawn for the entire tile.
        assert_eq!(samples.0, expected.0);
        Ok(())
    }

    #[test]
    fn sun_samples_follow_the_ring_density_and_size_law() -> Result<()> {
        let noon = Pose::from_isometry(Hyperboloid3::shift_x(12.0))?;
        let field = Biomes::in_frame(biomes([(noon, 0.0, pines(RING))])?.biomes.iter(), noon)?;
        let mut counts = [0_u32; 3];
        let bounds = [0.0, 0.24, 0.32, 0.55]; // These disks fit inside the pentagon.
        const SEEDS: u32 = 1024;
        for seed in 0..SEEDS {
            for ([_, x, y, _], size, _) in plants(&field, u64::from(seed), NIGHT)? {
                let r = x.hypot(y).asinh();
                let weight = RING.weight(r - RING.peak_radius);
                assert!((size - (0.2 + 0.8 * weight)).abs() < 1e-10);
                if let Some(i) = bounds[1..].iter().position(|&edge| r < edge) {
                    counts[i] += 1;
                }
            }
        }
        for (count, edges) in counts.into_iter().zip(bounds.windows(2)) {
            let dr = (edges[1] - edges[0]) / 128.0;
            let expected: f64 = (0..128)
                .map(|i| {
                    let r = edges[0] + (f64::from(i) + 0.5) * dr;
                    RING.peak_density * RING.weight(r - RING.peak_radius) * TAU * r.sinh() * dr
                })
                .sum::<f64>()
                * f64::from(SEEDS);
            assert!(
                (f64::from(count) - expected).abs() < 5.0 * expected.sqrt(),
                "{count} vs {expected}"
            );
        }
        Ok(())
    }
}
