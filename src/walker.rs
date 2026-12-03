//! Walking on the geodesic Earth plane (embedded Z = 0), in curvature-radius units.
use std::f64::consts::FRAC_PI_2;

use anyhow::{Context, Result, ensure};
use ccgeom::{Geometry3, Hyperboloid3, Space3};

use crate::{
    Movement,
    config::{
        observer::Observer,
        physics::{Physics, Spring},
    },
    physics::{Forces, contact::Contact},
    pose::Pose,
    world::scene::Capsule,
};
use wgame::glam::{DVec2, DVec3};

#[derive(Clone, Copy)]
pub(crate) struct Walker {
    observer: Observer,
    physics: Physics,
    /// Maps the origin to the ground beneath the feet and local +Z to the Earth normal.
    ground: Pose,
    pitch: f64,
    altitude: f64,
    /// Local [right, forward, up] speed components, in curvature radii per second.
    velocity: [f64; 3],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PoseChange {
    None,
    EyeOnly,
    /// Walking or yaw changed the ground frame and the eye attached to it.
    Ground,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ObserverCoordinates {
    /// Fermi ground coordinates in spawn order, followed by eye height, in curvature radii.
    pub position: [f64; 3],
    /// Unit viewing direction in the local orthonormal frame of the position axes.
    pub direction: [f64; 3],
}

impl Walker {
    pub(crate) fn new(observer: Observer, physics: Physics) -> Result<Self> {
        observer.validate()?;
        physics.validate()?;
        let yaw = Pose::from_isometry(Hyperboloid3::rotate_z(observer.yaw_degrees.to_radians()))?;
        let ground = Pose::at_ground(observer.spawn_ground)?.chain(&yaw)?;
        Ok(Self {
            observer,
            physics,
            ground,
            pitch: observer.pitch_degrees.to_radians(),
            altitude: 0.0,
            velocity: [0.0; 3],
        })
    }

    pub(crate) fn reconfigured(self, observer: Observer, physics: Physics) -> Result<Self> {
        observer.validate()?;
        physics.validate()?;
        let limit = observer.pitch_limit_degrees.to_radians();
        Ok(Self {
            observer,
            physics,
            pitch: self.pitch.clamp(-limit, limit),
            ..self
        })
    }

    fn eye_height(&self) -> f64 {
        self.observer.height + self.altitude
    }

    pub(crate) fn ground_pose(&self) -> Pose {
        self.ground
    }

    pub(crate) fn coordinates(&self) -> ObserverCoordinates {
        let [_, x, y, _] = self.ground.apply_vector([1.0, 0.0, 0.0, 0.0]);
        // Bx(a) By(b) maps the origin to (cosh(a)cosh(b), sinh(a)cosh(b), sinh(b), 0).
        let position = [(x / y.hypot(1.0)).asinh(), y.asinh(), self.eye_height()];
        // In Bx(a) By(b) Rz(yaw), the Y components of right and forward
        // are sin(yaw) and cos(yaw) multiplied by the same cosh(b).
        let right = self.ground.apply_vector([0.0, 1.0, 0.0, 0.0]);
        let forward = self.ground.apply_vector([0.0, 0.0, 1.0, 0.0]);
        let (sin_yaw, cos_yaw) = right[2].atan2(forward[2]).sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        ObserverCoordinates {
            position,
            direction: [-sin_yaw * cos_pitch, cos_yaw * cos_pitch, sin_pitch],
        }
    }

    pub(crate) fn velocity(&self) -> [f64; 3] {
        self.velocity
    }

    /// Maps renderer camera coordinates (+Y up, −Z forward) into the Z-up world.
    pub(crate) fn eye_pose(&self) -> Result<Pose> {
        self.ground.move_local(
            [0.0, 0.0, self.eye_height()],
            [FRAC_PI_2 + self.pitch, 0.0, 0.0],
            1.0,
        )
    }

    pub(crate) fn body_pose(&self) -> Result<Pose> {
        let center = self.altitude + 0.5 * self.observer.capsule().height;
        self.ground
            .chain(&Pose::from_isometry(Hyperboloid3::shift_z(center))?)
    }

    pub(crate) fn capsule(&self) -> Capsule {
        self.observer.capsule()
    }

    pub(crate) fn is_airborne(&self, obstacles: &[Contact]) -> bool {
        let velocity = DVec3::from_array(self.velocity);
        !Contact::earth(self.altitude).touching(velocity)
            && !obstacles
                .iter()
                .any(|c| c.normal.z >= self.physics.min_support_normal_z && c.touching(velocity))
    }

    /// Integrate one capped frame in the local chart, then update the f64 world pose.
    pub(crate) fn advance(
        &mut self,
        movement: Movement,
        max_frame_seconds: f64,
        contacts: impl FnOnce(Pose, Pose, Capsule, f64) -> Result<Vec<Contact>>,
    ) -> Result<PoseChange> {
        let Movement {
            walk: [right, forward],
            yaw,
            pitch,
            jump,
            dt,
        } = movement;
        ensure!(
            [right, forward, yaw, pitch, dt]
                .into_iter()
                .all(f64::is_finite)
                && dt >= 0.0,
            "invalid walking input or elapsed time"
        );
        let walk = DVec2::new(right, forward);
        let magnitude = right.hypot(forward);
        ensure!(
            magnitude.is_finite(),
            "walking input magnitude exceeds f64 range"
        );
        let foot_velocity = -walk / magnitude.max(1.0) * self.observer.walk_speed;
        let mut ground = self.ground;
        let mut altitude = self.altitude;
        let mut velocity = DVec3::from_array(self.velocity);
        let dt = dt.min(max_frame_seconds);
        let mut moved = false;
        let body_shape = self.observer.capsule();
        let Capsule { height, radius } = body_shape;
        let physics = self.physics;
        let solver = physics.solver;
        let wants_jump = jump && self.observer.jump_velocity > 0.0;
        let mut obstacles = Vec::new();
        if dt > 0.0 || wants_jump {
            let sweep_speed = if wants_jump {
                velocity.length().max(
                    velocity
                        .truncate()
                        .length()
                        .hypot(self.observer.jump_velocity),
                )
            } else {
                velocity.length()
            };
            let skin = sweep_speed.max(foot_velocity.length()) * dt
                + self.observer.gravity * dt * dt
                + radius * solver.contact_margin_fraction;
            obstacles = contacts(ground, self.body_pose()?, body_shape, skin)?;
            if wants_jump && !self.is_airborne(&obstacles) {
                velocity.z = self.observer.jump_velocity;
            }
        }
        if dt > 0.0 {
            let speed = velocity.length();
            let obstacle_spring = Spring {
                stiffness: physics
                    .obstacles
                    .stiffness
                    .max((physics.speed_stiffening * (speed / radius)).powi(2)),
                ..physics.obstacles
            };
            ensure!(
                dt as f32 > 0.0 && (dt as f32).is_finite(),
                "physics frame duration exceeds solver range"
            );
            let center = altitude + 0.5 * height;
            let forces = Forces {
                observer: self.observer,
                foot_velocity,
                altitude,
                physics,
                obstacle_spring,
                obstacles: &obstacles,
            };
            let (offset, next) = forces.integrate(velocity, dt);
            ensure!(
                offset.is_finite() && next.is_finite(),
                "physics state exceeds solver range"
            );
            let quiet_speed = height * solver.rest_speed_fraction;
            // Do not repeatedly rebuild a stationary camera for sub-pixel settling.
            let mut next_altitude = altitude + offset.z;
            velocity = next;
            if next_altitude.abs() <= height * solver.rest_height_fraction
                && velocity.z.abs() <= quiet_speed
            {
                next_altitude = 0.0;
                velocity.z = 0.0;
            }
            if foot_velocity == DVec2::ZERO && velocity.truncate().length() <= quiet_speed {
                velocity.x = 0.0;
                velocity.y = 0.0;
            }
            let xy = offset.truncate();
            let distance = xy.length() / center.cosh();
            if distance > 0.0 {
                let direction = (xy / xy.length()).extend(0.).to_array();
                let boost = Space3::<f64, -1>::unit()
                    .translation(direction.into(), distance)
                    .context("invalid ground displacement")?;
                ground = ground.chain(&Pose::from_isometry(boost)?)?;
                moved = true;
            }
            altitude = next_altitude;
        }
        if yaw != 0.0 {
            ground = ground.chain(&Pose::from_isometry(Hyperboloid3::rotate_z(yaw))?)?;
        }
        let (sin, cos) = yaw.sin_cos();
        let limit = self.observer.pitch_limit_degrees.to_radians();
        let pitch = (self.pitch + pitch).clamp(-limit, limit);
        let change = if moved || yaw != 0.0 {
            PoseChange::Ground
        } else if pitch != self.pitch || altitude != self.altitude {
            PoseChange::EyeOnly
        } else {
            PoseChange::None
        };
        *self = Self {
            ground,
            pitch,
            altitude,
            velocity: [
                cos * velocity.x + sin * velocity.y,
                cos * velocity.y - sin * velocity.x,
                velocity.z,
            ],
            ..*self
        };
        Ok(change)
    }

    #[cfg(test)]
    pub(crate) fn step(
        &mut self,
        right: f64,
        forward: f64,
        yaw: f64,
        pitch: f64,
        jump: bool,
        dt: f64,
    ) -> Result<PoseChange> {
        self.advance(
            Movement {
                walk: [right, forward],
                yaw,
                pitch,
                jump,
                dt,
            },
            0.1,
            |_, _, _, _| Ok(Vec::new()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: [f64; 4] = [1.0, 0.0, 0.0, 0.0];

    fn observer(pitch: f64) -> Observer {
        Observer {
            spawn_ground: [0.0; 2],
            yaw_degrees: 0.0,
            pitch_degrees: pitch.to_degrees(),
            pitch_limit_degrees: 87.5,
            height: 0.047,
            walk_speed: 0.18,
            jump_velocity: 0.1,
            gravity: 0.39,
            air_friction: 1.5,
            collider_height: None,
            collider_radius_fraction: 0.22,
        }
    }

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 2e-11, "{actual} != {expected}");
    }

    fn physics_close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 3e-7, "{actual} != {expected}");
    }

    // Keep these analytic response tests in the linear (unsaturated) slip regime.
    fn high_grip() -> Physics {
        Physics {
            ground_friction: 20.0,
            ..Physics::default()
        }
    }

    fn walked_from_rest(settings: Observer, dt: f64) -> f64 {
        let rate = Physics::default().walk_response + settings.air_friction;
        settings.walk_speed * high_grip().walk_response / rate * (dt + (-rate * dt).exp_m1() / rate)
            / (settings.height * 0.5).cosh()
    }

    fn height(walker: Walker) -> Result<f64> {
        Ok(walker.eye_pose()?.apply_vector(ORIGIN)[3].asinh())
    }

    // Exercise a sustained input as a sequence of rendered frames at 120 Hz.
    fn walk_for(walker: &mut Walker, walk: [f64; 2], duration: f64) -> Result<PoseChange> {
        let frames = (duration * 120.0).ceil() as usize;
        let mut change = PoseChange::None;
        for _ in 0..frames {
            let frame = walker.step(walk[0], walk[1], 0., 0., false, duration / frames as f64)?;
            if frame != PoseChange::None {
                change = frame;
            }
        }
        Ok(change)
    }

    #[test]
    fn level_camera_maps_right_forward_and_up_into_the_world_basis() -> Result<()> {
        let settings = observer(0.0);
        let walker = Walker::new(settings, Physics::default())?;
        let eye = walker.eye_pose()?;
        let h = settings.height;
        for (input, expected) in [
            (ORIGIN, [h.cosh(), 0.0, 0.0, h.sinh()]),
            ([0.0, 1.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]),
            ([0.0, 0.0, 0.0, -1.0], [0.0, 0.0, 1.0, 0.0]),
            ([0.0, 0.0, 1.0, 0.0], [h.sinh(), 0.0, 0.0, h.cosh()]),
        ] {
            for (actual, expected) in eye.apply_vector(input).into_iter().zip(expected) {
                close(actual, expected);
            }
        }
        Ok(())
    }

    #[test]
    fn diagonal_walk_is_one_ground_geodesic_and_independent_of_pitch() -> Result<()> {
        for pitch in [-1.3, 0.0, 1.2] {
            for (strafe, forward) in [(0.0_f64, 1.0_f64), (1.0, 1.0), (-1.0, -1.0)] {
                let settings = observer(pitch);
                let mut walker = Walker::new(settings, high_grip())?;
                walk_for(&mut walker, [strafe, forward], 1.0)?;
                let [w, x, y, z] = walker.ground.apply_vector(ORIGIN);
                let magnitude = strafe.hypot(forward);
                let distance = walked_from_rest(settings, 1.0);
                physics_close(w.acosh(), distance);
                physics_close(x, distance.sinh() * strafe / magnitude);
                physics_close(y, distance.sinh() * forward / magnitude);
                close(z, 0.0);
                close(height(walker)?, settings.height);
            }
        }
        Ok(())
    }

    #[test]
    fn yaw_turns_the_ground_heading_and_pitch_keeps_the_horizon_level() -> Result<()> {
        let settings = Observer {
            spawn_ground: [0.16, -0.24],
            yaw_degrees: 35.0,
            ..observer(0.0)
        };
        let mut walker = Walker::new(settings, high_grip())?;
        let [dx, dy] = settings.spawn_ground;
        let [w, x, y, z] = walker.ground.apply_vector(ORIGIN);
        close(w, dx.cosh() * dy.cosh());
        close(x, dx.sinh() * dy.cosh());
        close(y, dy.sinh());
        close(z, 0.0);

        let walk_frame = Pose::identity().move_local([dx, dy, 0.0], [0.0; 3], 1.0)?;
        let turn = FRAC_PI_2 - settings.yaw_degrees.to_radians();
        walker.step(0.0, 0.0, turn, 0.0, false, 0.0)?;
        walk_for(&mut walker, [0., 1.], 0.8)?;
        let local_ground = walk_frame.inverse()?.chain(&walker.ground)?;
        physics_close(
            local_ground.apply_vector(ORIGIN)[1],
            -walked_from_rest(settings, 0.8).sinh(),
        );

        for pitch in [0.5, 4.0, -8.0] {
            walker.step(0.4, 0.7, -0.3, pitch, false, 0.2)?;
            let eye = walker.eye_pose()?;
            let right = eye.apply_vector([0.0, 1.0, 0.0, 0.0]);
            let up = eye.apply_vector([0.0, 0.0, 1.0, 0.0]);
            // A tangent's Z component divided by cosh(h) is its dot product
            // with the local upward unit normal at height h.
            close(right[3], 0.0);
            close(up[3] / settings.height.cosh(), walker.pitch.cos());
            assert!(up[3] > 0.0 && walker.pitch.abs() < FRAC_PI_2);
        }
        Ok(())
    }

    #[test]
    fn looking_down_keeps_the_ground_beneath_the_walker_in_view() -> Result<()> {
        let walker = Walker::new(observer(-85.0_f64.to_radians()), Physics::default())?;
        let [w, x, y, z] = walker.eye_pose()?.inverse()?.apply_vector(ORIGIN);
        let ground = wgame::glam::Vec4::new(x as f32, y as f32, z as f32, w as f32);
        let clip = crate::projection::camera_matrix((640, 480), 0.66, 0.006) * ground;
        assert!(clip.z > 0.0 && clip.z < clip.w);
        assert!(clip.x.abs() < clip.w && clip.y.abs() < clip.w);
        Ok(())
    }

    #[test]
    fn coordinates_recover_spawn_and_reconstruct_a_transported_walking_frame() -> Result<()> {
        for (spawn_ground, yaw_degrees) in [
            ([-3.2, 0.0], 0.0),
            ([1.2, -2.4], 134.0),
            ([-0.7, 1.6], -123.0),
        ] {
            let settings = Observer {
                spawn_ground,
                yaw_degrees,
                ..observer(0.27)
            };
            let mut walker = Walker::new(settings, Physics::default())?;
            let initial = walker.coordinates();
            let [x, y, z] = initial.position;
            close(x, spawn_ground[0]);
            close(y, spawn_ground[1]);
            close(z, settings.height);
            let pitch = settings.pitch_degrees.to_radians();
            let yaw = yaw_degrees.to_radians();
            close(initial.direction[0], -yaw.sin() * pitch.cos());
            close(initial.direction[1], yaw.cos() * pitch.cos());
            close(initial.direction[2], pitch.sin());

            walker.step(0.6, 0.8, -0.8, 0.3, false, 1.4)?;
            walker.step(-0.4, 0.7, 0.35, -0.02, true, 0.09)?;
            assert!(walker.is_airborne(&[]));
            let location = walker.coordinates();
            let [x, y, z] = location.position;
            let [dx, dy, dz] = location.direction;
            close(dx.hypot(dy).hypot(dz), 1.0);
            let recreated = Walker::new(
                Observer {
                    spawn_ground: [x, y],
                    height: z,
                    yaw_degrees: (-dx).atan2(dy).to_degrees(),
                    pitch_degrees: dz.asin().to_degrees(),
                    ..settings
                },
                Physics::default(),
            )?;
            for axis in [ORIGIN, [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]] {
                let expected = walker.eye_pose()?.apply_vector(axis);
                let actual = recreated.eye_pose()?.apply_vector(axis);
                for (a, b) in actual.into_iter().zip(expected) {
                    close(a, b);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn momentum_rotates_with_heading_and_decays_on_release() -> Result<()> {
        let settings = observer(0.0);
        let mut walker = Walker::new(settings, high_grip())?;
        walk_for(&mut walker, [1., 1.], 0.5)?;
        let [right, forward, up] = walker.velocity();
        physics_close(right, forward);
        assert!(right > 0.0);
        close(up, 0.);
        walker.step(0., 0., FRAC_PI_2, 0., false, 0.)?;
        physics_close(walker.velocity()[0], forward);
        physics_close(walker.velocity()[1], -right);
        assert_eq!(walk_for(&mut walker, [0., 0.], 0.5)?, PoseChange::Ground);
        let decay = (-0.5 * (settings.air_friction + high_grip().walk_response)).exp();
        physics_close(walker.velocity()[0], forward * decay);
        physics_close(walker.velocity()[1], -right * decay);
        Ok(())
    }

    #[test]
    fn earth_traction_limits_acceleration_and_braking_and_requires_contact() -> Result<()> {
        let settings = Observer {
            air_friction: 0.0,
            ..observer(0.)
        };
        let physics = Physics {
            ground_friction: 0.5,
            ground: Spring {
                damping_ratio: 0.0,
                ..Spring::default()
            },
            ..Physics::default()
        };
        let mut walker = Walker::new(settings, physics)?;
        let dt = 0.1;
        let impulse = physics.ground_friction * settings.gravity * dt;
        walker.step(1., 1., 0., 0., false, dt)?;
        physics_close(walker.velocity()[0], impulse / 2.0_f64.sqrt());
        physics_close(walker.velocity()[1], impulse / 2.0_f64.sqrt());

        walker.velocity = [settings.walk_speed, 0., 0.];
        let mut ice = walker.reconfigured(
            settings,
            Physics {
                ground_friction: 0.0,
                ..physics
            },
        )?;
        ice.step(-1., 0., 0., 0., false, dt)?;
        physics_close(ice.velocity()[0], settings.walk_speed);
        walker.step(0., 0., 0., 0., false, dt)?;
        physics_close(walker.velocity()[0], settings.walk_speed - impulse);

        // A jump immediately unloads the Earth contact. Opposite input cannot brake in flight.
        let takeoff = walker.velocity()[0];
        walker.step(-1., 0., 0., 0., true, dt)?;
        assert!(walker.is_airborne(&[]));
        physics_close(walker.velocity()[0], takeoff);
        let mut coasting = walker;
        walker.step(0., 1., 0., 0., false, dt)?;
        coasting.step(0., 0., 0., 0., false, dt)?;
        assert_eq!(walker.velocity(), coasting.velocity());
        Ok(())
    }

    #[test]
    fn reload_preserves_walked_pose_and_applies_new_movement_settings() -> Result<()> {
        let settings = observer(0.1);
        let mut walker = Walker::new(settings, high_grip())?;
        walker.step(0.4, 0.8, 0.6, 0.5, false, 0.7)?;
        let edited = Observer {
            spawn_ground: [-1.2, 2.0],
            yaw_degrees: -55.0,
            pitch_degrees: 0.0,
            walk_speed: 2.0 * settings.walk_speed,
            ..settings
        };
        let restored = walker.reconfigured(edited, high_grip())?;
        assert_eq!(
            restored.eye_pose()?.components()?,
            walker.eye_pose()?.components()?
        );

        let edited = Observer {
            height: 0.12,
            pitch_limit_degrees: 20.0,
            ..edited
        };
        let mut limited = restored.reconfigured(edited, high_grip())?;
        assert_eq!(limited.ground.components()?, walker.ground.components()?);
        close(limited.pitch, 20_f64.to_radians());
        close(height(limited)?, edited.height);
        walk_for(&mut limited, [0., 1.], 1.0)?;
        let travel = walker.ground.inverse()?.chain(&limited.ground)?;
        assert!(travel.apply_vector(ORIGIN)[2] > settings.walk_speed.sinh());
        let rate = high_grip().walk_response + edited.air_friction;
        let terminal = edited.walk_speed * high_grip().walk_response / rate;
        let expected = terminal + (restored.velocity()[1] - terminal) * (-rate).exp();
        physics_close(limited.velocity()[1], expected);
        Ok(())
    }

    #[test]
    fn reload_during_jump_preserves_height_and_velocity_and_applies_new_gravity() -> Result<()> {
        let settings = Observer {
            air_friction: 0.,
            ..observer(0.0)
        };
        let mut walker = Walker::new(settings, Physics::default())?;
        let quarter = settings.flight_time() / 6.0;
        walker.step(0.0, 0.0, 0.0, 0.0, true, quarter)?;
        let edited = Observer {
            jump_velocity: 0.0,
            gravity: 2.0 * settings.gravity,
            ..settings
        };
        let mut restored = walker.reconfigured(edited, Physics::default())?;
        assert_eq!(
            restored.eye_pose()?.components()?,
            walker.eye_pose()?.components()?
        );
        let initial_height = walker.eye_height();
        let initial_velocity = walker.velocity()[2];
        assert_eq!(restored.velocity(), walker.velocity());
        restored.step(0.0, 0.0, 0.0, 0.0, false, quarter)?;
        physics_close(
            restored.velocity()[2],
            initial_velocity - edited.gravity * quarter,
        );
        physics_close(
            restored.eye_height(),
            initial_height + initial_velocity * quarter - 0.5 * edited.gravity * quarter.powi(2),
        );
        walk_for(&mut restored, [0., 0.], 1.0 + 2.0 * quarter)?;
        assert!(!restored.is_airborne(&[]));
        close(restored.velocity()[2], 0.0);
        assert_eq!(
            restored.step(0.0, 0.0, 0.0, 0.0, true, quarter)?,
            PoseChange::None
        );
        Ok(())
    }

    #[test]
    fn frame_time_is_capped_once_and_uses_reloaded_settings() -> Result<()> {
        let initial = observer(0.);
        let original = Walker::new(initial, Physics::default())?;
        let settings = Observer {
            collider_height: Some(0.08),
            collider_radius_fraction: 0.5,
            ..initial
        };
        let physics = Physics {
            walk_response: 2.0,
            ..Default::default()
        };
        let mut stalled = original.reconfigured(settings, physics)?;
        let mut normal = stalled;
        let movement = Movement {
            walk: [1., 0.],
            dt: 0.01,
            ..Default::default()
        };
        normal.advance(movement, 0.01, |_, _, _, _| Ok(Vec::new()))?;
        let mut queries = 0;
        stalled.advance(
            Movement {
                dt: f64::MAX,
                ..movement
            },
            0.01,
            |_, body, capsule, _| {
                queries += 1;
                assert_eq!((capsule.height, capsule.radius), (0.08, 0.04));
                close(body.apply_vector(ORIGIN)[3].asinh(), 0.04);
                Ok(Vec::new())
            },
        )?;
        assert_eq!(queries, 1);
        stalled.advance(Movement::default(), 0.01, |_, _, _, _| {
            panic!("zero elapsed time queried contacts")
        })?;
        assert!(normal.velocity()[0] > 0.0);
        assert_eq!(stalled.velocity(), normal.velocity());
        assert_eq!(
            stalled.ground_pose().components()?,
            normal.ground_pose().components()?
        );
        Ok(())
    }

    #[test]
    fn strong_drag_and_traction_stay_dissipative_at_the_frame_cap() -> Result<()> {
        let settings = Observer {
            air_friction: 100.0,
            ..observer(0.)
        };
        let mut walker = Walker::new(
            settings,
            Physics {
                walk_response: 120.0,
                ground_friction: 0.25,
                ..Default::default()
            },
        )?;
        let dt = 0.1;
        walker.step(1., 0., 0., 0., false, dt)?;
        let speed = walker.velocity()[0];
        assert!(speed > 0.0 && speed <= 0.25 * settings.gravity * dt);
        walker.altitude = 0.5;
        walker.velocity = [1., 0., 0.];
        for _ in 0..10 {
            let previous = walker.velocity()[0];
            walker.step(0., 0., 0., 0., false, dt)?;
            assert!((0.0..=previous).contains(&walker.velocity()[0]));
            assert!(walker.velocity()[2] <= 0.0);
            assert!(walker.velocity()[2] >= -settings.gravity / settings.air_friction - 1e-8);
        }
        Ok(())
    }

    #[test]
    fn ground_spring_recovers_from_penetration_and_landing_is_damped() -> Result<()> {
        let settings = observer(0.);
        let mut walker = Walker::new(settings, Physics::default())?;
        walker.altitude = -0.25;
        walker.step(0., 0., 0., 0., false, 0.01)?;
        assert!(walker.velocity()[2] > 0.0 && walker.altitude > -0.25);
        // A deeply compressed, push-only spring can lift the walker off Earth.
        for _ in 0..3000 {
            walker.step(0., 0., 0., 0., false, 0.01)?;
        }
        assert_eq!(walker.altitude, 0.0);

        // Compare rebounds from identical launches and landings.
        let rebound = |ratio| -> Result<f64> {
            let mut physics = Physics::default();
            physics.ground.damping_ratio = ratio;
            let mut walker = Walker::new(settings, physics)?;
            let mut landed = false;
            let mut rebound: f64 = 0.0;
            for frame in 0..360 {
                walker.step(0., 0., 0., 0., frame == 0, [0.009, 0.016, 0.027][frame % 3])?;
                landed |= walker.altitude < 0.0;
                if landed {
                    rebound = rebound.max(walker.altitude);
                }
            }
            assert!(landed && !walker.is_airborne(&[]));
            assert_eq!(walker.velocity(), [0.; 3]);
            Ok(rebound)
        };
        let undamped = rebound(0.0)?;
        let critical = rebound(1.0)?;
        assert!(
            critical < 0.0001 && critical < undamped,
            "rebound with critical damping {critical}, with zero damping {undamped}"
        );
        Ok(())
    }

    #[test]
    fn outward_launch_inside_the_ground_receives_no_inward_contact_force() -> Result<()> {
        let settings = Observer {
            jump_velocity: 0.15,
            ..observer(0.)
        };
        let mut buried = Walker::new(settings, Physics::default())?;
        buried.altitude = -0.001;
        buried.step(0., 0., 0., 0., true, 0.)?;
        assert_eq!(buried.velocity()[2], settings.jump_velocity);
        let mut free = buried;
        free.altitude = 0.4;
        for _ in 0..10 {
            buried.step(0., 0., 0., 0., false, 0.001)?;
            free.step(0., 0., 0., 0., false, 0.001)?;
            assert_eq!(buried.velocity(), free.velocity());
        }
        assert!(buried.altitude > 0.0);
        Ok(())
    }

    #[test]
    fn jumping_on_first_ground_contact_reproduces_the_free_launch() -> Result<()> {
        let settings = Observer {
            jump_velocity: 0.156739435193,
            gravity: 0.1125,
            air_friction: 0.1,
            ..observer(0.)
        };
        for dt in [1. / 60., 0.1] {
            for ratio in [0.8, 1.0, 0.2, 0.0] {
                let mut physics = Physics::default();
                physics.ground.damping_ratio = ratio;
                let mut walker = Walker::new(settings, physics)?;
                for jump in 1..=2 {
                    let start = walker.altitude;
                    let mut peak = start;
                    for frame in 0..(2. * settings.flight_time() / dt).ceil() as usize {
                        walker.step(0., 0., 0., 0., frame == 0, dt)?;
                        peak = peak.max(walker.altitude);
                        if !walker.is_airborne(&[]) {
                            break;
                        }
                    }
                    let rise = peak - start;
                    if jump == 2 {
                        assert!(start < 0.0, "expected spring compression at landing");
                    }
                    assert!(!walker.is_airborne(&[]));
                    assert!(
                        (rise - 0.1).abs() < 0.0002,
                        "jump {jump} rose {rise} with damping ratio {ratio} and dt={dt}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn jump_follows_normal_ballistics_and_lands_under_variable_steps() -> Result<()> {
        let settings = Observer {
            air_friction: 0.,
            ..observer(0.3)
        };
        let launch_speed = settings.jump_velocity;
        let flight_time = 2.0 * launch_speed / settings.gravity;
        let mut walker = Walker::new(settings, Physics::default())?;
        assert_eq!(
            walker.step(0.0, 0.0, 0.0, 0.0, false, 0.1)?,
            PoseChange::None
        );
        walker.step(0.0, 0.0, 0.0, 0.0, true, flight_time / 8.0)?;
        let t = flight_time / 8.0;
        physics_close(
            height(walker)?,
            settings.height + launch_speed * t - settings.gravity * t * t / 2.0,
        );
        // Repeated presses in the air do not restart the jump.
        for _ in 0..3 {
            walker.step(0.0, 0.0, 0.0, 0.0, true, t)?;
        }
        physics_close(
            height(walker)?,
            settings.height + launch_speed * launch_speed / (2.0 * settings.gravity),
        );
        close(walker.ground.apply_vector(ORIGIN)[0].acosh(), 0.0);
        assert_eq!(
            walk_for(&mut walker, [0., 0.], flight_time + 1.)?,
            PoseChange::EyeOnly
        );
        close(height(walker)?, settings.height);
        assert_eq!(
            walker.step(0.0, 0.0, 0.0, 0.0, false, 1.0)?,
            PoseChange::None
        );
        assert_eq!(
            walker.step(0.0, 0.0, 0.0, 0.0, true, 0.01)?,
            PoseChange::EyeOnly
        );
        assert!(height(walker)? > settings.height);
        assert_eq!(
            walk_for(&mut walker, [0., 0.], 1.0 + flight_time)?,
            PoseChange::EyeOnly
        );
        assert_eq!(walker.eye_height(), settings.height);
        assert!(!walker.is_airborne(&[]));

        let mut grounded = Walker::new(
            Observer {
                jump_velocity: 0.0,
                ..settings
            },
            Physics::default(),
        )?;
        assert_eq!(
            grounded.step(0.0, 0.0, 0.0, 0.0, true, 0.0)?,
            PoseChange::None
        );
        assert!(!grounded.is_airborne(&[]));
        close(height(grounded)?, settings.height);
        Ok(())
    }
}
