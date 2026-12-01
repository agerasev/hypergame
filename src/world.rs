use std::{collections::BTreeMap, rc::Rc};

use anyhow::{Context, Result, ensure};
use ccgeom::{Geometry3, Hyperboloid3, Space3};
use wgame::{
    Library,
    glam::{Vec3, Vec4},
    shapes::{Mesh, Polygon, shader::Vertex},
};

use crate::{
    atmosphere::Atmosphere,
    config::{AmbientLight, Config, stars::StarField},
    pose::Pose,
};

mod ecology;
mod ground_cells;
pub(crate) mod horosphere;
mod material;
mod plants;
mod stars;

use ecology::Biomes;
pub(crate) use ground_cells::Patch;
use ground_cells::{RootSampler, TileId};
pub(crate) use material::Material;
use plants::PlantModel;

#[derive(Clone, Copy)]
pub struct Object<S> {
    pub shape: S,
    pub pose: Pose,
    pub material: Material,
}

/// The complete geodesic plane through the local origin with normal +Z.
#[derive(Clone, Copy)]
pub struct InfinitePlane;

impl InfinitePlane {
    pub(crate) const NORMAL: [f64; 4] = [0.0, 0.0, 0.0, 1.0];
}

/// Instances batched for drawing in one Earth tile's coordinate frame.
#[derive(Clone)]
pub(crate) struct GroundTile {
    pub pose: Pose,
    pub meshes: Vec<Object<Polygon>>,
    pub planes: Vec<Object<InfinitePlane>>,
}

/// Free objects use world poses. Tile-bounded objects use their owning tile's frame.
#[derive(Default)]
pub struct Objects {
    pub horospheres: Vec<horosphere::PreparedHorosphere>,
    pub meshes: Vec<Object<Polygon>>,
    pub planes: Vec<Object<InfinitePlane>>,
    pub tiles: Vec<Rc<GroundTile>>,
}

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
pub struct Sun {
    pub(crate) detail: Option<SunDetail>,
    pub pose: Pose,
    pub surface_radiance: [f32; 3],
    pub scattering_radiance: [f32; 3],
    pub ambient: crate::config::SunAmbient,
}

pub struct World {
    pub(crate) atmosphere: Atmosphere,
    objects: Objects,
    patch: Patch,
    stars: StarField,
    center: Option<TileId>,
    active_offsets: Vec<usize>,
    loaded: BTreeMap<TileId, usize>,
    placed: BTreeMap<TileId, Vec<Object<Polygon>>>,
    plants: Vec<PlantModel>,
    vegetation_seed: u64,
    biomes: Biomes,
    pub suns: Vec<Sun>,
    pub ambient: AmbientLight,
}

/// Upload a static indexed mesh. Each vertex is (local upper-half-space point, RGB).
pub fn mesh(
    library: &Library,
    vertices: &[([f64; 3], [f32; 3])],
    indices: &[u32],
) -> Result<Polygon> {
    mesh_with_normals(library, vertices, indices, |_| Vec3::ZERO)
}

/// A nonzero vertex normal is the spatial part of its embedded tangent normal
/// in the local frame. Zero selects the geometric face normal for flat shading.
pub(super) fn mesh_with_normals(
    library: &Library,
    vertices: &[([f64; 3], [f32; 3])],
    indices: &[u32],
    normal_at: impl Fn([f64; 4]) -> Vec3,
) -> Result<Polygon> {
    ensure!(
        !indices.is_empty() && indices.len().is_multiple_of(3),
        "expected triangles"
    );
    ensure!(
        indices.iter().all(|&i| (i as usize) < vertices.len()),
        "invalid vertex index"
    );
    let space = Space3::<f64, -1>::unit();
    let vertices = vertices
        .iter()
        .map(|&(point, rgb)| {
            let p = space
                .point_from_half_space(point.into())
                .context("invalid half-space vertex")?;
            ensure!(
                p.into_iter().all(f64::is_finite) && p[0] > 0.0,
                "local vertex exceeds chart range"
            );
            // Homogeneous Klein coordinates bound all local GPU inputs by one.
            let xyzw = Vec4::new(
                (p[1] / p[0]) as f32,
                (p[2] / p[0]) as f32,
                (p[3] / p[0]) as f32,
                1.0,
            );
            ensure!(rgb.into_iter().all(f32::is_finite), "invalid vertex color");
            let normal = normal_at(p.into());
            ensure!(normal.is_finite(), "invalid vertex normal");
            Ok(Vertex::new(xyzw, Vec3::Z)
                .with_color(Vec3::from_array(rgb).extend(1.0))
                .with_normal(normal))
        })
        .collect::<Result<Vec<_>>>()?;
    let shapes = library.shapes();
    Ok(shapes.mesh(Mesh::from_arrays(shapes.state(), &vertices, Some(indices))?))
}

