//! First-person controls accumulated in event order, independently of drawing.
use std::{cell::RefCell, mem, rc::Rc};

use futures::{StreamExt, channel::mpsc};
use wgame::{
    Subscription, Window,
    app::{
        Event, RawWindow, WindowEventSink,
        input::{
            event::{DeviceEvent, DeviceId, MouseButton, MouseScrollDelta, TouchPhase},
            keyboard::{Key, NamedKey},
        },
    },
    glam::DVec2,
};

#[derive(Default)]
pub(crate) struct Actions {
    pub lost_focus: bool,
    pub quit: bool,
    pub reload: bool,
    pub jump: bool,
    pub toggle_grab: bool,
    pub toggle_fullscreen: bool,
    pub scroll: f64,
    pub look: DVec2,
}

// Either the letter or the arrow key holds a direction.
#[derive(Default)]
struct WalkKeys {
    right: [bool; 2],
    left: [bool; 2],
    forward: [bool; 2],
    back: [bool; 2],
}

impl WalkKeys {
    fn axes(&self) -> [f64; 2] {
        let held = |pair: [bool; 2]| f64::from(pair.contains(&true));
        [
            held(self.right) - held(self.left),
            held(self.forward) - held(self.back),
        ]
    }
}

#[derive(Default)]
struct Controls {
    focused: bool,
    grabbed: bool,
    dragging: bool,
    touch: Option<u64>,
    walk: WalkKeys,
    actions: Actions,
}

impl Controls {
    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.cancel_gesture();
            self.actions = Actions {
                lost_focus: true,
                ..Default::default()
            };
        }
    }

    fn cancel_gesture(&mut self) {
        self.walk = WalkKeys::default();
        self.dragging = false;
        self.touch = None;
        self.actions.look = DVec2::ZERO;
        self.actions.jump = false;
    }

    fn key(&mut self, key: Key<&str>, pressed: bool, fresh: bool) {
        use NamedKey::*;
        match key {
            Key::Character("d" | "D") => self.walk.right[0] = pressed,
            Key::Character("a" | "A") => self.walk.left[0] = pressed,
            Key::Character("w" | "W") => self.walk.forward[0] = pressed,
            Key::Character("s" | "S") => self.walk.back[0] = pressed,
            Key::Named(ArrowRight) => self.walk.right[1] = pressed,
            Key::Named(ArrowLeft) => self.walk.left[1] = pressed,
            Key::Named(ArrowUp) => self.walk.forward[1] = pressed,
            Key::Named(ArrowDown) => self.walk.back[1] = pressed,
            #[cfg(not(target_arch = "wasm32"))]
            Key::Named(Escape) if fresh => self.actions.quit = true,
            Key::Character("r" | "R") if fresh => self.actions.reload = true,
            Key::Named(Space) if fresh => self.actions.jump = true,
            Key::Named(F11) if fresh => self.actions.toggle_fullscreen ^= true,
            Key::Named(Tab) if fresh => {
                self.actions.toggle_grab ^= true;
                self.actions.look = DVec2::ZERO;
            }
            _ => {}
        }
    }

    fn motion(&mut self, delta: DVec2) {
        if self.focused
            && !self.actions.toggle_grab
            && (self.dragging || (self.grabbed && !self.actions.lost_focus))
            && delta.is_finite()
        {
            self.actions.look += delta;
        }
    }
}

struct Sink {
    controls: RefCell<Controls>,
    focus_changed: RefCell<mpsc::Sender<()>>,
}

impl WindowEventSink for Sink {
    fn on_window_event(&self, window: &RawWindow, event: &Event) {
        if let Event::Focused(focused) = event {
            self.controls.borrow_mut().focus(*focused);
            // A pending wake already covers the latest focus state.
            let _ = self.focus_changed.borrow_mut().try_send(());
            return;
        }
        if matches!(event, Event::CloseRequested) {
            self.focus_changed.borrow_mut().close_channel();
            return;
        }
        let mut state = self.controls.borrow_mut();
        if !state.focused {
            return;
        }
        match event {
            Event::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                let pressed = event.state.is_pressed();
                state.key(
                    event.logical_key.as_ref(),
                    pressed,
                    pressed && !event.repeat && !is_synthetic,
                );
            }
            Event::MouseInput {
                state: button,
                button: MouseButton::Left,
                ..
            } if state.touch.is_none() => state.dragging = button.is_pressed(),
            Event::Touch(touch) => match touch.phase {
                TouchPhase::Started if state.touch.is_none() => {
                    state.touch = Some(touch.id);
                    state.dragging = true;
                }
                TouchPhase::Ended if state.touch == Some(touch.id) => {
                    state.touch = None;
                    state.dragging = false;
                }
                TouchPhase::Cancelled if state.touch == Some(touch.id) => state.cancel_gesture(),
                _ => {}
            },
            Event::MouseWheel { delta, .. } => {
                state.actions.scroll += match delta {
                    MouseScrollDelta::LineDelta(_, y) => 40.0 * f64::from(*y),
                    MouseScrollDelta::PixelDelta(pos) => pos.y / window.scale_factor(),
                };
            }
            Event::CursorLeft { .. } if state.touch.is_none() => state.cancel_gesture(),
            Event::Resized(_) | Event::ScaleFactorChanged { .. } => state.cancel_gesture(),
            _ => {}
        }
    }

    fn on_device_event(&self, _: DeviceId, event: &DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event {
            self.controls.borrow_mut().motion((*delta).into());
        }
    }

    fn on_terminated(&self) {
        self.focus_changed.borrow_mut().close_channel();
    }
}

