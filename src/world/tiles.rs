use std::{collections::BTreeMap, rc::Rc};

use anyhow::Result;
use ccgeom::{Geometry3, Hyperboloid3};
use wgame::{Library, shapes::Polygon};

use super::{
    InfinitePlane, Object, Patch, RootSampler, TileId,
    ecology::Biomes,
    global::Sun,
    plants::{self, PlantModel},
    stars,
};
use crate::{
    config::{Config, stars::StarField},
    pose::Pose,
};

/// Instances in one Earth tile's coordinate frame.
#[derive(Clone)]
pub(crate) struct GroundTile {
    pub pose: Pose,
    pub plants: Vec<Object<Polygon>>,
    pub stars: Vec<Object<InfinitePlane>>,
    pub placed: Vec<Object<Polygon>>,
}

pub(crate) struct Tiles {
    patch: Patch,
    active: Vec<Rc<GroundTile>>,
    active_offsets: Vec<usize>,
    loaded: BTreeMap<TileId, usize>,
    placed: BTreeMap<TileId, Vec<Object<Polygon>>>,
    plants: Vec<PlantModel>,
    vegetation_seed: u64,
    stars: StarField,
}

impl Tiles {
    pub(super) fn new(library: &Library, config: &Config, patch: Patch) -> Result<Self> {
        Ok(Self {
            patch,
            active: Vec::new(),
            active_offsets: Vec::new(),
            loaded: BTreeMap::new(),
            placed: BTreeMap::new(),
            plants: plants::load(library, &config.vegetation)?,
            vegetation_seed: config.vegetation.seed,
            stars: config.stars,
        })
    }

    /// Place a finite mesh at a world pose. Its foot on Earth selects the
    /// streaming tile; the complete orientation and height are preserved.
    pub fn place_on_ground(&mut self, mut object: Object<Polygon>) -> Result<()> {
        let id = TileId::at(object.pose)?;
        let frame = id.upright_frame()?;
        object.pose = frame.inverse()?.chain(&object.pose)?;
        if let Some(&index) = self.loaded.get(&id) {
            // A previously prepared drawing may still refer to the old tile.
            Rc::make_mut(&mut self.active[index])
                .placed
                .push(object.clone());
        }
        self.placed.entry(id).or_default().push(object);
        Ok(())
    }

    /// Select intersecting pentagons from the viewer's absolute position, including after a teleport.
    pub(super) fn near(&mut self, ground: Pose, suns: &[Sun]) -> Result<&[Rc<GroundTile>]> {
        let (home, foot) = TileId::locate(ground)?;
        let nearby = self.patch.tiles_near(foot);
        // The home pentagon is first. Compare relative offsets before building absolute keys.
        if self.loaded.get(&home) == Some(&0)
            && nearby
                .clone()
                .map(|(i, _)| i)
                .eq(self.active_offsets.iter().copied())
        {
            return Ok(&self.active);
        }
        let mut active = Vec::with_capacity(self.active.len());
        let mut offsets = Vec::with_capacity(self.active_offsets.len());
        let mut loaded = BTreeMap::new();
        for (index, offset) in nearby {
            let id = home.compose(offset);
            let tile = match self.loaded.get(&id) {
                Some(&slot) => Rc::clone(&self.active[slot]),
                None => Rc::new(self.load_tile(&id, suns)?),
            };
            loaded.insert(id, active.len());
            active.push(tile);
            offsets.push(index);
        }
        self.active = active;
        self.active_offsets = offsets;
        self.loaded = loaded;
        Ok(&self.active)
    }

    fn load_tile(&self, id: &TileId, suns: &[Sun]) -> Result<GroundTile> {
        let pose = id.upright_frame()?;
        Ok(GroundTile {
            pose,
            plants: self.plants_in_tile(id, pose, suns)?,
            stars: stars::in_tile(&self.stars, id)?,
            placed: self.placed.get(id).cloned().unwrap_or_default(),
        })
    }

