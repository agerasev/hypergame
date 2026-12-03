//! Hexagonal geodesic facets with vertices on the horosphere h=1.
use crate::{
    config::{self, Edges, Faces},
    pose::Pose,
    world::Material,
};
use anyhow::{Context, Result, ensure};
use wgame::glam::{DMat3, DVec3};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Horosphere {
    pub pose: Pose,
    /// Center-to-center spacing in the h=1 chart.
    pub spacing: f32,
    pub interior_distance: Option<f64>,
    pub fog: config::HorosphereFog,
    pub faces: Option<Faces>,
    pub edges: Option<Edges>,
}

/// The immutable shell and its area-weighted source radiance, prepared together.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreparedHorosphere {
    shape: Horosphere,
    interior_emission: [f32; 3],
}

/// One shell in this camera's frame. Surfaces and fog share the same chart height and cutoff.
pub(crate) struct HorosphereView<'a> {
    pub shape: &'a Horosphere,
    pub interior_emission: [f32; 3],
    pub shell_to_eye: Pose,
    pub chart_eye: DVec3,
    pub axis: DVec3,
    pub interior_in_range: bool,
}

impl HorosphereView<'_> {
    pub(crate) fn chart_basis(&self) -> DMat3 {
        let [_, x, y, z] =
            self.shell_to_eye
                .apply_vector([self.chart_eye.x, 1., 0., self.chart_eye.x]);
        let forward = self.axis.cross(DVec3::new(x, y, z)).normalize();
        DMat3::from_cols(forward.cross(self.axis), forward, self.axis)
    }
}

impl PreparedHorosphere {
    pub(crate) fn in_frame(&self, frame: Pose) -> Result<Self> {
        let mut shell = *self;
        shell.shape.pose = frame.chain(&shell.shape.pose)?;
        Ok(shell)
    }

    pub(crate) fn pose(&self) -> Pose {
        self.shape.pose
    }

    pub(crate) fn in_view(&self, view: Pose) -> Result<Option<HorosphereView<'_>>> {
        let shape = &self.shape;
        if shape.materials().iter().all(Option::is_none)
            && (shape.fog.density == 0.0 || shape.interior_distance.is_none())
        {
            return Ok(None);
        }
        Ok(Some(self.chart_in_frame(view)?))
    }

    pub(crate) fn chart_in_frame(&self, view: Pose) -> Result<HorosphereView<'_>> {
        let shape = &self.shape;
        let shell_to_eye = view.chain(&shape.pose)?;
        let [w, x, y, z] = shell_to_eye.inverse()?.apply_vector([1.0, 0.0, 0.0, 0.0]);
        // h = 1/(W-Z). Use (W+Z)/(1+X²+Y²) on the +Z side to avoid cancellation.
        let h = if z > 0.0 {
            (w + z) / (1.0 + x * x + y * y)
        } else {
            1.0 / (w - z)
        };
        // The future null vector points toward the shell's ideal point in the eye frame.
        let [_, ax, ay, az] = shell_to_eye.apply_vector([1.0, 0.0, 0.0, 1.0]);
        Ok(HorosphereView {
            shape,
            interior_emission: self.interior_emission,
            shell_to_eye,
            chart_eye: DVec3::new(x * h, y * h, h),
            axis: DVec3::new(ax, ay, az).normalize(),
            interior_in_range: shape.interior_distance.is_some_and(|d| h >= (-d).exp()),
        })
    }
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
        if let Some(distance) = self.interior_distance {
            ensure!(
                distance.is_finite() && distance >= 0.0,
                "interior_distance must be finite and nonnegative"
            );
        }
        let fog = self.fog.unwrap_or_default();
        for (field, value) in [
            ("density", fog.density),
            ("start_distance", fog.start_distance),
            ("transition_width", fog.transition_width),
        ] {
            ensure!(
                value.is_finite() && value >= 0.0,
                "fog.{field} must be finite and nonnegative"
            );
        }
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
            ensure!(
                edges
                    .collision_width
                    .is_none_or(|w| w.is_finite() && w > 0.0),
                "edges.collision_width must be finite and positive"
            );
            let half_width = (0.5 * edges.width).sinh() as f32;
            ensure!(
                half_width.is_finite() && half_width > 0.0,
                "edges.width must be positive and representable in the shader"
            );
        }
        ensure!(
            self.rotation.into_iter().all(f64::is_finite),
            "rotation must be finite"
        );
        let pose = Pose::at_ground(self.ground_offset)?.move_local(
            [0.0, 0.0, self.distance],
            self.rotation.map(f64::to_radians),
            1.0,
        )?;
        Ok(Horosphere {
            pose,
            spacing,
            interior_distance: self.interior_distance,
            fog,
            faces: self.faces,
            edges: self.edges,
        })
    }
}

