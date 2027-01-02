# Architecture

Rewarp is two Windows programs built from one Cargo package, and a Setup.

| Binary | Source | Role |
|---|---|---|
| `rewarp.exe` | `src/bin/rewarp/` | The window: library, player, editor, settings. |
| `rewarp-recorder.exe` | `src/bin/rewarp_recorder/` | Windowless background service: capture, replay buffer, saving clips, the clip database. |
| `Rewarp-Setup-x64.exe` | `installer/setup.iss` | Setup, made with [Inno Setup](https://jrsoftware.org/isinfo.php) by `tools/setup.ps1`. Its window is in `installer/window.pas`. Installs, updates and removes both programs for one user, without an administrator. Closes them the way the tray menu does and never touches clips. `tools/test-setup.ps1` tries it out. |

The window and the recorder talk over a named pipe using the types in `src/ipc.rs`
(`Request` → recorder, `Reply` with a state snapshot ← recorder). The window
keeps running if the recorder restarts. Only programs of the same folder talk to
each other, so these types may change with any version. What is saved may not:
settings, the clip database, marks in clip files.

## Recorder (`src/bin/rewarp_recorder/`)

| File | What it does |
|---|---|
| `main` | Start-up, the message loop and shutdown. |
| `core` | `RecorderCore`, the state behind the lock, and the snapshot sent to the UI. Settings are written in the background, always through `save_settings`. |
| `capture_loop`, `audio_loop` | Feed picture and sound into the replay buffer. Both take what to record from `Live`, which looks at the core now and then without waiting for it. When nothing comes for a while although it should, `capture_loop::silence` notices (`RecorderCore::trouble`), and the card, the tray icon and the window say so. |
| `saving`, `recording`, `screenshot` | Write a clip, a full recording or a still. Each saved clip leaves a mark (`library::MarkKind::ClipSaved`) where it ends, which the next clip and a recording show; with `replay.no_overlap` the next clip begins there instead (`Footage::parts_since`). |
| `snip` + `snip/` | The screenshot key: `overlay` freezes the screen to mark an area or window (`choice`), with the `bar`, which starts at the top and can be moved, then it is copied, saved and shown in a `card`, or recorded by `filming` (`RecorderCore::begin_area`: the capture cuts that part out). The quick key takes everything at once (`screenshot`). Win+Shift+S and Print Screen open it when Rewarp is the default app for `ms-screenclip` (`screenshot::app` in the library). The Start menu entry (`--snipping-tool`) opens the same bar with New first (`tool`). Both have a second style with menus, Minimal (`SnipBar`). Without a running recorder the program is only this tool (`snip::alone`) and ends with it; recording a part of the screen turns it into the recorder. |
| `screen_words` | Only with `auto-clips`. Reads the middle of the picture now and then for words like "ELIMINATED" (`auto_clip::words`, `read_text::built_in`). |
| `requests` + `requests/` | Answers each `Request` from the UI: `clips`, `edits`, `settings`. |
| `upkeep` | Every few seconds, whether a window is open or not: missing files, details in clip files, the backup shortly after every change, the Trash. Uses its own database connection; slow library work belongs here, never under the core lock. |
| `rewarp::held` | The locks the recording waits for. A thread that gives way to the game (`upkeep`, everything that saves) goes before it while it has one. Saves that hardly get a turn are helped in `lifecycle`. |
| `games` | Reacts to foreground and pin changes, with a periodic check for closed windows. |
| `notice` | The cards that say whether capture is on, when a game starts while it is disabled and after the hotkey; whether the microphone is on; that a clip was saved, which a click opens (`News::show_clip`); and what went wrong (`Trouble`): nothing is captured, or the recorder crashed. How they look is in `notice::card`. |
| `sheet`, `corner` | Small floating windows drawn by us, for `notice` and `snip`; the place of the cards in the lower right corner, one above the other, on the screen of the game. |
| `lifecycle` | Wakes idle capture, audio and Discord workers on source or settings changes. Shutdown releases all waits. The upkeep and the game watch look at each other (`Pulse`), so the log tells when one is stuck. |
| `hotkeys` | Registers the hotkeys with Windows (in games also with Shift and Ctrl held) and says when another program has one. The keyboard is never read; the window chooses hotkeys from its own messages. |
| `talk_key` | Push to talk: looks at that one key, only while it is on and the microphone is recorded. |
| `tray`, `menu`, `window` | The tray icon, which is grey while nothing is captured, its menu, and opening the Rewarp window on click. A second launch brings the existing window forward if Windows allows it. |
| `hardware`, `discord` | Encoder checks, Discord status. |
| `auto_clips` | Automatic clips, only built with Cargo feature `auto-clips`: asks League for its events, takes the game state CS2 and Dota 2 post to `127.0.0.1:3721`, and saves a clip after a kill. |
| `crash` | Starts the recorder again when all of it crashes; single threads are restarted by `supervised` in `main`. |

## Lib crate (`src/lib.rs`)

Shared by both programs.

| Module | What it does |
|---|---|
| `capture` + `capture/` | Screen capture (`sources` picks the way: the window, or a copy of the screen (`screen_copy`) while a game has it to itself in exclusive full screen) and hardware encoding (`encoder`, its own thread in `worker`, textures handed over through `slots`). `hardware` picks the graphics card: the one chosen by name (`video.gpu`), else the main one. The recorder keeps the answer in `core.hardware`, looks again when cards come or go (`watch_hardware`), and the pipeline opens on that card. A game in exclusive full screen on another card's screen is recorded on that card, as only it can copy the screen. `turns` decides which picture of a game is recorded next: in turn while the game makes about as many as are recorded, else the newest. `inside` leaves out the title bar and the borders of a window. Pictures of an HDR screen hold light instead of colours: `light` asks Windows how bright white is there, and `stage` turns them into ordinary ones first of all, exactly up to white, with room above it once `glance` has seen something brighter. `sizes` decides how large the video gets, `losses` writes into the log when pictures are missing, with what the thread waited for (`laps`). |
| `capture::screen_copy`, `old_pictures` | While a game has the screen to itself, Windows ends each copy of the screen within milliseconds and hands out black or long gone pictures between the new ones, without marking them. `old_pictures` tells them apart by what is on some of their lines, and `look_ahead` uses the rest of a round to get the next picture. OpenGL games on NVIDIA cards also give the same window picture again and again then: `sources` opens a copy of the screen beside it for a moment to find that out. Before changing any of this run `fullscreen_test`, which plays every kind of such a game. |
| `capture::encoder`, `probe` | The encoder's settings. How thorough it may be (`quality_vs_speed`) depends on the pictures a second and on what the card managed when `probe` measured it: with too thorough a setting pictures go missing. Measure again with `busy_test` before changing it. Some encoders are of no use although Windows lists them (`silent_encoders`): Intel's driver has an AV1 one for chips without their own, far too slow next to a game, so AV1 is tried there before it is offered; and a codec that gives nothing twice in a row is left out for a while, so that the next best one records. |
| `photo` | Marks on a screenshot, cutting, turning, undo. Drawn by the processor into the pixels, so the file looks like the editor (`src/bin/rewarp/ui/photo.rs`). |
| `picture_file` | Opens picture files the way up they were taken. Use it instead of `image::open` for everything that comes from outside. Edits of versions that did not turn them keep looking as they did (`Media::upright`). |
| `screenshot` + `screenshot/` | Still pictures as PNG. `copy` gets a recorded picture from the graphics card: the capture thread only starts it, whoever asked reads it. `original` keeps what an edited one looked like (hidden, in `.originals` beside it), `small` its small version, `trash` the deleted ones (in `Trash\Screenshots` of the clips folder; deleted clips stay where they are and are only marked in the database); `app` offers Rewarp to Windows for Win+Shift+S. |
| `read_text` + `read_text/` | Reads text in a picture: `built_in` with what Windows has, `models` the optional download for more languages. `by_app`: the recorder has the app do it (`rewarp.exe --read-text`), so the recognition is not part of the recorder. |
| `canvas` | A picture in memory that GDI can draw into. |
| `replay_buffer` | The replay buffer. Footage survives a new window, size or encoder: each encoder start is marked as a stream (`begin_stream`), and `replay_buffer::parts` joins streams with the same format and headers into one clip, or makes one clip each. Never `clear` it because settings changed. What does not fit into the memory limit waits in files (`replay_buffer::overflow`); its thread is `run_overflow` in `capture_loop`. |
| `recording_first` | The recorder says when its pictures pile up in front of the encoder (an event with a name). Saving a video (`video_out`) then waits, at most twice as long as it works, and the player makes its motion blur less work. Without it a recording loses pictures while a clip is saved next to a stream. |
| `limits` | How much of the PC may be used: cores for the window (`cores`, and CPU sets for the whole process) and memory for the editors' pictures (`editing_bytes`). Ask here instead of `available_parallelism` or a constant of your own. |
| `recorder` | Manual recordings: packets go to a spool file that stays until the clips are saved, so a crash or full disk loses nothing. For MP4 the spool (`.rec`) is a finished MP4 once the recording stops (`clip_file::live`) and is only moved; the sound as it came lies beside it (`.sound`) in case it has to be saved from its packets. Packets read from it (`PacketData::File`) load their bytes when written, never all at once. |
| `audio::sessions` | Which programs play on which device, which process to record for each, and the check that the game track really hears them (reopens, or falls back to the whole system). Windows records a program together with those it has started itself, one level down: a game started from a web page would be on the browser's recording too. It lists programs that record, such as OBS, as if they played all they hear. |
| `audio` | Audio capture: the game, chosen programs, everything else and the microphone. With "Separate tracks" each has its own, otherwise the game and everything else share one. |
| `audio::routing`, `mixed` | Which programs belong on which track; a track that records the game, a device, all but one program, or several programs. Nothing but the game may be on the game's track while there are separate ones. |
| `audio::devices`, `device_watch` | The sound devices; Windows tells `device_watch` at once when one comes, goes or becomes the default one. |
| `clip_file`, `recode` | Writing clips to disk, lossless trims, compressing to a size limit. `recode::film` gives the pictures of a clip one after another, at the size and rate they are needed in and with motion blur if that is wanted; compressing and the editor's finished file both use it. |
| `card_effects` | Programs for the graphics card: sharpening, and HDR to ordinary colours (`set_light` says how bright white is). |
| `motion_blur` + `motion_blur/` | Motion blur as a camera makes it, for clips that have none, so that they look like more frames a second. `config::MotionBlur` has the levels; the higher, the longer the shutter is open (up to two pictures each way), and it opens and closes softly. `ways` finds out where everything goes from one picture to the next, also where too little can be seen to tell: there it goes the way of the camera (`Step::Camera`). `shaders/expose.hlsl` collects the light along the way; `shaders/even.hlsl` finds the places where nothing else has to be looked at, which is what makes it fast. A picture depends on nothing but those right before and after it, so the preview, a paused picture and the finished file look the same. Nothing is mixed across a cut, and what stands still stays sharp. The editor says how long the shutter is open and from where to where the file plays without a cut (`Project::shutter`, an `Exposure`): what was cut away gives no light. How thorough it is (`Care`) depends on what it is for: a file, or something that plays. The programs are compiled once, the first time they are needed (`card::ready` does it ahead). `scenes` has made-up movement whose right picture is known: look at its numbers and pictures (`REWARP_DUMP_DIR`) when changing a shader. |
| `gpu` | Makes graphics devices; capture, playback and encoding have one each. |
| `video_out` | Encodes D3D11 textures or BGRA pictures plus sound into an MP4: NVENC, then Media Foundation, then the CPU. Used by `recode`. |
| `clip_file::mp4_mux`, `mkv` | Writing captured packets to a new MP4 or MKV; `clip_file/mod.rs` picks between them. A file that is not finished yet ends in `.rewarptmp` (`TempFile`); only such files of ours are cleared away after a crash. |
| `clip_file::mp4_boxes`, `mp4_parse` | Building MP4 boxes; reading an existing MP4's tracks, metadata and keyframes. |
| `clip_file::edit` | Trims, cuts and mutes of an existing MP4 without encoding it again. When a piece begins between two key frames (`pieces`), only the pictures up to the next one are made again, by the recorder's encoder (`capture::remake`); `decoder_setup` checks that both fit together. Before changing how files are written, run the `fingerprint` test and compare its output afterwards. The pictures can come from another video (`NewPictures`): so a clip that gets motion blur from the window keeps its separate sounds. |
| `clip_file::mkv_read` | Reads an MKV into the same track table as an MP4, so probes and lossless edits take both. |
| `clip_file::parts` | MP4s that are written in parts, so that they survive a crash, as OBS makes them. What is missing at the end of a file is left out, wherever it was cut off. |
| `clip_file::pcm`, `aac`, `sound` | Lining up captured audio; AAC encoding; mixing and writing the tracks piece by piece. |
| `clip_file::sound_group` | The mix and the separate tracks are one group of alternatives in the file, with only the mix switched on; without it iPhones play two of them at once. Mends clips from before 2.6, called by `upkeep`. |
| `player` | Video playback for the clip viewer, editor and previews. Public API re-exported from `player/mod.rs`. |
| `player::decoder`, `worker` | `ClipPlayer`, the UI's handle, and the playback thread behind it (clock, A/V sync, seeking; its sound in `worker/sound`, motion blur in `worker/blur`). |
| `player::video_reader`, `blitter` | Reads a clip's pictures, on the GPU or (`open_cpu`, for thumbnails) on the CPU; scaling on the GPU and zero-copy frames. `video_reader/blurred` reads a little ahead for motion blur; while it plays, the card begins with the next picture before the last one is fetched. Where that takes too long the pictures get smaller (`effort`, shared by all clips with about as many pictures a second), and only then sharp. A PC that is far too slow is found out while the clip is opened, and one that was only busy gets another try later. A card without memory of its own begins with 1280x720. |
| `player::card`, `processor` | The graphics device that all open clips share, and the part of it that scales pictures and converts colours. |
| `player::audio_decode`, `audio_mix` | Decoding audio tracks to PCM, each piece at the time the file gives for it (`mf::sound_begins`); mixing them with ramped gains. |
| `player::fault` | Finds out why a clip cannot be opened (`Fault`): no drive, used by another program, unfinished, a format Windows has no decoder for. What is said about it is in the window's `ui/viewer/broken`; the window asks for clips without a length (`state/faults`) and opens one by itself when what was wrong has passed. |
| `player::stills`, `filmstrip` | Thumbnails, posters and warm-up; the pictures of the trim strip. |
| `player::pixels`, `frame_pool` | Pixel format conversion on the CPU; picture memory that goes round (`recycle` gives it back). |
| `player::room` | How many videos are open at once: new ones wait while earlier ones are still closing, but never for ever. Whatever opens videos waits there and ends them with `call_off`. |
| `editor` | The video editor's engine, without any UI: the edit as plain data with undo (`model`, its operations in `model/change`: a main track whose `parts` follow each other, `layers` anywhere on tracks above it), its sound (`mix`), titles (`titles`), colours (`look`), live preview (`preview`, pictures from `player::Reel`) and the finished file (`render`, pictures from `recode::film`, frames put together in `canvas`). A clip may change the size of its pictures on the way: `film` takes what follows as another clip. Preview and file share layout, sound, titles and motion blur; keep it that way. Motion blur must never slow down playing: where the PC can't keep up, the preview leaves it out until it is paused. |
| `editor::memory` | Counts the pictures the editor keeps in memory (stage and scrubbing) against `limits::editing_bytes`. The timeline has small pictures of its own, loaded by a few threads (`ui/editor/strips/queue`). |
| `library` + `library/` | SQLite clip database: metadata, favourites, folders (`collection` column). `sync` finds new and missing files, `names` makes file names, `rights` says what to do when Windows does not let a clip be changed, or another program still writes it (`upkeep` reads such a clip once it is finished), `import` copies from other recorders, `trash` deletes nothing for good while a clip is taken out of it (`last_word`) and also finds what can go for the storage limit (whether it goes is decided in the recorder's `requests/limit`), `disk` counts sizes and says whether there is room for a new file (`check_room`). |
| `config` + `config/` | User settings, saved as TOML and JSON (`load`, `save`); the choices in them (`choices`, `video`); what the card can encode in time (`encoder_load`) and how much memory the replay needs (`size_estimate`). Settings of versions before 2.2 are read by `former`. |
| `game_finder`, `local_game_icons` | Detecting the running game (`names` decides what is a game, `apps` lists open programs, `processes` running ones, `known` holds names for programs); its icon comes from the exe, Steam's cache, Epic's list, the installed-programs list, or from the game's window when an anti-cheat program guards the exe (`window_icon`; no network). |
| `ipc` + `ipc/` | What window and recorder tell each other, the pipe (`pipe`), and starting the recorder (`start`). Both ends only talk to a program of their own folder; the window says so when the recorder belongs to another copy of Rewarp. |
| `win32` + `win32/` | Win32 helpers, one file per topic: pickers, window state, monitors, keys, registry, timers. Look here before calling Windows directly. |
| `mf` | Media Foundation helpers for everybody: keeping it running, opening and seeking clips, finding encoders. |
| `turn` | Videos that are stored lying on their side, as phones do it: pictures and sizes as they are meant to be seen. |
| `pace` | Keeps a loop at a steady number of frames per second. |
| `redraw` | Has the window drawn once for a new picture of a video. |
| `screen` | Whether the screen slows down with our window (G-SYNC for windows), found out by a short trial. The window then draws steadily while it is in front. |
| `health` | A line in the log now and then: memory, graphics memory, open videos, slow pictures. A graphics driver that does not answer holds nothing up. |
| `win32::startup` | The entry behind "Start with Windows". Setup and the window manage the Run entry. The window reads Windows’ approval and opens Startup Apps if it is disabled there. The recorder has no startup task. Setup also removes the task that versions up to 2.5.1 used. |
| `ui_kit` | Shared UI: theme tokens, fonts, icons, button, dialog, toggle, tick box, `colors` (samples and a field to choose a colour), and `media` (progress line, icon button, level slider). `theme::color` holds the greys, made of the colour of the chosen theme, and the accent: the window calls `follow` in every frame, the recorder when it starts and with new settings. `theme::accent` has the accents to choose from and the one a theme brings along. |
| `audio::mic_meter` | Live level for "Test microphone"; closes itself when nobody reads it. |
| `player::scrub` | Frame-exact pictures for dragging and hovering (viewer, strip, library cards). The player only seeks when the pointer rests. |
| `audio::out` | The one stream everything is played through (clips, UI sounds). Fades inside the mix; never reset the device. |
| `audio::stream`, `listener`, `program` | One recorded sound. A thread of its own takes it from Windows, which keeps no more than 30 ms of a program. Whatever comes after it can take its time. |
| `audio::pending`, `track` | Several sounds, lined up by when they were heard and added up to one track; its place in time. |
| `audio::gate` | The microphone's switch and push to talk. Applied where its sound comes in, so nothing said before counts. |
| `audio::mic_fx`, `denoise`, `sides` | The microphone: noise reduction (RNNoise), and those that use only one side. |
| `audio::limiter` | Turns sounds that are too loud together down for a moment. Used wherever sounds are added up while recording, saving, playing or exporting. |
| `test_dir`, `test_server`, `test_card` | Tests only: a folder that removes itself; a web server on this PC that answers what it is told; a graphics device made by software, with pictures and videos to try things on. Only our two programs get at the real settings, clips, log and Recycle Bin: they say `config::this_is_rewarp()` first in `main`. Everything else, every test too, gets a folder in `%TEMP%`. |
| `cloud` + `cloud/` | The user's own S3 storage. `address` finds bucket and host in what was typed, `sign` signs requests and links (AWS Signature V4), `storage` checks a storage and puts its answers into plain words (`Problem`), `upload` sends a clip, a big one in parts, so that a bad line only costs one of them, `secret` keeps the secret key in Windows' Credential Manager. The key and signed links never go into the settings, the log or a report. |
| `auto_clip` | All builds understand existing marks and montages. With `auto-clips`, highlights (kill, multikill, ace, round won) from League's Live Client Data (`league`, read with WinHTTP in `live_client`) and Valve's Game State Integration (`gsi`; its cfg file in the game, `gsi_files`); `Combiner` makes one clip of a multikill. |
| `store` | What is different in the version from the Microsoft Store. Packed by `tools/store.ps1`. |
| `report` + `report/` | "Report a problem": the log with a few facts about the PC in front (`pc`), and without names, paths, devices and addresses (`private`). |
| `crash` | Writes into the log what a program died of, with the file it happened in: mostly the graphics driver. |
| `updater`, `discord_status`, `log`, `app_icon` | Update checks, Discord status, logging, icons. |

## The window (`src/bin/rewarp/`)

- `state.rs`: `RewarpUiState`, everything the window remembers between frames,
  plus the IPC client and helpers that send requests (`state/`: `nav`, `viewer`,
  `recorder`, `pictures`, `player`: everything about the clip that plays;
  `uploads`: what goes to the cloud storage, on a thread of its own, and what
  is there already; `making`: files made of a clip, which are smaller or
  have the motion blur it is shown with; `unsaved`: changes to a clip that are not saved yet, or
  for which the recorder gave no answer). A clip file never gets
  motion blur by itself. The setting only says how clips are shown and copied; what
  is chosen in the viewer is an edit like a trim, and for saving it the window makes
  the pictures and the recorder puts the clip together (`TrimEdit::pictures`). On a
  PC that is too slow to play it the clip pauses when it is turned on
  (`BlurTurnedOn`), because a paused picture always has it.
- `ui.rs`: `draw_window` plus shared theme/text helpers. The screens live in
  `ui/`: `pages/` (rail, top bar, library, folders, home, settings,
  setup), `viewer.rs` + `viewer/` (clip viewer, player controls, export
  menu, action pills), `editor/` (the video editor: `timeline` with `lanes`
  and `tools`, `keys` (all shortcuts and the list of them), `stage`, `clips`,
  `library` (import window), `panels`,
  `inspect`, `menu`, `save`; projects on disk in `drafts`, listed by
  `pages/projects.rs`), `photo.rs` + `photo/` (the photo editor), `modals.rs`
  (dialogs), `toast.rs` and `import.rs`.
- `pages/page_bar.rs`: the bar at the top of everything that fills the window: an
  open clip or screenshot, the editors, the first steps.
- `pages/cloud.rs` + `pages/cloud/`: connecting a cloud storage. `providers` has
  the steps for each company, `guide` draws them.
- `drawing.rs`: small pieces of painting that several pages share.
- `app.rs`: opens the window; `window_place` puts it where it was; `dev` has the
  switches for scripted checks in debug builds or with the Cargo feature `dev`.
  The same guard applies to `scripted` in the library.

### Frame flow

1. `state` polls the recorder for a new snapshot (non-blocking).
2. `ui::draw_window` draws the rail, top bar and the active screen from the
   snapshot plus local state.
3. User actions either change local state or send a `Request`; the recorder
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
| Places: a strip, the right end of a line, a click beside something | `ui_kit::place` |
| A name that is typed where it stands | `ui/pages/mod.rs` `Naming`, `place::typing_over` |
| A text in the window | `tr` (English only for now) |
| A graphics device or texture | `gpu::create_device`, `gpu::texture_desc` |
| Media Foundation: starting it, reading samples, media types, finding encoders | `mf` |
| A bitmap for GDI | `canvas` |
| Registry, monitors, clipboard, file pickers, opening files and folders, start-up entry | `win32` |
| The time, a date in a text | `win32` (`unix_time`, `now_100ns`, `format_local_datetime`) |
| Room on the drive before something is written | `library::check_room` |
| "3 clips" in a message | `library::clips_in_words` |
| Web requests | `https`; one connection for many of them: `https::line` |
| Processor cores and memory limits | `limits`, `threads` |
| A folder for a test | `test_dir::TestDir` |

## Where to put new code

- A new reusable widget → `src/ui_kit/`.
- A new screen or a screen rewrite → its own module under `src/bin/rewarp/ui/`.
- Work that touches disk, capture or the database → the recorder, exposed
  through a new `Request` variant.
- A new event or answer of the recorder → a short sentence anybody understands. If
  the name of a clip, a game or a folder is in it, its first words also go into the
  lists in `report/private.rs`, which keep such names out of reports.
- Pure logic you want to unit-test → a lib crate module with `#[cfg(test)]`
  tests.
