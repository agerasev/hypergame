use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ccgeom::Space3;
use wgame::{
    Library,
    glam::{Vec3, Vec4},
    shapes::{Mesh, Polygon, shader::Vertex},
};

use crate::{config::Config, pose::Pose};

mod ecology;
mod global;
mod ground_cells;
pub(crate) mod horosphere;
mod material;
mod plants;
pub(crate) mod scene;
mod stars;
mod tiles;

pub(crate) use global::{Global, MAX_SUNS, SunDetail, SunLight};
pub(crate) use ground_cells::Patch;
use ground_cells::RootSampler;
pub(crate) use ground_cells::TileId;
pub(crate) use material::Material;
#[cfg(test)]
pub(crate) use tiles::TileContents;
pub(crate) use tiles::{GroundTile, Tiles};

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

pub(crate) struct World {
    pub global: Global,
    pub tiles: Tiles,
}

pub(crate) struct WorldView<'a> {
    pub global: &'a Global,
    pub tiles: &'a [Rc<GroundTile>],
}

impl World {
    pub(crate) fn new(
        library: &Library,
        config: &Config,
        patch: Patch,
        placed: impl IntoIterator<Item = Object<Polygon>>,
    ) -> Result<Self> {
        let global = Global::new(config)?;
        let mut tiles = Tiles::new(library, config, patch)?;
        for object in placed {
            tiles.place_on_ground(object)?;
        }
        Ok(Self { global, tiles })
    }

    pub(crate) fn within_reach(&mut self, ground: Pose, reach: f64) -> Result<WorldView<'_>> {
        Ok(WorldView {
            global: &self.global,
            tiles: self.tiles.within_reach(ground, reach, &self.global.suns)?,
        })
    }

    /// Globals apply their own view-distance rules. Only tiles stream with the observer.
    pub(crate) fn near(&mut self, ground: Pose) -> Result<WorldView<'_>> {
        Ok(WorldView {
            global: &self.global,
            tiles: self.tiles.near(ground, &self.global.suns)?,
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;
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
