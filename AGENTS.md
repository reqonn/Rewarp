# Working on Rewarp

Instructions for anyone (human or AI agent) changing this repo. Read
`docs/ARCHITECTURE.md` for how the pieces fit and `DESIGN.md` for how it should
look.

## Check before you commit

```powershell
powershell -ExecutionPolicy Bypass -File tools/check.ps1
```

It runs `cargo check` with warnings as errors, for all targets and once more as
it is released, `cargo clippy` for likely bugs, then `cargo test --workspace`.
All must pass.

Do not run `cargo fmt` on whole files: the existing code is not rustfmt-clean
and a whole-file format buries the real change. Format only what you touch.

## Bugs

- Find the cause before fixing anything. Say how you know it is the cause.
- Every fixed bug gets a test that fails without the fix.
- Go through [docs/REVIEW.md](docs/REVIEW.md) before opening a pull request.
- Check each point of a review bot against the code. Fix what is real, and say
  why the rest is not.
- Say what was not tested.

## Branches

- One branch per change, named `fix/...`, `feat/...`, `perf/...`,
  `refactor/...` or `docs/...`, cut from `main`.
- Each branch should make sense as its own pull request: one topic, a short
  description of what changed and why, and how it was tested.

## UI rules

1. **Build screens from `src/ui_kit/`.** Buttons, dialogs, toggles and icons
   come from the kit. If a screen needs a widget the kit lacks, add it to the
   kit first, then use it.
2. **Theme tokens only.** Colours, spacing, radii and font sizes come from
   `ui_kit::theme`. No new `Color32::from_rgb(..)` or magic numbers in screens.
   The user chooses the theme and the accent colour, so the greys and the
   accent are functions (`color::surface()`): never keep one in a constant.
3. **Icons by name.** Use `ui_kit::icons::SETTINGS`, not raw glyphs, so an icon
   can be swapped in one place.
4. **Every confirmation is a `ConfirmDialog`.** Title is a question, buttons
   name the action, destructive actions use `.destructive()`. Any other dialog
   window uses `ui_kit::modal` (dimmed backdrop, Esc and outside-click close,
   one card style); numeric −/+ pills use `pages::widgets::stepper`.
5. **One look everywhere.** Menus use `pages::widgets::popup_menu` /
   `menu_item` / `submenu`; pop-outs use `widgets::popout`; dropdowns use
   `widgets::dropdown`; every "x" is `ui_kit::close_button`. Hover must be visibly lighter (`color::hover()` or
   `menu_hover()` on dark fills). No white outlines; tone-on-tone panels.
6. **The accent means "chosen" or "go".** It (`color::accent()`, which comes with
   the theme until the user takes another, with `accent_soft()` behind it and
   `on_accent()` for words on it) is for switches that are on, ticks, the chosen tile or filter,
   the icon of the open tool, the first entry of a menu and the main action of
   a screen (`Button::accent`, one at a time). Sliders, handles and frames are
   white. Timeline tracks have their own colours (`theme::track`); red (`DANGER`) only for destructive actions
   and live recording.
7. **Own wording.** Short, plain, standard words, like any normal app; never
   copy another app's text. Nothing cute, no explanations. Labels are clear at
   first sight ("Voice chat", not "Voice"). Use the terms OBS and other
   recorders use ("CQP", "Bitrate", "Audio sources"), never made-up ones. Release notes follow
   [docs/RELEASING.md](docs/RELEASING.md). Made-up clip names show as "Untitled"; unknown games as "Unknown".
8. **Nothing jumps.** Text keeps its position across states (no padding that
   only appears on hover); animations are short (≤ 0.16 s) and never block. A
   window placed by its own size (centred, growing upwards) calls
   `ui_kit::settle`; scrolling pages use `pages::widgets::page_scroll`.
9. **Don't ask what nobody needs to decide.** No formats, codecs or quality
   choices when saving; pick the best and do it. Descriptions in the settings
   are one short sentence.

## Code layout rules

- New files stay under about 800 lines. A new screen gets its own
  module under `src/bin/rewarp/ui/`.
- `src/` itself is the library that all programs share; what only one program
  needs goes into its folder in `src/bin/`.
- Look at "Shared helpers" in `docs/ARCHITECTURE.md` before writing a helper.
  The second place that needs the same code moves it there.
- Every file starts with a `//!` line that says what it is for.
- Shared logic goes in the lib crate (`src/lib.rs` modules) so the window and the
  recorder can both use it.
- Whatever goes wrong is in the log with its reason (`log::warn`, or
  `warn_once` for what repeats): a problem report has nothing else. Never write
  clip names, device names, web addresses or keys there.
- The window never blocks on disk, network or the recorder. Slow work runs
  in the recorder or a background thread and reports back.

## Performance rules

Rewarp runs next to games, so the UI must be cheap.

- Don't rebuild lists every frame. Cache derived data (filtered clips, game
  lists) and rebuild it only when the inputs change.
- Long lists must be virtualised (`ScrollArea::show_rows` or equivalent).
- Don't clone large data out of a mutex every frame.
- Only request repaints while something is actually animating or playing.
- Keep IPC messages small: send changes, not the whole state, when possible.
  Snapshot polls use `Request::StateSince`, which leaves the clip
  lists out when unchanged.
- Audio: everything audible goes through `audio::out` (one steady stream).
  Volume and mute are a live gain there, skips use `flush`; never open a
  second output or reset the device. Sounds that are added up go through
  `audio::limiter`: never clamp or bend them, that crackles.
- The recorder runs next to games: work under its core lock must be short
  (no long file I/O or loops there); background work goes on its own
  low-priority thread.
- Video previews use the GPU reader (`player::video_reader`) at the size shown;
  never decode full-size frames for small tiles.

## Windows specifics

- File and folder pickers must be owned by the visible window
  (`win32::ask_for_folder` and the like handle this). Never open a picker from the
  recorder; it has no window.
- Test fullscreen and maximised states when touching window code.
