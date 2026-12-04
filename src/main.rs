//! First-person navigation through a world of hyperbolic triangle meshes.
use std::{
    path::{Path, PathBuf},
    pin::pin,
};

use anyhow::{Context, Result};
#[cfg(not(target_arch = "wasm32"))]
use anyhow::{bail, ensure};
use futures::future::{Either, select};
use wgame::{
    Library, Window, WindowConfig,
    app::time::Instant,
    gfx::{BakedScene, Camera, Target, types::color},
};
use winit::window::Fullscreen;

mod atmosphere;
mod config;
mod fog;
#[cfg(test)]
mod gpu_tests;
mod input;
mod physics;
mod pose;
mod projection;
mod readout;
mod smoke;
mod walker;
#[cfg(target_arch = "wasm32")]
mod web;
mod world;

use config::{Config, observer::View};
use projection::minimap::{self, Minimap};
use smoke::SmokeRun;
use walker::{PoseChange, Walker};

fn load_config(path: &Path) -> Result<(Config, world::Patch)> {
    let config = Config::load(path)?;
    let patch = world::Patch::new(&config.earth.grid, config.max_sites_per_tile())
        .with_context(|| format!("invalid earth.grid in {}", path.display()))?;
    Ok((config, patch))
}

struct Game {
    world: world::World,
    shader: projection::Shader,
    minimap: Option<(Minimap, BakedScene)>,
    drawing: projection::Drawing,
    walker: Walker,
    view: View,
}

#[derive(Clone, Copy, Default)]
struct Movement {
    walk: [f64; 2],
    yaw: f64,
    pitch: f64,
    jump: bool,
    dt: f64,
}

impl Game {
    fn new(
        library: &Library,
        config: &Config,
        patch: world::Patch,
        current: Option<Walker>,
    ) -> Result<Self> {
        let walker = match current {
            Some(current) => current.reconfigured(config.observer, config.physics)?,
            None => Walker::new(config.observer, config.physics)?,
        };
        let mut world = world::World::new(library, config, patch, [])?;
        let shader = projection::Shader::new(library, &world.global)?;
        let drawing = Self::drawing_at(&mut world, &shader, &walker)?;
        let minimap = config
            .view
            .show_minimap
            .then(|| -> Result<_> {
                let map = Minimap::new(library, &world.global)?;
                let scene = map.prepare(walker.ground_pose(), &shader)?;
                Ok((map, scene))
            })
            .transpose()?;
        Ok(Self {
            world,
            shader,
            minimap,
            drawing,
            walker,
            view: config.view,
        })
    }

    fn drawing_at(
        world: &mut world::World,
        shader: &projection::Shader,
        walker: &Walker,
    ) -> Result<projection::Drawing> {
        let eye = walker.eye_pose()?;
        projection::prepare(world.near(walker.ground_pose())?, eye, shader)
    }

    fn step(&mut self, movement: Movement) -> Result<PoseChange> {
        let mut next = self.walker;
        let change = next.advance(
            movement,
            self.view.max_frame_seconds,
            |ground, body, capsule, skin| {
                physics::contact::nearby(&mut self.world, ground, body, capsule, skin)
            },
        )?;
        if change != PoseChange::None {
            let drawing = Self::drawing_at(&mut self.world, &self.shader, &next)?;
            if change == PoseChange::Ground
                && let Some((map, scene)) = &mut self.minimap
            {
                *scene = map.prepare(next.ground_pose(), &self.shader)?;
            }
            self.drawing = drawing;
        }
        self.walker = next;
        Ok(change)
    }

    fn reload(&mut self, library: &Library, path: &Path) -> Result<()> {
        let (config, patch) = load_config(path)?;
        *self = Self::new(library, &config, patch, Some(self.walker))?;
        Ok(())
    }

    fn draw(&self, target: &mut impl Target, camera: &Camera) -> Result<()> {
        target.clear(color::BLACK);
        self.drawing.draw(target, camera);
        if let Some((_, map)) = &self.minimap {
            minimap::draw(target, camera, map, self.view.minimap_scale)?;
        }
        Ok(())
    }
}

