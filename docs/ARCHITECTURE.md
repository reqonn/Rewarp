# Architecture

Rewarp is three Windows executables built from one Cargo package.

| Binary | Source | Role |
|---|---|---|
| `rewarp.exe` | `src/bin/rewarp/` | The window: library, player, editor, settings. |
| `rewarp-recorder.exe` | `src/bin/rewarp_recorder/` | Windowless background service: capture, replay buffer, saving clips, the clip database. |
| `Rewarp-Setup.exe` | `src/bin/rewarp_installer/` | Installer (`main` is its window, `install` does the work). Never touches clips. |

The UI and the daemon talk over a named pipe using the types in `src/ipc.rs`
(`Request` → daemon, `Reply` with a state snapshot ← daemon). The UI
keeps running if the daemon restarts.

## Recorder (`src/bin/rewarp_recorder/`)

| File | What it does |
|---|---|
| `main` | Start-up, the message loop and shutdown. |
| `core` | `DaemonCore`, the state behind the lock, and the snapshot sent to the UI. Settings are written in the background, always through `save_settings`. |
| `capture_loop`, `audio_loop` | Feed picture and sound into the replay buffer. Both take what to record from `Live`, which looks at the core now and then without waiting for it. |
| `saving`, `recording`, `screenshot` | Write a clip, a full recording or a still. |
| `snip` + `snip/` | The screenshot key: `overlay` freezes the screen to mark an area or window (`choice`), then it is copied, saved and shown in a `card`, or recorded by `filming` (`DaemonCore::begin_area`: the capture cuts that part out). The quick key takes everything at once (`screenshot`). Win+Shift+S and Print Screen open it when Rewarp is the default app for `ms-screenclip` (`screenshot::app` in the library); until then `windows_tool` closes the tool of Windows and opens ours, if the user wants. |
| `screen_words` | Reads the middle of the picture now and then for words like "ELIMINATED" (`auto_clip::words`, `read_text::built_in`). |
| `requests` + `requests/` | Answers each `Request` from the UI: `clips`, `edits`, `settings`. |
| `upkeep` | Every few seconds, whether a window is open or not: missing files, details in clip files, the backup shortly after every change, the Trash. Uses its own database connection; slow library work belongs here, never under the core lock. |
| `games` | Which game is running and in front. |
| `hotkeys`, `tray`, `menu`, `window` | Keys, the tray icon and its menu, and opening the Rewarp window. |
| `hardware`, `discord` | Encoder checks, Discord status. |
| `auto_clips` | Automatic clips, switched off until `auto_clip::IS_OUT` is true: asks League for its events, takes the game state CS2 and Dota 2 post to `127.0.0.1:3721`, and saves a clip after a kill. |
| `crash` | Starts the recorder again when all of it crashes; single threads are restarted by `supervised` in `main`. |

## Lib crate (`src/lib.rs`)

Shared by all three binaries.

