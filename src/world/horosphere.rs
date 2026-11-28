//! Hexagonal geodesic facets with vertices on the horosphere h=1.
use crate::{
    config::{self, Edges, Faces},
    pose::Pose,
    world::Material,
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Horosphere {
    pub pose: Pose,
    /// Center-to-center spacing in the h=1 chart.
    pub spacing: f32,
    pub faces: Option<Faces>,
    pub edges: Option<Edges>,
}

fn validate_sides(exterior: Option<Material>, interior: Option<Material>) -> Result<()> {
    if let Some(material) = exterior {
        material.validate().context("exterior")?;
    }
    if let Some(material) = interior {
        material.validate().context("interior")?;
    }
    Ok(())
}

impl config::Horosphere {
    pub(crate) fn object(&self) -> Result<Horosphere> {
        // At h=1, a geodesic segment of length L has chart chord 2 sinh(L/2).
        // For a regular chart hexagon that chord is also its circumradius.
        let chord = 2.0 * (0.5 * self.edge_length).sinh();
        let spacing = (3.0_f64.sqrt() * chord) as f32;
        ensure!(
            spacing > 0.0 && (spacing * spacing).is_normal(),
            "edge_length must be positive and representable in the shader"
        );
        if let Some(faces) = self.faces {
            validate_sides(faces.exterior, faces.interior).context("faces")?;
            ensure!(
                faces.opening_period == 0 || (2..=16_777_216).contains(&faces.opening_period),
                "faces.opening_period must be zero or a representable lattice period of at least two"
            );
        }
        if let Some(edges) = self.edges {
            validate_sides(edges.exterior, edges.interior).context("edges")?;
            let half_width = (0.5 * edges.width).sinh() as f32;
            ensure!(
                half_width.is_finite() && half_width > 0.0,
                "edges.width must be positive and representable in the shader"
            );
        }
        let [x, y] = self.ground_offset;
        ensure!(
            self.rotation.into_iter().all(f64::is_finite),
            "rotation must be finite"
        );
        let pose = Pose::identity().move_local(
            [x, y, self.distance],
            self.rotation.map(f64::to_radians),
            1.0,
        )?;
        Ok(Horosphere {
            pose,
            spacing,
            faces: self.faces,
            edges: self.edges,
        })
    }
}

#[cfg(test)]
mod tests;
