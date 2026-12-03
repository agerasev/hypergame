//! Unit-mass observer dynamics in the walker's local orthonormal frame.
pub(crate) mod contact;

use phy::{Rk4, Solver, System, Var, Visitor};
use wgame::glam::{DVec2, DVec3, Vec3};

use crate::config::{
    observer::Observer,
    physics::{Physics, Spring},
};
use contact::Contact;

pub(crate) struct Forces<'a> {
    pub observer: Observer,
    /// Tangential foot velocity relative to the body, in its right/forward frame.
    pub foot_velocity: DVec2,
    pub altitude: f64,
    pub physics: Physics,
    pub obstacle_spring: Spring,
    pub obstacles: &'a [Contact],
}

struct Motion {
    position: Var<Vec3, Rk4>,
    velocity: Var<Vec3, Rk4>,
    air_friction: f64,
    gravity: f64,
    foot_velocity: DVec2,
    walk_response: f64,
    grip: f64,
}

// Implicit contact force along the normal. An acceleration N changes the
// normal speed by response*N and the end gap by active*response*N.
fn resolve_contact(
    offset: &mut DVec3,
    velocity: &mut DVec3,
    contact: Contact,
    spring: Spring,
    dt: f64,
    force_time: f64,
    preload: f64,
) {
    let n = contact.normal;
    let travel = offset.dot(n);
    let end_gap = contact.gap + travel;
    if end_gap >= 0.0 {
        return;
    }
    let fraction = if contact.gap > 0.0 {
        end_gap / travel
    } else {
        1.0
    };
    let active = dt * fraction;
    let response = force_time * fraction;
    let normal_speed = velocity.dot(n);
    let initial_gap = contact.gap.min(0.0);
    let force = spring.reaction(initial_gap + active * normal_speed, normal_speed, preload)
        / (1.0 + response * (spring.damping() + active * spring.stiffness));
    if force > 0.0 {
        let impulse = response * force;
        *velocity += n * impulse;
        *offset += n * (initial_gap + active * (normal_speed + impulse) - end_gap);
    }
}

impl Forces<'_> {
    pub fn integrate(self, velocity: DVec3, dt: f64) -> (DVec3, DVec3) {
        let ground = self.physics.ground;
        let gravity = self.observer.gravity;
        let earth = Contact::earth(self.altitude);
        let load = if earth.touching(velocity) {
            ground.reaction(self.altitude, velocity.z, gravity)
        } else {
            0.0
        };
        let motion = Motion {
            position: Var::default(),
            velocity: Var::new(velocity.as_vec3()),
            air_friction: self.observer.air_friction,
            gravity,
            foot_velocity: self.foot_velocity,
            walk_response: self.physics.walk_response,
            grip: self.physics.ground_friction * load,
        };
        let (mut offset, mut next, force_time) = motion.advance(dt);
        for &contact in self.obstacles {
            resolve_contact(
                &mut offset,
                &mut next,
                contact,
                self.obstacle_spring,
                dt,
                force_time,
                0.0,
            );
        }
        resolve_contact(
            &mut offset,
            &mut next,
            earth,
            ground,
            dt,
            force_time,
            gravity,
        );
        (offset, next)
    }
}

impl Motion {
    fn advance(mut self, dt: f64) -> (DVec3, DVec3, f64) {
        let drag = self.air_friction;
        let response = if self.grip > 0.0 {
            self.walk_response
        } else {
            0.0
        };
        // Keep a single RK4 step. Resolve rapid velocity relaxation implicitly
        // when the frame spans more than two damping time constants.
        let stiff = dt * (drag + response) > 2.0;
        if stiff {
            self.air_friction = 0.0;
            self.walk_response = 0.0;
        }
        Rk4.solve_step(&mut self, dt as f32);
        let next = self.velocity.as_dvec3();
        if !stiff {
            // Velocity gained per unit of constant acceleration in this RK4 step
            // under linear drag. Using the same response balances weight at rest.
            let z = dt * drag;
            let force_time = dt * (1.0 - z * (0.5 - z * (1.0 / 6.0 - z / 24.0)));
            return (self.position.as_dvec3(), next, force_time);
        }
        // v_end = v_free + dt * (traction(v_end) - drag * v_end).
        let drag_factor = 1.0 / (1.0 + dt * drag);
        let free = next * drag_factor;
        let target = -self.foot_velocity;
        let traction_impulse = ((target - free.truncate())
            * (response / (1.0 / dt + drag + response)))
            .clamp_length_max(self.grip * dt * drag_factor);
        let end = free + traction_impulse.extend(0.0);
        (dt * end, end, dt * drag_factor)
    }
}

impl System<Rk4> for Motion {
    fn compute_derivs(&mut self, _: &<Rk4 as Solver>::Context) {
        self.position.deriv = *self.velocity;
        let velocity = self.velocity.as_dvec3();
        let slip = velocity.truncate() + self.foot_velocity;
        let friction = (-self.walk_response * slip).clamp_length_max(self.grip);
        self.velocity.deriv =
            (friction.extend(-self.gravity) - self.air_friction * velocity).as_vec3();
    }

    fn visit_vars<V: Visitor<Rk4>>(&mut self, visitor: &mut V) {
        visitor.apply(&mut self.position);
        visitor.apply(&mut self.velocity);
    }
}
