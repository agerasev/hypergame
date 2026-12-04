#[cfg(not(debug_assertions))]
mod performance;

use crate::{
    config::{AmbientLight, SunAmbient, test_world_path},
    pose::Pose,
    projection::{self, Drawing},
    world::{self, InfinitePlane, Material, Object, SunLight},
};
use anyhow::Result;
use futures::executor::block_on;
use std::f64::consts::{FRAC_PI_2, PI};
use wgame::{
    Library,
    gfx::{
        Camera, Graphics, Target,
        types::{Color, color},
    },
    glam::Vec3,
    half::f16,
    image::{Image, ImageRead},
    prelude::Transformable,
    rgb::Rgba,
    texture::RenderTexture,
};

/// Independent primitive scenes for probing the renderer.
#[derive(Default)]
pub(crate) struct TestScene {
    pub planes: Vec<Object<InfinitePlane>>,
    pub meshes: Vec<Object<wgame::shapes::Polygon>>,
    pub horospheres: Vec<world::horosphere::PreparedHorosphere>,
    pub tiles: Vec<std::rc::Rc<world::GroundTile>>,
}

impl TestScene {
    pub fn prepare(&self, camera: Pose, shader: &projection::Shader) -> Result<Drawing> {
        projection::prepare_surfaces(
            &self.planes,
            &self.meshes,
            &self.horospheres,
            &self.tiles,
            camera,
            shader,
        )
    }
}

const NO_AMBIENT: AmbientLight = AmbientLight { night: [0.0; 3] };

fn plane_light(pose: Pose, surface_radiance: [f32; 3], scattering_radiance: [f32; 3]) -> SunLight {
    SunLight {
        glow_rect: None,
        pose,
        surface_radiance,
        scattering_radiance,
        ambient: SunAmbient {
            color: [0.0; 3],
            response_factor: 1.0,
            response_exponent: 1.0,
        },
    }
}

pub(crate) fn headless_library() -> Result<Library> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("Adapter: {:?}", adapter.get_info());
    let (device, queue) = block_on(adapter.request_device(&Default::default()))?;
    // Wgame decodes sRGB readback to linear RGB, so the probes can compare radiance directly.
    let graphics = Graphics::new(adapter, device, queue, wgpu::TextureFormat::Rgba8UnormSrgb);
    Ok(Library::new(&graphics))
}

// The renderer looks along local -Z. A level game observer looks along +Y with +Z up.
fn eye_at(foot: Pose, height: f64, pitch: f64) -> Result<Pose> {
    foot.move_local([0.0, 0.0, height], [FRAC_PI_2 + pitch, 0.0, 0.0], 1.0)
}

pub(crate) fn snapshot(
    target: &mut RenderTexture,
    camera: &Camera,
    drawing: &Drawing,
) -> Result<Image<Rgba<f16>>> {
    target.clear(color::BLACK);
    drawing.draw(target, camera);
    let submission = target.submit();
    target.state().device().poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(std::time::Duration::from_secs(30)),
    })?;
    Ok(block_on(target.readback())?)
}

