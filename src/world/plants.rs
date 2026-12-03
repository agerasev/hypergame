use std::{f64::consts::TAU, fs, path::Path};

use anyhow::{Context, Result, bail, ensure};
use wgame::{
    Library,
    glam::{Mat3, Vec3},
    prelude::Transformable,
    shapes::Polygon,
};

use crate::config::vegetation::{Ecology, Grass, PlantCollider, Species, Vegetation};

use super::{Material, mesh, scene::Capsule};

pub(super) struct PlantModel {
    pub species: Species,
    pub ecology: Ecology,
    pub trunk: Option<Capsule>,
    shape: Polygon,
    material: Material,
}

impl PlantModel {
    pub(super) fn grown(&self, growth: f64) -> (Polygon, Material) {
        (self.shape.scale(growth as f32), self.material)
    }
}

// OBJ positions are Z-up with the root at zero. In the half-space chart
// the ground is v=0. Rotate its embedded frame so +v points up on Earth.
const CHART_TO_PLANT: Mat3 = Mat3::from_cols(Vec3::X, Vec3::Z, Vec3::NEG_Y);

#[derive(Default)]
struct PlantMesh {
    vertices: Vec<([f64; 3], [f32; 3])>,
    indices: Vec<u32>,
}

impl PlantMesh {
    fn append(
        &mut self,
        part: &tobj::Mesh,
        mut vertex: impl FnMut(usize, [f64; 3]) -> ([f64; 3], [f32; 3]),
    ) -> Result<()> {
        let offset = u32::try_from(self.vertices.len())?;
        for (i, &position) in part.positions.as_chunks::<3>().0.iter().enumerate() {
            let ([x, y, z], color) = vertex(i, position);
            self.vertices.push(([x, z, 1.0 - y], color));
        }
        ensure!(
            u32::try_from(self.vertices.len()).is_ok(),
            "plant exceeds the mesh index range"
        );
        self.indices
            .extend(part.indices.iter().map(|index| offset + index));
        Ok(())
    }

    fn upload(&self, library: &Library) -> Result<Polygon> {
        Ok(mesh(library, &self.vertices, &self.indices)?.transform(CHART_TO_PLANT))
    }
}

struct ObjAsset {
    file: &'static str,
    bundled: &'static [u8],
}

macro_rules! obj {
    ($file:literal) => {
        ObjAsset {
            file: $file,
            bundled: include_bytes!(concat!("../../assets/plants/", $file)),
        }
    };
}

const DECIDUOUS: ObjAsset = obj!("deciduous.obj");
const PINE: ObjAsset = obj!("pine.obj");
const GRASS_BLADE: ObjAsset = obj!("grass_blade.obj");
const DEAD_TREE: ObjAsset = obj!("dead_tree.obj");
const CACTUS: ObjAsset = obj!("cactus.obj");
const SILVER_FAN: ObjAsset = obj!("silver_fan.obj");

impl ObjAsset {
    fn read(&self, dir: Option<&Path>) -> Result<Vec<tobj::Model>> {
        let source;
        let mut bytes = if let Some(dir) = dir {
            let path = dir.join(self.file);
            source = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            &source[..]
        } else {
            self.bundled
        };
        // Hypergame supplies colors and materials. OBJ object/group names identify parts.
        let (parts, _) = tobj::load_obj_buf(&mut bytes, &tobj::GPU_LOAD_OPTIONS, |_| {
            Ok(Default::default())
        })
        .with_context(|| format!("loading {}", self.file))?;
        ensure!(!parts.is_empty(), "{} has no model parts", self.file);
        Ok(parts)
    }
}

fn colored_mesh(
    parts: &[tobj::Model],
    height: f64,
    color: impl Fn(&str) -> Option<[f32; 3]>,
) -> Result<PlantMesh> {
    let mut mesh = PlantMesh::default();
    for part in parts {
        let rgb =
            color(&part.name).with_context(|| format!("unknown plant part {:?}", part.name))?;
        mesh.append(&part.mesh, |_, p| (p.map(|v| height * v), rgb))?;
    }
    Ok(mesh)
}

