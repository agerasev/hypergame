//! Release-only, synchronized frame benchmarks. Run with --ignored --nocapture.
use super::*;
use crate::{
    Game, Movement,
    config::{Config, observer::View},
    world::Patch,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

fn benchmark_scene() -> Result<(Config, Patch)> {
    let path = std::env::var_os("HYPERGAME_BENCH_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| "benchmarks/scene.toml".into());
    crate::load_config(&path)
}

fn offscreen_view(library: &Library, view: View) -> Result<(Camera, RenderTexture)> {
    let size = view.window_size.into();
    let camera = Camera::new(
        library.state(),
        projection::camera_matrix(
            size,
            View::tan_half_fov(view.fov_degrees),
            view.near_distance,
        ),
    );
    let target = library
        .texturing()
        .render_texture(size, Default::default())?;
    Ok((camera, target))
}

fn submit_and_wait(target: &mut RenderTexture) -> Result<()> {
    let submission = target.submit();
    target.state().device().poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(60)),
    })?;
    Ok(())
}

fn median_p95_ms(times: &mut [Duration]) -> (f64, f64) {
    times.sort_unstable();
    let n = times.len();
    let ms = |index: usize| times[index].as_secs_f64() * 1000.0;
    (
        (ms((n - 1) / 2) + ms(n / 2)) * 0.5,
        ms((95 * n).div_ceil(100) - 1),
    )
}

#[test]
#[ignore = "measures release frame times on a dedicated graphics adapter"]
fn render_frame_times() -> Result<()> {
    let (config, patch) = benchmark_scene()?;
    let library = headless_library()?;
    let mut world = world::world(&library, &config, patch, [])?;
    let shader = projection::shader(&library, &world.suns, world.ambient, Some(world.atmosphere))?;
    let (camera, mut target) = offscreen_view(&library, config.view)?;
    let mut views = Vec::new();
    if let Some(shell) = config.horospheres.first() {
        views.push((
            "exterior",
            shell
                .object()?
                .pose
                .move_local([0., 0., -0.75], [0., PI, 0.], 1.)?,
        ));
    }
    if let Some(shell) = config.horospheres.get(2) {
        let pose = shell.object()?.pose;
        let far = shell.interior_distance.unwrap_or(2.0) + 0.6;
        for (name, distance) in [("near opening", -0.35), ("distant opening", -far)] {
            views.push((name, pose.move_local([0., 0., distance], [0., PI, 0.], 1.)?));
        }
        views.push(("hall", pose.move_local([0., 0., 0.48], [0., PI, 0.], 1.)?));
    }
    views.push(("noon", eye_at(Pose::identity(), 0.06, 0.18)?));
    let night = Pose::identity().move_local([8., 0., 0.], [0., 0., FRAC_PI_2], 1.)?;
    views.push(("distant suns", eye_at(night, 0.06, 0.04)?));
    for (name, base) in views {
        let mut times = Vec::new();
        for i in 0..52 {
            let yaw = 0.035 * (f64::from(i) * 0.17).sin();
            let eye = base.move_local([0.; 3], [0., yaw, 0.], 1.)?;
            let start = Instant::now();
            let drawing = projection::prepare(world.objects_near(eye)?, eye, &shader)?;
            target.clear(color::BLACK);
            drawing.draw(&mut target, &camera);
            submit_and_wait(&mut target)?;
            if i >= 12 {
                times.push(start.elapsed());
            }
        }
        let (median, p95) = median_p95_ms(&mut times);
        println!("BENCH {name}: median={median:.3} ms p95={p95:.3} ms");
    }
    Ok(())
}

#[test]
#[ignore = "measures walking and tile streaming on a dedicated graphics adapter"]
fn walking_frame_times() -> Result<()> {
    let (mut config, patch) = benchmark_scene()?;
    // Keep the route and tile crossings identical across scene configurations.
    config.view.show_minimap = true;
    config.observer.spawn_ground = [0.0, -1.3];
    config.observer.yaw_degrees = 0.0;
    config.observer.walk_speed = 0.5;
    let library = headless_library()?;
    let mut game = Game::new(&library, &config, patch, None)?;
    let (camera, mut target) = offscreen_view(&library, config.view)?;

    let mut previous_tile = game.world.center_tile().cloned();
    let mut within_tile = Vec::new();
    let mut crossings = Vec::new();
    // Warm up for one full traversal. Then walk the same path in both directions.
    for leg in 0..=8 {
        let forward = if leg % 2 == 0 { 1.0 } else { -1.0 };
        for _ in 0..80 {
            let start = Instant::now();
            game.step(Movement {
                walk: [0.0, forward],
                yaw: 0.0,
                pitch: 0.0,
                jump: false,
                dt: 0.1,
            })?;
            let preparation = start.elapsed();
            game.draw(&mut target, &camera)?;
            submit_and_wait(&mut target)?;
            let frame = start.elapsed();

            let tile = game.world.center_tile();
            let samples = if tile != previous_tile.as_ref() {
                previous_tile = tile.cloned();
                &mut crossings
            } else {
                &mut within_tile
            };
            if leg > 0 {
                samples.push((preparation, frame));
            }
        }
    }
    for (name, samples) in [("within tile", within_tile), ("crossing", crossings)] {
        let count = samples.len();
        anyhow::ensure!(count >= 20, "too few {name} frames for p95: {count}");
        let (mut preparation, mut frames): (Vec<_>, Vec<_>) = samples.into_iter().unzip();
        let (prep_median, prep_p95) = median_p95_ms(&mut preparation);
        let (median, p95) = median_p95_ms(&mut frames);
        println!(
            "BENCH walking {name}: n={count} prep_median={prep_median:.3} ms prep_p95={prep_p95:.3} ms frame_median={median:.3} ms frame_p95={p95:.3} ms"
        );
    }
    Ok(())
}