| Module | What it does |
|---|---|
| `capture` + `capture/` | Screen capture (`sources` picks the way: the window, or a copy of the screen while a game has it to itself in exclusive full screen) and hardware encoding (`encoder`, its own thread in `worker`, textures handed over through `slots`). `hardware` picks the graphics card: the one chosen by name (`video.gpu`), else the main one. The recorder keeps the answer in `core.hardware`, looks again when cards come or go (`watch_hardware`), and the pipeline opens on that card. A game in exclusive full screen on another card's screen is recorded on that card, as only it can copy the screen. |
| `photo` | Marks on a screenshot, cutting, turning, undo. Drawn by the processor into the pixels, so the file looks like the editor (`src/bin/rewarp/ui/photo.rs`). |
| `screenshot` + `screenshot/` | Still pictures as PNG. `original` keeps what an edited one looked like, `small` its small version, `trash` the deleted ones; `app` offers Rewarp to Windows for Win+Shift+S. |
| `read_text` + `read_text/` | Reads text in a picture: `built_in` with what Windows has, `models` the optional download for more languages. |
| `canvas` | A picture in memory that GDI can draw into. |
| `ring_buffer` | The replay buffer. Footage survives a new window, size or encoder: each encoder start is marked as a stream (`begin_stream`), and `ring_buffer::parts` joins streams with the same format and headers into one clip, or makes one clip each. Never `clear` it because settings changed. What does not fit into the memory limit waits in files (`ring_buffer::overflow`); its thread is `run_overflow` in `capture_loop`. |
| `limits` | How much of the PC may be used: cores for the window (`cores`, and CPU sets for the whole process) and memory for the editors' pictures (`editing_bytes`). Ask here instead of `available_parallelism` or a constant of your own. |
| `recorder` | Manual recordings: packets go to a spool file that stays until the clips are saved, so a crash or full disk loses nothing. Packets read from it (`PacketData::File`) load their bytes when written, never all at once. |
| `audio::sessions` | Which programs play on which device, and the check that the game track really hears them (reopens, or falls back to the whole system). |
| `audio` | Audio capture: system, game and microphone tracks. |
| `remuxer`, `transcoder` | Writing clips to disk, lossless trims, compressing to a size limit. |
| `enhance` | Programs for the graphics card: sharpening and HDR to ordinary colours. |
| `gpu` | Makes graphics devices; capture, playback and encoding have one each. |
| `video_out` | Encodes D3D11 textures or BGRA pictures plus sound into an MP4: NVENC, then Media Foundation, then the CPU. Used by `transcoder`. |
| `remuxer::mp4_mux`, `mkv` | Writing captured packets to a new MP4 or MKV; `remuxer/mod.rs` picks between them. |
| `remuxer::mp4_boxes`, `mp4_parse` | Building MP4 boxes; reading an existing MP4's tracks, metadata and keyframes. |
| `remuxer::edit` | Lossless trims, cuts and mutes of an existing MP4. Before changing how files are written, run the `fingerprint` test and compare its output afterwards. |
| `remuxer::mkv_read` | Reads an MKV into the same track table as an MP4, so probes and lossless edits take both. |
| `remuxer::pcm`, `aac`, `sound` | Lining up captured audio; AAC encoding; mixing and writing the tracks piece by piece. |
| `player` | Video playback for the clip viewer, editor and previews. Public API re-exported from `player/mod.rs`. |
| `player::decoder`, `worker` | `VideoDecoder`, the UI's handle, and the playback thread behind it (clock, A/V sync, seeking; its sound in `worker/sound`). |
| `player::video_reader`, `blitter` | Reads a clip's pictures, on the GPU or (`open_cpu`, for thumbnails) on the CPU; scaling on the GPU and zero-copy frames. |
| `player::audio_decode`, `audio_mix` | Decoding audio tracks to PCM; mixing them with ramped gains and the limiter. |
| `player::stills`, `filmstrip` | Thumbnails, posters and warm-up; the pictures of the trim strip. |
| `player::pixels`, `frame_pool` | Pixel format conversion on the CPU; reused frame buffers. |
| `editor` | The video editor's engine, without any UI: the edit as plain data with undo (`model`, its operations in `model/change`: a main track whose `parts` follow each other, `layers` anywhere on tracks above it), its sound (`mix`), titles (`titles`), colours (`look`), live preview (`preview`, pictures from `player::Reel`) and the finished file (`render`, frames put together in `canvas`). Preview and file share layout, sound and titles; keep it that way. |
| `editor::memory` | Counts the pictures the editor keeps in memory (stage and scrubbing) against `limits::editing_bytes`. The timeline has small pictures of its own, loaded by a few threads (`ui/editor/strips/queue`). |
| `library` + `library/` | SQLite clip database: metadata, favourites, folders (`collection` column). `sync` finds new and missing files, `names` makes file names, `import` copies from other recorders, `trash` also keeps the size limit, `disk` counts sizes. |
| `config` + `config/` | User settings, saved as TOML and JSON (`file`); the choices in them (`options`); bitrates and memory (`budget`). |
| `game_detector`, `local_game_icons` | Detecting the running game (`names` decides what is a game, `apps` lists open programs, `processes` running ones, `known` holds names for programs); its icon comes from the exe, Steam's cache or the installed-programs list (no network). |
| `ipc` + `ipc/` | UI ⇄ daemon message types, the pipe (`pipe`), and starting the recorder (`start`). |
| `i18n` | Translations (English, German, Greek), one line each in `i18n/texts.rs`. |
| `win_ffi` + `win_ffi/` | Win32 helpers, one file per topic: pickers, window state, monitors, keys, registry, timers. Look here before calling Windows directly. |
| `standby` | The window that waits hidden for up to 20 s so the tray can open Rewarp at once. |
| `mf` | Media Foundation helpers for everybody: keeping it running, opening and seeking clips, finding encoders. |
| `pace` | Keeps a loop at a steady number of frames per second. |
| `win_ffi::startup` | The entry behind "Start with Windows", which the daemon keeps right. No admin rights anywhere; removes the task that older versions used for them. |
| `ui_kit` | Shared UI: theme tokens, fonts, icons, button, dialog, toggle, tick box, and `media` (progress line, icon button, level slider). |
| `audio::mic_meter` | Live level for "Test microphone"; closes itself when nobody reads it. |
| `player::scrub` | Frame-exact pictures for dragging and hovering (viewer, strip, library cards). The player only seeks when the pointer rests. |
| `audio::out` | The one stream everything is played through (clips, UI sounds). Fades inside the mix; never reset the device. |
| `audio::mic_fx` | Microphone noise reduction (RNNoise) and the push-to-talk gate. |
| `test_dir` | Tests only: a folder that removes itself. |
| `auto_clip` | Highlights (kill, multikill, ace, round won) from League's Live Client Data (`league`, read with WinHTTP in `live_client`) and Valve's Game State Integration (`gsi`; its cfg file in the game, `gsi_files`); `Combiner` makes one clip of a multikill. |
| `updater`, `discord_rpc`, `log`, `app_icon` | Update checks, Discord status, logging, icons. |

