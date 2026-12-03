use crate::world::scene::Capsule;
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, de::Error};

/// Distances are in curvature radii and times are in seconds.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observer {
    /// Signed Fermi coordinates on Earth, in world X then Y.
    pub spawn_ground: [f64; 2],
    pub yaw_degrees: f64,
    pub pitch_degrees: f64,
    pub pitch_limit_degrees: f64,
    pub height: f64,
    pub collider_height: Option<f64>,
    #[serde(default = "default_radius_fraction")]
    pub collider_radius_fraction: f64,
    pub walk_speed: f64,
    /// Upward velocity at takeoff, in curvature radii per second.
    pub jump_velocity: f64,
    pub gravity: f64,
    #[serde(default = "default_air_friction")]
    pub air_friction: f64,
}

fn default_radius_fraction() -> f64 {
    0.22
}

fn default_air_friction() -> f64 {
    1.5
}

pub(super) fn read_observer<'de, D: Deserializer<'de>>(input: D) -> Result<Observer, D::Error> {
    let mut table = toml::Table::deserialize(input)?;
    let Some(height) = table.remove("jump_height") else {
        return table.try_into().map_err(D::Error::custom);
    };
    if table.contains_key("jump_velocity") {
        return Err(D::Error::custom(
            "specify only one of jump_velocity and legacy jump_height",
        ));
    }
    let height: f64 = height.try_into().map_err(D::Error::custom)?;
    if !height.is_finite() || height < 0.0 {
        return Err(D::Error::custom(
            "observer.jump_height must be finite and nonnegative",
        ));
    }
    table.insert("jump_velocity".into(), 0.0.into());
    let mut observer: Observer = table.try_into().map_err(D::Error::custom)?;
    // Older files specified the apex and compensated for air drag at launch.
    let mut low = std::f64::consts::SQRT_2 * height.sqrt() * observer.gravity.sqrt();
    let mut high = low + 2.0 * observer.air_friction * height;
    for _ in 0..52 {
        let v = low.midpoint(high);
        if jump_rise(v, observer.gravity, observer.air_friction) < height {
            low = v;
        } else {
            high = v;
        }
    }
    observer.jump_velocity = low.midpoint(high);
    Ok(observer)
}

fn jump_rise(velocity: f64, gravity: f64, drag: f64) -> f64 {
    // Integrate dv/dt = -gravity - drag*v up to v = 0.
    let x = drag * velocity / gravity;
    if x < 1e-4 {
        velocity * (velocity / gravity) * (0.5 - x / 3.0 + x * x / 4.0)
    } else {
        (velocity - (gravity / drag) * x.ln_1p()) / drag
    }
}

impl Observer {
    pub fn capsule(&self) -> Capsule {
        let height = self.collider_height.unwrap_or(self.height);
        Capsule {
            height,
            radius: height * self.collider_radius_fraction,
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.spawn_ground.into_iter().all(f64::is_finite) && self.yaw_degrees.is_finite(),
            "observer.spawn_ground and yaw_degrees must be finite"
        );
        ensure!(
            (0.0..90.0).contains(&self.pitch_limit_degrees)
                && self.pitch_degrees.abs() <= self.pitch_limit_degrees,
            "observer.pitch_limit_degrees must be in [0, 90) and include the initial pitch"
        );
        ensure!(
            self.height.is_finite() && self.height > 0.0,
            "observer.height must be finite and positive"
        );
        ensure!(
            self.walk_speed.is_finite() && self.walk_speed >= 0.0,
            "observer.walk_speed must be finite and nonnegative"
        );
        ensure!(
            self.gravity.is_finite() && self.gravity > 0.0,
            "observer.gravity must be finite and positive"
        );
        ensure!(
            self.jump_velocity.is_finite() && self.jump_velocity >= 0.0,
            "observer.jump_velocity must be finite and nonnegative"
        );
        ensure!(
            self.air_friction.is_finite() && self.air_friction >= 0.0,
            "observer.air_friction must be finite and nonnegative"
        );
        let body = self.capsule();
        ensure!(
            body.height.is_finite() && body.height > 0.0,
            "observer.collider_height must be finite and positive"
        );
        ensure!(
            body.radius > 0.0 && self.collider_radius_fraction <= 0.5,
            "observer.collider_radius_fraction must be in (0, 0.5] and give a positive radius"
        );
        let [x, y] = self.spawn_ground;
        let rise = jump_rise(self.jump_velocity, self.gravity, self.air_friction);
        ensure!(
            (x.cosh() * y.cosh() * (self.height + rise).cosh()).is_finite(),
            "observer spawn and peak eye position exceed f64 hyperboloid coordinates"
        );
        ensure!(
            self.flight_time().is_finite()
                && (self.jump_velocity == 0.0 || self.flight_time() > 0.0),
            "observer.jump_velocity and gravity give an unrepresentable flight time"
        );
        Ok(())
    }

    /// Upper bound for a jump's duration, used to pace the scripted smoke run.
    pub fn flight_time(&self) -> f64 {
        2.0 * (self.jump_velocity / self.gravity)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct View {
    pub window_size: [u32; 2],
    #[serde(default = "default_show_minimap")]
    pub show_minimap: bool,
    #[serde(default = "default_minimap_scale")]
    pub minimap_scale: f64,
    pub fov_degrees: f64,
    pub min_fov_degrees: f64,
    pub max_fov_degrees: f64,
    pub near_distance: f64,
    pub look_sensitivity: f64,
    pub zoom_sensitivity: f64,
    pub max_frame_seconds: f64,
}

fn default_show_minimap() -> bool {
    true
}

fn default_minimap_scale() -> f64 {
    1.0
}

impl View {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.window_size.into_iter().all(|size| size > 0),
            "view.window_size must have positive dimensions"
        );
        ensure!(
            self.minimap_scale.is_finite() && self.minimap_scale > 0.0,
            "view.minimap_scale must be finite and positive"
        );
        ensure!(
            self.min_fov_degrees > 0.0
                && self.max_fov_degrees < 180.0
                && self.min_fov_degrees <= self.fov_degrees
                && self.fov_degrees <= self.max_fov_degrees,
            "view fields of view must satisfy 0 < min_fov_degrees <= fov_degrees <= max_fov_degrees < 180"
        );
        let near = self.near_distance.tanh() as f32;
        ensure!(
            near > 0.0 && near < 1.0,
            "view.near_distance must give a positive clipping distance inside the f32 Klein ball"
        );
        for degrees in [self.min_fov_degrees, self.max_fov_degrees] {
            let projection = crate::projection::camera_matrix(
                self.window_size.into(),
                Self::tan_half_fov(degrees),
                self.near_distance,
            );
            ensure!(
                projection.is_finite() && projection.x_axis.x > 0.0 && projection.y_axis.y > 0.0,
                "view field of view is outside f32 projection range"
            );
        }
        ensure!(
            self.look_sensitivity.is_finite() && self.look_sensitivity >= 0.0,
            "view.look_sensitivity must be finite and nonnegative"
        );
        ensure!(
            self.zoom_sensitivity.is_finite() && self.zoom_sensitivity >= 0.0,
            "view.zoom_sensitivity must be finite and nonnegative"
        );
        ensure!(
            self.max_frame_seconds.is_finite() && self.max_frame_seconds > 0.0,
            "view.max_frame_seconds must be finite and positive"
        );
        Ok(())
    }

    pub fn tan_half_fov(degrees: f64) -> f64 {
        (0.5 * degrees.to_radians()).tan()
    }
}
