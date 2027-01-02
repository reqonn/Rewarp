//! Notices when nothing is captured although it should be, so that the user hears
//! of it while playing, and not when there is no clip.

use rewarp::ipc::CaptureTrouble;

use super::*;

/// A game can take a while to show something, and a driver to start again.
const LASTS: Duration = Duration::from_secs(10);
/// Video does not come at an even pace.
const COMES_WITHIN: Duration = Duration::from_secs(1);
/// When it happens again sooner, the user knows already.
const TELL_AGAIN: Duration = Duration::from_secs(600);

/// How the capture looks right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seen {
    Works,
    Fails(CaptureTrouble),
    /// The game is behind other windows, so it need not show anything.
    Hidden,
}

#[derive(Default)]
pub(super) struct Silence {
    last_video: Option<Instant>,
    since: Option<Instant>,
    trouble: Option<CaptureTrouble>,
    told: Option<Instant>,
}

impl Silence {
    pub(super) fn video_came(&mut self, now: Instant) {
        self.last_video = Some(now);
    }

    pub(super) fn is_video_coming(&self, now: Instant) -> bool {
        self.last_video.is_some_and(|last| now.duration_since(last) < COMES_WITHIN)
    }

    pub(super) fn trouble(&self) -> Option<CaptureTrouble> {
        self.trouble
    }

    /// True when there is trouble now, or none any more.
    pub(super) fn look(&mut self, seen: Seen, now: Instant) -> bool {
        let before = self.trouble;
        match seen {
            Seen::Works => (self.since, self.trouble) = (None, None),
            Seen::Hidden => self.since = None,
            Seen::Fails(why) => {
                let since = *self.since.get_or_insert(now);
                if now.duration_since(since) >= LASTS {
                    // Every new try can look a little different.
                    self.trouble.get_or_insert(why);
                }
            }
        }
        self.trouble != before
    }

    /// Whether the user should hear of it. Only asked when there is trouble.
    pub(super) fn is_news(&mut self, now: Instant) -> bool {
        let is_known = self.told.is_some_and(|told| now.duration_since(told) < TELL_AGAIN);
        if !is_known {
            self.told = Some(now);
        }
        !is_known
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAILS: Seen = Seen::Fails(CaptureTrouble::NoEncoder);

    #[test]
    fn only_what_lasts_is_trouble() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut silence = Silence::default();
        assert!(!silence.look(FAILS, at(0)) && !silence.look(FAILS, at(9)));
        assert!(!silence.look(Seen::Works, at(9)), "it was nothing");
        assert!(!silence.look(FAILS, at(10)) && !silence.look(FAILS, at(19)));
        assert!(silence.look(FAILS, at(20)));
        assert_eq!(silence.trouble(), Some(CaptureTrouble::NoEncoder));
        // Another try begins without a picture as well.
        assert!(!silence.look(Seen::Fails(CaptureTrouble::NoPicture), at(21)));
        assert!(silence.look(Seen::Works, at(22)));
        assert_eq!(silence.trouble(), None);
    }

    #[test]
    fn a_game_in_the_background_need_not_show_anything() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut silence = Silence::default();
        silence.look(FAILS, at(0));
        assert!(!silence.look(Seen::Hidden, at(9)));
        assert!(!silence.look(FAILS, at(11)), "counted from here");
        assert!(silence.look(FAILS, at(21)));
        // Going to the desktop to see what is wrong does not solve it.
        assert!(!silence.look(Seen::Hidden, at(22)));
        assert!(silence.trouble().is_some());
    }

    #[test]
    fn it_is_not_told_all_the_time() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut silence = Silence::default();
        assert!(silence.is_news(at(0)));
        assert!(!silence.is_news(at(300)));
        assert!(silence.is_news(at(600)));
    }

    #[test]
    fn video_may_come_in_heaps() {
        let (start, mut silence) = (Instant::now(), Silence::default());
        assert!(!silence.is_video_coming(start));
        silence.video_came(start);
        assert!(silence.is_video_coming(start + Duration::from_millis(900)));
        assert!(!silence.is_video_coming(start + Duration::from_millis(1100)));
    }
}
