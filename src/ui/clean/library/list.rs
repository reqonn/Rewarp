//! Which clips are shown: filter, search and order, remembered between frames.

use super::*;

/// Which list a grid shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(in crate::ui) enum Source {
    #[default]
    Library,
    Trash,
}

pub(in crate::ui) fn clips_of(state: &RewarpUiState, src: Source) -> &[ClipRecord] {
    match src {
        Source::Library => &state.snapshot.library.clips,
        Source::Trash => &state.snapshot.library.trash,
    }
}

// ---------------------------------------------------------------------------
// Cached clip lists

pub(in crate::ui) type ListKey = (u64, LibraryView, Option<String>, String, SortOrder);

#[derive(Default)]
pub(in crate::ui) struct ClipListCache {
    pub(super) key: Option<ListKey>,
    pub(super) indices: Rc<[usize]>,
}

/// Indices into the clip list for the current view, game filter, search and
/// sort. Rebuilt only when one of those changes, not every frame.
pub(in crate::ui) fn visible_clips(state: &mut RewarpUiState) -> Rc<[usize]> {
    let query = state.browsing.search.trim().to_lowercase();
    let key: ListKey = (
        state.clips_rev,
        state.clean.view.clone(),
        state.clean.game_filter.clone(),
        query,
        state.browsing.sort,
    );
    if state.clean.list_cache.key.as_ref() == Some(&key) {
        return state.clean.list_cache.indices.clone();
    }
    // What is marked but cannot be seen any more would be deleted unseen.
    if state.clean.list_cache.key.as_ref().is_some_and(|before| (&before.1, &before.2, &before.3) != (&key.1, &key.2, &key.3)) {
        state.marked.clear();
    }
    let (_, view, game, query, sort) = &key;
    let trash = *view == LibraryView::Trash;
    let clips = clips_of(state, if trash { Source::Trash } else { Source::Library });
    // The Trash stays as it is: deleted last comes first.
    let indices: Rc<[usize]> = pick(clips, Some(view), game.as_deref(), query, (!trash).then_some(*sort)).into();
    state.clean.list_cache = ClipListCache { key: Some(key), indices: indices.clone() };
    indices
}

/// The one filter and order for clips: places in `clips` of those that fit.
/// No `view` takes them from everywhere; `query` is in small letters; without
/// `sort` they stay as they are.
fn pick(clips: &[ClipRecord], view: Option<&LibraryView>, game: Option<&str>, query: &str, sort: Option<SortOrder>) -> Vec<usize> {
    let fits = |c: &ClipRecord| {
        let in_view = match view {
            None | Some(LibraryView::Trash) => true,
            // Clips filed in a folder live in that folder, not in the main list.
            Some(LibraryView::All) => c.collection.is_none(),
            Some(LibraryView::Favorites) => c.favorite,
            Some(LibraryView::Folder(f)) => c.collection.as_deref() == Some(f.as_str()),
        };
        in_view
            && game.is_none_or(|g| c.game == g)
            && (query.is_empty() || c.title.to_lowercase().contains(query) || c.game.to_lowercase().contains(query))
    };
    let mut places: Vec<usize> = (0..clips.len()).filter(|&i| fits(&clips[i])).collect();
    if let Some(sort) = sort {
        places.sort_by(|&a, &b| sort.compare(&clips[a], &clips[b]));
    }
    places
}

/// The clips of the page behind the viewer, in their order there. Other pages
/// than the library have all of them, like Home.
pub(in crate::ui) fn page_order(state: &mut RewarpUiState) -> Vec<i64> {
    let library = state.browsing.page == crate::state::NavTab::AllClips && state.clean.view != LibraryView::Trash;
    let places = if library { visible_clips(state) } else { recent_clips(state) };
    places.iter().filter_map(|&i| state.snapshot.library.clips.get(i)).map(|c| c.id).collect()
}

/// Newest clips for Home, cached on the clip revision.
pub(in crate::ui) fn recent_clips(state: &mut RewarpUiState) -> Rc<[usize]> {
    let key: ListKey = (state.clips_rev, LibraryView::All, None, String::new(), SortOrder::Newest);
    if state.clean.home_cache.key.as_ref() == Some(&key) {
        return state.clean.home_cache.indices.clone();
    }
    // Home shows every clip, filed or not, newest first.
    let indices: Rc<[usize]> = pick(&state.snapshot.library.clips, None, None, "", Some(SortOrder::Newest)).into();
    state.clean.home_cache = ClipListCache { key: Some(key), indices: indices.clone() };
    indices
}

