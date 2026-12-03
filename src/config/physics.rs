//! Runtime tuning for unit-mass walker dynamics. Distances use curvature radii.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "SpringInput")]
pub(crate) struct Spring {
    /// Restoring acceleration per unit of penetration, in inverse seconds squared.
    pub stiffness: f64,
    pub damping_ratio: f64,
}

impl Default for Spring {
    fn default() -> Self {
        Self {
            stiffness: 6400.0,
            damping_ratio: 1.0,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpringInput {
    stiffness: Option<f64>,
    frequency: Option<f64>,
    damping_ratio: Option<f64>,
}

impl TryFrom<SpringInput> for Spring {
    type Error = anyhow::Error;
    fn try_from(input: SpringInput) -> Result<Self> {
        let defaults = Self::default();
        let stiffness = match (input.stiffness, input.frequency) {
            (Some(_), Some(_)) => {
                anyhow::bail!("specify only one of stiffness and legacy frequency")
            }
            (Some(k), None) => k,
            (None, Some(f)) => {
                ensure!(
                    f.is_finite() && f > 0.0,
                    "legacy frequency must be finite and positive"
                );
                f * f
            }
            (None, None) => defaults.stiffness,
        };
        Ok(Self {
            stiffness,
            damping_ratio: input.damping_ratio.unwrap_or(defaults.damping_ratio),
        })
    }
}

impl Spring {
    fn validate(self) -> Result<()> {
        ensure!(
            self.stiffness.is_finite() && self.stiffness > 0.0,
            "stiffness must be finite and positive"
        );
        ensure!(
            self.damping_ratio.is_finite() && self.damping_ratio >= 0.0,
            "damping_ratio must be finite and nonnegative"
        );
        Ok(())
    }
    pub fn damping(self) -> f64 {
        2.0 * self.damping_ratio * self.stiffness.sqrt()
    }

    pub fn reaction(self, gap: f64, outward_speed: f64, preload: f64) -> f64 {
        (preload - self.stiffness * gap - self.damping() * outward_speed).max(0.0)
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SolverSettings {
    pub contact_margin_fraction: f64,
    pub rest_height_fraction: f64,
    pub rest_speed_fraction: f64,
}

impl Default for SolverSettings {
    fn default() -> Self {
        Self {
            contact_margin_fraction: 1e-5,
            rest_height_fraction: 1e-6,
            rest_speed_fraction: 1e-6,
        }
    }
}

impl SolverSettings {
    fn validate(self) -> Result<()> {
        for (name, value) in [
            ("contact_margin_fraction", self.contact_margin_fraction),
            ("rest_height_fraction", self.rest_height_fraction),
            ("rest_speed_fraction", self.rest_speed_fraction),
        ] {
            ensure!(
                value.is_finite() && value >= 0.0,
                "{name} must be finite and nonnegative"
            );
        }
        Ok(())
    }
}

// Older worlds specified adaptive substep controls in this table.
fn solver_settings<'de, D: serde::Deserializer<'de>>(input: D) -> Result<SolverSettings, D::Error> {
    let mut table = toml::Table::deserialize(input)?;
    for legacy in ["step_fraction", "gravity_step_fraction", "max_substeps"] {
        table.remove(legacy);
    }
    table.try_into().map_err(serde::de::Error::custom)
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Physics {
    pub walk_response: f64,
    /// Maximum tangential force per unit of compressive Earth contact force.
    pub ground_friction: f64,
    pub min_support_normal_z: f64,
    pub speed_stiffening: f64,
    pub ground: Spring,
    pub obstacles: Spring,
    #[serde(deserialize_with = "solver_settings")]
    pub solver: SolverSettings,
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            walk_response: 12.0,
            ground_friction: 1.0,
            min_support_normal_z: 0.6,
            speed_stiffening: 1.0,
            ground: Spring::default(),
            obstacles: Spring::default(),
            solver: SolverSettings::default(),
        }
    }
}

impl Physics {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.walk_response.is_finite() && self.walk_response >= 0.0,
            "walk_response must be finite and nonnegative"
        );
        ensure!(
            self.ground_friction.is_finite() && self.ground_friction >= 0.0,
            "ground_friction must be finite and nonnegative"
        );
        ensure!(
            (0.0..=1.0).contains(&self.min_support_normal_z),
            "min_support_normal_z must be in [0, 1]"
        );
        ensure!(
            self.speed_stiffening.is_finite() && self.speed_stiffening >= 0.0,
            "speed_stiffening must be finite and nonnegative"
        );
        self.ground.validate().context("ground")?;
        self.obstacles.validate().context("obstacles")?;
        self.solver.validate().context("solver")
    }
}