## The window (`src/bin/rewarp/`)

- `state.rs`: `RewarpUiState`, everything the window remembers between frames,
  plus the IPC client and helpers that send requests (`state/`: `nav`, `viewer`,
  `recorder`, `pictures`, `player`: everything about the clip that plays).
- `ui.rs`: `render_app` plus shared theme/text helpers. The screens live in
  `ui/`: `pages/` (rail, top bar, library, folders, home, settings,
  setup), `viewer.rs` + `viewer/` (clip viewer, player controls, export
  menu, action pills), `editor/` (the video editor: `timeline` with `lanes`
  and `tools`, `stage`, `clips`, `library` (import window), `panels`,
  `inspect`, `menu`, `save`; projects on disk in `drafts`, listed by
  `pages/projects.rs`), `photo.rs` + `photo/` (the photo editor), `modals.rs`
  (dialogs), `toast.rs` and `import.rs`.
- `art.rs`: small pieces of painting that several pages share.
- `app.rs`: opens the window; `window_place` puts it where it was; `dev` has the
  switches for scripted checks.

### Frame flow

1. `state` polls the daemon for a new snapshot (non-blocking).
2. `ui::render_app` draws the rail, top bar and the active screen from the
   snapshot plus local state.
3. User actions either change local state or send an `Request`; the daemon
   replies with an updated snapshot.

## Shared helpers

Use these instead of writing the same again.

| For | Use |
|---|---|
| Colours, spacing, font sizes, icons | `ui_kit::theme`, `ui_kit::icons` |
| Buttons, toggles, dialogs, dialog windows | `ui_kit` |
| Menus, pop-outs, dropdowns, scrolling pages | `ui/pages/widgets.rs` |
| A row or card in the settings | `ui/pages/settings/kit.rs` |
| Rows of tiles | `ui/pages/tile.rs` |
| Text in the user's language | `tr_ui`, with one line in `i18n/texts.rs` |
| A graphics device or texture | `gpu::create_device`, `gpu::texture_desc` |
| Media Foundation: starting it, media types, finding encoders | `mf` |
| A bitmap for GDI | `canvas` |
| Registry, monitors, clipboard, file pickers, start-up entry | `win_ffi` |
| Web requests | `https` |
| Processor cores and memory limits | `limits`, `threads` |
| A folder for a test | `test_dir::TestDir` |

## Where to put new code

- A new reusable widget → `src/ui_kit/`.
- A new screen or a screen rewrite → its own module under `src/bin/rewarp/ui/`.
- Work that touches disk, capture or the database → the daemon, exposed
  through a new `Request` variant.
- Pure logic you want to unit-test → a lib crate module with `#[cfg(test)]`
  tests.