pub(crate) struct Input {
    sink: Rc<Sink>,
    focus_changed: mpsc::Receiver<()>,
    _subscription: Subscription,
}

impl Input {
    pub fn new(window: &Window<'_>) -> Self {
        // A single sender has one reserved slot even with zero shared capacity.
        let (notify, focus_changed) = mpsc::channel(0);
        let sink = Rc::new(Sink {
            controls: RefCell::new(Controls {
                focused: window.raw().has_focus(),
                ..Default::default()
            }),
            focus_changed: RefCell::new(notify),
        });
        let subscription = window.subscribe(sink.clone());
        Self {
            sink,
            focus_changed,
            _subscription: subscription,
        }
    }

    /// Acknowledge pending focus changes. A closed window ends the game.
    pub fn read_focus(&mut self) -> Option<bool> {
        let _ = self.focus_changed.try_recv();
        (!self.sink.focus_changed.borrow().is_closed()).then(|| self.sink.controls.borrow().focused)
    }

    pub async fn wait_for_focus_or_close(&mut self) {
        self.focus_changed.next().await;
    }

    pub fn read(&self) -> (Actions, [f64; 2]) {
        let mut state = self.sink.controls.borrow_mut();
        // The browser can release or reject a pointer lock independently.
        #[cfg(target_arch = "wasm32")]
        {
            state.grabbed = crate::web::pointer_locked();
        }
        (mem::take(&mut state.actions), state.walk.axes())
    }

    pub fn set_grabbed(&self, window: &Window<'_>, grabbed: bool) -> anyhow::Result<()> {
        if self.sink.controls.borrow().grabbed == grabbed {
            return Ok(());
        }
        window.set_cursor_grabbed(grabbed)?;
        #[cfg(not(target_arch = "wasm32"))]
        window.raw().set_cursor_visible(!grabbed);
        self.sink.controls.borrow_mut().grabbed = grabbed;
        Ok(())
    }

    pub fn toggle_grab(&self, window: &Window<'_>) -> anyhow::Result<()> {
        let grabbed = self.sink.controls.borrow().grabbed;
        self.set_grabbed(window, !grabbed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_toggles_once_per_fresh_press() {
        const F11: Key<&str> = Key::Named(NamedKey::F11);
        let mut controls = Controls::default();
        controls.key(F11, true, true);
        controls.key(F11, true, false);
        controls.key(F11, false, false);
        assert!(controls.actions.toggle_fullscreen);
        controls.key(F11, true, true);
        assert!(!controls.actions.toggle_fullscreen);
    }

    #[test]
    fn a_focus_cycle_between_reads_keeps_only_new_controls() {
        let mut controls = Controls {
            focused: true,
            grabbed: true,
            ..Default::default()
        };
        controls.key(Key::Character("w"), true, true);
        controls.key(Key::Named(NamedKey::Space), true, true);
        controls.motion(DVec2::ONE);
        controls.focus(false);
        for _ in 0..2048 {
            controls.motion(DVec2::ONE);
        }
        controls.focus(true);
        // Motion before the old grab is released still belongs to that grab.
        controls.motion(DVec2::ONE);
        controls.key(Key::Character("R"), true, true);
        controls.key(Key::Character("d"), true, true);
        controls.key(Key::Named(NamedKey::ArrowRight), true, true);
        controls.key(Key::Character("d"), false, false);

        assert!(controls.actions.lost_focus && controls.actions.reload);
        assert!(!controls.actions.jump);
        assert_eq!(controls.actions.look, DVec2::ZERO);
        assert_eq!(controls.walk.axes(), [1.0, 0.0]);
    }
}
