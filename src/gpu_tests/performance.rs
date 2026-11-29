//! Release-only, synchronized 3D scene benchmark. Run with --ignored --nocapture.
use super::*;
use crate::{
    config::{Config, observer::View},
    world::Patch,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[test]
#[ignore = "measures release frame times on a dedicated graphics adapter"]
fn render_frame_times() -> Result<()> {
    let path = std::env::var_os("HYPERGAME_BENCH_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| "benchmarks/scene.toml".into());
    let config = Config::load(&path)?;
    let library = headless_library()?;
    let patch = Patch::new(&config.earth.grid, config.max_sites_per_tile())?;
    let mut world = world::world(&library, &config, patch, [])?;
    let shader = projection::shader(&library, &world.suns, world.ambient, Some(world.atmosphere))?;
    let size = config.view.window_size.into();
    let camera = Camera::new(
        library.state(),
        projection::camera_matrix(
            size,
            View::tan_half_fov(config.view.fov_degrees),
            config.view.near_distance,
        ),
    );
    let mut target = library
        .texturing()
        .render_texture(size, Default::default())?;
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
            let submission = target.submit();
            library.state().device().poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(60)),
            })?;
            if i >= 12 {
                times.push(start.elapsed().as_secs_f64() * 1000.);
            }
        }
        times.sort_by(f64::total_cmp);
        println!(
            "BENCH {name}: median={:.3} ms p95={:.3} ms",
            (times[19] + times[20]) * 0.5,
            times[37]
        );
    }
    Ok(())
}
