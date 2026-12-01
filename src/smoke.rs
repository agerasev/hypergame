//! Scripted input and observations for the windowed smoke check.
use anyhow::{Error, Result, anyhow, ensure};
use wgame::app::{RawWindow, Size};

use crate::{Movement, config::observer::Observer, walker::Walker};

pub(super) struct SmokeRun {
    frames: u32,
    flight_time: f64,
    jumped: bool,
    resized: bool,
}

impl SmokeRun {
    pub(super) const INITIAL_SIZE: (u32, u32) = (320, 240);
    const RESIZED: (u32, u32) = (480, 270);

    pub(super) fn new(observer: Observer) -> Self {
        Self {
            frames: 0,
            flight_time: observer.flight_time(),
            jumped: false,
            resized: false,
        }
    }

    pub(super) fn apply_movement(&self, movement: &mut Movement) {
        if self.frames == 1 {
            movement.walk = [1.0, 1.0];
            movement.yaw = 0.12;
            movement.pitch = -0.15;
        }
        movement.jump |= self.frames == 2;
        // Fit a full ballistic flight into the remaining frame budget.
        movement.dt = if self.frames >= 2 {
            self.flight_time / 8.0
        } else {
            0.05
        };
    }

    pub(super) fn requests_reload(&self) -> bool {
        self.frames == 5
    }

    pub(super) fn check_reload(before: &Walker, after: &Walker) -> Result<()> {
        ensure!(
            before.eye_pose()?.components()? == after.eye_pose()?.components()?
                && before.velocity() == after.velocity(),
            "reloading the smoke configuration changed the observer's pose or velocity"
        );
        Ok(())
    }

    pub(super) fn after_present(
        &mut self,
        window: &RawWindow,
        size: (u32, u32),
        walker: &Walker,
    ) -> Result<bool> {
        self.frames += 1;
        self.jumped |= walker.is_airborne();
        if self.frames == 3 {
            let _ = window.request_inner_size(Size::new(Self::RESIZED.0, Self::RESIZED.1));
        }
        self.resized |= size == Self::RESIZED;
        if self.frames < 16 {
            return Ok(false);
        }
        ensure!(
            self.jumped == (self.flight_time > 0.0) && !walker.is_airborne(),
            "unexpected jump state at the end of the smoke check"
        );
        ensure!(self.resized, "window resize was not observed");
        eprintln!(
            "Rendered 16 frames with walking, looking, jump input, config reload and resize."
        );
        Ok(true)
    }

    pub(super) fn closed_early(&self) -> Error {
        anyhow!("window closed after {} smoke frames", self.frames)
    }
}
