//! What is open right now, and what follows from it.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::state::RewarpUiState;

/// The viewer's picture has faded in completely after this time.
const VIEWER_FADE_SECS: f64 = 0.22;

#[derive(Clone, Copy, Default, Hash)]
pub struct Layers {
    pub viewer: bool,
    pub editor: bool,
    pub photo: bool,
    pub setup: bool,
    pub import: bool,
    pub rename: bool,
    pub close_notice: bool,
    pub news: bool,
    pub logs: bool,
    pub deleting: bool,
    pub cloud: bool,
}

impl Layers {
    pub fn of(state: &RewarpUiState) -> Self {
        Self {
            viewer: state.viewer.clip.is_some(),
            editor: state.editor.is_some(),
            photo: state.photo.is_some() || state.pages.screenshots.is_showing_one(),
            setup: state.link.works() && setup_wanted(state),
            import: state.import.open,
            rename: state.rename.clip.is_some(),
            close_notice: state.frame.close_notice,
            news: state.pages.whats_new.is_some(),
            logs: state.pages.send_logs.is_some(),
            deleting: state.pages.deleting.is_some(),
            cloud: state.pages.cloud.is_open(),
        }
    }

    /// Nothing is open that would use Esc for itself.
    pub fn esc_is_free(self) -> bool {
        !(self.setup || self.any_window())
    }

    /// The app behind must not react to the pointer or keys.
    pub fn block_shell(self, state: &RewarpUiState) -> bool {
        self.any_window() || setup_wanted(state)
    }

    fn any_window(self) -> bool {
        self.viewer
            || self.editor
            || self.photo
            || self.import
            || self.rename
            || self.close_notice
            || self.news
            || self.logs
            || self.deleting
            || self.cloud
    }
}

fn setup_wanted(state: &RewarpUiState) -> bool {
    !state.snapshot.config.app.welcomed || state.first_run.again
}

/// Stands for what fills the window. Another number: another page, or something
/// else is open over it.
pub fn shown(state: &RewarpUiState) -> u64 {
    let mut hasher = DefaultHasher::new();
    let settings = &state.settings;
    (state.browsing.page, &state.pages.view, settings.category, settings.tab, &settings.open_profile).hash(&mut hasher);
    (Layers::of(state), state.viewer.fullscreen).hash(&mut hasher);
    hasher.finish()
}

pub fn viewer_is_opaque(state: &RewarpUiState, now: f64) -> bool {
    let faded_in =
        state.viewer.backdrop.is_some() && now - state.viewer.opened_at >= VIEWER_FADE_SECS;
    state.viewer.clip.is_some() && (state.viewer.fullscreen || faded_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esc_is_free_only_with_nothing_open() {
        assert!(Layers::default().esc_is_free());
        let none = Layers::default();
        for open in [
            Layers { viewer: true, ..none },
            Layers { editor: true, ..none },
            Layers { setup: true, ..none },
            Layers { import: true, ..none },
            Layers { rename: true, ..none },
            Layers { close_notice: true, ..none },
            Layers { news: true, ..none },
            Layers { logs: true, ..none },
            Layers { cloud: true, ..none },
        ] {
            assert!(!open.esc_is_free());
        }
    }

    #[test]
    fn setup_needs_the_recorder_but_blocks_without_it() {
        let mut state = RewarpUiState::for_tests();
        state.snapshot.config.app.welcomed = false;
        for (answered, lost) in [(false, false), (true, true)] {
            (state.link.answered, state.link.lost) = (answered, lost);
            let open = Layers::of(&state);
            assert!(!open.setup && open.block_shell(&state));
        }
        state.link.lost = false;
        // A late answer does not close it.
        state.link.up = false;
        assert!(Layers::of(&state).setup);
        state.snapshot.config.app.welcomed = true;
        let open = Layers::of(&state);
        assert!(!open.setup && !open.block_shell(&state));
    }

    #[test]
    fn another_page_or_window_is_noticed_but_not_another_clip() {
        use crate::state::MainPage;
        use crate::ui::pages::LibraryView;
        let mut state = RewarpUiState::for_tests();
        let mut last = shown(&state);
        assert_eq!(shown(&state), last);
        let changes: [fn(&mut RewarpUiState); 6] = [
            |s| s.navigate(MainPage::AllClips),
            |s| s.pages.view = LibraryView::Folder("Aces".into()),
            |s| s.pages.view = LibraryView::Folder("Aces/Best".into()),
            |s| s.navigate(MainPage::Settings),
            |s| s.settings.open_profile = Some("VALORANT".into()),
            |s| s.viewer.clip = Some(1),
        ];
        for change in changes {
            change(&mut state);
            assert_ne!(std::mem::replace(&mut last, shown(&state)), last);
        }
        state.viewer.clip = Some(2);
        assert_eq!(shown(&state), last);
    }

    #[test]
    fn viewer_hides_the_app_once_faded_in() {
        let mut state = RewarpUiState::for_tests();
        state.viewer.fullscreen = true;
        assert!(!viewer_is_opaque(&state, 9.0));
        state.viewer.clip = Some(1);
        assert!(viewer_is_opaque(&state, 9.0));
        state.viewer.fullscreen = false;
        assert!(!viewer_is_opaque(&state, 9.0));
    }
}