impl Horosphere {
    pub(crate) fn prepare(self) -> PreparedHorosphere {
        PreparedHorosphere {
            shape: self,
            interior_emission: self.interior_emission(),
        }
    }
    pub(crate) fn materials(&self) -> [Option<Material>; 4] {
        [
            self.faces.and_then(|f| f.exterior),
            self.faces.and_then(|f| f.interior),
            self.edges.and_then(|e| e.exterior),
            self.edges.and_then(|e| e.interior),
        ]
    }

    pub(crate) fn facet_radius(self) -> f64 {
        (f64::from(self.spacing) / 3.0_f64.sqrt()).hypot(1.0)
    }

    // Project the vertical side plane's normal into the geodesic facet.
    pub(crate) fn edge_band(self) -> f64 {
        let r = f64::from(self.spacing) / 3.0_f64.sqrt();
        self.edges.map_or(0.0, |e| {
            (0.5 * e.width).sinh() * (0.5 * r).hypot(1.0) / self.facet_radius()
        })
    }

    fn interior_emission(self) -> [f32; 3] {
        let edge = self.edges.and_then(|e| e.interior);
        let rim = edge.map_or(0.0, |_| self.border_area_fraction());
        let period = self.faces.map_or(0, |f| f.opening_period);
        let face_weight = (1.0 - rim)
            * if period == 0 {
                1.0
            } else {
                1.0 - f64::from(period).recip().powi(2)
            };
        let face = self.faces.and_then(|f| f.interior).unwrap_or_default();
        let edge = edge.unwrap_or_default();
        std::array::from_fn(|i| {
            (f64::from(face.emission[i]) * face_weight + f64::from(edge.emission[i]) * rim) as f32
        })
    }

    // Integrate one twelfth of the regular hexagon, from its center to half
    // a side. On the facet's unit hemisphere the intrinsic area element is
    // dx dy / h³. Integrate radially to the same margin = h * band boundary
    // as the surface shader, then integrate along the half-side numerically.
    fn border_area_fraction(self) -> f64 {
        // One twelfth of the hexagon is the triangle from its center to half a
        // side. Normalize chart coordinates by the facet hemisphere radius, so
        // h² = 1 - r² and intrinsic area is proportional to dx dy / h³.
        let apothem = 0.5 * f64::from(self.spacing) / self.facet_radius();
        let inset = self.edge_band() / apothem;
        if inset >= 1.0 {
            return 1.0;
        }
        let mut rim_area = 0.0;
        let mut total_area = 0.0;
        for i in 0..32 {
            // Along a ray to the side, solve margin = height * edge_band for
            // the radial fraction covered by the rim. Integrate r dr / h³
            // analytically along that ray and use quadrature along the side.
            let angle = (i as f64 + 0.5) * std::f64::consts::FRAC_PI_2 / 32.0;
            let (t, weight) = angle.sin_cos();
            let r2 = apothem * apothem * (1.0 + t * t / 3.0);
            let outer_h = (1.0 - r2).sqrt();
            let h = (1.0 - r2 * (1.0 - inset * inset)).sqrt();
            let rim = inset * (inset + h) / (1.0 + inset * h);
            let area = rim * (2.0 - rim);
            let inner_h = (1.0 - r2 + r2 * area).sqrt();
            rim_area += weight * area / (outer_h * inner_h * (outer_h + inner_h));
            total_area += weight / (outer_h * (1.0 + outer_h));
        }
        rim_area / total_area
    }
}

#[cfg(test)]
mod tests;
