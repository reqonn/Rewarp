//! The window opens the way it was left. Saved numbers are physical pixels on
//! the whole desktop: the size of the window's inside and its top left corner.

mod left;
mod screens;

pub use left::{Left, Settled};
pub use screens::{let_see, move_window_to, present_monitors, show_unseen};

use rewarp::config::AppConfig;

/// Smallest and default inner size, in points.
pub const MIN_SIZE: [f32; 2] = [820.0, 540.0];
const DEFAULT_SIZE: [f32; 2] = [1280.0, 800.0];

/// Height of the strip at the top by which the window is dragged, and how much
/// of its width must be on a screen to get hold of it. In points.
const GRAB_HEIGHT: f32 = 46.0;
const GRAB_WIDTH: f32 = 40.0;

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl PxRect {
    pub fn right(self) -> i32 {
        self.left.saturating_add(self.width)
    }

    pub fn bottom(self) -> i32 {
        self.top.saturating_add(self.height)
    }

    fn area(self) -> i64 {
        i64::from(self.width) * i64::from(self.height)
    }

    /// Width and height of the shared part, 0 when there is none.
    fn overlap(self, other: Self) -> (i32, i32) {
        let width = self.right().min(other.right()) - self.left.max(other.left);
        let height = self.bottom().min(other.bottom()) - self.top.max(other.top);
        if width > 0 && height > 0 {
            (width, height)
        } else {
            (0, 0)
        }
    }

    fn distance_squared(self, other: Self) -> i64 {
        let gap = |a0: i32, a1: i32, b0: i32, b1: i32| {
            (i64::from(b0) - i64::from(a1)).max(i64::from(a0) - i64::from(b1)).max(0)
        };
        let dx = gap(self.left, self.right(), other.left, other.right());
        let dy = gap(self.top, self.bottom(), other.top, other.bottom());
        dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
    }

    fn moved_inside(self, area: Self) -> Self {
        let width = self.width.min(area.width);
        let height = self.height.min(area.height);
        Self {
            left: self.left.clamp(area.left, area.right() - width),
            top: self.top.clamp(area.top, area.bottom() - height),
            width,
            height,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    pub bounds: PxRect,
    /// Without the taskbar.
    pub work: PxRect,
    /// 1.5 for a display scale of 150%.
    pub scale: f32,
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StartPlace {
    /// Points at the scale of the main screen, which is what eframe goes by.
    pub size: [f32; 2],
    /// The exact place, when one was saved. eframe cannot be told about it: it
    /// does not know the scale of the screen the window will be on.
    pub exact: Option<PxRect>,
    /// Then the place is where the window goes when it is restored.
    pub maximized: bool,
    pub fullscreen: bool,
}

impl StartPlace {
    pub const DEFAULT: Self =
        Self { size: DEFAULT_SIZE, exact: None, maximized: false, fullscreen: false };

    pub fn from_config(config: &AppConfig, monitors: &[Monitor]) -> Self {
        let window = &config.window;
        let size = window.width.zip(window.height);
        let corner = window.x.zip(window.y);
        let place = match (window.maximized, size) {
            // Older versions did not say so, and some saved the size of the
            // maximized window.
            (None, Some(size)) if fills_a_screen(size, corner, monitors) => {
                let there = corner.map_or((0, 0), |(x, y)| (x + size.0 / 2, y + size.1 / 2));
                Self { maximized: true, ..Self::in_the_middle(DEFAULT_SIZE, there, monitors) }
            }
            (maximized, _) => Self {
                maximized: maximized == Some(true),
                ..Self::restore(size, corner, monitors)
            },
        };
        Self { fullscreen: window.fullscreen, ..place }
    }

    /// In the middle of the screen with this point, a little smaller where that
    /// is needed.
    pub fn in_the_middle(points: [f32; 2], of: (i32, i32), monitors: &[Monitor]) -> Self {
        let has = |m: &&Monitor| {
            let b = m.bounds;
            (b.left..b.right()).contains(&of.0) && (b.top..b.bottom()).contains(&of.1)
        };
        let main = monitors.iter().find(|m| m.primary).or(monitors.first());
        let Some((home, main)) = monitors.iter().find(has).or(main).zip(main) else { return Self { size: points, ..Self::DEFAULT } };
        let long = |points: f32, most: i32| ((points * home.scale) as i32).min(most * 9 / 10);
        let (width, height) = (long(points[0], home.work.width), long(points[1], home.work.height));
        let left = home.work.left + (home.work.width - width) / 2;
        let top = home.work.top + (home.work.height - height) / 2;
        let exact = Some(PxRect { left, top, width, height });
        Self { size: [width as f32 / main.scale, height as f32 / main.scale], exact, ..Self::DEFAULT }
    }

    fn restore(size: Option<(i32, i32)>, corner: Option<(i32, i32)>, monitors: &[Monitor]) -> Self {
        let [min_w, min_h] = MIN_SIZE;
        if size.is_some_and(|(w, h)| (w as f32) < min_w && (h as f32) < min_h) {
            return Self::DEFAULT;
        }
        let Some(main) = monitors.iter().find(|m| m.primary).or(monitors.first()) else {
            // Nothing known about the screens: a sensible size, Windows places it.
            let size = size.map_or(DEFAULT_SIZE, |(w, h)| {
                [(w as f32).clamp(min_w, 3840.0), (h as f32).clamp(min_h, 2160.0)]
            });
            return Self { size, ..Self::DEFAULT };
        };

        let home = home_of(size, corner, monitors).unwrap_or(main);
        let px = |points: f32| (points * home.scale).floor() as i32;
        let (width, height) = size.unwrap_or((px(DEFAULT_SIZE[0]), px(DEFAULT_SIZE[1])));
        let (width, height) = (width.max(px(min_w)), height.max(px(min_h)));

        let exact = corner.map(|(left, top)| {
            let rect = PxRect { left, top, width, height };
            // One that is larger than the screen could not be moved into full
            // view by hand.
            let too_large = width > home.work.width || height > home.work.height;
            let fine = !too_large || is_all_seen(rect, monitors);
            if fine && can_be_grabbed(rect, home.scale, monitors) {
                rect
            } else {
                rect.moved_inside(home.work)
            }
        });
        let (width, height) = match exact {
            Some(rect) => (rect.width, rect.height),
            None => (width.min(main.work.width), height.min(main.work.height)),
        };
        Self { size: [width as f32 / main.scale, height as f32 / main.scale], exact, ..Self::DEFAULT }
    }
}

/// Whether this is the size of a maximized window.
fn fills_a_screen(size: (i32, i32), corner: Option<(i32, i32)>, monitors: &[Monitor]) -> bool {
    home_of(Some(size), corner, monitors).is_some_and(|home| {
        let screen = home.bounds;
        size.0 >= screen.width.max(1280) - 40 && size.1 >= screen.height.max(720) - 60
    })
}

/// The screen with most of the window on it, or else the nearest one. Without a
/// corner it is the main one.
fn home_of(size: Option<(i32, i32)>, corner: Option<(i32, i32)>, monitors: &[Monitor]) -> Option<&Monitor> {
    let Some((left, top)) = corner else {
        return monitors.iter().find(|m| m.primary).or(monitors.first());
    };
    let (width, height) = size.unwrap_or((1, 1));
    let rect = PxRect { left, top, width, height };
    monitors.iter().min_by_key(|m| (-shared(rect, m.bounds), rect.distance_squared(m.bounds)))
}

fn shared(rect: PxRect, area: PxRect) -> i64 {
    let (width, height) = rect.overlap(area);
    i64::from(width) * i64::from(height)
}

fn is_all_seen(rect: PxRect, monitors: &[Monitor]) -> bool {
    monitors.iter().map(|m| shared(rect, m.work)).sum::<i64>() >= rect.area()
}

fn can_be_grabbed(rect: PxRect, scale: f32, monitors: &[Monitor]) -> bool {
    let strip = PxRect { height: (GRAB_HEIGHT * scale) as i32, ..rect };
    let enough = ((GRAB_WIDTH * scale) as i32, strip.height / 2);
    monitors.iter().any(|m| {
        let (width, height) = strip.overlap(m.work);
        width >= enough.0 && height >= enough.1
    })
}

#[cfg(test)]
mod tests;