/// Games with clip counts, most clips first (newest activity breaks ties).
pub(in crate::ui) fn game_list(state: &RewarpUiState) -> Vec<(String, usize)> {
    // Cached until the clips change (asked several times per frame).
    thread_local! {
        static CACHE: std::cell::RefCell<(u64, Vec<(String, usize)>)> = const { std::cell::RefCell::new((u64::MAX, Vec::new())) };
    }
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.0 != state.clips_rev {
            *c = (state.clips_rev, build_game_list(state));
        }
        c.1.clone()
    })
}

pub(in crate::ui) fn build_game_list(state: &RewarpUiState) -> Vec<(String, usize)> {
    let mut map: std::collections::HashMap<&str, (usize, i64)> = Default::default();
    for c in &state.snapshot.library.clips {
        let e = map.entry(c.game.as_str()).or_insert((0, c.made_at));
        e.0 += 1;
        e.1 = e.1.max(c.made_at);
    }
    let mut v: Vec<(&str, (usize, i64))> = map.into_iter().collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(b.1 .1.cmp(&a.1 .1)));
    v.into_iter().map(|(g, (n, _))| (g.to_owned(), n)).collect()
}

pub(in crate::ui) fn view_key(view: &LibraryView) -> String {
    match view {
        LibraryView::All => "all".into(),
        LibraryView::Favorites => "fav".into(),
        LibraryView::Trash => "trash".into(),
        LibraryView::Folder(f) => format!("folder:{f}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::NavTab;
    use crate::ui::viewer::tests::clip;

    fn library(clips: Vec<ClipRecord>) -> RewarpUiState {
        let mut state = RewarpUiState::for_tests();
        state.snapshot.library.clips = clips;
        state.browsing.page = NavTab::AllClips;
        state
    }

    #[test]
    fn clips_have_a_fixed_order_for_equal_dates_and_lengths() {
        let one = |id, made_at, secs| ClipRecord { made_at, secs, ..clip(id) };
        let mut state = library(vec![one(1, 10, 5.0), one(3, 20, 5.0), one(2, 20, 9.0)]);
        for (sort, ids) in [(SortOrder::Newest, [3, 2, 1]), (SortOrder::Oldest, [1, 2, 3]), (SortOrder::Longest, [2, 3, 1])] {
            state.browsing.sort = sort;
            assert_eq!(page_order(&mut state), ids);
        }
        // Home keeps to the newest.
        state.browsing.page = NavTab::Home;
        assert_eq!(page_order(&mut state), [3, 2, 1]);
    }

    #[test]
    fn search_game_and_folder_narrow_the_list() {
        let mut state = library(vec![
            clip(1),
            ClipRecord { game: "KÄSE Quest".into(), favorite: true, ..clip(2) },
            ClipRecord { collection: Some("Best".into()), ..clip(3) },
        ]);
        assert_eq!(page_order(&mut state), [1, 2]);
        state.browsing.search = "  käse ".into();
        assert_eq!(page_order(&mut state), [2]);
        state.browsing.search.clear();
        state.clean.game_filter = Some("Valorant".into());
        assert_eq!(page_order(&mut state), [1]);
        state.clean.game_filter = None;
        state.clean.view = LibraryView::Favorites;
        assert_eq!(page_order(&mut state), [2]);
        state.clean.view = LibraryView::Folder("Best".into());
        assert_eq!(page_order(&mut state), [3]);
        state.browsing.page = NavTab::Home;
        assert_eq!(page_order(&mut state), [1, 2, 3]);
    }

    #[test]
    fn marks_go_with_what_is_out_of_sight() {
        let mut state = library(vec![clip(1), clip(2)]);
        visible_clips(&mut state);
        let mark = |state: &mut RewarpUiState| state.marked.ids = vec![1, 2];
        mark(&mut state);
        // Another order, or a new clip: they are all still there.
        state.browsing.sort = SortOrder::Oldest;
        state.clips_rev += 1;
        visible_clips(&mut state);
        assert_eq!(state.marked.ids.len(), 2);
        state.browsing.search = "ace 1".into();
        visible_clips(&mut state);
        assert!(state.marked.ids.is_empty());
        mark(&mut state);
        state.clean.game_filter = Some("Valorant".into());
        visible_clips(&mut state);
        assert!(state.marked.ids.is_empty());
        mark(&mut state);
        state.navigate(NavTab::Home);
        assert!(state.marked.ids.is_empty());
    }
}