// SplitMix64. Each tile has a separate stream independent of visit order.
struct Samples(u64);

impl Samples {
    const STEP: u64 = 0x9e3779b97f4a7c15;

    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(Self::STEP);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Stochastic rounding preserves the mean even below one site per pentagon.
    fn site_count(&mut self, mean: f64) -> u32 {
        mean.floor() as u32 + u32::from(self.next() < mean.fract())
    }
}

impl World {
    pub(crate) fn center_tile(&self) -> Option<&TileId> {
        self.center.as_ref()
    }

    /// Place a finite mesh at a world pose. Its foot on Earth selects the
    /// streaming tile; the complete orientation and height are preserved.
    pub fn place_on_ground(&mut self, mut object: Object<Polygon>) -> Result<()> {
        let id = TileId::at(object.pose)?;
        let frame = id.upright_frame()?;
        object.pose = frame.inverse()?.chain(&object.pose)?;
        if let Some(&index) = self.loaded.get(&id) {
            // A previously prepared drawing may still refer to the old tile.
            Rc::make_mut(&mut self.objects.tiles[index])
                .meshes
                .push(object.clone());
        }
        self.placed.entry(id).or_default().push(object);
        Ok(())
    }

    /// Load whole tiles that intersect the observer's ground-distance disk.
    pub fn objects_near(&mut self, eye: Pose) -> Result<&Objects> {
        let (center, foot) = TileId::locate(eye)?;
        let nearby = self.patch.tiles_near(foot);
        if self.center_tile() != Some(&center)
            || !nearby
                .clone()
                .map(|(index, _)| index)
                .eq(self.active_offsets.iter().copied())
        {
            let mut tiles = Vec::with_capacity(self.objects.tiles.len());
            let mut loaded = BTreeMap::new();
            let mut active_offsets = Vec::with_capacity(self.active_offsets.len());
            for (index, offset) in nearby {
                let id = center.compose(offset);
                let tile = match self.loaded.get(&id) {
                    Some(&index) => Rc::clone(&self.objects.tiles[index]),
                    None => Rc::new(self.load_tile(&id)?),
                };
                loaded.insert(id, tiles.len());
                tiles.push(tile);
                active_offsets.push(index);
            }
            self.objects.tiles = tiles;
            self.loaded = loaded;
            self.active_offsets = active_offsets;
            self.center = Some(center);
        }
        Ok(&self.objects)
    }

    fn load_tile(&self, id: &TileId) -> Result<GroundTile> {
        let pose = id.upright_frame()?;
        let mut meshes = self.plants_in_tile(id, pose)?;
        if let Some(placed) = self.placed.get(id) {
            meshes.extend_from_slice(placed);
        }
        Ok(GroundTile {
            pose,
            meshes,
            planes: stars::in_tile(&self.stars, id)?,
        })
    }