async fn run(
    mut window: Window<'_>,
    path: PathBuf,
    config: Config,
    patch: world::Patch,
    mut smoke: Option<SmokeRun>,
) -> Result<()> {
    let mut input = input::Input::new(&window);
    let graphics = window.graphics().clone();
    eprintln!("Adapter: {:?}", graphics.adapter().get_info());
    let library = Library::new(&graphics);
    let mut game = Game::new(&library, &config, patch, None)?;
    let mut fov = View::tan_half_fov(game.view.fov_degrees);
    let raw = window.raw();
    let initial_size = raw.inner_size();
    let mut size = (initial_size.width.max(1), initial_size.height.max(1));
    let mut camera_params = (size, fov, game.view.near_distance);
    let mut camera = Camera::new(
        &graphics,
        projection::camera_matrix(size, fov, game.view.near_distance),
    );
    let mut previous = Instant::now();
    let mut readout = readout::FrameReadout::new(previous);
    let mut blocked = false;

    let mut presented = false;
    let mut paused = false;
    while let Some(focused) = input.read_focus() {
        // Wayland needs the initial buffer before it can grant keyboard focus.
        if smoke.is_none() && presented && !focused {
            if !paused {
                input.set_grabbed(&window, false)?;
                raw.set_title("Hypergame | Paused");
                paused = true;
            }
            input.wait_for_focus_or_close().await;
            continue;
        }
        let (actions, walk) = input.read();
        if actions.quit {
            break;
        }
        let now = Instant::now();
        if paused || actions.lost_focus {
            input.set_grabbed(&window, false)?;
            previous = now;
            readout = readout::FrameReadout::new(now);
            if paused {
                raw.set_title("Hypergame");
                paused = false;
            }
        }
        if actions.toggle_grab
            && let Err(error) = input.toggle_grab(&window)
        {
            eprintln!("Unable to toggle mouse capture: {error}");
        }
        if actions.toggle_fullscreen {
            raw.set_fullscreen(
                raw.fullscreen()
                    .is_none()
                    .then_some(Fullscreen::Borderless(None)),
            );
        }
        let old_view = game.view;
        if actions.reload || smoke.as_ref().is_some_and(SmokeRun::requests_reload) {
            let before = game.walker;
            match game.reload(&library, &path) {
                Ok(()) => {
                    if smoke.is_some() {
                        SmokeRun::check_reload(&before, &game.walker)?;
                    }
                    eprintln!("Reloaded {}", path.display());
                    blocked = false;
                    if game.view.window_size != old_view.window_size {
                        let [w, h] = game.view.window_size;
                        let _ = raw.request_inner_size(wgame::app::Size::new(w, h));
                    }
                }
                Err(error) if smoke.is_some() => return Err(error),
                Err(error) => eprintln!("Unable to reload {}: {error:#}", path.display()),
            }
            // Time spent reading the file and rebuilding the world is not a movement step.
            previous = Instant::now();
        }
        let view = game.view;
        fov = if view.fov_degrees != old_view.fov_degrees {
            View::tan_half_fov(view.fov_degrees)
        } else {
            (fov * (-view.zoom_sensitivity * actions.scroll).exp()).clamp(
                View::tan_half_fov(view.min_fov_degrees),
                View::tan_half_fov(view.max_fov_degrees),
            )
        };

        let redraw = window.next_frame();
        let frame = if presented && smoke.is_none() {
            // An obscured window may receive focus or close before it gets a redraw.
            match select(pin!(input.wait_for_focus_or_close()), pin!(redraw)).await {
                Either::Left(_) => continue,
                Either::Right((frame, _)) => frame?,
            }
        } else {
            redraw.await?
        };
        let Some(mut frame) = frame else {
            break;
        };
        let now = Instant::now();
        let mut movement = Movement {
            walk,
            yaw: -view.look_sensitivity * actions.look.x / f64::from(size.0),
            pitch: -view.look_sensitivity * actions.look.y / f64::from(size.1),
            jump: actions.jump,
            dt: (now - previous).as_secs_f64(),
        };
        previous = now;
        if let Some(smoke) = &smoke {
            smoke.apply_movement(&mut movement);
        }
        match game.step(movement) {
            Ok(PoseChange::None) => {}
            Ok(_) => blocked = false,
            Err(error) if smoke.is_some() => return Err(error),
            Err(error) => {
                if !blocked {
                    eprintln!("Camera movement stopped: {error:#}. Try moving back.");
                }
                blocked = true;
            }
        }
        size = frame.size();
        let params = (size, fov, game.view.near_distance);
        if params != camera_params {
            camera = Camera::new(
                &graphics,
                projection::camera_matrix(size, fov, game.view.near_distance),
            );
            camera_params = params;
        }
        game.draw(&mut frame, &camera)?;
        frame.present();
        #[cfg(target_arch = "wasm32")]
        if !presented {
            web::status("");
        }
        if let Some(title) = readout.title(Instant::now(), &game.walker) {
            raw.set_title(&title);
        }

        if let Some(smoke) = &mut smoke
            && smoke.after_present(raw, size, &mut game)?
        {
            return Ok(());
        }
        presented = true;
    }
    if let Some(smoke) = smoke {
        return Err(smoke.closed_early());
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<()> {
    let mut smoke = false;
    let mut path = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--config") => {
                ensure!(path.is_none(), "--config was provided more than once");
                path = Some(PathBuf::from(
                    args.next().context("--config requires a TOML file path")?,
                ));
            }
            Some("--smoke") => smoke = true,
            Some("--help" | "-h") => {
                println!(
                    "hypergame --config PATH [--smoke]\nWASD/arrows to walk, Space to jump, left-drag to look.\nTab toggles mouse capture, scroll changes field of view, F11 toggles fullscreen, R reloads the config, Esc closes."
                );
                return Ok(());
            }
            _ => bail!("unknown option {argument:?}; use --help"),
        }
    }
    let path = path.context("missing required --config PATH; use --help")?;
    play(path, smoke)
}

#[cfg(target_arch = "wasm32")]
fn main() -> Result<()> {
    play("config.toml".into(), false)
}

fn play(path: PathBuf, smoke: bool) -> Result<()> {
    let (config, patch) = load_config(&path)?;
    let smoke = smoke.then(|| SmokeRun::new(config.observer, config.view.max_frame_seconds));
    let size = smoke
        .as_ref()
        .map_or(config.view.window_size.into(), |_| SmokeRun::INITIAL_SIZE);
    let window_config = WindowConfig::default().title("Hypergame").size(size);
    wgame::app::entry(async move || {
        let result = wgame::within_window(window_config, async move |window| {
            run(window, path, config, patch, smoke).await
        })
        .await;
        #[cfg(target_arch = "wasm32")]
        if let Err(error) = &result {
            web::status(&format!("Unable to start Hypergame with WebGL2. {error:#}"));
        }
        result
    });
    Ok(())
}
