use super::Horosphere;
use crate::{
    config::{AmbientLight, Edges, Faces},
    gpu_tests::{TestScene, headless_library, snapshot},
    pose::Pose,
    projection,
    world::{self, InfinitePlane, Material, Object, SunLight},
};
use anyhow::{Result, ensure};
use ccgeom::{EmbeddedIsometry, Hyperbolic3};
use std::{collections::BTreeMap, f64::consts::PI};
use vecmat::complex::Complex;
use wgame::{
    gfx::{
        Camera,
        types::{Color, color},
    },
    glam::{DVec2, Vec3},
    image::ImageRead,
};

// Independent triangle-mesh reference for the procedural shell facets.
struct HexGrid {
    radius: f64,
    width: f64,
    columns: u32,
    rows: u32,
}

impl HexGrid {
    fn new(width: f64) -> Result<Self> {
        let radius = width / 3.0_f64.sqrt();

        // A facet lies on a hemisphere with heights from 1 to H = hypot(1, r)
        // across the hexagon. An eye below the shell gap has chart height < 1
        // and horizontal radius at most exp(-gap) * cosh(altitude) < 1.
        // A ray reaching H must hit on ascent within horizontal travel H. A lower
        // ray can travel at most another sqrt(H²-1) = r past its apex at height ≥ 1.
        let extent = 1.0 + radius.hypot(1.0) + radius;
        let columns = 2 * (extent / width).ceil() as u64 + 1;
        let rows = 2 * ((extent + radius) / (1.5 * radius)).ceil() as u64 + 1;
        // Four indexed triangles per hexagon. The shared vertex count is smaller.
        ensure!(
            columns <= u64::from(u32::MAX) / 12 / rows,
            "reference grid must fit indexed triangle buffers"
        );
        Ok(Self {
            radius,
            width,
            columns: columns as u32,
            rows: rows as u32,
        })
    }

    // Each boundary between rows is one zigzag of shared vertices. Adjacent
    // rows of hexagons are offset horizontally by half a hexagon width.
    fn stride(&self) -> u32 {
        2 * self.columns + 2
    }

    fn stagger(&self, row: u32) -> u32 {
        (row + self.rows / 2) % 2
    }

    fn vertex(&self, index: u32) -> [f64; 3] {
        let row = index / self.stride();
        let lane = index % self.stride();
        let x = f64::from(lane) - f64::from(self.columns);
        let y = 3.0 * (f64::from(row) - f64::from(self.rows / 2));
        let drop = if lane % 2 == self.stagger(row) {
            1.0
        } else {
            2.0
        };
        [0.5 * self.width * x, 0.5 * self.radius * (y - drop), 1.0]
    }

    fn face(&self, column: u32, row: u32) -> [u32; 6] {
        let lower = row * self.stride() + 2 * column + self.stagger(row);
        let upper = lower + self.stride();
        [lower + 1, lower + 2, upper + 2, upper + 1, upper, lower]
    }
}

#[test]
fn configured_side_length_and_rotation_set_the_world_geometry() -> Result<()> {
    let config: crate::config::Horosphere = toml::from_str(
        "ground_offset = [0,0]\ndistance = 0\nrotation = [0,90,-90]\nedge_length = 1.2",
    )?;
    let shell = config.object()?;
    let grid = HexGrid::new(shell.spacing.into())?;
    let [a, b, ..] = grid.face(0, 0);
    let space = ccgeom::Space3::<f64, -1>::unit();
    let point = |i| space.point_from_half_space(grid.vertex(i).into()).unwrap();
    assert!((space.distance(point(a), point(b)) - config.edge_length).abs() < 1e-6);
    // The hall's local +Z points along +X, and its local +X points along -Y.
    for (axis, expected) in [
        ([0., 0., 0., 1.], [0., 1., 0., 0.]),
        ([0., 1., 0., 0.], [0., 0., -1., 0.]),
    ] {
        let actual = shell.pose.apply_vector(axis);
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-12)
        );
    }
    Ok(())
}

