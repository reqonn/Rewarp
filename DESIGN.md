---
name: Rewarp
description: Clips and records games on Windows. Everything stays on the PC
source-of-truth: src/ui_kit/theme.rs
colors:
  bg: "#0b0b0c"
  side: "#000000"
  surface: "#141415"
  raised: "#1d1d1f"
  hover: "#262629"
  popover: "#1e1e21"
  line: "#2a2a2d"
  line-soft: "#1b1b1e"
  text: "#ececef"
  text-muted: "#a0a0a8"
  text-dim: "#66666e"
  primary: "#ececef"
  on-primary: "#0c0c0d"
  danger: "#ff4d4d"
  danger-bg: "rgba(255,77,77,0.16)"
  success: "#3ecf8e"
  favorite: "#ffd166"
  accent: "#b6f03c"
typography:
  caption: "Segoe UI 12 regular"
  body: "Segoe UI 13 regular"
  label: "Segoe UI Semibold 13"
  title: "Segoe UI Semibold 15"
  heading: "Segoe UI Semibold 20"
  section: "Segoe UI Semibold 11, uppercase"
rounded:
  sm: "6px"
  md: "8px"
  lg: "12px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  xl: "20px"
  xxl: "24px"
sizes:
  button: "34px (28px small)"
  dialog-width: "360px"
  toggle: "34x20px"
icons: "Phosphor Fill (egui-phosphor), 18px, greyscale"
---

# Rewarp design

The tokens above mirror `src/ui_kit/theme.rs` and `theme/color.rs`, with the
black theme and the lime accent everybody starts with. If the two disagree, the
code wins; update this file in the same change.

## Principles

1. **Tone, not outlines.** Panels are told apart by background shade
   (`bg` → `side` → `surface` → `raised`). Borders are only used on floating
   layers: dialogs, menus, popovers.
2. **Greyscale chrome, colourful content.** Navigation, buttons and icons are
   grey or white. Colour comes from clip thumbnails and game art.
3. **One accent, used sparingly.** It comes with the theme: lime green
   (`#b6f03c`) with black, white with gray, a light blue with blue and so on. The
   user can take any other colour in its place. It marks
   what is on or chosen (switches, ticks, the picked tile or filter, the open
   tool) and the main action of a screen. Sliders and handles are white, other
   buttons white or grey. The editor's tracks have a hue each, see
   `theme::track`. Red only for record and delete, gold for favourites.
4. **Weight for hierarchy.** Titles and labels use Segoe UI Semibold; body text
   is regular and muted. No all-caps except the small side-panel section labels.
5. **One spacing scale.** 4 / 8 / 12 / 16 / 20 / 24. No other gaps.
6. **Filled icons.** Phosphor Fill only, 18 px, through `ui_kit::icons` names.

## Layout

- **Icon rail** (left, icons only): Home, Clips, Folders, Storage at the
  bottom, Settings. The active item is a rounded square on `raised`.
- **Library panel** (beside the rail, collapsible): All clips, Favorites,
  then Folders (user-created, right-click empty space → New folder) and Games
  (automatic folders, one per detected game), then Trash.
- **Top bar**: current game banner and status, hotkeys shown as keycaps.
- **Clip grid**: thumbnail with the info below it (title, game, length, age).
- **Opening a clip**: a pop-up over the library with the player, the audio
  tracks (tick to include) above the trim strip, and an "Edit" button.
- **Editor**: fills the window. Tools on a narrow rail with a panel beside
  it, the picture in the middle, settings of the selection on the right, the
  timeline below. Tracks run from edge to edge: text, videos on top,
  the main video with its sound, music. An empty track only opens while a
  video is dragged up. Selected things get a white frame with a grip at each end. Sound is
  drawn from the middle of its lane, up and down.
- **Themes**: black, gray, blue, teal, green, purple, pink, red, and any colour of
  the user's own. Each is made of one colour: a little of it lies behind everything,
  and every grey takes on some of it, the rail, the top bar and the bars of the player
  too. Each brings the accent of its hue (`theme::accent`). Text, red, amber
  and the tracks of the editor stay the same. All are dark, so the white logo can
  always be seen. The cards, menus and bars the recorder draws itself take the same
  colours.
- **Dragging clips**: when their folders are out of sight, they come down from the
  top of the page for as long as a clip is held.
- **A clip that can't be opened** says why in the place of the picture, in a few
  plain words, with one button that helps. A file that could never be read is no
  clip: it is not shown until it can be read, and nothing ever deletes it.
- **Settings**: eleven pages in three groups, some with tabs, each a card or two of rows
  separated by `line-soft`. Descriptions are one short sentence.
- **First-run setup**: steps listed on the left, one step's content on the
  right. No account, no sign-in.
- **Notifications** (clip saved, export done): bottom centre. Cards on the desktop
  (screenshot, capture on or off) are in the lower right corner of the screen,
  one above the other (`corner` in the recorder); each kind can be turned off.

## Components (all in `src/ui_kit/`)

| Component | Use |
|---|---|
| `Button::primary` | The main action. White. At most one per view. |
| `Button::secondary` | Other actions. |
| `Button::ghost` | Low-emphasis actions. |
| `Button::danger` | Delete, Discard. Soft red. |
| `ConfirmDialog` | Every confirmation. Title, message, actions stacked full-width with the main action on top. Enter confirms, Esc and backdrop cancel. |
| `Toggle` | On/off settings. Accent when on. |

## Writing

- Dialog titles are questions about the result: "Delete 3 clips?",
  "Discard your edits?".
- Buttons name the action: "Delete", "Discard", "Keep editing". Never "OK",
  "Yes" or "No".
- Sentence case everywhere ("Start recording", not "Start Recording").
- Every visible string goes through `tr`. Rewarp is in English only for now.

## Don'ts

- No coloured outlines, glows or gradients on controls.
- No accent-coloured buttons.
- No raw `Color32::from_rgb` or literal sizes in screens; use `theme`.
- No telemetry, accounts or cloud prompts.
