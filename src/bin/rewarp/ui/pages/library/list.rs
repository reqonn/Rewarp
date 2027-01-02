//! Which clips are shown: filter, search and order, remembered between frames.

use super::*;

/// Which list a grid shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(in crate::ui) enum Source {
    #[default]
    Library,
    Trash,
}

pub(in crate::ui) fn clips_of(state: &RewarpUiState, src: Source) -> &[SavedClip] {
    match src {
        Source::Library => &state.snapshot.library.clips,
        Source::Trash => &state.snapshot.library.trash,
    }
}

// ---------------------------------------------------------------------------
// Cached clip lists

pub(in crate::ui) type ListKey = (u64, LibraryView, Option<String>, String, ClipSort);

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
        state.pages.view.clone(),
        state.pages.game_filter.clone(),
        query,
        state.browsing.sort,
    );
    if state.pages.list_cache.key.as_ref() == Some(&key) {
        return state.pages.list_cache.indices.clone();
    }
    if state.pages.list_cache.key.as_ref().is_some_and(|before| (&before.1, &before.2, &before.3) != (&key.1, &key.2, &key.3)) {
        state.marked.clear();
    }
    let (_, view, game, query, sort) = &key;
    let trash = *view == LibraryView::Trash;
    let clips = if trash { &state.snapshot.library.trash } else { &state.snapshot.library.clips };
    // The Trash stays as it is: deleted last comes first.
    let indices: Rc<[usize]> = pick(clips, Some(view), game.as_deref(), query, (!trash).then_some(*sort)).into();
    // One that is no favorite any more, was moved or deleted.
    state.marked.keep_only(indices.iter().map(|&i| clips[i].id));
    state.pages.list_cache = ClipListCache { key: Some(key), indices: indices.clone() };
    indices
}

/// Whether the page is one of the library with clips to choose: not the Trash,
/// and not Home, which only has the newest.
pub(in crate::ui) fn is_library(state: &RewarpUiState) -> bool {
    state.browsing.page == crate::state::MainPage::AllClips && state.pages.view != LibraryView::Trash
}

/// Marks everything the page shows.
pub(in crate::ui) fn mark_all(state: &mut RewarpUiState) {
    if is_library(state) {
        let list = visible_clips(state);
        state.marked.ids = list.iter().map(|&i| state.snapshot.library.clips[i].id).collect();
    }
}

/// Whether there is nothing more to mark on this page. On Home each is marked by
/// itself.
pub(in crate::ui) fn all_marked(state: &mut RewarpUiState) -> bool {
    !is_library(state) || state.marked.ids.len() >= visible_clips(state).len()
}

/// Whether every marked clip is a favorite already.
pub(in crate::ui) fn all_starred(state: &RewarpUiState) -> bool {
    let marked: std::collections::HashSet<i64> = state.marked.ids.iter().copied().collect();
    let mut chosen = state.snapshot.library.clips.iter().filter(|c| marked.contains(&c.id)).peekable();
    chosen.peek().is_some() && chosen.all(|c| c.favorite)
}

