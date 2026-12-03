//! Ground tiles in the regular right-angled pentagonal tiling of Earth.
use std::{collections::BTreeSet, f64::consts::PI};

use anyhow::{Result, ensure};

use crate::{config::GroundGrid, pose::Pose};

mod sampling;
mod tile;

pub(super) use sampling::{PLANT_SECTORS, RootSampler};
pub(crate) use tile::TileId;
pub(super) use tile::circumradius;

type Vector = [f64; 4];

fn dot(a: Vector, b: Vector) -> f64 {
    -a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

struct Pentagon {
    normals: [Vector; 5],
    vertices: [Vector; 5],
}

impl Pentagon {
    fn origin() -> Self {
        let r = tile::inradius();
        let c = tile::circumradius();
        Self {
            normals: std::array::from_fn(|i| {
                let [x, y] = tile::side_direction(i as u8);
                [r.sinh(), r.cosh() * x, r.cosh() * y, 0.0]
            }),
            vertices: std::array::from_fn(|i| {
                let angle = -((2 * i + 1) as f64) * PI / 5.0;
                [
                    c.cosh(),
                    c.sinh() * angle.cos(),
                    c.sinh() * angle.sin(),
                    0.0,
                ]
            }),
        }
    }

    fn placed(&self, frame: Pose) -> Self {
        Self {
            normals: self.normals.map(|v| frame.apply_vector(v)),
            vertices: self.vertices.map(|v| frame.apply_vector(v)),
        }
    }

    // The two neighboring sides meet this one at right angles. Orthogonally
    // projecting onto its supporting line therefore preserves the signs of
    // both neighboring half-space tests. The foot lies between the endpoints
    // exactly when both tests accept it.
    fn projects_onto_side(&self, side: usize, v: Vector, sign: f64, tol: f64) -> bool {
        [self.normals[(side + 4) % 5], self.normals[(side + 1) % 5]]
            .into_iter()
            .all(|n| sign * dot(n, v) <= tol)
    }

    fn within(&self, other: &Self, cosh_limit: f64, sinh_limit: f64) -> bool {
        let tol = 128.0 * f64::EPSILON * cosh_limit;
        // A shortest segment joins two vertices, a vertex to a side, or the
        // interiors of two sides along their common perpendicular.
        for i in 0..5 {
            for j in 0..5 {
                let (a, b) = (self.vertices[i], other.vertices[j]);
                let (n, m) = (self.normals[i], other.normals[j]);
                if -dot(a, b) <= cosh_limit + tol
                    || (dot(a, m).abs() <= sinh_limit + tol
                        && other.projects_onto_side(j, a, 1.0, tol))
                    || (dot(b, n).abs() <= sinh_limit + tol
                        && self.projects_onto_side(i, b, 1.0, tol))
                {
                    return true;
                }
                // The outward normals at closest interior points face one
                // another with <n,m> = -cosh(d). The future feet are positive
                // multiples of -m + <n,m>n and -n + <n,m>m, respectively.
                let cosh_gap = -dot(n, m);
                if cosh_gap > 1.0 + tol
                    && cosh_gap <= cosh_limit + tol
                    && self.projects_onto_side(i, m, -1.0, tol)
                    && other.projects_onto_side(j, n, -1.0, tol)
                {
                    return true;
                }
            }
        }
        false
    }
}

struct CandidateTile {
    offset: TileId,
    normals: [Vector; 5],
}

impl CandidateTile {
    fn within_radius(&self, foot: Vector, sinh_radius_squared: f64) -> bool {
        // A positive side projection is sinh(distance to its supporting line).
        // At a right-angle corner, the two outward normals are orthonormal,
        // so their squared projections add to sinh²(distance to the vertex).
        // The closest point is in the tile, on a side, or at such a corner.
        let gaps = self.normals.map(|n| dot(n, foot).max(0.0).powi(2));
        (0..5).all(|i| gaps[i] + gaps[(i + 1) % 5] <= sinh_radius_squared)
    }
}

/// All possible tiles for one home tile, filtered by the current ground foot.
pub(crate) struct Patch {
    candidates: Vec<CandidateTile>,
    sinh_radius_squared: f64,
}

impl Patch {
    /// Count all candidate plant and star sites together. Empty tiles cost one site.
    pub(crate) fn new(grid: &GroundGrid, sites_per_tile: u64) -> Result<Self> {
        let radius = grid.view_radius;
        ensure!(
            radius.is_finite() && radius > 0.0,
            "view_radius must be finite and positive"
        );
        let tile_budget = u64::from(grid.max_patch_sites) / sites_per_tile.max(1);
        // A pentagon has area π/2 and the patch must at least cover a disk of
        // area 4π sinh²(radius/2). Reject oversized requests before traversal.
        let min_tiles = 8.0 * (0.5 * radius).sinh().powi(2);
        let check_budget = |count: f64| -> Result<()> {
            ensure!(
                count <= tile_budget as f64,
                "ground patch exceeds max_patch_sites ({})",
                grid.max_patch_sites
            );
            Ok(())
        };
        check_budget(min_tiles.max(1.0))?;

        let home = Pentagon::origin();
        let cosh_limit = radius.cosh();
        let sinh_limit = radius.sinh();
        let max_center = (radius + 2.0 * tile::circumradius()).cosh();
        let mut candidates = vec![CandidateTile {
            offset: TileId::default(),
            normals: home.normals,
        }];
        let mut seen = BTreeSet::from([TileId::default()]);
        let mut i = 0;
        // The inflated pentagon is convex. Every intersecting tile is
        // reachable inside it by crossing sides, also at four-tile corners.
        while i < candidates.len() {
            for side in 0..5 {
                let next = candidates[i].offset.neighbor(side);
                if !seen.insert(next.clone()) {
                    continue;
                }
                let frame = next.frame()?;
                let center = frame.apply_vector([1.0, 0.0, 0.0, 0.0]);
                if center[0] > max_center * (1.0 + 128.0 * f64::EPSILON) {
                    continue;
                }
                let tile = home.placed(frame);
                if center[0] <= cosh_limit || home.within(&tile, cosh_limit, sinh_limit) {
                    check_budget((candidates.len() + 1) as f64)?;
                    candidates.push(CandidateTile {
                        offset: next,
                        normals: tile.normals,
                    });
                }
            }
            i += 1;
        }
        Ok(Self {
            candidates,
            sinh_radius_squared: (sinh_limit + 128.0 * f64::EPSILON * cosh_limit).powi(2),
        })
    }

    /// The home pentagon is always the first candidate and contains the foot.
    pub(super) fn tiles_near(
        &self,
        foot: Vector,
    ) -> impl Iterator<Item = (usize, &TileId)> + Clone {
        self.candidates
            .iter()
            .enumerate()
            .filter(move |(index, tile)| {
                *index == 0 || tile.within_radius(foot, self.sinh_radius_squared)
            })
            .map(|(index, tile)| (index, &tile.offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccgeom::Space3;

    fn grid(radius: f64, budget: u32) -> GroundGrid {
        GroundGrid {
            view_radius: radius,
            max_patch_sites: budget,
        }
    }

    #[test]
    fn first_ring_includes_all_edge_and_corner_neighbors() -> Result<()> {
        let origin = TileId::default();
        let patch = Patch::new(&grid(1.0, 11), 0)?;
        let actual: BTreeSet<_> = patch
            .candidates
            .iter()
            .map(|tile| tile.offset.clone())
            .collect();
        let mut expected = BTreeSet::from([origin.clone()]);
        for side in 0..5 {
            let edge = origin.neighbor(side);
            expected.insert(edge.neighbor((side + 1) % 5));
            expected.insert(edge);
        }
        assert_eq!(actual.len(), 11);
        assert_eq!(actual, expected);
        assert!(Patch::new(&grid(1.1, 11), 0).is_err());
        Ok(())
    }

    #[test]
    fn neighborhood_covers_travel_from_sides_and_corners_of_moved_tile() -> Result<()> {
        let home = TileId::default().neighbor(0).neighbor(2).neighbor(4);
        let patch = Patch::new(&grid(1.5, 10_000), 3)?;
        let tiles: BTreeSet<_> = patch
            .candidates
            .iter()
            .map(|tile| home.compose(&tile.offset))
            .collect();
        let mut reached = BTreeSet::from([home.clone()]);
        assert_eq!(tiles.len(), patch.candidates.len());
        let geometry = Space3::<f64, -1>::unit();
        for radius in [0.0, tile::inradius(), tile::circumradius()] {
            for j in 0..5 {
                let azimuth = (2 * j) as f64 * PI / 5.0
                    + if radius == tile::circumradius() {
                        PI / 5.0
                    } else {
                        0.0
                    };
                let step = geometry
                    .translation([azimuth.cos(), -azimuth.sin(), 0.0].into(), radius)
                    .unwrap();
                let start = home.frame()?.chain(&Pose::from_isometry(step)?)?;
                for k in 0..50 {
                    let angle = (k as f64) * 2.0 * PI / 50.0;
                    let walk = geometry
                        .translation([angle.cos(), -angle.sin(), 0.0].into(), 1.5)
                        .unwrap();
                    let end = TileId::at(start.chain(&Pose::from_isometry(walk)?)?)?;
                    assert!(tiles.contains(&end));
                    reached.insert(end);
                }
            }
        }
        assert_eq!(reached, tiles);
        Ok(())
    }

    #[test]
    fn disk_reaches_tile_sides_and_corners_before_crossing_the_home_boundary() -> Result<()> {
        let radius = 0.25;
        let patch = Patch::new(&grid(radius, 100), 0)?;
        let space = Space3::<f64, -1>::unit();
        let active = |eye| -> Result<_> {
            let (home, foot) = TileId::locate(eye)?;
            let ids: BTreeSet<_> = patch
                .tiles_near(foot)
                .map(|(_, offset)| home.compose(offset))
                .collect();
            Ok((home, ids))
        };
        for home in [
            TileId::default(),
            TileId::default().neighbor(2).neighbor(4).neighbor(1),
        ] {
            let frame = home.frame()?;
            let neighbor = home.neighbor(0);
            for (angle, distance, target) in [
                (0.0_f64, tile::inradius(), neighbor.clone()),
                (-PI / 5.0, tile::circumradius(), neighbor.neighbor(1)),
            ] {
                for (delta, included) in [(-1e-6, false), (0.0, true), (1e-6, true)] {
                    let step = space
                        .translation(
                            [angle.cos(), angle.sin(), 0.0].into(),
                            distance - radius + delta,
                        )
                        .unwrap();
                    let position = frame.chain(&Pose::from_isometry(step)?)?;
                    let (owner, ids) = active(position)?;
                    assert_eq!(owner, home);
                    assert_eq!(ids.contains(&target), included);
                    assert_eq!(
                        active(position.move_local([0.0, 0.0, 0.5], [0.2, 0.4, -0.7], 1.0)?)?.1,
                        ids
                    );
                }
            }
            for (delta, owner) in [(-1e-6, &home), (1e-6, &neighbor)] {
                let position = frame.chain(&Pose::at_ground([tile::inradius() + delta, 0.0])?)?;
                let (actual_owner, ids) = active(position)?;
                assert_eq!(&actual_owner, owner);
                assert_eq!(ids, BTreeSet::from([home.clone(), neighbor.clone()]));
            }
        }
        Ok(())
    }

    #[test]
    fn patch_budget_counts_all_sites_and_empty_tiles() -> Result<()> {
        assert!(Patch::new(&grid(1.0, 10), 0).is_err());
        assert!(Patch::new(&grid(1.0, 32), 3).is_err());
        assert!(Patch::new(&grid(1e5, u32::MAX), 0).is_err());
        assert!(Patch::new(&grid(1.0, u32::MAX), u64::MAX).is_err());
        assert!(Patch::new(&grid(f64::NAN, 1000), 0).is_err());
        Patch::new(&grid(1.0, 33), 3)?;
        Ok(())
    }
}