fn grass_mesh(parts: &[tobj::Model], grass: &Grass) -> Result<PlantMesh> {
    let [blade] = parts else {
        bail!("grass_blade.obj must contain one blade")
    };
    let blade = &blade.mesh;
    ensure!(
        blade.texcoords.len() / 2 == blade.positions.len() / 3,
        "grass blade needs a UV at each vertex"
    );
    let mut colors = Vec::new();
    for &[_, v] in blade.texcoords.as_chunks::<2>().0 {
        ensure!(
            (0.0..=1.0).contains(&v),
            "grass blade UV V must be in [0, 1]"
        );
        let palette = &grass.colors;
        let (from, to, mix) = if v <= 0.5 {
            (palette.root, palette.middle, 2.0 * v)
        } else {
            (palette.middle, palette.tip, 2.0 * v - 1.0)
        };
        colors.push(std::array::from_fn(|i| {
            (1.0 - mix as f32) * from[i] + mix as f32 * to[i]
        }));
    }
    let mut mesh = PlantMesh::default();
    let [low, high] = grass.blade_height;
    for i in 0..u32::from(grass.blades) {
        let (sin, cos) = (-TAU * f64::from(i) / f64::from(grass.blades)).sin_cos();
        let height = low + (high - low) * f64::from(i * 5 % 7) / 6.0;
        mesh.append(blade, |j, [x, y, z]| {
            let (x, y) = (x * grass.spread_radius, y * grass.blade_width);
            (
                [cos * x - sin * y, sin * x + cos * y, z * height],
                colors[j],
            )
        })?;
    }
    Ok(mesh)
}

impl PlantCollider {
    fn fit(&self, parts: &[tobj::Model], scale: f64) -> Result<Option<Capsule>> {
        if !self.enabled {
            return Ok(None);
        }
        let name = self.mesh_part.as_deref().unwrap_or("bark");
        let points = parts
            .iter()
            .filter(|part| part.name == name)
            .flat_map(|part| part.mesh.positions.as_chunks::<3>().0);
        let mesh_height = points.clone().map(|p| p[2]).fold(0.0, f64::max);
        let height = self.height.unwrap_or(mesh_height * scale);
        let radius = self.radius.unwrap_or_else(|| {
            let base = points
                .filter(|p| p[2] <= self.base_fraction * mesh_height)
                .map(|p| p[0].hypot(p[1]))
                .fold(0.0, f64::max);
            (base * scale).min(0.5 * height)
        });
        // A mesh with no measurable base was historically passable.
        if radius == 0.0
            && self.height.is_none()
            && self.radius.is_none()
            && self.mesh_part.is_none()
        {
            return Ok(None);
        }
        ensure!(
            height.is_finite() && height > 0.0 && radius.is_finite() && radius > 0.0,
            "provide positive height and radius or a measurable mesh_part ({name:?})"
        );
        ensure!(
            radius <= 0.5 * height,
            "radius must be at most half the collider height"
        );
        Ok(Some(Capsule { height, radius }))
    }
}