#[test]
fn regular_shell_faces_share_edges_across_the_visible_disk() -> Result<()> {
    for width in [4.0, 0.25] {
        let grid = HexGrid::new(width)?;
        let xy = |index| {
            let [u, v, h] = grid.vertex(index);
            assert_eq!(h, 1.0);
            DVec2::new(u, v)
        };
        let tolerance = 1e-11;
        let mut edges = BTreeMap::new();
        let mut contains_origin = false;
        for row in 0..grid.rows {
            for column in 0..grid.columns {
                let face = grid.face(column, row);
                let center = face.map(xy).into_iter().sum::<DVec2>() / 6.0;
                let mut encloses_origin = true;
                for (&i, &j) in face.iter().zip(face.iter().cycle().skip(1)) {
                    let a = xy(i);
                    let side = xy(j) - a;
                    // Equal chart radii at h=1 put all corners on one hemisphere
                    // orthogonal to h=0, hence in the same geodesic plane.
                    assert!((a.distance(center) - grid.radius).abs() < tolerance);
                    assert!((side.length() - grid.radius).abs() < tolerance);
                    assert!(side.perp_dot(center - a) > 0.0);
                    encloses_origin &= side.perp_dot(-a) >= -tolerance;
                    let (count, winding) = edges.entry((i.min(j), i.max(j))).or_insert((0, 0));
                    *count += 1;
                    *winding += if i < j { 1 } else { -1 };
                }
                contains_origin |= encloses_origin;
            }
        }
        assert!(contains_origin);
        let visible_radius = 1.0 + 1.0_f64.hypot(grid.radius) + grid.radius;
        for ((i, j), (count, winding)) in edges {
            if count == 2 {
                assert_eq!(winding, 0, "shared edges must have opposite winding");
            } else {
                assert_eq!(count, 1);
                let a = xy(i);
                let side = xy(j) - a;
                let t = (-a.dot(side) / side.length_squared()).clamp(0.0, 1.0);
                assert!((a + t * side).length() >= visible_radius - tolerance);
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn exterior_mesh_and_two_sided_shader_match_independently_rasterized_facets() -> Result<()> {
    let library = headless_library()?;
    let grid = HexGrid::new(0.5)?;
    let vertices: Vec<_> = (0..grid.stride() * (grid.rows + 1))
        .map(|i| (grid.vertex(i), [1.0; 3]))
        .collect();
    let mut indices = Vec::new();
    for row in 0..grid.rows {
        for col in 0..grid.columns {
            let [a, b, c, d, e, f] = grid.face(col, row);
            indices.extend([a, b, c, a, c, d, a, d, e, a, e, f]);
        }
    }
    let pose = Pose::identity().move_local([1.0, -0.9, 0.6], [0.4, -0.6, 0.3], 1.0)?;
    let material = Material {
        reflection: [0.85; 3],
        transmission: [0.17; 3],
        emission: [0.035; 3],
        ..Material::default()
    };
    let mut horosphere = Horosphere {
        interior_distance: Some(2.0),
        fog: Default::default(),
        spacing: grid.width as f32,
        pose,
        faces: Some(Faces {
            collidable: None,
            opening_period: 0,
            exterior: Some(material),
            interior: None,
        }),
        edges: None,
    };
    let reference = TestScene {
        meshes: vec![Object {
            shape: world::mesh(&library, &vertices, &indices)?,
            pose,
            material,
        }],
        ..TestScene::default()
    };
    let sun = SunLight {
        glow_rect: None,
        pose: pose.move_local([0.2, 0.3, -0.7], [0.5, 0.4, 0.0], 1.0)?,
        surface_radiance: [0.8, 0.5, 0.2],
        scattering_radiance: [0.0; 3],
        ambient: crate::config::SunAmbient {
            color: [0.0; 3],
            response_factor: 1.0,
            response_exponent: 1.0,
        },
    };
    let shader = projection::shader(&library, &[sun], AmbientLight { night: [0.0; 3] }, None)?;
    let size = (97, 73);
    let camera = Camera::new(library.state(), projection::camera_matrix(size, 1.0, 0.005));
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    for yaw in [0.0, 0.25] {
        let eye = pose.move_local([0.1, 0.05, -0.72], [0.0, PI + yaw, 0.0], 1.0)?;
        let a = snapshot(&mut target, &camera, &reference.prepare(eye, &shader)?)?;
        assert!(a.data().iter().filter(|p| p.r.to_f32() > 0.02).count() > 400);
        for interior in [None, Some(Material::emissive([1.; 3]))] {
            horosphere.faces.as_mut().unwrap().interior = interior;
            let shell_scene = TestScene {
                horospheres: vec![horosphere.prepare()],
                ..TestScene::default()
            };
            let b = snapshot(&mut target, &camera, &shell_scene.prepare(eye, &shader)?)?;
            let differing = a
                .data()
                .iter()
                .zip(b.data())
                .filter(|(old, new)| (old.r.to_f32() - new.r.to_f32()).abs() > 0.012)
                .count();
            assert!(
                differing <= 4,
                "{differing} mismatched pixels at yaw {yaw}, interior {interior:?}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn shell_openings_depth_sidedness_and_ambient_are_independent() -> Result<()> {
    let library = headless_library()?;
    let size = (33, 33);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let camera = Camera::new(library.state(), projection::camera_matrix(size, 0.5, 0.005));
    let shader = projection::shader(
        &library,
        &[],
        AmbientLight {
            night: [0.5, 1.0, 0.25],
        },
        None,
    )?;
    let ground = Pose::identity().move_local([1.7, -0.4, 0.15], [-PI / 2.0, 0.0, 0.3], 1.0)?;
    let red = Material::emissive([1.0, 0.0, 0.0]);
    let white = Material {
        reflection: [1.0; 3],
        ..Material::default()
    };
    let ambient_only = Material {
        ambient: [0.25, 0.5, 0.0],
        ..Material::default()
    };
    let shell = |period, material| Horosphere {
        interior_distance: Some(2.0),
        fog: Default::default(),
        spacing: 1.0,
        pose: ground,
        faces: Some(Faces {
            collidable: None,
            opening_period: period,
            exterior: Some(material),
            interior: if period > 0 { Some(material) } else { None },
        }),
        edges: None,
    };
    let mut center = |horosphere: Horosphere, eye: Pose, plane: Option<f64>| -> Result<_> {
        let mut objects = TestScene {
            horospheres: vec![horosphere.prepare()],
            ..TestScene::default()
        };
        if let Some(d) = plane {
            objects.planes.push(Object {
                shape: InfinitePlane,
                pose: eye.move_local([0.0, 0.0, -d], [0.0; 3], 1.0)?,

                material: Material::emissive([0.0, 1.0, 0.0]),
            });
        }
        let pixels = snapshot(&mut target, &camera, &objects.prepare(eye, &shader)?)?;
        Ok(pixels.data()[16 * 33 + 16])
    };
    let outside_h = 0.7_f64;
    let above = |h: f64, angle| ground.move_local([0.0, 0.0, h.ln()], [0.0, angle, 0.0], 1.0);
    let outside = above(outside_h, PI)?;
    let inside = above(1.6, 0.0)?;
    assert_eq!(
        center(shell(0, red), outside, None)?,
        color::RED.to_rgba_f16()
    );
    assert_eq!(
        center(shell(0, red), inside, None)?,
        color::BLACK.to_rgba_f16()
    );
    assert_eq!(
        center(shell(0, white), outside, None)?,
        color::BLACK.to_rgba_f16()
    );
    assert_eq!(
        center(shell(3, red), inside, None)?,
        color::BLACK.to_rgba_f16()
    );
    // Move vertically above cells far from the chart origin and across negative
    // rows. Recentring the GPU chart must preserve the periodic window pattern.
    for (q, row, expected) in [
        (24., -33., color::BLACK),
        (25., -33., color::RED),
        (24., -32., color::RED),
    ] {
        let uv = Complex::new(q + 0.5 * row, 0.5 * 3.0_f64.sqrt() * row);
        let shift = EmbeddedIsometry::from_moebius(Hyperbolic3::horosphere(uv)).unwrap();
        let eye = ground.chain(&Pose::from_isometry(shift)?)?.move_local(
            [0.0, 0.0, 1.6_f64.ln()],
            [0.0; 3],
            1.0,
        )?;
        assert_eq!(center(shell(3, red), eye, None)?, expected.to_rgba_f16());
    }

    // Aim at the apex of axial cell (q,0); in the chart the ray is a circle
    // centered on h=0. It first crosses the hole in (0,0).
    let facet_h = (4.0_f64 / 3.0).sqrt();
    let aim = |h: f64, q: f64| {
        let c = (q * q + facet_h * facet_h - h * h) / (2.0 * q);
        above(h, (-h).atan2(-c))
    };
    let eye = aim(outside_h, 2.0)?;
    let mut gated = shell(3, red);
    for (range, expected_red) in [(None, 0.), (Some(0.2), 8. / 9.), (Some(0.5), 1.)] {
        gated.interior_distance = range;
        let p = center(gated, eye, None)?;
        assert!((p.r.to_f32() - expected_red).abs() < 0.006);
        assert_eq!((p.g.to_f32(), p.b.to_f32()), (0., 0.));
    }
    gated.interior_distance = None;
    assert_eq!(center(gated, outside, None)?, color::BLACK.to_rgba_f16());
    assert_eq!(center(gated, inside, None)?, color::BLACK.to_rgba_f16());
    let far = (1.0 + (4.0 + (facet_h - outside_h).powi(2)) / (2.0 * outside_h * facet_h)).acosh();
    assert_eq!(
        center(shell(3, red), eye, Some(far - 0.02))?,
        color::GREEN.to_rgba_f16()
    );
    assert_eq!(
        center(shell(3, red), eye, Some(far + 0.02))?,
        color::RED.to_rgba_f16()
    );
    assert_eq!(
        center(shell(3, red), aim(outside_h, 3.0)?, None)?,
        color::BLACK.to_rgba_f16()
    );
    for (period, eye) in [(0, outside), (3, aim(1.6, 1.0)?)] {
        let p = center(shell(period, ambient_only), eye, None)?;
        let actual = Vec3::new(p.r.to_f32(), p.g.to_f32(), p.b.to_f32());
        assert!(
            actual.abs_diff_eq(Vec3::new(0.125, 0.5, 0.0), 0.004),
            "{actual}"
        );
    }
    let blue = Material::emissive([0.0, 0.0, 1.0]);
    let green = Material::emissive([0.0, 1.0, 0.0]);
    let yellow = Material::emissive([1.0, 1.0, 0.0]);
    let mut parts = Horosphere {
        interior_distance: Some(2.0),
        fog: Default::default(),
        spacing: 1.0,
        pose: ground,
        faces: Some(Faces {
            collidable: None,
            opening_period: 0,
            exterior: Some(red),
            interior: Some(blue),
        }),
        edges: Some(Edges {
            collidable: None,
            collision_width: None,
            width: 0.08,
            exterior: Some(green),
            interior: Some(yellow),
        }),
    };
    let eye_at = |x, h: f64, pitch| -> Result<Pose> {
        let shift =
            EmbeddedIsometry::from_moebius(Hyperbolic3::horosphere(Complex::new(x, 0.0))).unwrap();
        ground.chain(&Pose::from_isometry(shift)?)?.move_local(
            [0.0, 0.0, h.ln()],
            [0.0, pitch, 0.0],
            1.0,
        )
    };
    // Keep looking at the solid exterior of cell (-1,0) as the eye crosses
    // the rebase boundary. Its index plus the opening phase goes from 2 to -1.
    for eye_x in [-0.51, -0.49] {
        let dx = -1.0 - eye_x;
        let pitch =
            (-2.0 * outside_h * dx).atan2(outside_h * outside_h - dx * dx - facet_h * facet_h);
        let eye = eye_at(eye_x, outside_h, pitch)?;
        for interior in [None, Some(blue)] {
            let mut hall = shell(3, red);
            hall.faces.as_mut().unwrap().interior = interior;
            assert_eq!(
                center(hall, eye, None)?,
                color::RED.to_rgba_f16(),
                "eye x={eye_x}, interior={interior:?}"
            );
        }
    }
    // A vertical ray at chart x just inside the right edge of cell (0,0).
    let rim_out = eye_at(0.48, outside_h, PI)?;
    let rim_in = eye_at(0.48, 1.6, 0.0)?;
    assert_eq!(center(parts, outside, None)?, color::RED.to_rgba_f16());
    assert_eq!(center(parts, inside, None)?, color::BLUE.to_rgba_f16());
    assert_eq!(center(parts, rim_out, None)?, color::GREEN.to_rgba_f16());
    assert_eq!(center(parts, rim_in, None)?, color::YELLOW.to_rgba_f16());
    parts.edges.as_mut().unwrap().width = 0.01;
    assert_eq!(center(parts, rim_in, None)?, color::BLUE.to_rgba_f16());
    parts.edges.as_mut().unwrap().width = 0.08;
    parts.faces.as_mut().unwrap().opening_period = 3;
    assert_eq!(center(parts, inside, None)?, color::BLACK.to_rgba_f16());
    assert_eq!(center(parts, rim_in, None)?, color::YELLOW.to_rgba_f16());
    // The far solid facet is viewed from its interior through the near opening.
    assert_eq!(center(parts, eye, None)?, color::BLUE.to_rgba_f16());
    parts.faces = None;
    assert_eq!(center(parts, inside, None)?, color::BLACK.to_rgba_f16());
    assert_eq!(center(parts, rim_in, None)?, color::YELLOW.to_rgba_f16());
    parts.edges.as_mut().unwrap().interior = None;
    assert_eq!(center(parts, rim_in, None)?, color::BLACK.to_rgba_f16());
    parts.edges = None;
    assert_eq!(center(parts, rim_out, None)?, color::BLACK.to_rgba_f16());
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn interior_fog_obeys_beer_lambert_through_openings_without_suns() -> Result<()> {
    let library = headless_library()?;
    let size = (65, 65);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let shader = projection::shader(&library, &[], AmbientLight { night: [0.5; 3] }, None)?;
    let blue = Material::emissive([0., 0., 1.]);
    let mut hall = Horosphere {
        pose: Pose::identity(),
        spacing: 1.0,
        interior_distance: Some(2.0),
        fog: crate::config::HorosphereFog {
            density: 0.6,
            ..Default::default()
        },
        faces: Some(Faces {
            collidable: None,
            opening_period: 2,
            exterior: Some(blue),
            interior: Some(Material {
                emission: [1., 0., 0.],
                ambient: [0., 0., 1.],
                ..Material::default()
            }),
        }),
        edges: Some(Edges {
            collidable: None,
            collision_width: None,
            width: 0.1,
            exterior: None,
            interior: Some(Material::emissive([0., 1., 0.])),
        }),
    };
    let eye = |h: f64, angle| Pose::identity().move_local([0., 0., h.ln()], [0., angle, 0.], 1.);
    let mut render =
        |shells: Vec<Horosphere>, eye: Pose, plane: Option<f64>, fov| -> Result<Vec3> {
            let camera = Camera::new(library.state(), projection::camera_matrix(size, fov, 0.005));
            let mut objects = TestScene {
                horospheres: shells.into_iter().map(Horosphere::prepare).collect(),
                ..TestScene::default()
            };
            if let Some(d) = plane {
                objects.planes.push(Object {
                    shape: InfinitePlane,
                    pose: eye.move_local([0., 0., -d], [0.; 3], 1.)?,
                    material: blue,
                });
            }
            let frame = snapshot(&mut target, &camera, &objects.prepare(eye, &shader)?)?;
            let pixel = frame.data()[32 * 65 + 32];
            Ok(Vec3::new(
                pixel.r.to_f32(),
                pixel.g.to_f32(),
                pixel.b.to_f32(),
            ))
        };
    // Independent area integration: the hyperbolic area element on the facet
    // hemisphere is proportional to du dv / h^3. Sample a twelfth of the hexagon.
    let rim_fraction = |width: f64| {
        let r2: f64 = 1.0 / 3.0;
        let band = (0.5 * width).sinh() * ((1.0 + 0.25 * r2) / (1.0 + r2)).sqrt();
        let (mut rim, mut total) = (0., 0.);
        for i in 0..256 {
            let x = 0.5 * ((i as f64 + 0.5) / 256.).sqrt();
            for j in 0..256 {
                let y = x * (j as f64 + 0.5) / (3.0_f64.sqrt() * 256.);
                let h = (1.0 + r2 - x * x - y * y).sqrt();
                let area = h.powi(-3);
                total += area;
                if 0.5 - x <= h * band {
                    rim += area;
                }
            }
        }
        (rim / total) as f32
    };
    let compare = |actual: Vec3, expected: Vec3| {
        assert!(
            actual.abs_diff_eq(expected, 0.006),
            "{actual} vs {expected}"
        );
    };
    let boundary = hall.facet_radius();
    let inside = eye(boundary * 1.6, PI)?;
    for width in [0.1, 0.2] {
        hall.edges.as_mut().unwrap().width = width;
        let rim = rim_fraction(width);
        let mean = Vec3::new(0.75 * (1. - rim), rim, 0.);
        // Beyond the detail cutoff, the doorway has the same radiance as the
        // optically thick hall. It still lies behind foreground geometry.
        let distant = eye((-2.5_f64).exp(), PI)?;
        compare(render(vec![hall], distant, Some(4.), 0.8)?, mean);
        compare(render(vec![hall], distant, Some(1.), 0.8)?, Vec3::Z);
        for shift in [0., 0.012, -0.008] {
            let moved = inside.move_local([shift, 0., 0.], [0., shift, 0.], 1.)?;
            compare(render(vec![hall], moved, None, 0.8)?, mean);
        }
    }
    hall.edges = None;
    let mean = 0.75 * Vec3::X;
    // Straddle the reference horoball's cutoff more closely than f32 resolves.
    // The blue plane is one radius of travel past the tangent fog boundary.
    let fog_only = Horosphere {
        faces: None,
        ..hall
    };
    let transmission = (-hall.fog.density).exp();
    for (offset, doorway_color, fog_color) in [
        (
            -1e-9,
            mean.lerp(Vec3::Z, transmission),
            Vec3::Z * transmission,
        ),
        (1e-9, mean, Vec3::Z),
    ] {
        let distance = hall.interior_distance.unwrap() + offset;
        let view = eye((-distance).exp(), PI)?;
        let depth = distance + boundary.ln() + 1.0;
        compare(render(vec![hall], view, Some(depth), 0.8)?, doorway_color);
        // With no faces to occlude the plane, fog switching off is directly observable.
        compare(render(vec![fog_only], view, Some(depth), 0.8)?, fog_color);
    }
    // The fine-lattice analytic fallback also fills a distant shell whose
    // only authored surface is inside, even with volumetric fog turned off.
    let mut fine = hall;
    fine.spacing = 0.01;
    fine.fog.density = 0.;
    fine.faces.as_mut().unwrap().exterior = None;
    let distant = eye((-2.5_f64).exp(), PI)?;
    compare(render(vec![fine], distant, Some(4.), 0.8)?, mean);
    fine.faces.as_mut().unwrap().interior = Some(Material::default());
    compare(render(vec![fine], distant, Some(4.), 0.8)?, Vec3::ZERO);
    fine.interior_distance = None;
    compare(render(vec![fine], distant, Some(4.), 0.8)?, Vec3::Z);
    // Enter through a missing face at d=0.5. A blue plane in front is clear.
    // The one at d=1.5 receives exactly one curvature radius of attenuation.
    let outside = eye(boundary * (-0.5_f64).exp(), PI)?;
    compare(render(vec![hall], outside, Some(0.25), 1.)?, Vec3::Z);
    for density in [0., 0.15, 0.6, 1.5] {
        hall.fog.density = density;
        for fov in [0.35, 1.0] {
            compare(
                render(vec![hall], outside, Some(1.5), fov)?,
                mean.lerp(Vec3::Z, (-density).exp()),
            );
        }
    }
    // Looking out through a window only integrates up to the exit. Moving the
    // backdrop farther away adds no fog. Looking away from the volume adds none.
    let outside_view = eye(boundary * 0.8_f64.exp(), 0.)?;
    for d in [1.1, 2.5] {
        compare(
            render(vec![hall], outside_view, Some(d), 0.8)?,
            mean.lerp(Vec3::Z, (-0.8 * hall.fog.density).exp()),
        );
    }
    compare(
        render(vec![hall], eye(boundary * 0.5, 0.)?, Some(1.), 0.8)?,
        Vec3::Z,
    );

    // Coincident volumes add extinction and mix their sources in density ratio.
    let mut green = hall;
    green.fog.density = 0.5;
    green.faces.as_mut().unwrap().interior = Some(Material::emissive([0., 1., 0.]));
    let mixed = 0.75 * Vec3::new(0.75, 0.25, 0.);
    for shells in [vec![hall, green], vec![green, hall]] {
        compare(
            render(shells, outside, Some(1.5), 1.)?,
            mixed.lerp(Vec3::Z, (-2.0_f32).exp()),
        );
    }

    // The integral of smoothstep(u) from zero to u is u³ - u⁴/2.
    hall.fog.start_distance = 1.;
    hall.fog.transition_width = 2.;
    let optical_depth = |d: f64| {
        let u = ((d - 1.) / 2.).clamp(0., 1.);
        f64::from(hall.fog.density) * (2. * u.powi(3) * (1. - 0.5 * u) + (d - 3.).max(0.))
    };
    for d in [0.5, 1.0, 1.2, 2.0, 2.8, 3.0, 3.4] {
        compare(
            render(vec![hall], inside, Some(d), 0.6)?,
            mean.lerp(Vec3::Z, (-optical_depth(d)).exp() as f32),
        );
    }
    // Enter halfway through the transition. The clear distance is measured
    // from the eye even when the first part of the ray runs outside the shell.
    let entry: f64 = 1.5;
    let doorway = eye(boundary * (-entry).exp(), PI)?;
    let t = (optical_depth(entry) - optical_depth(2.5)).exp() as f32;
    compare(
        render(vec![hall], doorway, Some(2.5), 1.)?,
        mean.lerp(Vec3::Z, t),
    );
    // Leave halfway through the ramp. Empty space beyond the exit stays clear.
    let exit = 1.8;
    let looking_out = eye(boundary * f64::exp(exit), 0.)?;
    compare(
        render(vec![hall], looking_out, Some(3.4), 1.)?,
        mean.lerp(Vec3::Z, (-optical_depth(exit)).exp() as f32),
    );
    let mut sharp = hall;
    sharp.fog.transition_width = 0.;
    compare(render(vec![sharp], inside, Some(0.8), 1.)?, Vec3::Z);
    compare(
        render(vec![sharp], inside, Some(2.), 1.)?,
        mean.lerp(Vec3::Z, (-sharp.fog.density).exp()),
    );

    // A numerical transport reference for two different, overlapping ramps.
    green.fog.start_distance = 0.3;
    green.fog.transition_width = 2.2;
    let mut expected = Vec3::Z;
    let step = 3.5 / 4096.;
    for i in (0..4096).rev() {
        let d = (i as f32 + 0.5) * step;
        let local = |fog: crate::config::HorosphereFog| {
            let u = ((d - fog.start_distance) / fog.transition_width).clamp(0., 1.);
            fog.density * u * u * (3. - 2. * u)
        };
        let (red, green) = (local(hall.fog), local(green.fog));
        let density = red + green;
        if density > 0. {
            let source = 0.75 * Vec3::new(red, green, 0.) / density;
            expected = source.lerp(expected, (-step * density).exp());
        }
    }
    for shells in [vec![green, hall], vec![hall, green]] {
        compare(render(shells, inside, Some(3.5), 1.)?, expected);
    }
    Ok(())
}
