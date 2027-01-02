//! Which of the viewer's own menus is open, and whose click it is.

use super::*;
use crate::ui::pages::widgets;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ViewerMenu {
    More,
    Speed,
    Smoothness,
}

/// The open menu, with the opening of the clip it belongs to: going to another
/// clip closes it by itself.
type OpenMenu = Option<(ViewerMenu, u64)>;

/// Whether something lay over the viewer, so a click only puts that away.
#[derive(Clone, Copy, Default)]
struct Covered {
    now: bool,
    at_press: bool,
}

fn open_slot() -> Id {
    Id::new("viewer_menu_open")
}

fn covered_slot() -> Id {
    Id::new("viewer_covered")
}

pub(super) fn is_open(ctx: &egui::Context, state: &RewarpUiState, menu: ViewerMenu) -> bool {
    let open = ctx.data(|d| d.get_temp::<OpenMenu>(open_slot())).flatten();
    open == Some((menu, state.viewer.clip_since.to_bits()))
}

fn set_open(ctx: &egui::Context, state: &RewarpUiState, menu: Option<ViewerMenu>) {
    let open: OpenMenu = menu.map(|m| (m, state.viewer.clip_since.to_bits()));
    ctx.data_mut(|d| d.insert_temp(open_slot(), open));
}

pub(super) fn close(ctx: &egui::Context, state: &RewarpUiState) {
    set_open(ctx, state, None);
}

/// A menu of the bar over the picture, which has to stay as long.
pub(super) fn holds_the_bar(ctx: &egui::Context, state: &RewarpUiState) -> bool {
    [ViewerMenu::Speed, ViewerMenu::Smoothness].into_iter().any(|menu| is_open(ctx, state, menu))
}

pub(super) fn any_open(ctx: &egui::Context, state: &RewarpUiState) -> bool {
    state.viewer.compress_open
        || holds_the_bar(ctx, state)
        || (!state.viewer.fullscreen && is_open(ctx, state, ViewerMenu::More))
}

/// Notes what is open before anything of this frame changes it.
pub(super) fn begin_frame(state: &RewarpUiState, f: &ViewerFrame) {
    let now = f.modal_blocked || state.pages.clip_menu.is_some() || any_open(f.ctx, state);
    let (pressed, held) = f.ctx.input(|i| {
        let p = &i.pointer;
        (p.any_pressed(), p.any_down() || p.any_released())
    });
    f.ctx.data_mut(|d| {
        let covered = d.get_temp_mut_or_default::<Covered>(covered_slot());
        // Some menus close on the press; the release then belongs to them too.
        covered.at_press = if pressed { now } else { covered.at_press && held };
        covered.now = now;
    });
}

/// The click of this frame belongs to a menu or question, not to the viewer.
pub(super) fn click_is_taken(ctx: &egui::Context) -> bool {
    let covered = ctx.data(|d| d.get_temp::<Covered>(covered_slot())).unwrap_or_default();
    covered.now || covered.at_press
}

/// A menu that its button opens and closes. `build` returns true on a pick.
pub(super) fn attached(
    state: &mut RewarpUiState,
    f: &ViewerFrame,
    menu: ViewerMenu,
    button: &Response,
    pos: Pos2,
    width: f32,
    build: impl FnOnce(&mut Ui, &mut RewarpUiState) -> bool,
) {
    let ctx = f.ctx;
    let id = Id::new(("viewer_menu", menu as u8));
    if button.clicked() {
        let open = !is_open(ctx, state, menu);
        set_open(ctx, state, open.then_some(menu));
        widgets::forget_menu(ctx, id);
    }
    if !is_open(ctx, state, menu) {
        return;
    }
    let esc = ctx.input(|i| i.key_pressed(Key::Escape));
    let mut picked = false;
    let done = widgets::popup_menu(ctx, id, pos, width, |ui| picked = build(ui, state));
    // For the menu its button is "outside". Leave that click to the button, or
    // the press would close the menu and the release open it again.
    if picked || (done && (esc || !button.contains_pointer())) {
        close(ctx, state);
        widgets::forget_menu(ctx, id);
    }
}
