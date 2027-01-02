//! How the window is left, to open like that again.

use super::{PxRect, MIN_SIZE};
use rewarp::config::WindowSettings;
use rewarp::win32;

/// Smaller than any size the window can have, so it is not a real one.
const PLAUSIBLE_CLIENT: (i32, i32) = (800, 520);

/// How long the window stays as it is before that is saved, in seconds.
const SETTLED_AFTER: f64 = 2.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// The place of the normal window, or the one a maximized window goes back
    /// to. `None` until it is known: then the saved one stays.
    pub normal: Option<PxRect>,
    pub maximized: bool,
    pub fullscreen: bool,
}

impl Left {
    /// Looks where the window is. The caller knows that it is not in full
    /// screen. Nothing changes while it is minimized.
    pub fn look(&mut self) {
        let restored = win32::own_restored_rect();
        let place = restored.or_else(|| {
            let (left, top, ..) = win32::our_window_rect()?;
            let (width, height) = win32::our_inner_size()?;
            Some((left, top, width, height))
        });
        let Some((left, top, width, height)) = place else { return };
        self.maximized = restored.is_some();
        if width >= PLAUSIBLE_CLIENT.0 && height >= PLAUSIBLE_CLIENT.1 {
            self.normal = Some(PxRect { left, top, width, height });
        }
    }

    pub fn put_into(self, window: &mut WindowSettings) {
        if let Some(place) = self.normal {
            window.width = Some(place.width.max(MIN_SIZE[0] as i32));
            window.height = Some(place.height.max(MIN_SIZE[1] as i32));
            window.x = Some(place.left);
            window.y = Some(place.top);
        }
        window.maximized = Some(self.maximized);
        window.fullscreen = self.fullscreen;
    }
}

/// Says once when the window has stayed as it is for a moment.
#[derive(Default)]
pub struct Settled {
    last: Left,
    since: f64,
    said: bool,
}

impl Settled {
    pub fn is_new(&mut self, left: Left, now: f64) -> bool {
        if left != self.last {
            *self = Self { last: left, since: now, said: false };
        }
        !self.said && now - self.since >= SETTLED_AFTER && {
            self.said = true;
            true
        }
    }
}
