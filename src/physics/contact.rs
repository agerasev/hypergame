//! Capsule contacts in the Klein chart centered halfway up the observer.
//! Geodesic segments are straight in this chart, including the tree axes and facet edges.
use anyhow::Result;
use wgame::glam::{DVec2, DVec3};

use crate::{
    pose::Pose,
    world::{
        World,
        horosphere::{HorosphereView, PreparedHorosphere},
        scene::{Capsule, SceneObject, SceneVisitor, Trunk},
    },
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Contact {
    pub normal: DVec3,
    /// Signed separation between the two surfaces, in curvature radii.
    pub gap: f64,
}

impl Contact {
    pub fn earth(altitude: f64) -> Self {
        Self {
            normal: DVec3::Z,
            gap: altitude,
        }
    }

    pub fn touching(self, velocity: DVec3) -> bool {
        self.gap < 0.0 || (self.gap == 0.0 && velocity.dot(self.normal) <= 0.0)
    }
}

#[derive(Clone, Copy)]
struct Segment(DVec3, DVec3);

impl Segment {
    fn nearest(self, point: DVec3) -> DVec3 {
        let d = self.1 - self.0;
        self.0 + d * fraction((point - self.0).dot(d), d.length_squared())
    }

    fn closest_pair(self, other: Self) -> (DVec3, DVec3) {
        let u = self.1 - self.0;
        let v = other.1 - other.0;
        let w = self.0 - other.0;
        let cross = u.cross(v);
        let t = fraction(v.cross(w).dot(cross), cross.length_squared());
        let b = other.nearest(self.0 + t * u);
        let a = self.nearest(b);
        (a, other.nearest(a))
    }
}

fn fraction(num: f64, denom: f64) -> f64 {
    if denom > 0.0 {
        (num / denom).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

struct Probe {
    axis: Segment,
    radius: f64,
    reach: f64,
    skin: f64,
    contacts: Vec<Contact>,
}

impl Probe {
    fn new(Capsule { height, radius }: Capsule, skin: f64) -> Self {
        let end = DVec3::Z * (0.5 * height - radius).tanh();
        Self {
            axis: Segment(-end, end),
            radius,
            reach: 0.5 * height + skin,
            skin,
            contacts: Vec::new(),
        }
    }

    fn measure(&self, a: DVec3, b: DVec3, other_radius: f64, fallback: DVec3) -> Contact {
        // Boost from the central frame to the witness on the observer's upright axis.
        let delta = DVec3::new(b.x, b.y, (b.z - a.z) / (1.0 - a.z * a.z).sqrt());
        let distance =
            (delta.length() / (1.0 - b.length_squared()).max(f64::MIN_POSITIVE).sqrt()).asinh();
        Contact {
            normal: (-delta).try_normalize().unwrap_or(fallback),
            gap: distance - self.radius - other_radius,
        }
    }
}

fn klein([w, x, y, z]: [f64; 4]) -> DVec3 {
    DVec3::new(x, y, z) / w
}

impl SceneVisitor for Probe {
    fn enter_group(&mut self, frame: Pose, radius: f64) -> bool {
        frame.apply_vector([1., 0., 0., 0.])[0] <= (self.reach + radius).cosh()
    }

    fn trunks(&mut self, frame: Pose, trunks: &[Trunk]) -> Result<()> {
        let up = frame.apply_vector([0., 0., 0., 1.]);
        for trunk in trunks {
            let root = frame.apply_vector(trunk.root);
            if root[0] > (self.reach + trunk.shape.height).cosh() {
                continue;
            }
            let point = |z: f64| {
                let t = z.tanh();
                klein(std::array::from_fn(|i| root[i] + t * up[i]))
            };
            let axis = Segment(
                point(trunk.shape.radius),
                point(trunk.shape.height - trunk.shape.radius),
            );
            let (a, b) = self.axis.closest_pair(axis);
            let contact = self.measure(a, b, trunk.shape.radius, DVec3::X);
            if contact.gap <= self.skin {
                self.contacts.push(contact);
            }
        }
        Ok(())
    }

    fn shell(&mut self, frame: Pose, shell: &PreparedHorosphere) -> Result<()> {
        let view = shell.chart_in_frame(frame)?;
        if let Some(hit) = self.shell_contact(&view) {
            self.contacts.push(hit);
        }
        Ok(())
    }
}

pub(crate) fn nearby(
    world: &mut World,
    ground: Pose,
    body: Pose,
    capsule: Capsule,
    skin: f64,
) -> Result<Vec<Contact>> {
    let world = world.within_reach(ground, capsule.radius + skin)?;
    let frame = body.inverse()?;
    let mut probe = Probe::new(capsule, skin);
    world.global.visit(frame, &mut probe)?;
    for tile in world.tiles {
        tile.visit(frame, &mut probe)?;
    }
    Ok(probe.contacts)
}

const ROW: f64 = 0.866_025_403_784_438_6;
const CORNERS: [DVec2; 6] = [
    DVec2::new(ROW, 0.5),
    DVec2::Y,
    DVec2::new(-ROW, 0.5),
    DVec2::new(-ROW, -0.5),
    DVec2::NEG_Y,
    DVec2::new(ROW, -0.5),
];

impl Probe {
    fn shell_contact(&self, view: &HorosphereView<'_>) -> Option<Contact> {
        let shell = view.shape;
        let faces = shell.faces.is_some_and(|f| {
            f.collidable
                .unwrap_or(f.exterior.is_some() || f.interior.is_some())
        });
        let rim = shell
            .edges
            .filter(|e| {
                e.collidable
                    .unwrap_or(e.exterior.is_some() || e.interior.is_some())
            })
            .map_or(0.0, |e| 0.5 * e.collision_width.unwrap_or(e.width));
        let eye = view.chart_eye;
        // Every facet lies between h=1 (corners) and h=facet_radius (centers).
        // log(h) has unit gradient, so this rejects the entire shell conservatively.
        let bound = self.reach + rim;
        if (!faces && rim == 0.0)
            || eye.z.ln() < -bound
            || eye.z.ln() > shell.facet_radius().ln() + bound
        {
            return None;
        }
        let basis = view.chart_basis();
        let spacing = f64::from(shell.spacing);
        let period = f64::from(shell.faces.map_or(0, |f| f.opening_period));
        let axis = basis.transpose() * self.axis.1;
        let mut cells = Vec::new();
        // A Klein axis point t*axis projects onto a straight line in (u,v).
        // On a fine grid the body can cross the shell between its caps. Include
        // the chart-height extremum and crossings of both bounding horospheres.
        let mut samples = vec![-1.0, 0.0, 1.0];
        let axis2 = axis.length_squared();
        let chart_span = 2.0 * eye.z * axis.truncate().length() / (1.0 - axis.z * axis.z);
        if chart_span > spacing {
            samples.push((axis.z / axis2).clamp(-1.0, 1.0));
            for level in [1.0, shell.facet_radius()] {
                // h(t) = h(0) sqrt(1-t²|axis|²) / (1-t*axis.z).
                let ratio = level / eye.z;
                let a = axis2 + (ratio * axis.z).powi(2);
                let b = ratio * ratio * axis.z;
                let disc = b * b - a * (ratio - 1.0) * (ratio + 1.0);
                if disc >= 0.0 {
                    for t in [(b - disc.sqrt()) / a, (b + disc.sqrt()) / a] {
                        if (-1.0..1.0).contains(&t) {
                            samples.push(t);
                        }
                    }
                }
            }
        }
        let cell_radius = spacing / 3.0_f64.sqrt();
        // A hyperbolic query ball has Euclidean radius h*sinh(bound) in this chart.
        let footprint = eye.z * bound.sinh() + cell_radius;
        for t in samples {
            let k = t * axis;
            let uv = eye.truncate() + eye.z * k.truncate() / (1.0 - k.z);
            let row = uv.y / (ROW * spacing);
            let col = uv.x / spacing - 0.5 * row;
            for dy in -1..=1 {
                let y = row.round() + f64::from(dy);
                for dx in -1..=1 {
                    let id = (col.round() + f64::from(dx), y);
                    if !cells.contains(&id) {
                        cells.push(id);
                    }
                }
            }
        }
        let mut best = None;
        for (x, y) in cells {
            let solid = faces && (period == 0.0 || x % period != 0.0 || y % period != 0.0);
            if !solid && rim == 0.0 {
                continue;
            }
            let offset = DVec2::new(x + 0.5 * y, ROW * y) * spacing - eye.truncate();
            if offset.length_squared() > footprint * footprint {
                continue;
            }
            let vertices = CORNERS.map(|corner| {
                let p = offset + corner * cell_radius;
                let d = 1.0 + p.length_squared();
                basis * (2.0 * eye.z * p).extend(d - eye.z * eye.z) / (d + eye.z * eye.z)
            });
            self.facet(&vertices, solid, rim, &mut best);
        }
        best
    }

    fn facet(&self, vertices: &[DVec3; 6], solid: bool, rim: f64, best: &mut Option<Contact>) {
        let Some(normal) = (vertices[1] - vertices[0])
            .cross(vertices[2] - vertices[0])
            .try_normalize()
        else {
            return;
        };
        let edges = || (0..6).map(|i| Segment(vertices[i], vertices[(i + 1) % 6]));
        let level = vertices[0].dot(normal);
        let fallback = if level > 0.0 { -normal } else { normal };
        let mut consider = |a, b, r| {
            let contact = self.measure(a, b, r, fallback);
            if contact.gap <= self.skin && best.is_none_or(|old| contact.gap < old.gap) {
                *best = Some(contact);
            }
        };
        if solid {
            let a = self.axis.0;
            let d = self.axis.1 - a;
            let nd = normal.dot(d);
            let t = if nd == 0.0 {
                0.0
            } else {
                ((level - normal.dot(a)) / nd).clamp(0., 1.)
            };
            let axis_point = a + t * d;
            let foot = axis_point + (level - normal.dot(axis_point)) * normal;
            if edges().all(|e| (e.1 - e.0).cross(foot - e.0).dot(normal) >= 0.0) {
                consider(axis_point, foot, 0.);
                return;
            }
        }
        for edge in edges() {
            let (a, b) = self.axis.closest_pair(edge);
            consider(a, b, if solid { 0. } else { rim });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Movement,
        config::{self, Config},
        walker::Walker,
        world::{Material, scene::Group},
    };

    fn shell(period: u32) -> Result<PreparedHorosphere> {
        Ok(config::Horosphere {
            ground_offset: [0.; 2],
            distance: 0.,
            rotation: [0., 90., 0.],
            edge_length: 0.45,
            faces: Some(config::Faces {
                collidable: None,
                opening_period: period,
                exterior: Some(Material::default()),
                interior: None,
            }),
            edges: None,
            fog: None,
            interior_distance: None,
        }
        .object()?
        .prepare())
    }

    fn advance(
        walker: &mut Walker,
        movement: Movement,
        object: &impl SceneObject,
        frame_seconds: f64,
    ) -> Result<()> {
        let frames = (movement.dt / frame_seconds).ceil() as usize;
        for _ in 0..frames {
            walker.advance(
                Movement {
                    dt: movement.dt / frames as f64,
                    ..movement
                },
                frame_seconds,
                |_, body, capsule, skin| {
                    let mut probe = Probe::new(capsule, skin);
                    object.visit(body.inverse()?, &mut probe)?;
                    Ok(probe.contacts)
                },
            )?;
        }
        Ok(())
    }

    #[test]
    fn fast_walk_hits_both_sides_of_a_solid_facet_and_passes_through_a_window() -> Result<()> {
        let shell = shell(0)?;
        let physics = config::physics::Physics {
            ground_friction: 10.,
            ..Default::default()
        };
        let mut settings = Config::load(crate::config::test_world_path())?.observer;
        settings.height = 0.02;
        settings.walk_speed = 0.8;
        let x_face = shell
            .in_view(Pose::identity())?
            .unwrap()
            .shape
            .facet_radius()
            .ln();
        let window = self::shell(2)?;
        for frame_seconds in [1. / 60., 1. / 30., 0.1] {
            for sign in [-1., 1.] {
                settings.spawn_ground = [x_face - sign * 0.2, 0.];
                let mut walker = Walker::new(settings, physics)?;
                advance(
                    &mut walker,
                    Movement {
                        walk: [sign, 0.],
                        dt: 0.9,
                        ..Default::default()
                    },
                    &shell,
                    frame_seconds,
                )?;
                let gap = sign * (x_face - walker.coordinates().position[0]);
                assert!(
                    gap > 0.0 && gap < 0.01,
                    "facet gap {gap} at dt={frame_seconds}"
                );
            }
            settings.spawn_ground = [-0.2, 0.];
            let mut walker = Walker::new(settings, physics)?;
            advance(
                &mut walker,
                Movement {
                    walk: [1., 0.],
                    dt: 0.8,
                    ..Default::default()
                },
                &window,
                frame_seconds,
            )?;
            assert!(walker.coordinates().position[0] > x_face + 0.2);
        }
        Ok(())
    }

    #[test]
    fn open_lattice_blocks_only_its_edge_rails() -> Result<()> {
        let mut config = Config::load(crate::config::test_world_path())?;
        let shell = &mut config.horospheres[0];
        shell.ground_offset = [0.; 2];
        shell.distance = 0.;
        shell.faces = None;
        shell.edges = Some(config::Edges {
            collidable: None,
            collision_width: None,
            width: 0.02,
            interior: Some(Material::default()),
            exterior: None,
        });
        let shape = shell.object()?;
        let spacing = f64::from(shape.spacing);
        // Chart seam midway between adjacent centers, on the facet hemisphere.
        let u = 0.5 * spacing;
        let h = (shape.facet_radius().powi(2) - u * u).sqrt();
        let center_at = |u: f64, h: f64| -> Result<Pose> {
            let w = (1. + u * u + h * h) / (2. * h);
            let z = (u * u + h * h - 1.) / (2. * h);
            let ground = Pose::at_ground([((u / h) / w).atanh(), 0.])?;
            ground.move_local([0., 0., z.asinh()], [0.; 3], 1.)
        };
        let shell = shape.prepare();
        for (u, h, hit) in [
            (u, h, true),
            (0., shape.facet_radius(), false),
            (u, h * 3., false),
        ] {
            let mut probe = Probe::new(
                Capsule {
                    height: 0.01,
                    radius: 0.0022,
                },
                0.,
            );
            shell.visit(center_at(u, h)?.inverse()?, &mut probe)?;
            assert_eq!(!probe.contacts.is_empty(), hit);
        }
        Ok(())
    }

    #[test]
    fn face_and_rail_contact_overrides_are_independent_of_their_materials() -> Result<()> {
        let mut config = Config::load(crate::config::test_world_path())?;
        let source = &mut config.horospheres[0];
        source.ground_offset = [0.; 2];
        source.distance = 0.;
        let mut faces = source.faces.unwrap();
        for (material, enabled) in [(None, true), (Some(Material::default()), false)] {
            faces.exterior = material;
            faces.interior = None;
            faces.collidable = Some(enabled);
            source.faces = Some(faces);
            let shape = source.object()?;
            let body =
                Pose::identity().move_local([0., 0., shape.facet_radius().ln()], [0.; 3], 1.)?;
            let mut probe = Probe::new(config.observer.capsule(), 0.0);
            shape.prepare().visit(body.inverse()?, &mut probe)?;
            assert_eq!(!probe.contacts.is_empty(), enabled);
        }
        source.faces = None;
        source.edges = Some(config::Edges {
            width: 0.001,
            collision_width: Some(2.0 * source.edge_length),
            collidable: Some(true),
            exterior: None,
            interior: None,
        });
        let shape = source.object()?;
        let body = Pose::identity().move_local([0., 0., shape.facet_radius().ln()], [0.; 3], 1.)?;
        let mut probe = Probe::new(config.observer.capsule(), 0.);
        shape.prepare().visit(body.inverse()?, &mut probe)?;
        assert!(!probe.contacts.is_empty());
        source.edges.as_mut().unwrap().collision_width = None;
        probe.contacts.clear();
        source
            .object()?
            .prepare()
            .visit(body.inverse()?, &mut probe)?;
        assert!(probe.contacts.is_empty());
        Ok(())
    }

    #[test]
    fn nested_tree_capsule_blocks_the_walker_and_has_a_finite_rounded_top() -> Result<()> {
        let tree = Group {
            pose: Pose::at_ground([0.75, 0.])?,
            interaction_radius: 0.35,
            children: vec![Group {
                pose: Pose::at_ground([-0.25, 0.])?,
                interaction_radius: 0.1,
                children: vec![Trunk {
                    root: [1., 0., 0., 0.],
                    shape: Capsule {
                        height: 0.1,
                        radius: 0.005,
                    },
                }],
            }],
        };
        let mut settings = Config::load(crate::config::test_world_path())?.observer;
        settings.height = 0.025;
        settings.walk_speed = 0.65;
        for frame_seconds in [1. / 60., 1. / 30., 0.1] {
            let mut walker = Walker::new(settings, Default::default())?;
            advance(
                &mut walker,
                Movement {
                    walk: [1., 0.],
                    dt: 1.5,
                    ..Default::default()
                },
                &tree,
                frame_seconds,
            )?;
            let x = walker.coordinates().position[0];
            assert!(
                (0.48..0.5).contains(&x),
                "walked to {x} at dt={frame_seconds}"
            );
        }
        for (z, expected) in [(0.109, true), (0.14, false)] {
            let center = Pose::at_ground([0.5, 0.])?.move_local([0., 0., z], [0.; 3], 1.)?;
            let mut probe = Probe::new(settings.capsule(), 0.0);
            tree.visit(center.inverse()?, &mut probe)?;
            assert_eq!(probe.contacts.len(), usize::from(expected));
            if let Some(hit) = probe.contacts.first() {
                assert!(hit.normal.z > 0.999);
            }
        }
        Ok(())
    }
}