pub(super) fn load(library: &Library, vegetation: &Vegetation) -> Result<Vec<PlantModel>> {
    let dir = vegetation.model_dir.as_deref();
    let tree = &vegetation.deciduous;
    let pine = &vegetation.pine;
    let grass = &vegetation.grass;
    let deciduous_parts = DECIDUOUS.read(dir)?;
    let pine_parts = PINE.read(dir)?;
    let mut plants = vec![
        PlantModel {
            species: Species::Deciduous,
            trunk: tree
                .collider
                .fit(&deciduous_parts, tree.height)
                .context("vegetation.deciduous.collider")?,
            ecology: tree.ecology,
            material: tree.material,
            shape: colored_mesh(&deciduous_parts, tree.height, |name| match name {
                "bark" => Some(tree.bark),
                "foliage" => Some(tree.foliage),
                _ => None,
            })?
            .upload(library)?,
        },
        PlantModel {
            species: Species::Pine,
            trunk: pine
                .collider
                .fit(&pine_parts, pine.height)
                .context("vegetation.pine.collider")?,
            ecology: pine.ecology,
            material: pine.material,
            shape: colored_mesh(&pine_parts, pine.height, |name| match name {
                "bark" => Some(pine.bark),
                "foliage.lower" => Some(pine.foliage.lower),
                "foliage.middle" => Some(pine.foliage.middle),
                "foliage.upper" => Some(pine.foliage.upper),
                _ => None,
            })?
            .upload(library)?,
        },
        PlantModel {
            species: Species::Grass,
            trunk: grass
                .collider
                .fit(&[], 1.0)
                .context("vegetation.grass.collider")?,
            ecology: grass.ecology,
            material: grass.material,
            shape: grass_mesh(&GRASS_BLADE.read(dir)?, grass)?.upload(library)?,
        },
    ];

    for (species, settings, asset) in [
        (Species::DeadTree, &vegetation.dead_tree, DEAD_TREE),
        (Species::Cactus, &vegetation.cactus, CACTUS),
        (Species::SilverFan, &vegetation.silver_fan, SILVER_FAN),
    ] {
        if let Some(plant) = settings {
            let parts = asset.read(dir)?;
            for name in plant.colors.keys() {
                ensure!(
                    parts.iter().any(|part| &part.name == name),
                    "{} has no part named {name:?}",
                    asset.file
                );
            }
            let mesh = colored_mesh(&parts, plant.height, |name| plant.colors.get(name).copied())
                .context(asset.file)?;
            plants.push(PlantModel {
                species,
                trunk: plant
                    .collider
                    .fit(&parts, plant.height)
                    .with_context(|| format!("vegetation.{}.collider", species.name()))?,
                ecology: plant.ecology,
                shape: mesh.upload(library)?,
                material: plant.material,
            });
        }
    }
    Ok(plants)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::vegetation::BladeColors;
    use ccgeom::Space3;

    #[test]
    fn plant_capsules_fit_selected_parts_or_explicit_mature_dimensions() -> Result<()> {
        let parts = DECIDUOUS.read(None)?;
        let mut collider = PlantCollider::default();
        let bark = collider.fit(&parts, 0.1)?.unwrap();
        collider.mesh_part = Some("foliage".to_string());
        collider.base_fraction = 1.0;
        let foliage = collider.fit(&parts, 0.1)?.unwrap();
        assert!(foliage.height > bark.height && foliage.radius > bark.radius);
        collider.radius = Some(0.002);
        collider.height = Some(0.01);
        let small = collider.fit(&[], 0.1)?.unwrap().scaled(0.5);
        assert_eq!((small.height, small.radius), (0.005, 0.001));
        collider.enabled = false;
        assert!(collider.fit(&parts, 0.1)?.is_none());
        Ok(())
    }

    #[test]
    fn tree_assets_preserve_the_original_triangle_meshes_and_z_up_ground_contact() -> Result<()> {
        for (asset, triangles, groups) in [
            (DECIDUOUS, 72, &["bark", "foliage"][..]),
            (
                PINE,
                54,
                &["bark", "foliage.lower", "foliage.middle", "foliage.upper"][..],
            ),
        ] {
            let parts = asset.read(None)?;
            assert_eq!(parts.len(), groups.len());
            let mesh = colored_mesh(&parts, 0.1, |name| {
                groups.contains(&name).then_some([1.; 3])
            })?;
            assert_eq!(mesh.indices.len(), 3 * triangles);
            let space = Space3::<f64, -1>::unit();
            let vertices: Vec<_> = mesh
                .vertices
                .iter()
                .map(|(chart, _)| {
                    let p = space.point_from_half_space((*chart).into()).unwrap();
                    CHART_TO_PLANT * Vec3::new(p[1] as f32, p[2] as f32, p[3] as f32) / p[0] as f32
                })
                .collect();
            let mut bottom_faces = 0;
            for face in mesh.indices.as_chunks::<3>().0 {
                let [a, b, c] = face.map(|i| vertices[i as usize]);
                assert!(a.z >= 0.0 && b.z >= 0.0 && c.z >= 0.0);
                if a.z == 0.0 && b.z == 0.0 && c.z == 0.0 {
                    assert!((b - a).cross(c - a).z < 0.0);
                    bottom_faces += 1;
                }
            }
            assert_eq!(bottom_faces, 3);
        }
        Ok(())
    }

    #[test]
    fn grass_asset_preserves_blade_count_dimensions_and_vertex_palette() -> Result<()> {
        let grass = Grass {
            collider: Default::default(),
            blades: 8,
            blade_height: [0.01, 0.02],
            blade_width: 0.002,
            spread_radius: 0.012,
            colors: BladeColors {
                root: [1., 0., 0.],
                middle: [0., 1., 0.],
                tip: [0., 0., 1.],
            },
            material: Default::default(),
            ecology: Ecology {
                night_density: 0.,
                night_size: [0.; 2],
            },
        };
        let mesh = grass_mesh(&GRASS_BLADE.read(None)?, &grass)?;
        assert_eq!(mesh.indices.len(), 9 * usize::from(grass.blades));
        let (blades, remainder) = mesh.vertices.as_chunks::<5>();
        assert!(remainder.is_empty());
        assert_eq!(blades.len(), usize::from(grass.blades));
        for (i, blade) in blades.iter().enumerate() {
            let (tip, _) = blade.iter().find(|v| v.1 == grass.colors.tip).unwrap();
            let height = 0.01 + 0.01 * (i * 5 % 7) as f64 / 6.0;
            assert!((height - tip[1]).abs() < 1e-10);
            assert!((tip[0].hypot(1.0 - tip[2]) - grass.spread_radius).abs() < 1e-10);
            let roots: Vec<_> = blade.iter().filter(|v| v.1 == grass.colors.root).collect();
            assert_eq!(roots.len(), 2);
            let width = (roots[0].0[0] - roots[1].0[0]).hypot(roots[0].0[2] - roots[1].0[2]);
            assert!((width - grass.blade_width).abs() < 1e-10);
            assert_eq!(
                blade.iter().filter(|v| v.1 == grass.colors.middle).count(),
                2
            );
        }
        Ok(())
    }

    #[test]
    fn native_models_have_named_parts_and_stand_on_the_ground() -> Result<()> {
        for (asset, names) in [
            (DEAD_TREE, &["bark", "wood"][..]),
            (CACTUS, &["skin", "ribs", "flower"][..]),
            (SILVER_FAN, &["stem", "blade", "fold"][..]),
        ] {
            let parts = asset.read(None)?;
            assert!(
                names
                    .iter()
                    .all(|name| parts.iter().any(|part| part.name == *name))
            );
            let geometry =
                colored_mesh(&parts, 0.1, |name| names.contains(&name).then_some([1.; 3]))?;
            let heights = geometry.vertices.iter().map(|(p, _)| p[1]);
            assert_eq!(heights.clone().fold(f64::INFINITY, f64::min), 0.0);
            assert!((0.095..=0.101).contains(&heights.fold(0.0, f64::max)));
            for triangle in geometry.indices.as_chunks::<3>().0 {
                let [a, b, c] = triangle.map(|index| {
                    wgame::glam::DVec3::from_array(geometry.vertices[index as usize].0)
                });
                assert!(
                    (b - a).cross(c - a).length_squared() > 0.0,
                    "degenerate triangle in {}",
                    asset.file
                );
            }
        }
        Ok(())
    }
}
