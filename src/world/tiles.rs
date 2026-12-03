use std::{collections::BTreeMap, rc::Rc};

use anyhow::Result;
use ccgeom::{Geometry3, Hyperboloid3};
use wgame::{Library, shapes::Polygon};

use super::{
    InfinitePlane, Object, Patch, RootSampler, TileId,
    ecology::Biomes,
    global::Sun,
    plants::{self, PlantModel},
    scene::{Group, SceneObject, SceneVisitor, Trunk},
    stars,
};
use crate::{
    config::{Config, GroundGrid, stars::StarField},
    pose::Pose,
};

/// Instances in one Earth tile's coordinate frame.
#[derive(Clone)]
pub(crate) struct TileContents {
    pub trunks: Vec<Trunk>,
    pub plants: Vec<Object<Polygon>>,
    pub stars: Vec<Object<InfinitePlane>>,
    pub placed: Vec<Object<Polygon>>,
}

pub(crate) type GroundTile = Group<TileContents>;

impl SceneObject for TileContents {
    fn visit(&self, frame: Pose, visitor: &mut dyn SceneVisitor) -> Result<()> {
        visitor.meshes(frame, &self.plants)?;
        visitor.meshes(frame, &self.placed)?;
        visitor.planes(frame, &self.stars)?;
        visitor.trunks(frame, &self.trunks)
    }
}

pub(crate) struct Tiles {
    visible: Neighborhood,
    interactive: Neighborhood,
    source: TileSource,
    contact_grid: GroundGrid,
    trunk_radius: f64,
    sites_per_tile: u64,
}

struct Neighborhood {
    patch: Patch,
    active: Vec<Rc<GroundTile>>,
    active_offsets: Vec<usize>,
    loaded: BTreeMap<TileId, usize>,
}

struct TileSource {
    placed: BTreeMap<TileId, Vec<Object<Polygon>>>,
    plants: Vec<PlantModel>,
    vegetation_seed: u64,
    stars: StarField,
}

impl Tiles {
    pub(super) fn new(library: &Library, config: &Config, patch: Patch) -> Result<Self> {
        let plants = plants::load(library, &config.vegetation)?;
        let trunk_radius = plants
            .iter()
            .filter_map(|p| p.trunk)
            .map(|c| c.radius)
            .fold(0., f64::max);
        let observer = config.observer;
        let dt = config.view.max_frame_seconds;
        let contact_grid = GroundGrid {
            view_radius: trunk_radius
                + observer.capsule().radius * (1.0 + config.physics.solver.contact_margin_fraction)
                + observer.walk_speed * dt
                + observer.gravity * dt * dt,
            ..config.earth.grid
        };
        let sites_per_tile = config.max_sites_per_tile();
        let interactive = Patch::new(&contact_grid, sites_per_tile)?;
        Ok(Self {
            visible: Neighborhood::new(patch),
            interactive: Neighborhood::new(interactive),
            contact_grid,
            trunk_radius,
            sites_per_tile,
            source: TileSource {
                placed: BTreeMap::new(),
                plants,
                vegetation_seed: config.vegetation.seed,
                stars: config.stars,
            },
        })
    }

    /// Place a finite mesh at a world pose, retaining the orientation and height.
    pub fn place_on_ground(&mut self, mut object: Object<Polygon>) -> Result<()> {
        let id = TileId::at(object.pose)?;
        let frame = id.upright_frame()?;
        object.pose = frame.inverse()?.chain(&object.pose)?;
        if let Some(tile) = self.visible.get(&id).or_else(|| self.interactive.get(&id)) {
            let mut updated = Rc::clone(tile);
            Rc::make_mut(&mut updated)
                .children
                .placed
                .push(object.clone());
            for window in [&mut self.visible, &mut self.interactive] {
                if let Some(&slot) = window.loaded.get(&id) {
                    window.active[slot] = Rc::clone(&updated);
                }
            }
        }
        self.source.placed.entry(id).or_default().push(object);
        Ok(())
    }

    pub(super) fn near(&mut self, ground: Pose, suns: &[Sun]) -> Result<&[Rc<GroundTile>]> {
        self.visible
            .near(ground, &self.interactive, &self.source, suns)
    }

    pub(super) fn within_reach(
        &mut self,
        ground: Pose,
        reach: f64,
        suns: &[Sun],
    ) -> Result<&[Rc<GroundTile>]> {
        let radius = reach + self.trunk_radius;
        if radius > self.contact_grid.view_radius {
            let grid = GroundGrid {
                view_radius: radius,
                ..self.contact_grid
            };
            self.interactive = Neighborhood::new(Patch::new(&grid, self.sites_per_tile)?);
            self.contact_grid = grid;
        }
        self.interactive
            .near(ground, &self.visible, &self.source, suns)
    }
}

impl Neighborhood {
    fn new(patch: Patch) -> Self {
        Self {
            patch,
            active: Vec::new(),
            active_offsets: Vec::new(),
            loaded: BTreeMap::new(),
        }
    }

    fn get(&self, id: &TileId) -> Option<&Rc<GroundTile>> {
        self.loaded.get(id).map(|&i| &self.active[i])
    }

