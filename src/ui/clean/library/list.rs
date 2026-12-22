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
    let indices = build_list(state, &key);
    state.clean.list_cache = ClipListCache { key: Some(key), indices: indices.clone() };
    indices
}

pub(in crate::ui) fn build_list(state: &RewarpUiState, key: &ListKey) -> Rc<[usize]> {
    let (_, view, game, query, sort) = key;
    let src = if *view == LibraryView::Trash { Source::Trash } else { Source::Library };
    let clips = clips_of(state, src);
    let mut idx: Vec<usize> = (0..clips.len())
        .filter(|&i| {
            let c = &clips[i];
            let in_view = match view {
                // Clips filed in a folder live in that folder, not in the main list.
                LibraryView::All => c.collection.is_none() || src == Source::Trash,
                LibraryView::Trash => true,
                LibraryView::Favorites => c.favorite,
                LibraryView::Folder(f) => c.collection.as_deref() == Some(f.as_str()),
            };
            in_view
                && game.as_ref().is_none_or(|g| &c.game == g)
                && (query.is_empty()
                    || c.title.to_lowercase().contains(query.as_str())
                    || c.game.to_lowercase().contains(query.as_str()))
        })
        .collect();
    if src == Source::Library {
        match sort {
            SortOrder::Newest => idx.sort_by(|&a, &b| {
                (clips[b].created_at_unix, clips[b].id).cmp(&(clips[a].created_at_unix, clips[a].id))
            }),
            SortOrder::Oldest => idx.sort_by(|&a, &b| {
                (clips[a].created_at_unix, clips[a].id).cmp(&(clips[b].created_at_unix, clips[b].id))
            }),
            SortOrder::Longest => idx.sort_by(|&a, &b| clips[b].duration_secs.total_cmp(&clips[a].duration_secs)),
        }
    }
    idx.into()
}

/// Newest clips for Home, cached on the clip revision.
pub(in crate::ui) fn recent_clips(state: &mut RewarpUiState) -> Rc<[usize]> {
    let key: ListKey = (state.clips_rev, LibraryView::All, None, String::new(), SortOrder::Newest);
    if state.clean.home_cache.key.as_ref() == Some(&key) {
        return state.clean.home_cache.indices.clone();
    }
    // Home shows every clip, filed or not, newest first.
    let clips = &state.snapshot.library.clips;
    let mut idx: Vec<usize> = (0..clips.len()).collect();
    idx.sort_by(|&a, &b| (clips[b].created_at_unix, clips[b].id).cmp(&(clips[a].created_at_unix, clips[a].id)));
    let indices: Rc<[usize]> = idx.into();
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
        let e = map.entry(c.game.as_str()).or_insert((0, c.created_at_unix));
        e.0 += 1;
        e.1 = e.1.max(c.created_at_unix);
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