    fn plants_in_tile(
        &self,
        tile: &TileId,
        frame: Pose,
        suns: &[Sun],
    ) -> Result<Vec<Object<Polygon>>> {
        let seed = tile.seed(self.vegetation_seed);
        let biomes = Biomes::in_frame(suns.iter().map(|sun| &sun.biome), frame)?;
        let sampler = RootSampler::new();
        let mut meshes = Vec::new();
        for plant in &self.plants {
            biomes.sample_species(
                seed,
                plant.species,
                plant.ecology,
                &sampler,
                |root, size, yaw| {
                    let (shape, material) = plant.grown(size);
                    meshes.push(Object {
                        shape,
                        pose: root.chain(&Pose::from_isometry(Hyperboloid3::rotate_z(yaw))?)?,
                        material,
                    });
                    Ok(())
                },
            )?;
        }
        Ok(meshes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        gpu_tests::headless_library,
        world::{Material, World, mesh},
    };

    #[test]
    #[ignore = "requires a graphics adapter"]
    fn teleport_keeps_global_landmarks_and_samples_the_destination_biome() -> Result<()> {
        let library = headless_library()?;
        let mut config = Config::load(crate::config::test_world_path())?;
        let sun = &mut config.suns[0];
        sun.detail_range = Some([1.0, 2.0]);
        sun.vegetation.pine.as_mut().unwrap().peak_density = 40.0;
        let shell = &mut config.horospheres[0];
        shell.ground_offset = [0.0; 2];
        shell.distance = 0.0;
        shell.interior_distance = Some(1.0);
        let patch = Patch::new(&config.earth.grid, config.max_sites_per_tile())?;
        let mut world = World::new(&library, &config, patch, [])?;
        let plants_at = |world: &mut World, x: f64, near: bool| -> Result<Vec<_>> {
            let ground = Pose::at_ground([x, 0.0])?;
            let view = world.near(ground)?;
            let eye_inverse = ground.inverse()?;
            let detail = view.global.suns[0].light.detail.unwrap();
            assert_eq!(
                detail.near_weight(eye_inverse)?,
                if near { 1.0 } else { 0.0 }
            );
            let shell = view.global.horospheres[0].in_view(eye_inverse)?.unwrap();
            assert_eq!(shell.interior_in_range, near);
            view.tiles
                .iter()
                .flat_map(|tile| &tile.plants)
                .map(|plant| plant.pose.components())
                .collect()
        };
        let at_noon = plants_at(&mut world, 0.0, true)?;
        assert!(!at_noon.is_empty());
        assert!(plants_at(&mut world, 12.0, false)?.is_empty());
        assert_eq!(plants_at(&mut world, 0.0, true)?, at_noon);
        Ok(())
    }

    #[test]
    #[ignore = "requires a graphics adapter"]
    fn placed_ground_meshes_survive_streaming_and_only_replace_their_own_tile() -> Result<()> {
        let library = headless_library()?;
        let mut config = Config::load(crate::config::test_world_path())?;
        config.suns.clear();
        config.stars.density = 2.0;
        config.earth.grid.view_radius = 0.25;
        let patch = Patch::new(&config.earth.grid, config.max_sites_per_tile())?;
        let shape = mesh(
            &library,
            &[
                ([0.0, 0.0, 1.0], [1.0; 3]),
                ([0.1, 0.0, 1.0], [1.0; 3]),
                ([0.0, 0.1, 1.0], [1.0; 3]),
            ],
            &[0, 1, 2],
        )?;
        let origin = TileId::default();
        let id = origin.neighbor(0);
        let frame = id.upright_frame()?;
        let poses = [
            frame.move_local([0.1, 0.1, 0.05], [0.2, 0.4, 0.1], 1.0)?,
            frame.move_local([-0.2, 0.0, 0.04], [0.1, -0.7, -0.3], 1.0)?,
        ];
        let object = |pose| Object {
            shape: shape.clone(),
            pose,
            material: Material::emissive([1.0, 0.2, 0.0]),
        };
        let mut world = World::new(&library, &config, patch, [object(poses[0])])?;
        let loaded =
            |world: &World, id: &TileId| Rc::clone(&world.tiles.active[world.tiles.loaded[id]]);
        world.near(Pose::identity())?;
        let origin_tile = loaded(&world, &origin);
        assert!(!world.tiles.loaded.contains_key(&id));
        world.near(Pose::at_ground([0.45, 0.0])?)?;
        let first = loaded(&world, &id);
        assert!(!first.stars.is_empty());
        world.near(Pose::at_ground([0.7, 0.0])?)?;
        assert!(Rc::ptr_eq(&first, &loaded(&world, &id)));
        world.tiles.place_on_ground(object(poses[1]))?;
        assert!(Rc::ptr_eq(&origin_tile, &loaded(&world, &origin)));
        assert_eq!(first.placed.len(), 1);
        assert_eq!(loaded(&world, &id).placed.len(), 2);

        world.near(Pose::at_ground([0.45, 0.0])?)?;
        assert_eq!(loaded(&world, &id).placed.len(), 2);
        world.near(Pose::at_ground([0.30, 0.0])?)?;
        assert!(!world.tiles.loaded.contains_key(&id));
        world.near(Pose::from_isometry(Hyperboloid3::shift_y(-6.0))?)?;
        assert!(!world.tiles.loaded.contains_key(&id));
        world.near(frame)?;
        let restored = loaded(&world, &id);
        assert_eq!(restored.placed.len(), 2);
        assert_eq!(first.stars.len(), restored.stars.len());
        for (original, regenerated) in first.stars.iter().zip(&restored.stars) {
            assert_eq!(original.pose.components()?, regenerated.pose.components()?);
            assert_eq!(original.material.emission, regenerated.material.emission);
            assert_eq!(TileId::at(restored.pose.chain(&regenerated.pose)?)?, id);
        }
        for (mesh, pose) in restored.placed.iter().zip(poses) {
            let relative = pose.inverse()?.chain(&restored.pose.chain(&mesh.pose)?)?;
            for axis in 0..4 {
                let mut basis = [0.0; 4];
                basis[axis] = 1.0;
                let mapped = relative.apply_vector(basis);
                assert!(
                    mapped
                        .into_iter()
                        .zip(basis)
                        .all(|(a, b)| (a - b).abs() < 1e-12)
                );
            }
        }
        Ok(())
    }
}
