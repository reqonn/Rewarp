//! How bright ordinary white is on the recorded screen, if that shows HDR. Its
//! pictures then hold light instead of colours, and only with this number they
//! come out as they look on the screen. It can change at any time: HDR goes on
//! and off, its brightness has a slider in the settings of Windows, and a game
//! can go to another screen.

use super::asked::Asked;
use super::surface::hdr_on;
use super::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

const ASK_EVERY: i64 = SECOND / 2;
/// When Windows does not say it. As everywhere here 1 is 80 nits.
const USUAL_WHITE: f32 = 2.5;

pub(super) struct Light {
    asked: Asked<isize, Option<f32>>,
    /// The screen that was asked about last, and when it is time again.
    screen: isize,
    ask_at: i64,
    /// `None` on an ordinary screen.
    pub(super) white: Option<f32>,
}

impl Light {
    /// Takes a moment.
    pub(super) fn of(screen: Option<HMONITOR>) -> Self {
        let screen = screen.map_or(0, |screen| screen.0 as isize);
        let mut look = Look::default();
        let white = look.at(screen);
        Self { asked: Asked::new(move |screen| look.at(screen)), screen, ask_at: 0, white }
    }

    /// Before every picture: what the last answer was, and the next question.
    pub(super) fn look(&mut self, screen: Option<HMONITOR>, now: i64) {
        let screen = screen.map_or(0, |screen| screen.0 as isize);
        self.white = self.asked.answer().unwrap_or(self.white);
        if (screen != self.screen || now >= self.ask_at) && self.asked.ask(screen) {
            (self.screen, self.ask_at) = (screen, now + ASK_EVERY);
        }
    }
}

#[derive(Default)]
struct Look {
    /// Says when something about the screens has changed.
    factory: Option<IDXGIFactory1>,
    /// A screen, and whether it shows HDR.
    known: Option<(isize, bool)>,
}

impl Look {
    fn at(&mut self, screen: isize) -> Option<f32> {
        // SAFETY: plain calls on a live object, here and below.
        if !self.factory.as_ref().is_some_and(|factory| unsafe { factory.IsCurrent() }.as_bool()) {
            (self.factory, self.known) = (unsafe { CreateDXGIFactory1() }.ok(), None);
        }
        let monitor = HMONITOR(screen as *mut _);
        if self.known.is_none_or(|(of, _)| of != screen) {
            self.known = Some((screen, hdr_on(self.factory.as_ref()?, monitor) == Some(true)));
        }
        let hdr = self.known.is_some_and(|(_, hdr)| hdr);
        hdr.then(|| crate::win_ffi::ordinary_white(monitor).unwrap_or(USUAL_WHITE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_that_is_gone_is_an_ordinary_one() {
        let mut light = Light::of(None);
        assert_eq!(light.white, None);
        light.look(Some(HMONITOR(7 as *mut _)), 1);
        light.look(None, 2 * ASK_EVERY);
        assert_eq!(light.white, None);
    }

    /// `cargo test --lib light::tests::what_windows_says -- --ignored --nocapture`
    #[test]
    #[ignore = "only shows what this PC has"]
    fn what_windows_says_about_each_screen() {
        for screen in crate::win_ffi::monitors() {
            let start = std::time::Instant::now();
            let mut look = Look::default();
            let (white, first) = (look.at(screen.handle), start.elapsed());
            look.at(screen.handle);
            println!("{}: {white:?}; took {first:?}, then {:?}", screen.name, start.elapsed() - first);
        }
    }
}
