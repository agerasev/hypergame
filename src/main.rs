//! First-person navigation through a world of hyperbolic triangle meshes.
use std::{
    path::{Path, PathBuf},
    pin::pin,
};

use anyhow::{Context, Result, bail, ensure};
use futures::future::{Either, select};
use wgame::{
    Library, Window, WindowConfig,
    app::time::Instant,
    gfx::{BakedScene, Camera, Target, types::color},
};

mod atmosphere;
mod config;
mod fog;
#[cfg(test)]
mod gpu_tests;
mod input;
mod pose;
mod projection;
mod readout;
mod walker;
mod world;

use config::{Config, observer::View};
use projection::minimap::{self, Minimap};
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
            Some(current) => current.reconfigured(config.observer)?,
            None => Walker::new(config.observer)?,
        };
        let mut world = world::world(library, config, patch, [])?;
        let shader =
            projection::shader(library, &world.suns, world.ambient, Some(world.atmosphere))?;
        let drawing = Self::drawing_at(&mut world, &shader, &walker)?;
        let minimap = config
            .view
            .show_minimap
            .then(|| -> Result<_> {
                let map = Minimap::new(library, config)?;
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
        projection::prepare(world.objects_near(eye)?, eye, shader)
    }

    fn step(&mut self, movement: Movement) -> Result<PoseChange> {
        let mut next = self.walker;
        let [strafe, forward] = movement.walk;
        let change = next.step(
            strafe,
            forward,
            movement.yaw,
            movement.pitch,
            movement.jump,
            movement.dt,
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
}

async fn run(
    mut window: Window<'_>,
    path: PathBuf,
    config: Config,
    patch: world::Patch,
    smoke: bool,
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
    let mut smoke_frames = 0;
    let mut smoke_resized = false;
    let mut smoke_jumped = false;

    let mut presented = false;
    let mut paused = false;
    while let Some(focused) = input.read_focus() {
        // Wayland needs the initial buffer before it can grant keyboard focus.
        if !smoke && presented && !focused {
            if !paused {
                input.set_grabbed(&window, false)?;
                raw.set_title("Hypergame | Paused");
                paused = true;
            }
            input.wait_for_focus_or_close().await;
            continue;
        }
        let (actions, [mut strafe, mut forward]) = input.read();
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
        let elapsed = (now - previous).as_secs_f64();
        previous = now;
        if actions.toggle_grab
            && let Err(error) = input.toggle_grab(&window)
        {
            eprintln!("Unable to toggle mouse capture: {error}");
        }
        let old_view = game.view;
        if actions.reload || (smoke && smoke_frames == 5) {
            let before = game.walker;
            match game.reload(&library, &path) {
                Ok(()) => {
                    if smoke {
                        ensure!(
                            before.eye_pose()?.components()?
                                == game.walker.eye_pose()?.components()?
                                && before.velocity() == game.walker.velocity(),
                            "reloading the smoke configuration changed the observer's pose or velocity"
                        );
                    }
                    eprintln!("Reloaded {}", path.display());
                    blocked = false;
                    if game.view.window_size != old_view.window_size {
                        let [w, h] = game.view.window_size;
                        let _ = raw.request_inner_size(wgame::app::Size::new(w, h));
                    }
                }
                Err(error) if smoke => return Err(error),
                Err(error) => eprintln!("Unable to reload {}: {error:#}", path.display()),
            }
            // Time spent reading the file and rebuilding the world is not a movement step.
            previous = Instant::now();
        }
        let view = game.view;
        let dt = if smoke {
            // Exercise a whole ballistic flight in the fixed smoke frame budget.
            if smoke_frames >= 2 {
                config.observer.flight_time() / 8.0
            } else {
                0.05
            }
        } else {
            elapsed.min(view.max_frame_seconds)
        };
        let mut yaw = -view.look_sensitivity * actions.look.x / f64::from(size.0);
        let mut pitch = -view.look_sensitivity * actions.look.y / f64::from(size.1);
        let mut jump = actions.jump;
        if smoke && smoke_frames == 1 {
            strafe = 1.0;
            forward = 1.0;
            yaw = 0.12;
            pitch = -0.15;
        }
        jump |= smoke && smoke_frames == 2;
        match game.step(Movement {
            walk: [strafe, forward],
            yaw,
            pitch,
            jump,
            dt,
        }) {
            Ok(PoseChange::None) => {}
            Ok(_) => blocked = false,
            Err(error) if smoke => return Err(error),
            Err(error) => {
                if !blocked {
                    eprintln!("Camera movement stopped: {error:#}. Try moving back.");
                }
                blocked = true;
            }
        }
        fov = if view.fov_degrees != old_view.fov_degrees {
            View::tan_half_fov(view.fov_degrees)
        } else {
            (fov * (-view.zoom_sensitivity * actions.scroll).exp()).clamp(
                View::tan_half_fov(view.min_fov_degrees),
                View::tan_half_fov(view.max_fov_degrees),
            )
        };

        let redraw = window.next_frame();
        let frame = if presented && !smoke {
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
        size = frame.size();
        let params = (size, fov, game.view.near_distance);
        if params != camera_params {
            camera = Camera::new(
                &graphics,
                projection::camera_matrix(size, fov, game.view.near_distance),
            );
            camera_params = params;
        }
        frame.clear(color::BLACK);
        game.drawing.draw(&mut frame, &camera);
        if let Some((_, map)) = &game.minimap {
            minimap::draw(&mut frame, &camera, map, view.minimap_scale)?;
        }
        frame.present();
        if let Some(title) = readout.title(Instant::now(), &game.walker) {
            raw.set_title(&title);
        }

        if smoke {
            smoke_frames += 1;
            smoke_jumped |= game.walker.is_airborne();
            if smoke_frames == 3 {
                let _ = raw.request_inner_size(wgame::app::Size::new(480, 270));
            }
            smoke_resized |= size == (480, 270);
            if smoke_frames == 16 {
                ensure!(
                    smoke_jumped == (config.observer.jump_height > 0.0)
                        && !game.walker.is_airborne(),
                    "unexpected jump state at the end of the smoke check"
                );
                ensure!(smoke_resized, "window resize was not observed");
                eprintln!(
                    "Rendered 16 frames with walking, looking, jump input, config reload and resize."
                );
                return Ok(());
            }
        }
        presented = true;
    }
    ensure!(!smoke, "window closed after {smoke_frames} smoke frames");
    Ok(())
}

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
                    "hypergame --config PATH [--smoke]\nWASD/arrows to walk, Space to jump, left-drag to look.\nTab toggles mouse capture, scroll changes field of view, R reloads the config, Esc closes."
                );
                return Ok(());
            }
            _ => bail!("unknown option {argument:?}; use --help"),
        }
    }
    let path = path.context("missing required --config PATH; use --help")?;
    let (config, patch) = load_config(&path)?;
    let window_config = WindowConfig::default().title("Hypergame").size(if smoke {
        (320, 240)
    } else {
        config.view.window_size.into()
    });
    wgame::app::entry(async move || {
        wgame::within_window(window_config, async move |window| {
            run(window, path, config, patch, smoke).await
        })
        .await
    });
    Ok(())
}