#[test]
#[ignore = "requires a graphics adapter"]
fn moved_camera_sees_depth_ordered_triangles_in_a_distant_world_frame() -> Result<()> {
    let library = headless_library()?;
    let size = (64, 64);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let projection_camera =
        Camera::new(library.state(), projection::camera_matrix(size, 1.0, 0.005));
    let shader = projection::shader(&library, &[], NO_AMBIENT, None)?;

    // At local chart height 1, all three corners have the same horizontal
    // radius, hence the same embedded Z. Translating along -Z scales all
    // half-space coordinates by 1/2 (near) or 1/3 (far).
    let triangle = |radius, tint| {
        world::mesh(
            &library,
            &[
                [-0.8 * radius, -0.6 * radius, 1.0],
                [0.8 * radius, -0.6 * radius, 1.0],
                [0.0, radius, 1.0],
            ]
            .map(|point| (point, tint)),
            &[0, 1, 2],
        )
    };
    let near = triangle(0.3, [1.0, 0.0, 0.0])?;
    let far = triangle(1.0, [0.0, 0.0, 1.0])?;
    let identity = Pose::identity();
    for world_offset in [0.0, 20.0] {
        let foot = identity.move_local([world_offset, 0.0, 0.0], [0.0; 3], 1.0)?;
        let frame = eye_at(foot, 0.0, 0.0)?;
        // Draw the red foreground first so a painter's-order renderer would
        // incorrectly show the blue background triangle at the red probe.
        let mut objects = TestScene {
            meshes: vec![
                Object {
                    shape: near.clone(),

                    material: Material::emissive([1.0; 3]),
                    pose: frame.move_local([0.0, 0.0, -2_f64.ln()], [0.0; 3], 1.0)?,
                },
                Object {
                    shape: far.clone(),

                    material: Material::emissive([1.0; 3]),
                    pose: frame.move_local([0.0, 0.0, -3_f64.ln()], [0.0; 3], 1.0)?,
                },
            ],
            ..TestScene::default()
        };

        // With tan(half-FOV)=1, screen x is 32*(1+X/-Z). Moving the
        // camera by d replaces X with cosh(d)*X-sinh(d)*W. The chosen
        // pixel centres lie well inside the red, blue and uncovered regions.
        // Rolling by a quarter turn maps pixel (x, y) to (63-y, x).
        for (dx, roll, red, blue, black) in [
            (0.0, 0.0, (32, 32), (32, 12), (16, 30)),
            (0.28, 0.0, (16, 30), (18, 10), (36, 30)),
            (
                0.28,
                std::f64::consts::FRAC_PI_2,
                (33, 16),
                (53, 18),
                (33, 36),
            ),
        ] {
            let camera = frame.move_local([dx, 0.0, 0.0], [0.0, 0.0, roll], 1.0)?;
            let drawing = objects.prepare(camera, &shader)?;
            let image = snapshot(&mut target, &projection_camera, &drawing)?;
            for ((x, y), expected) in [
                (red, color::RED),
                (blue, color::BLUE),
                (black, color::BLACK),
            ] {
                assert_eq!(
                    image.data()[y * size.0 as usize + x],
                    expected.to_rgba_f16(),
                    "pixel ({x}, {y}) with world offset {world_offset}, camera shift {dx}, roll {roll}"
                );
            }
        }

        // The triangle faces cross the optical axis at about 0.65 and 0.75
        // curvature radii. The intermediate plane must occlude only the far face.
        objects.planes.push(Object {
            shape: InfinitePlane,

            pose: frame.move_local([0.0, 0.0, -0.7], [0.0; 3], 1.0)?,
            material: Material::emissive([0.0, 1.0, 0.0]),
        });
        let drawing = objects.prepare(frame, &shader)?;
        let image = snapshot(&mut target, &projection_camera, &drawing)?;
        for (y, expected) in [(32, color::RED), (12, color::GREEN)] {
            assert_eq!(
                image.data()[y * size.0 as usize + 32],
                expected.to_rgba_f16(),
                "plane between triangles at pixel (32, {y}) with world offset {world_offset}"
            );
        }
        // Growth scales the local mesh about its root before the hyperbolic pose.
        objects.meshes[0].shape = near.scale(0.5);
        let smaller = objects.prepare(frame, &shader)?;
        let smaller = snapshot(&mut target, &projection_camera, &smaller)?;
        let red_area = |frame: &Image<Rgba<f16>>| {
            frame
                .data()
                .iter()
                .filter(|&&pixel| pixel == color::RED.to_rgba_f16())
                .count()
        };
        assert_eq!(smaller.data()[32 * 64 + 32], color::RED.to_rgba_f16());
        assert!(red_area(&smaller) * 2 < red_area(&image));
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn queued_tile_drawings_match_global_meshes_and_planes_from_each_camera() -> Result<()> {
    use crate::{atmosphere::Atmosphere, world::GroundTile};
    use std::rc::Rc;

    let library = headless_library()?;
    let size = (96, 96);
    let target = || library.texturing().render_texture(size, Default::default());
    let projection = projection::camera_matrix(size, 0.85, 0.005);
    let camera = Camera::new(library.state(), projection);
    let ground = Pose::identity().move_local([12.0, 0.0, 0.0], [0.0, 0.0, 0.3], 1.0)?;
    let shader = projection::shader(
        &library,
        &[
            plane_light(
                ground.move_local([0.0, 0.0, 1.1], [0.0; 3], 1.0)?,
                [0.7, 0.9, 0.6],
                [0.2, 0.5, 0.6],
            ),
            plane_light(
                ground.move_local([0.7, 0.3, 1.8], [0.0; 3], 1.0)?,
                [0.4, 0.15, 0.0],
                [0.1, 0.0, 0.02],
            ),
        ],
        AmbientLight { night: [0.15; 3] },
        Some(Atmosphere {
            ground,
            height: 0.6,
            background: [0.01; 3],
        }),
    )?;
    let triangle = world::mesh_with_normals(
        &library,
        &[
            ([-0.13, -0.11, 1.0], [0.9, 0.8, 0.7]),
            ([0.13, -0.11, 1.0], [0.8, 0.7, 0.9]),
            ([0.0, 0.16, 1.0], [0.7, 0.9, 0.8]),
        ],
        &[0, 1, 2],
        |[_, x, _, _]| Vec3::new(x as f32, 0.7, 1.0),
    )?;
    let diamond = world::mesh(
        &library,
        &[
            [-0.12, 0.0, 1.0],
            [0.0, -0.14, 1.0],
            [0.12, 0.0, 1.0],
            [0.0, 0.14, 1.0],
        ]
        .map(|point| (point, [1.0; 3])),
        &[0, 1, 2, 0, 2, 3],
    )?;
    let object = |shape: &wgame::shapes::Polygon, position, yaw, scale, emission| -> Result<_> {
        Ok(Object {
            shape: shape.scale(scale),

            // The raw chart triangles face their local Z axis. Stand them upright.
            pose: Pose::identity()
                .move_local(position, [0.0, 0.0, yaw], 1.0)?
                .move_local([0.0; 3], [FRAC_PI_2, 0.0, 0.0], 1.0)?,
            material: Material {
                ambient: [0.45, 0.41, 0.37],
                reflection: [0.42, 0.33, 0.21],
                transmission: [0.03, 0.08, 0.16],
                emission,
            },
        })
    };
    let star = |yaw, emission| -> Result<_> {
        Ok(Object {
            shape: InfinitePlane,

            pose: Pose::identity()
                .move_local([0.0; 3], [0.48, 0.0, yaw], 1.0)?
                .move_local([0.0, 2.5, 0.0], [FRAC_PI_2, 0.0, 0.0], 1.0)?,
            // The star reflects direct light and emits its own color.
            material: Material {
                reflection: [0.3; 3],
                ..Material::emissive(emission)
            },
        })
    };
    let tiles = vec![
        Rc::new(GroundTile {
            pose: ground,
            interaction_radius: 1.0,
            children: crate::world::TileContents {
                trunks: vec![],
                placed: vec![],
                stars: vec![star(-0.34, [0.8, 0.1, 0.0])?, star(0.37, [0.0, 0.7, 0.1])?],
                plants: vec![
                    object(&triangle, [-0.21, 0.65, 0.10], 0.15, 0.85, [0.32, 0.0, 0.0])?,
                    object(&diamond, [0.0, 0.95, 0.23], -0.20, 0.95, [0.0, 0.32, 0.0])?,
                    object(&triangle, [-0.14, 0.73, 0.42], 0.04, 0.8, [0.32, 0.12, 0.0])?,
                ],
            },
        }),
        Rc::new(GroundTile {
            pose: ground.move_local([0.4, 0.1, 0.0], [0.0, 0.0, 0.25], 1.0)?,
            interaction_radius: 1.0,
            children: crate::world::TileContents {
                trunks: vec![],
                plants: vec![],
                stars: vec![],
                placed: vec![object(
                    &triangle,
                    [0.03, 0.62, 0.07],
                    0.1,
                    0.9,
                    [0.0, 0.0, 0.32],
                )?],
            },
        }),
    ];
    let mut global = TestScene::default();
    for tile in &tiles {
        for mesh in tile.children.plants.iter().chain(&tile.children.placed) {
            global.meshes.push(Object {
                pose: tile.pose.chain(&mesh.pose)?,
                ..mesh.clone()
            });
        }
        for plane in &tile.children.stars {
            global.planes.push(Object {
                pose: tile.pose.chain(&plane.pose)?,
                ..*plane
            });
        }
    }
    let tiled = TestScene {
        tiles,
        ..TestScene::default()
    };
    let eyes = [
        eye_at(ground, 0.12, 0.0)?,
        ground
            .move_local([0.10, -0.04, 0.20], [0.0, 0.0, -0.1], 1.0)?
            .move_local([0.0; 3], [FRAC_PI_2 - 0.04, 0.0, 0.02], 1.0)?,
    ];
    let mut reference = target()?;
    let first = snapshot(&mut reference, &camera, &global.prepare(eyes[0], &shader)?)?;
    let second = snapshot(&mut reference, &camera, &global.prepare(eyes[1], &shader)?)?;

    // Both drawings share static tile buffers. Each must see its own eye and
    // atmosphere even when the queue receives both command buffers together.
    let drawings = [
        tiled.prepare(eyes[0], &shader)?,
        tiled.prepare(eyes[1], &shader)?,
    ];
    let mut outputs = [target()?, target()?];
    for (output, drawing) in outputs.iter_mut().zip(drawings.iter()) {
        // The first tile's triangle, diamond and triangle form two instanced
        // draws, and both stars batch into a third. The next tile draws one mesh.
        assert_eq!(drawing.ground_batch_count(), 4);
        output.clear(color::BLACK);
        drawing.draw(output, &camera);
    }
    let submission = library
        .state()
        .queue()
        .submit(outputs.each_mut().map(RenderTexture::finish));
    library.state().device().poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(std::time::Duration::from_secs(30)),
    })?;
    for ((output, eye), expected) in outputs.iter_mut().zip(eyes).zip([first, second]) {
        let actual = block_on(output.readback())?;
        let rgb = |p: Rgba<f16>| Vec3::new(p.r.to_f32(), p.g.to_f32(), p.b.to_f32());
        let poses = global
            .meshes
            .iter()
            .map(|mesh| mesh.pose)
            .chain(global.planes.iter().map(|plane| plane.pose));
        for (pose, channel) in poses.zip([0, 1, 0, 2, 0, 1]) {
            // Compare interior pixels, clear of subpixel rounding at the edges.
            let [w, x, y, z] = eye
                .inverse()?
                .chain(&pose)?
                .apply_vector([1.0, 0.0, 0.0, 0.0]);
            let clip = projection * wgame::glam::Vec4::new(x as f32, y as f32, z as f32, w as f32);
            let px = (0.5 * (1.0 + clip.x / clip.w) * size.0 as f32) as usize;
            let py = (0.5 * (1.0 - clip.y / clip.w) * size.1 as f32) as usize;
            for index in [
                py * size.0 as usize + px,
                (py + 1) * size.0 as usize + px + 1,
            ] {
                let baseline = rgb(expected.data()[index]);
                assert!(
                    baseline[channel] > 0.20,
                    "missing reference surface at ({px}, {py})"
                );
                let pixel = rgb(actual.data()[index]);
                assert!(
                    pixel.abs_diff_eq(baseline, 0.009),
                    "tile {pixel:?} vs world {baseline:?} at ({px}, {py})"
                );
            }
        }
        // Include the sky around the two circular silhouettes. Omitting the
        // open-disk clip would leave bright corners on the tile's plane quads.
        let differing = actual
            .data()
            .iter()
            .zip(expected.data())
            .filter(|(a, b)| !rgb(**a).abs_diff_eq(rgb(**b), 0.04))
            .count();
        assert!(
            differing <= 4,
            "{differing} pixels differ around the surfaces"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn configured_sun_disk_and_reflected_sunlight_have_independent_colors() -> Result<()> {
    let library = headless_library()?;
    let mut config = crate::config::Config::load(test_world_path())?;
    config.earth.material = Material {
        reflection: [1.0; 3],
        ..Material::default()
    };
    let sun = &mut config.suns[0];
    sun.ground_offset = [0.0; 2];
    sun.distance = 1.0;
    sun.surface_radiance = [0.0, 0.0, 1.0];
    sun.ambient.color = [0.0; 3];
    config.horospheres.clear();
    config.earth.grid.view_radius = 0.1;
    let size = (33, 33);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let camera = Camera::new(library.state(), projection::camera_matrix(size, 1.0, 0.005));
    for (disk_radiance, visible_disk) in [
        ([2.0, 0.5, 0.0], Vec3::new(1.0, 0.5, 0.0)),
        ([100.0, 100.0, 60.0], Vec3::ONE),
    ] {
        config.suns[0].disk_radiance = disk_radiance;
        let patch = world::Patch::new(&config.earth.grid, config.max_sites_per_tile())?;
        let mut world = world::World::new(&library, &config, patch, [])?;
        let shader = projection::shader(&library, &world.global.lights(), NO_AMBIENT, None)?;
        // Looking down measures reflected light from the same blue source in both cases.
        for (pitch, expected) in [
            (FRAC_PI_2, visible_disk),
            (-FRAC_PI_2, Vec3::Z / 1.0_f32.cosh().powi(2)),
        ] {
            let eye = eye_at(Pose::identity(), 0.1, pitch)?;
            let drawing = projection::prepare(world.near(Pose::identity())?, eye, &shader)?;
            let image = snapshot(&mut target, &camera, &drawing)?;
            let pixel = image.data()[image.data().len() / 2];
            let actual = Vec3::new(pixel.r.to_f32(), pixel.g.to_f32(), pixel.b.to_f32());
            assert!(
                actual.abs_diff_eq(expected, 0.006),
                "disk {disk_radiance:?}, pitch {pitch}: {actual} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn minimap_matches_ground_light_and_keeps_landmarks_on_their_bearings() -> Result<()> {
    use crate::{Walker, config::Config, projection::minimap};

    let library = headless_library()?;
    let mut config = Config::load(test_world_path())?;
    config.observer.spawn_ground = [1.5, 0.0];
    config.observer.yaw_degrees = 0.0;
    config.suns[0].ground_offset = [1.5, 3.0_f64.ln()]; // disk radius 1/2, ahead
    config.suns[0].disk_radiance = [12.0, 0.4, 0.125];
    let sun_color = Vec3::new(1.0, 0.4 / 12.0, 0.125 / 12.0);
    let mut dim_sun = config.suns[0].clone();
    dim_sun.ground_offset = [-10.5, 0.0];
    dim_sun.disk_radiance = [0.25, 0.0625, 0.0];
    config.suns.push(dim_sun);
    // The red channel stays full when an outline-free red Sun blends into this ground.
    config.earth.material.emission = [1.0, 0.25, 0.0];
    config.horospheres[0].ground_offset = [13.5, 0.0]; // near the ideal boundary, right
    let mut overlapping_shell = config.horospheres[0].clone();
    overlapping_shell.ground_offset = config.suns[0].ground_offset;
    config.horospheres.push(overlapping_shell);
    let mut walker = Walker::new(config.observer, config.physics)?;
    let patch = world::Patch::new(&config.earth.grid, config.max_sites_per_tile())?;
    let world = world::World::new(&library, &config, patch, [])?;
    let shader = projection::shader(&library, &world.global.lights(), world.global.ambient, None)?;
    let map = minimap::Minimap::new(&library, &world.global)?;

    // An odd 129-pixel map places the observer exactly at pixel (631,72).
    let size = (704, 516);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let camera = Camera::new(library.state(), projection::camera_matrix(size, 1.0, 0.005));
    let render_map =
        |target: &mut RenderTexture, walker: &Walker, scale| -> Result<Image<Rgba<f16>>> {
            target.clear(color::BLACK);
            minimap::draw(
                target,
                &camera,
                &map.prepare(walker.ground_pose(), &shader)?,
                scale,
            )?;
            target.submit();
            Ok(block_on(target.readback())?)
        };
    let frame = render_map(&mut target, &walker, 1.0)?;
    let pixel = |image: &Image<Rgba<f16>>, dx: i32, dy: i32| {
        let p = image.data()[(72 + dy) as usize * 704 + (631 + dx) as usize];
        Vec3::new(p.r.to_f32(), p.g.to_f32(), p.b.to_f32())
    };
    // Probe the Sun's center and the overlapping hexagon's stroke.
    for (dx, dy) in [(0, -32), (0, -30), (3, -32)] {
        assert!(
            pixel(&frame, dx, dy).abs_diff_eq(sun_color, 0.01),
            "Sun at ({dx},{dy})"
        );
    }
    assert!(
        pixel(&frame, 5, -32).y >= 0.24,
        "ground just outside the Sun"
    );
    // The distant, dim Sun also reaches full red. Its edge blends directly into the ground.
    assert!(pixel(&frame, -59, 0).abs_diff_eq(Vec3::new(1.0, 0.25, 0.0), 0.01));
    for dx in -59..=-52 {
        assert!(pixel(&frame, dx, 0).x >= 0.99, "dark outline at x={dx}");
    }
    assert!(pixel(&frame, 0, 0).min_element() > 0.9);
    assert!(
        pixel(&frame, 60, -2).min_element() > 0.65,
        "distant hexagon"
    );
    assert_eq!(pixel(&frame, 63, -63), Vec3::ZERO, "corner outside disk");
    let smaller = render_map(&mut target, &walker, 0.5)?;
    assert_eq!(
        pixel(&smaller, 0, 0),
        Vec3::ZERO,
        "old center outside smaller disk"
    );
    assert!(
        pixel(&smaller, 36, -52).abs_diff_eq(sun_color, 0.01),
        "Sun halfway from the smaller map's center to its top"
    );

    // Look straight down at the ground points sampled by two map pixels.
    let earth = TestScene {
        planes: vec![Object {
            shape: InfinitePlane,
            pose: Pose::identity(),
            material: config.earth.material,
        }],
        ..TestScene::default()
    };
    let mut probe = library
        .texturing()
        .render_texture((33, 33), Default::default())?;
    let probe_camera = Camera::new(
        library.state(),
        projection::camera_matrix((33, 33), 1.0, 0.005),
    );
    for (dx, dy) in [(-10, -22), (19, 40)] {
        let (u, v) = (f64::from(dx) / 64.5, -f64::from(dy) / 64.5);
        let scale = 2.0 / (1.0 - u * u - v * v);
        let y = (scale * v).asinh();
        let x = (scale * u / y.cosh()).asinh();
        let foot = walker
            .ground_pose()
            .move_local([x, y, 0.0], [0.0; 3], 1.0)?;
        let eye = eye_at(foot, 0.1, -FRAC_PI_2)?;
        let main = snapshot(&mut probe, &probe_camera, &earth.prepare(eye, &shader)?)?;
        let p = main.data()[16 * 33 + 16];
        let expected = Vec3::new(p.r.to_f32(), p.g.to_f32(), p.b.to_f32());
        assert!(
            pixel(&frame, dx, dy).abs_diff_eq(expected, 0.007),
            "ground at ({dx},{dy})"
        );
    }

    walker.step(0.0, 0.0, 0.0, 0.8, true, 0.1)?;
    assert_eq!(render_map(&mut target, &walker, 1.0)?.data(), frame.data());
    walker.step(0.0, 0.0, FRAC_PI_2, 0.0, false, 0.0)?;
    let turned = render_map(&mut target, &walker, 1.0)?;
    assert!(pixel(&turned, 32, 0).abs_diff_eq(sun_color, 0.01));
    assert!(pixel(&turned, 0, 0).min_element() > 0.9);
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn reload_applies_minimap_visibility_and_scale() -> Result<()> {
    let library = headless_library()?;
    let path = test_world_path();
    let (mut config, patch) = crate::load_config(path)?;
    let saved = config.view;
    config.view.show_minimap = !saved.show_minimap;
    config.view.minimap_scale = if saved.minimap_scale == 1.0 { 0.5 } else { 1.0 };
    let mut game = crate::Game::new(&library, &config, patch, None)?;
    assert_eq!(game.minimap.is_some(), config.view.show_minimap);
    game.reload(&library, path)?;
    assert_eq!(game.minimap.is_some(), saved.show_minimap);
    assert_eq!(game.view.minimap_scale, saved.minimap_scale);
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn minimap_rebuilds_only_when_the_ground_pose_changes() -> Result<()> {
    use crate::{Game, Movement};
    use wgame::gfx::Scene;

    let library = headless_library()?;
    let (config, patch) = crate::load_config(test_world_path())?;
    let mut game = Game::new(&library, &config, patch, None)?;

    let still = Movement {
        walk: [0.0; 2],
        yaw: 0.0,
        pitch: 0.0,
        jump: false,
        dt: 0.05,
    };
    let mut check = |movement, rebuilt| -> Result<()> {
        // An empty scene makes reuse observable even when a rebuild would draw identical pixels.
        game.minimap.as_mut().unwrap().1 = Scene::default().bake();
        game.step(movement)?;
        assert_eq!(!game.minimap.as_ref().unwrap().1.is_empty(), rebuilt);
        Ok(())
    };
    check(
        Movement {
            pitch: 0.2,
            ..still
        },
        false,
    )?;
    check(
        Movement {
            jump: true,
            ..still
        },
        false,
    )?;
    check(Movement { yaw: 0.1, ..still }, true)?;
    // Walking in midair has no Earth contact to propel the observer.
    let walk = Movement {
        walk: [0., 1.],
        ..still
    };
    check(walk, false)?;
    for _ in 0..10 {
        check(still, false)?;
    }
    check(walk, true)?;
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn geodesic_plane_light_has_a_finite_disc_and_lights_diffuse_faces() -> Result<()> {
    let library = headless_library()?;
    // Odd dimensions put the central pixel exactly on the camera's optical axis.
    const WIDTH: usize = 65;
    const CENTER: usize = WIDTH / 2;
    let size = (WIDTH as u32, WIDTH as u32);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let camera = Camera::new(library.state(), projection::camera_matrix(size, 1.0, 0.005));
    let mut render = |objects: &TestScene, eye, light: &projection::Shader| {
        let drawing = objects.prepare(eye, light)?;
        snapshot(&mut target, &camera, &drawing)
    };
    let plane = |pose, material| TestScene {
        planes: vec![Object {
            shape: InfinitePlane,
            pose,
            material,
        }],
        ..TestScene::default()
    };
    let white = Material {
        reflection: [1.0; 3],
        ..Material::default()
    };
    let earth = plane(
        Pose::identity(),
        Material {
            ambient: [1.0; 3],
            ..white
        },
    );
    let above = |foot: Pose, height: f64| eye_at(foot, height, -height.signum() * FRAC_PI_2);
    let illuminated = |pose, surface_radiance| {
        projection::shader(
            &library,
            &[plane_light(pose, surface_radiance, [0.0; 3])],
            NO_AMBIENT,
            None,
        )
    };
    let check_center = |image: &Image<Rgba<f16>>, expected: f64| {
        let p = image.data()[CENTER * WIDTH + CENTER];
        for value in [p.r, p.g, p.b] {
            let actual = f64::from(value.to_f32());
            assert!(
                (actual - expected).abs() < 0.0004 + 0.007 * expected,
                "expected linear radiance {expected}, got {actual}"
            );
        }
    };

    let gap = 1.1_f64;
    for translation in [0.0, 12.0] {
        // Translate the light and observer along an infinite receiver. Its stored
        // pose stays fixed, even when the bright spot is 12 radii away.
        let center = Pose::identity().move_local([translation, 0.0, 0.0], [0.0; 3], 1.0)?;
        let sun = center.move_local([0.0, 0.0, gap], [0.0; 3], 1.0)?;
        let light = illuminated(sun, [1.0; 3])?;
        for radius in [0.0_f64, 1.8, 3.0] {
            let foot = center.move_local([radius, 0.0, 0.0], [0.0; 3], 1.0)?;
            let frame = render(&earth, above(foot, 0.2)?, &light)?;
            // Angular radius a of the solar disc satisfies sin(a)=sech(d),
            // sinh(d)=sinh(gap)*cosh(radius). Its cosine-weighted solid angle
            // divided by pi is cos(incidence)*sin(a)^2 for this plane.
            let cosh_d_squared = 1.0 + (gap.sinh() * radius.cosh()).powi(2);
            check_center(&frame, gap.cosh() / cosh_d_squared.powf(1.5));
        }
    }

    let sun = Pose::identity().move_local([0.0, 0.0, gap], [0.0; 3], 1.0)?;
    let light = illuminated(sun, [1.0; 3])?;
    let plane_height = 0.35;
    let plane_pose = Pose::identity().move_local([0.0, 0.0, plane_height], [0.0; 3], 1.0)?;
    let raised_plane = plane(plane_pose, white);
    check_center(
        &render(&raised_plane, above(plane_pose, 0.2)?, &light)?,
        (gap - plane_height).cosh().recip().powi(2),
    );
    check_center(
        &render(&raised_plane, above(plane_pose, -0.2)?, &light)?,
        0.0,
    );

    // At normal incidence the entire solar disc lies on one side of the surface.
    // Moving the eye across it exchanges the reflection and transmission terms.
    let mixed = Material {
        ambient: [0.18, 0.75, 0.32],
        reflection: [0.4, 0.12, 0.0],
        transmission: [0.0, 0.2, 0.55],
        emission: [0.05, 0.025, 0.04],
    };
    let tint = [0.7, 0.85, 0.6];
    // The unit hemisphere of the half-space chart maps to the Z=0 receiver.
    let h = (1.0_f64 - 0.2_f64.powi(2)).sqrt();
    let receiver = [[-0.16, -0.12, h], [0.16, -0.12, h], [0.0, 0.2, h]];
    let triangle = world::mesh(&library, &receiver.map(|point| (point, tint)), &[0, 1, 2])?;
    let mesh = |material| TestScene {
        meshes: vec![Object {
            shape: triangle.clone(),
            pose: plane_pose,
            material,
        }],
        ..TestScene::default()
    };
    let sunlight = [0.8, 0.45, 0.7];
    let night = [0.06, 0.09, 0.12];
    let day = [0.05, 0.07, 0.02];
    let mut source = plane_light(sun, sunlight, [0.0; 3]);
    // The daytime response saturates at the centre of the triangle.
    source.ambient.color = day;
    source.ambient.response_factor = 10.0;
    let colored = projection::shader(&library, &[source], AmbientLight { night }, None)?;
    let extinguished = illuminated(sun, [0.0; 3])?;
    let disc = (gap - plane_height).cosh().recip().powi(2) as f32;
    let no_fill = Material {
        ambient: [0.0; 3],
        ..mixed
    };
    let ambient_only = Material {
        ambient: mixed.ambient,
        ..Material::default()
    };
    for (surface, tint, material) in [
        (plane(plane_pose, mixed), [1.0; 3], mixed),
        (mesh(mixed), tint, mixed),
        (mesh(no_fill), tint, no_fill),
        (plane(plane_pose, ambient_only), [1.0; 3], ambient_only),
        (mesh(ambient_only), tint, ambient_only),
    ] {
        let ambient: [f32; 3] = std::array::from_fn(|i| (night[i] + day[i]) * material.ambient[i]);
        for (light, height, direct, fill) in [
            (&colored, 0.2, material.reflection, ambient),
            (&colored, -0.2, material.transmission, ambient),
            (&extinguished, 0.2, [0.0; 3], [0.0; 3]),
        ] {
            let frame = render(&surface, above(plane_pose, height)?, light)?;
            let p = frame.data()[CENTER * WIDTH + CENTER];
            for (i, value) in [p.r, p.g, p.b].into_iter().enumerate() {
                let expected =
                    tint[i] * (material.emission[i] + fill[i] + direct[i] * disc * sunlight[i]);
                let actual = value.to_f32();
                assert!(
                    (actual - expected).abs() < 0.001 + 0.009 * expected,
                    "surface tint {tint:?}, eye height {height}, channel {i}: {actual} vs {expected}"
                );
            }
        }
    }

    // Tilt the vertex normals of a flat receiver. Their spatial components
    // interpolate to (0.5,0,1) on the axis; the analytic disk is above its
    // shading horizon, so irradiance scales with the inclination cosine.
    let tilted = TestScene {
        meshes: vec![Object {
            shape: world::mesh_with_normals(
                &library,
                &receiver.map(|point| (point, [1.0; 3])),
                &[0, 1, 2],
                |[w, x, _, _]| Vec3::new((0.5 + 2.0 * x / w) as f32, 0.0, 1.0),
            )?,

            pose: Pose::identity(),
            material: white,
        }],
        ..TestScene::default()
    };
    check_center(
        &render(&tilted, above(Pose::identity(), 0.2)?, &light)?,
        gap.cosh().recip().powi(2) / 1.25_f64.sqrt(),
    );
    check_center(
        &render(&tilted, above(Pose::identity(), -0.2)?, &light)?,
        0.0,
    );

    // Tilt the light to put its disc centre on the receiver's horizon.
    // Integrating the visible half-disc gives (a - sin(a)*cos(a))/pi.
    let grazing_sun = Pose::identity().move_local([gap, 0.0, 0.0], [0.0, FRAC_PI_2, 0.0], 1.0)?;
    let grazing = illuminated(grazing_sun, [1.0; 3])?;
    let a = gap.tanh().acos();
    check_center(
        &render(&earth, above(Pose::identity(), 0.2)?, &grazing)?,
        (a - a.sin() * a.cos()) / PI,
    );

    let emitter = plane(sun, Material::emissive([1.0; 3]));
    let looking_up = eye_at(Pose::identity(), 0.0, FRAC_PI_2)?;
    let frame = render(&emitter, looking_up, &light)?;
    // At this distance the disc's image radius is 32.5/sinh(gap) pixels.
    // The diagonal probe is outside the disc but inside its two-triangle scaffold.
    assert_eq!(
        frame.data()[CENTER * WIDTH + CENTER + 20],
        color::WHITE.to_rgba_f16()
    );
    assert_eq!(
        frame.data()[(CENTER + 20) * WIDTH + CENTER + 20],
        color::BLACK.to_rgba_f16()
    );

    check_center(
        &render(&raised_plane, above(plane_pose, 0.2)?, &extinguished)?,
        0.0,
    );
    check_center(&render(&emitter, looking_up, &extinguished)?, 1.0);

    // On the unlit side of a white receiver, only local ambient light remains.
    let fill = AmbientLight { night: [0.005; 3] };
    let with_fill = projection::shader(
        &library,
        &[SunLight {
            ambient: SunAmbient {
                color: [0.145; 3],
                response_factor: 1.5,
                response_exponent: 2.0,
            },
            ..plane_light(sun, [1.0; 3], [0.0; 3])
        }],
        fill,
        None,
    )?;
    check_center(
        &render(&raised_plane, above(plane_pose, -0.2)?, &with_fill)?,
        0.0,
    );
    let ambient_plane = plane(
        Pose::identity(),
        Material {
            ambient: [1.0; 3],
            ..Material::default()
        },
    );
    for radius in [0.0_f64, 1.8, 6.0] {
        let foot = Pose::identity().move_local([radius, 0.0, 0.0], [0.0; 3], 1.0)?;
        let weight = (1.5 / (1.0 + (gap.sinh() * radius.cosh()).powi(2)))
            .min(1.0)
            .powi(2);
        let expected = 0.005 + 0.145 * weight;
        check_center(&render(&earth, above(foot, -0.2)?, &with_fill)?, expected);
        check_center(
            &render(&ambient_plane, above(foot, 0.2)?, &with_fill)?,
            expected,
        );
    }
    let dark = projection::shader(&library, &[], fill, None)?;
    check_center(
        &render(&earth, above(Pose::identity(), 0.2)?, &dark)?,
        f64::from(fill.night[0]),
    );

    // Add the projected irradiances of three distinct disks before clipping each channel.
    let mut suns = Vec::new();
    let mut direct = Vec3::ZERO;
    let mut ambient = Vec3::from(fill.night);
    for (offset, gap, color) in [
        (0.0_f64, 1.1_f64, Vec3::new(3.1, 0.07, 0.3)),
        (0.5, 0.8, Vec3::new(1.6, 0.75, 0.09)),
        (-0.35, 0.55, Vec3::new(0.05, 0.2, 2.5)),
    ] {
        let pose = Pose::identity().move_local([offset, 0.0, gap], [0.0; 3], 1.0)?;
        let fill = SunAmbient {
            color: (color * 0.1).to_array(),
            response_factor: gap as f32,
            response_exponent: 1.0 + offset as f32,
        };
        suns.push(SunLight {
            ambient: fill,
            ..plane_light(pose, color.to_array(), [0.0; 3])
        });
        let cosh_d = (gap.sinh() * offset.cosh()).hypot(1.0);
        direct += color * (gap.cosh() / cosh_d.powi(3)) as f32;
        let weight = (fill.response_factor * color.max_element() / cosh_d.powi(2) as f32)
            .min(1.0)
            .powf(fill.response_exponent);
        ambient += Vec3::from(fill.color) * weight;
    }
    // A surface-only Sun can illuminate the receiver from inside the air layer.
    let combined = projection::shader(
        &library,
        &suns,
        fill,
        Some(crate::atmosphere::Atmosphere {
            ground: Pose::identity(),
            height: 0.9,
            background: [0.0; 3],
        }),
    )?;
    for (height, direct) in [(0.2, direct), (-0.2, Vec3::ZERO)] {
        let expected = (direct + ambient).min(Vec3::ONE);
        let frame = render(&earth, above(Pose::identity(), height)?, &combined)?;
        let p = frame.data()[CENTER * WIDTH + CENTER];
        let actual = Vec3::new(p.r.to_f32(), p.g.to_f32(), p.b.to_f32());
        assert!(
            actual.abs_diff_eq(expected, 0.006),
            "{actual} vs {expected}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn atmosphere_matches_rayleigh_quadrature_to_surfaces_and_open_sky() -> Result<()> {
    use crate::atmosphere::Atmosphere;
    let library = headless_library()?;
    let size = (65, 65);
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let camera = Camera::new(library.state(), projection::camera_matrix(size, 1.0, 0.005));
    let mut suns = Vec::new();
    for (foot, gap, scattering_radiance) in [
        (0.0, 1.3, [0.8, 0.1, 0.0]),
        (0.85, 0.95, [0.2, 0.7, 0.0]),
        (-0.45, 1.9, [0.0, 0.1, 1.0]),
    ] {
        let pose = Pose::identity().move_local([foot, 0.0, gap], [0.0; 3], 1.0)?;
        suns.push(plane_light(pose, [0.0; 3], scattering_radiance));
    }
    let air = Atmosphere {
        ground: Pose::identity(),
        height: 0.65,
        background: [0.012; 3],
    };
    let shader = projection::shader(&library, &suns, AmbientLight { night: [0.2; 3] }, Some(air))?;
    let height = 0.05_f64;
    let horizon_pitch = -height.tanh().asin();
    // Use direct numerical quadrature of the finite solar disk's Rayleigh phase
    // moment at each position. This reference never solves a layer intersection.
    let reference = |eye: Pose, limit: f64, sun: &SunLight, transmission: &dyn Fn(f64) -> f64| {
        let start = eye.apply_vector([1.0, 0.0, 0.0, 0.0]);
        let forward = eye.apply_vector([0.0, 0.0, 0.0, -1.0]);
        let step = limit / 16384.0;
        let [w, x, y, z] = sun.pose.apply_vector([0.0, 0.0, 0.0, 1.0]);
        let signed_distance_sinh = |p: [f64; 4]| -w * p[0] + x * p[1] + y * p[2] + z * p[3];
        let (a, b) = (signed_distance_sinh(start), signed_distance_sinh(forward));
        let mut sum = 0.0;
        for i in 0..16384 {
            let distance = (i as f64 + 0.5) * step;
            let (s, c) = (distance.sinh(), distance.cosh());
            let altitude = start[3] * c + forward[3] * s;
            if !(0.0..=air.height.sinh()).contains(&altitude) {
                continue;
            }
            let q = a * c + b * s;
            let cosh_d = q.hypot(1.0);
            let cap_cos = q.abs() / cosh_d;
            let mu = (a * s + b * c) / cosh_d;
            let moment = cap_cos * (1.0 - cap_cos.powi(2)) * (3.0 * mu * mu - 1.0) / 16.0;
            sum += step * (0.5 * (1.0 - cap_cos) + moment) * transmission(distance);
        }
        sum
    };
    for (label, ground_offset, eye_height, pitch, hit) in [
        ("noon zenith", 0.0, height, FRAC_PI_2, None),
        ("night zenith", 4.0, height, FRAC_PI_2, None),
        ("ideal ground horizon", 0.0, height, horizon_pitch, None),
        ("dayward horizon", 1.8, height, horizon_pitch, None),
        ("outside outward", 0.0, 1.0, FRAC_PI_2, None),
        ("outside inward", 0.0, 1.0, -FRAC_PI_2, None),
        ("near emitter", 0.0, height, FRAC_PI_2, Some(0.025)),
        ("distant emitter", 0.0, height, FRAC_PI_2, Some(0.85)),
    ] {
        let foot = Pose::identity().move_local([0.0, -ground_offset, 0.0], [0.0; 3], 1.0)?;
        let eye = eye_at(foot, eye_height, pitch)?;
        let mut objects = TestScene::default();
        let emission = if let Some(distance) = hit {
            objects.planes.push(Object {
                shape: InfinitePlane,

                pose: foot.move_local([0.0, 0.0, eye_height + distance], [0.0; 3], 1.0)?,
                material: Material {
                    reflection: [0.5; 3],
                    transmission: [0.5; 3],
                    emission: [0.08; 3],
                    ..Material::default()
                },
            });
            0.08
        } else {
            f64::from(air.background[0])
        };
        let drawing = objects.prepare(eye, &shader)?;
        let image = snapshot(&mut target, &camera, &drawing)?;
        let pixel = image.data()[32 * 65 + 32];
        let scattered: wgame::glam::DVec3 = suns
            .iter()
            .map(|sun| {
                Vec3::from(sun.scattering_radiance).as_dvec3()
                    * reference(eye, hit.unwrap_or(24.0), sun, &|_| 1.0)
            })
            .sum();
        for (i, value) in [pixel.r, pixel.g, pixel.b].into_iter().enumerate() {
            let expected = emission + scattered[i];
            let actual = f64::from(value.to_f32());
            assert!(
                (actual - expected).abs() < 0.001 + 0.009 * expected,
                "{label}: {actual} vs {expected}"
            );
        }
    }
    // A finite ray wholly inside both media sees the hall's own red source
    // plus solar scattering attenuated from each point where it was produced.
    let eye = eye_at(Pose::identity(), height, FRAC_PI_2)?;
    let distance = 0.55;
    let density = 1.2;
    let mut shell = crate::world::horosphere::Horosphere {
        spacing: 0.3,
        pose: Pose::identity().move_local([0., 0., -0.5], [0.; 3], 1.)?,
        interior_distance: Some(2.0),
        fog: crate::config::HorosphereFog {
            density: density as f32,
            ..Default::default()
        },
        faces: Some(crate::config::Faces {
            collidable: None,
            opening_period: 0,
            exterior: None,
            interior: Some(Material::emissive([1., 0., 0.])),
        }),
        edges: None,
    };
    let mut scene = TestScene {
        planes: vec![Object {
            shape: InfinitePlane,
            pose: eye.move_local([0., 0., -distance], [0.; 3], 1.)?,
            material: Material::default(),
        }],
        ..TestScene::default()
    };
    for (clear, width) in [(0., 0.), (0.1, 0.3)] {
        shell.fog.start_distance = clear;
        shell.fog.transition_width = width;
        scene.horospheres = vec![shell.prepare()];
        let transmission = |d: f64| {
            let past_start = (d - f64::from(clear)).max(0.);
            let w = f64::from(width);
            let integrated = if w > 0. {
                let u = (past_start / w).min(1.);
                w * u.powi(3) * (1. - 0.5 * u) + (past_start - w).max(0.)
            } else {
                past_start
            };
            (-density * integrated).exp()
        };
        let frame = snapshot(&mut target, &camera, &scene.prepare(eye, &shader)?)?;
        let p = frame.data()[32 * 65 + 32];
        let actual = Vec3::new(p.r.to_f32(), p.g.to_f32(), p.b.to_f32());
        let mut expected = wgame::glam::DVec3::X * (1.0 - transmission(distance));
        for sun in &suns {
            expected += Vec3::from(sun.scattering_radiance).as_dvec3()
                * reference(eye, distance, sun, &transmission);
        }
        assert!(
            actual.abs_diff_eq(expected.as_vec3(), 0.005),
            "{actual} vs {expected}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a graphics adapter"]
fn far_sun_rectangle_tracks_the_analytic_glow_and_respects_foreground_depth() -> Result<()> {
    use crate::{atmosphere::Atmosphere, world::GlowRect};
    let library = headless_library()?;
    let size = (65, 65);
    let camera = Camera::new(
        library.state(),
        projection::camera_matrix(size, 0.15, 0.005),
    );
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
    let noon = Pose::identity();
    let height = 1.4;
    let sun = plane_light(
        noon.move_local([0., 0., height], [0.; 3], 1.)?,
        [0.; 3],
        [1., 0.2, 0.],
    );
    let air = Some(Atmosphere {
        ground: noon,
        height: 0.5,
        background: [0.; 3],
    });
    let near = projection::shader(&library, &[sun], NO_AMBIENT, air)?;
    let rectangular = |rgb, half_size| SunLight {
        scattering_radiance: rgb,
        glow_rect: Some(GlowRect {
            noon,
            switch_distance: 4.0,
            half_size,
        }),
        ..sun
    };
    let lod = projection::shader(
        &library,
        &[
            rectangular([1., 0., 0.], [4., 2.5]),
            rectangular([0., 0.2, 0.], [3., 0.01]),
        ],
        NO_AMBIENT,
        air,
    )?;
    let aim = |base: Pose, point: Pose| -> Result<Pose> {
        let [_, x, _, z] = base
            .inverse()?
            .chain(&point)?
            .apply_vector([1., 0., 0., 0.]);
        base.move_local([0.; 3], [0., (-x).atan2(-z), 0.], 1.)
    };
    for distance in [3.99_f64, 4.01, 6., 10.] {
        let camera = Camera::new(
            library.state(),
            projection::camera_matrix(size, 2.0 / distance.sinh(), 0.005),
        );
        let base = noon.move_local([distance, 0., 0.06], [0.; 3], 1.)?;
        for (altitude, depth, fog) in [
            (0.18, None, false),
            (0.18, Some(0.3), false),
            (0.18, Some(distance), false),
            (0., None, false),
            (0., None, true),
        ] {
            let eye = aim(base, noon.move_local([0., 0., altitude], [0.; 3], 1.)?)?;
            let mut scene = TestScene::default();
            if let Some(d) = depth {
                scene.planes.push(Object {
                    shape: InfinitePlane,
                    pose: eye.move_local([0., 0., -d], [0.; 3], 1.)?,
                    material: Material::default(),
                });
            }
            if fog {
                let shell = crate::world::horosphere::Horosphere {
                    spacing: 0.3,
                    pose: eye.move_local([0., 0., 0.5], [0., PI, 0.], 1.)?,
                    interior_distance: Some(2.0),
                    fog: crate::config::HorosphereFog {
                        density: 0.15,
                        ..Default::default()
                    },
                    faces: Some(crate::config::Faces {
                        collidable: None,
                        opening_period: 0,
                        exterior: None,
                        interior: Some(Material::emissive([0., 0., 0.2])),
                    }),
                    edges: None,
                };
                scene.horospheres.push(shell.prepare());
            }
            let mut sample = |shader| -> Result<Vec3> {
                let img = snapshot(&mut target, &camera, &scene.prepare(eye, shader)?)?;
                let pixel = img.data()[32 * 65 + 32];
                Ok(Vec3::new(
                    pixel.r.to_f32(),
                    pixel.g.to_f32(),
                    pixel.b.to_f32(),
                ))
            };
            let mut expected = sample(&near)?;
            let actual = sample(&lod)?;
            if depth.is_none() {
                assert!(expected.x > 0.01, "missing glow at {distance}: {expected}");
            }
            if fog {
                assert!(expected.z > 0.1);
            }
            // The narrow green rectangle excludes the ray above noon immediately
            // after the switch. Both rectangles cover the ray through noon.
            if distance > 4. && altitude > 0.0 {
                expected.y = 0.;
            }
            assert!(
                expected.abs_diff_eq(actual, 0.003),
                "distance {distance}, depth {depth:?}, fog {fog}: {actual} vs {expected}"
            );
        }
    }
    // The scattering-only Sun has no surface slot. The red Sun switches off, and
    // the green Sun stays at full weight in the following slot.
    let direct = SunLight {
        ambient: SunAmbient {
            color: [0.3, 0., 0.],
            response_factor: 10_000.0,
            response_exponent: 1.0,
        },
        ..plane_light(sun.pose, [1., 0., 0.], [0.; 3])
    };
    let steady = SunLight {
        surface_radiance: [0., 1., 0.],
        ambient: SunAmbient {
            color: [0., 0.3, 0.],
            ..direct.ambient
        },
        ..direct
    };
    let full = projection::shader(&library, &[direct, steady], NO_AMBIENT, None)?;
    let gated = projection::shader(
        &library,
        &[
            sun,
            SunLight {
                glow_rect: Some(GlowRect {
                    noon,
                    switch_distance: 4.0,
                    half_size: [4., 2.5],
                }),
                ..direct
            },
            steady,
        ],
        NO_AMBIENT,
        None,
    )?;
    for (distance, enabled) in [(0., true), (3.99, true), (4.01, false)] {
        let eye = noon.move_local([distance, 0., 0.06], [0.; 3], 1.)?;
        let scene = TestScene {
            planes: vec![Object {
                shape: InfinitePlane,
                pose: eye.move_local([0., 0., -0.03], [0.; 3], 1.)?,
                material: Material {
                    ambient: [1.; 3],
                    reflection: [0.5; 3],
                    transmission: [0.5; 3],
                    ..Material::default()
                },
            }],
            ..TestScene::default()
        };
        let mut sample = |shader| -> Result<[f32; 2]> {
            let image = snapshot(&mut target, &camera, &scene.prepare(eye, shader)?)?;
            let pixel = image.data()[32 * 65 + 32];
            Ok([pixel.r.to_f32(), pixel.g.to_f32()])
        };
        let [red, green] = sample(&full)?;
        let [gated_red, gated_green] = sample(&gated)?;
        assert!(red > 0. && green > 0.);
        assert_eq!(gated_red, if enabled { red } else { 0. });
        assert_eq!(gated_green, green);
    }
    Ok(())
}
