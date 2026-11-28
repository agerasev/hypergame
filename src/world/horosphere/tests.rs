use super::Horosphere;
use crate::{
    config::{AmbientLight, Edges, Faces},
    gpu_tests::{headless_library, snapshot},
    pose::Pose,
    projection,
    world::{self, InfinitePlane, Material, Object, Objects, Sun},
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
fn sky_shell_matches_independently_rasterized_facets() -> Result<()> {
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
    let horosphere = Horosphere {
        spacing: grid.width as f32,
        pose,
        faces: Some(Faces {
            opening_period: 0,
            exterior: Some(material),
            interior: None,
        }),
        edges: None,
    };
    let reference = Objects {
        meshes: vec![Object {
            shape: world::mesh(&library, &vertices, &indices)?,
            pose,
            material,
        }],
        ..Objects::default()
    };
    let analytic = Objects {
        horospheres: vec![horosphere],
        ..Objects::default()
    };
    let sun = Sun {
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
        let a = snapshot(
            &mut target,
            &camera,
            &projection::prepare(&reference, eye, &shader)?,
        )?;
        let b = snapshot(
            &mut target,
            &camera,
            &projection::prepare(&analytic, eye, &shader)?,
        )?;
        let mut differing = 0;
        let mut visible = 0;
        for (old, new) in a.data().iter().zip(b.data()) {
            visible += usize::from(old.r.to_f32() > 0.02);
            if (old.r.to_f32() - new.r.to_f32()).abs() > 0.012 {
                differing += 1;
            }
        }
        assert!(visible > 400);
        assert!(differing <= 4, "{differing} mismatched pixels at yaw {yaw}");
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
        spacing: 1.0,
        pose: ground,
        faces: Some(Faces {
            opening_period: period,
            exterior: Some(material),
            interior: if period > 0 { Some(material) } else { None },
        }),
        edges: None,
    };
    let mut center = |horosphere, eye: Pose, plane: Option<f64>| -> Result<_> {
        let mut objects = Objects {
            horospheres: vec![horosphere],
            ..Objects::default()
        };
        if let Some(d) = plane {
            objects.planes.push(Object {
                shape: InfinitePlane,
                pose: eye.move_local([0.0, 0.0, -d], [0.0; 3], 1.0)?,

                material: Material::emissive([0.0, 1.0, 0.0]),
            });
        }
        let pixels = snapshot(
            &mut target,
            &camera,
            &projection::prepare(&objects, eye, &shader)?,
        )?;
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
        spacing: 1.0,
        pose: ground,
        faces: Some(Faces {
            opening_period: 0,
            exterior: Some(red),
            interior: Some(blue),
        }),
        edges: Some(Edges {
            width: 0.08,
            exterior: Some(green),
            interior: Some(yellow),
        }),
    };
    // A vertical ray at chart x just inside the right edge of cell (0,0).
    let vertical = |x, h: f64, pitch| -> Result<Pose> {
        let shift =
            EmbeddedIsometry::from_moebius(Hyperbolic3::horosphere(Complex::new(x, 0.0))).unwrap();
        ground.chain(&Pose::from_isometry(shift)?)?.move_local(
            [0.0, 0.0, h.ln()],
            [0.0, pitch, 0.0],
            1.0,
        )
    };
    let rim_out = vertical(0.48, outside_h, PI)?;
    let rim_in = vertical(0.48, 1.6, 0.0)?;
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