/// The one filter and order for clips: places in `clips` of those that fit.
/// No `view` takes them from everywhere; `query` is in small letters; without
/// `sort` they stay as they are.
fn pick(clips: &[SavedClip], view: Option<&LibraryView>, game: Option<&str>, query: &str, sort: Option<ClipSort>) -> Vec<usize> {
    // Clips filed in a folder live in that folder, not in the list above it. Who
    // looks for something finds them there as well.
    let deep = !query.is_empty() || game.is_some();
    let fits = |c: &SavedClip| {
        let its = c.collection.as_deref();
        let in_view = match view {
            None | Some(LibraryView::Trash) => true,
            Some(LibraryView::All) => deep || its.is_none(),
            Some(LibraryView::Favorites) => c.favorite,
            Some(LibraryView::Folder(f)) => its.is_some_and(|its| its == f || deep && folders::is_within(its, f)),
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
    let places = if is_library(state) { visible_clips(state) } else { recent_clips(state) };
    places.iter().filter_map(|&i| state.snapshot.library.clips.get(i)).map(|c| c.id).collect()
}

/// Newest clips for Home, cached on the clip revision.
pub(in crate::ui) fn recent_clips(state: &mut RewarpUiState) -> Rc<[usize]> {
    let key: ListKey = (state.clips_rev, LibraryView::All, None, String::new(), ClipSort::Newest);
    if state.pages.home_cache.key.as_ref() == Some(&key) {
        return state.pages.home_cache.indices.clone();
    }
    // Home shows every clip, filed or not, newest first.
    let indices: Rc<[usize]> = pick(&state.snapshot.library.clips, None, None, "", Some(ClipSort::Newest)).into();
    state.pages.home_cache = ClipListCache { key: Some(key), indices: indices.clone() };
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
    use crate::state::MainPage;
    use crate::ui::viewer::tests::clip;

    fn library(clips: Vec<SavedClip>) -> RewarpUiState {
        let mut state = RewarpUiState::for_tests();
        state.snapshot.library.clips = clips;
        state.browsing.page = MainPage::AllClips;
        state
    }

    #[test]
    fn clips_have_a_fixed_order_for_equal_dates_and_lengths() {
        let one = |id, made_at, secs| SavedClip { made_at, secs, ..clip(id) };
        let mut state = library(vec![one(1, 10, 5.0), one(3, 20, 5.0), one(2, 20, 9.0)]);
        for (sort, ids) in [(ClipSort::Newest, [3, 2, 1]), (ClipSort::Oldest, [1, 2, 3]), (ClipSort::Longest, [2, 3, 1])] {
            state.browsing.sort = sort;
            assert_eq!(page_order(&mut state), ids);
        }
        // Home keeps to the newest.
        state.browsing.page = MainPage::Home;
        assert_eq!(page_order(&mut state), [3, 2, 1]);
    }

    #[test]
    fn search_game_and_folder_narrow_the_list() {
        let mut state = library(vec![
            clip(1),
            SavedClip { game: "KÄSE Quest".into(), favorite: true, ..clip(2) },
            SavedClip { collection: Some("Best".into()), ..clip(3) },
            SavedClip { collection: Some("Best/Of".into()), ..clip(4) },
            SavedClip { collection: Some("Bester".into()), ..clip(5) },
        ]);
        assert_eq!(page_order(&mut state), [1, 2]);
        state.browsing.search = "  käse ".into();
        assert_eq!(page_order(&mut state), [2]);
        // Also what is in a folder.
        state.browsing.search = "ace 4".into();
        assert_eq!(page_order(&mut state), [4]);
        state.browsing.search.clear();
        state.pages.game_filter = Some("Valorant".into());
        assert_eq!(page_order(&mut state), [1, 3, 4, 5]);
        state.pages.view = LibraryView::Folder("Best".into());
        assert_eq!(page_order(&mut state), [3, 4]);
        state.pages.game_filter = None;
        state.pages.view = LibraryView::Favorites;
        assert_eq!(page_order(&mut state), [2]);
        state.pages.view = LibraryView::Folder("Best".into());
        assert_eq!(page_order(&mut state), [3]);
        state.browsing.page = MainPage::Home;
        assert_eq!(page_order(&mut state), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_range_starts_at_the_clip_clicked_last() {
        let mut state = library((1..=6).map(clip).collect());
        let list = visible_clips(&mut state);
        select_click(&mut state, &list, 1, true, false);
        assert_eq!(state.marked.ids, [2]);
        // A new clip moves it on by one place.
        state.snapshot.library.clips.push(clip(0));
        state.clips_rev += 1;
        let list = visible_clips(&mut state);
        select_click(&mut state, &list, 4, false, true);
        assert_eq!(state.marked.ids, [2, 3, 4]);
    }

    #[test]
    fn marks_go_with_what_is_out_of_sight() {
        let mut state = library(vec![clip(1), clip(2)]);
        visible_clips(&mut state);
        let mark = |state: &mut RewarpUiState| state.marked.ids = vec![1, 2];
        mark(&mut state);
        // Another order, or a new clip: they are all still there.
        state.browsing.sort = ClipSort::Oldest;
        state.clips_rev += 1;
        visible_clips(&mut state);
        assert_eq!(state.marked.ids.len(), 2);
        // One was deleted, by another program or by itself.
        state.marked.anchor = Some(2);
        state.snapshot.library.clips.pop();
        state.clips_rev += 1;
        visible_clips(&mut state);
        assert_eq!((state.marked.ids.as_slice(), state.marked.anchor), ([1].as_slice(), None));
        state.browsing.search = "ace 1".into();
        visible_clips(&mut state);
        assert!(state.marked.ids.is_empty());
        mark(&mut state);
        state.pages.game_filter = Some("Valorant".into());
        visible_clips(&mut state);
        assert!(state.marked.ids.is_empty());
        mark(&mut state);
        state.navigate(MainPage::Home);
        assert!(state.marked.ids.is_empty());
    }
}