    fn plants_in_tile(&self, tile: &TileId, frame: Pose) -> Result<Vec<Object<Polygon>>> {
        let seed = tile.seed(self.vegetation_seed);
        let biomes = self.biomes.in_frame(frame)?;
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

pub fn world(
    library: &Library,
    config: &Config,
    patch: Patch,
    ground_objects: impl IntoIterator<Item = Object<Polygon>>,
) -> Result<World> {
    let earth = Pose::identity();
    let mut planes = vec![Object {
        shape: InfinitePlane,
        pose: earth,
        material: config.earth.material,
    }];
    let mut suns = Vec::with_capacity(config.suns.len());
    let mut biomes = Vec::with_capacity(config.suns.len());
    for source in &config.suns {
        let noon = Pose::at_ground(source.ground_offset)?;
        let pose = noon.move_local([0.0, 0.0, source.distance], [0.0; 3], 1.0)?;
        biomes.push((noon, source.night_radius, source.vegetation));
        planes.push(Object {
            shape: InfinitePlane,
            pose,
            material: Material::emissive(source.disk_radiance),
        });
        suns.push(Sun {
            detail: source.detail_range.map(|range| SunDetail {
                noon,
                altitude: source.distance,
                range,
            }),
            pose,
            surface_radiance: source.surface_radiance,
            scattering_radiance: source.scattering_radiance,
            ambient: source.ambient,
        });
    }
    let mut world = World {
        atmosphere: Atmosphere {
            ground: earth,
            height: config.atmosphere.height,
            background: config.atmosphere.background,
        },
        objects: Objects {
            planes,
            horospheres: config
                .horospheres
                .iter()
                .map(|horosphere| horosphere.object().map(horosphere::Horosphere::prepare))
                .collect::<Result<_>>()?,
            ..Objects::default()
        },
        center: None,
        active_offsets: Vec::new(),
        loaded: BTreeMap::new(),
        placed: BTreeMap::new(),
        patch,
        stars: config.stars,
        plants: plants::load(library, &config.vegetation)?,
        vegetation_seed: config.vegetation.seed,
        biomes: Biomes::new(biomes)?,
        suns,
        ambient: config.ambient,
    };
    for object in ground_objects {
        world.place_on_ground(object)?;
    }
    Ok(world)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu_tests::headless_library;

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
        let mut world = world(&library, &config, patch, [object(poses[0])])?;
        let loaded = |world: &World, id: &TileId| Rc::clone(&world.objects.tiles[world.loaded[id]]);
        world.objects_near(Pose::identity())?;
        let origin_tile = loaded(&world, &origin);
        assert!(!world.loaded.contains_key(&id));
        world.objects_near(Pose::at_ground([0.45, 0.0])?)?;
        assert_eq!(world.center_tile(), Some(&origin));
        let first = loaded(&world, &id);
        assert!(!first.planes.is_empty());
        world.objects_near(Pose::at_ground([0.7, 0.0])?)?;
        assert_eq!(world.center_tile(), Some(&id));
        assert!(Rc::ptr_eq(&first, &loaded(&world, &id)));
        world.place_on_ground(object(poses[1]))?;
        assert!(Rc::ptr_eq(&origin_tile, &loaded(&world, &origin)));
        assert_eq!(first.meshes.len(), 1);
        assert_eq!(loaded(&world, &id).meshes.len(), 2);

        world.objects_near(Pose::at_ground([0.45, 0.0])?)?;
        assert_eq!(loaded(&world, &id).meshes.len(), 2);
        world.objects_near(Pose::at_ground([0.30, 0.0])?)?;
        assert_eq!(world.center_tile(), Some(&origin));
        assert!(!world.loaded.contains_key(&id));
        world.objects_near(Pose::from_isometry(Hyperboloid3::shift_y(-6.0))?)?;
        assert!(!world.loaded.contains_key(&id));
        world.objects_near(frame)?;
        let restored = loaded(&world, &id);
        assert_eq!(restored.meshes.len(), 2);
        assert_eq!(first.planes.len(), restored.planes.len());
        for (original, regenerated) in first.planes.iter().zip(&restored.planes) {
            assert_eq!(original.pose.components()?, regenerated.pose.components()?);
            assert_eq!(original.material.emission, regenerated.material.emission);
            assert_eq!(TileId::at(restored.pose.chain(&regenerated.pose)?)?, id);
        }
        for (mesh, pose) in restored.meshes.iter().zip(poses) {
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

    #[test]
    fn fractional_site_counts_keep_the_requested_mean() {
        for mean in [0.0_f64, 0.25, 2.0, 20.625] {
            let mut samples = Samples(7);
            let mut total = 0;
            for _ in 0..16_384 {
                let n = samples.site_count(mean);
                assert!((mean.floor() as u32..=mean.ceil() as u32).contains(&n));
                total += n;
            }
            assert!((f64::from(total) / 16_384.0 - mean).abs() < 0.01);
        }
    }
}
