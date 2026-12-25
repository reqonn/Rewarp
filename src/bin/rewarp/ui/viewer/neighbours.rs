//! The clips before and after the open one.

use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};

/// The list the clip was opened from (a folder, a game), if it is known.
fn came_from(state: &RewarpUiState) -> Option<&[i64]> {
    state.viewer.list.as_deref()
}

/// The clips around `clip_id`, in the order the user saw them in.
pub(super) fn listed(state: &mut RewarpUiState, clip_id: i64, trashed: bool) -> Vec<i64> {
    if trashed {
        return crate::ui::pages::trash::order(state);
    }
    match came_from(state).filter(|list| list.contains(&clip_id)) {
        Some(list) => list.to_vec(),
        None => crate::ui::pages::page_order(state),
    }
}

/// The clip before and the clip after `clip_id`, as the user saw them listed.
pub(super) fn neighbours(state: &mut RewarpUiState, clip_id: i64, trashed: bool) -> (Option<i64>, Option<i64>) {
    let list = listed(state, clip_id, trashed);
    // The list may be from when the clip was opened: skip what was deleted since.
    beside(&list, clip_id, |id| trashed || state.snapshot.library.clips.iter().any(|c| c.id == id))
}

fn beside(list: &[i64], id: i64, there: impl Fn(i64) -> bool) -> (Option<i64>, Option<i64>) {
    let Some(at) = list.iter().position(|i| *i == id) else { return (None, None) };
    let prev = list[..at].iter().rev().copied().find(|i| there(*i));
    let next = list[at + 1..].iter().copied().find(|i| there(*i));
    (prev, next)
}

/// The neighbours with their thumbnail paths.
#[derive(Clone, Default)]
pub(super) struct Around {
    pub prev: Option<i64>,
    pub next: Option<i64>,
    pub thumbs: [Option<Arc<str>>; 2],
}

/// `neighbours`, worked out again only when a list, the clip or the search
/// changed: sorting the library in every frame is wasted work.
pub(super) fn cached(ctx: &egui::Context, state: &mut RewarpUiState, clip_id: i64, trashed: bool) -> Around {
    let mut key = DefaultHasher::new();
    (clip_id, trashed, state.clips_rev, state.viewer.clip_since.to_bits()).hash(&mut key);
    (came_from(state), &state.browsing.search, state.browsing.sort as u8, state.browsing.page as u8).hash(&mut key);
    (&state.pages.view, &state.pages.game_filter).hash(&mut key);
    let key = key.finish();

    let slot = Id::new("viewer_neighbours");
    if let Some((_, kept)) = ctx.data(|d| d.get_temp::<(u64, Around)>(slot)).filter(|(k, _)| *k == key) {
        return kept;
    }
    let (prev, next) = neighbours(state, clip_id, trashed);
    let thumb = |id: Option<i64>| Some(Arc::from(state.any_clip(id?)?.picture.as_str()));
    let around = Around { prev, next, thumbs: [thumb(prev), thumb(next)] };
    ctx.data_mut(|d| d.insert_temp(slot, (key, around.clone())));
    around
}