    /// Select intersecting pentagons from the viewer's absolute position, including after a teleport.
    fn near(
        &mut self,
        ground: Pose,
        shared: &Neighborhood,
        source: &TileSource,
        suns: &[Sun],
    ) -> Result<&[Rc<GroundTile>]> {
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
            let tile = match self.get(&id).or_else(|| shared.get(&id)) {
                Some(tile) => Rc::clone(tile),
                None => Rc::new(source.load_tile(&id, suns)?),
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
}

impl TileSource {
    fn load_tile(&self, id: &TileId, suns: &[Sun]) -> Result<GroundTile> {
        let pose = id.upright_frame()?;
        let mut trunks = Vec::new();
        let plants = self.plants_in_tile(id, pose, suns, &mut trunks)?;
        let tallest = trunks.iter().map(|t| t.shape.height).fold(0.0, f64::max);
        Ok(GroundTile {
            pose,
            interaction_radius: super::ground_cells::circumradius() + tallest,
            children: TileContents {
                trunks,
                plants,
                stars: stars::in_tile(&self.stars, id)?,
                placed: self.placed.get(id).cloned().unwrap_or_default(),
            },
        })
    }

    fn plants_in_tile(
        &self,
        tile: &TileId,
        frame: Pose,
        suns: &[Sun],
        trunks: &mut Vec<Trunk>,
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
                    if let Some(shape) = plant.trunk
                        && size > 0.0
                    {
                        trunks.push(Trunk {
                            root: root.apply_vector([1., 0., 0., 0.]),
                            shape: shape.scaled(size),
                        });
                    }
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
    fn contact_window_reaches_over_a_tile_boundary_and_shares_the_rendered_trees() -> Result<()> {
        let library = headless_library()?;
        let mut config = Config::load(crate::config::test_world_path())?;
        config.earth.grid.view_radius = 0.001;
        let patch = Patch::new(&config.earth.grid, config.max_sites_per_tile())?;
        let mut world = World::new(&library, &config, patch, [])?;
        let neighbor = TileId::default().neighbor(0);
        let frame = neighbor.upright_frame()?;
        let boundary = 0.5 * frame.apply_vector([1., 0., 0., 0.])[0].acosh();
        let ground = Pose::at_ground([boundary - 0.01, 0.])?;
        assert_eq!(world.near(ground)?.tiles.len(), 1);
        world.within_reach(Pose::identity(), config.observer.capsule().radius)?;
        assert!(world.tiles.interactive.get(&neighbor).is_none());
        world.within_reach(Pose::identity(), boundary + 0.01)?;
        assert!(world.tiles.interactive.get(&neighbor).is_some());
        world.within_reach(ground, config.observer.capsule().radius)?;
        let touched = Rc::clone(world.tiles.interactive.get(&neighbor).unwrap());
        world.near(frame)?;
        assert!(Rc::ptr_eq(
            &touched,
            world.tiles.visible.get(&neighbor).unwrap()
        ));
        Ok(())
    }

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
                .flat_map(|tile| &tile.children.plants)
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
        let loaded = |world: &World, id: &TileId| {
            Rc::clone(&world.tiles.visible.active[world.tiles.visible.loaded[id]])
        };
        world.near(Pose::identity())?;
        let origin_tile = loaded(&world, &origin);
        assert!(!world.tiles.visible.loaded.contains_key(&id));
        world.near(Pose::at_ground([0.45, 0.0])?)?;
        let first = loaded(&world, &id);
        assert!(!first.children.stars.is_empty());
        world.near(Pose::at_ground([0.7, 0.0])?)?;
        assert!(Rc::ptr_eq(&first, &loaded(&world, &id)));
        world.tiles.place_on_ground(object(poses[1]))?;
        assert!(Rc::ptr_eq(&origin_tile, &loaded(&world, &origin)));
        assert_eq!(first.children.placed.len(), 1);
        assert_eq!(loaded(&world, &id).children.placed.len(), 2);

        world.near(Pose::at_ground([0.45, 0.0])?)?;
        assert_eq!(loaded(&world, &id).children.placed.len(), 2);
        world.near(Pose::at_ground([0.30, 0.0])?)?;
        assert!(!world.tiles.visible.loaded.contains_key(&id));
        world.near(Pose::from_isometry(Hyperboloid3::shift_y(-6.0))?)?;
        assert!(!world.tiles.visible.loaded.contains_key(&id));
        world.near(frame)?;
        let restored = loaded(&world, &id);
        assert_eq!(restored.children.placed.len(), 2);
        assert_eq!(first.children.stars.len(), restored.children.stars.len());
        for (original, regenerated) in first.children.stars.iter().zip(&restored.children.stars) {
            assert_eq!(original.pose.components()?, regenerated.pose.components()?);
            assert_eq!(original.material.emission, regenerated.material.emission);
            assert_eq!(TileId::at(restored.pose.chain(&regenerated.pose)?)?, id);
        }
        for (mesh, pose) in restored.children.placed.iter().zip(poses) {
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
