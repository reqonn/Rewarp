// Takes parts out of the recorder, for a test build: without.mjs <keys|processes|capture>...
// The program that comes out is only looked at by scanners, nobody uses it.
import fs from 'node:fs';
const change = (file, pairs) => {
  let text = fs.readFileSync(file, 'utf8').replaceAll('\r\n', '\n');
  for (const [from, to, times = 1] of pairs) {
    const parts = text.split(from);
    if (parts.length - 1 !== times) throw new Error(`${file}: ${parts.length - 1} times instead of ${times}: ${from}`);
    text = parts.join(to);
  }
  fs.writeFileSync(file, text);
};
const KEYS = `
unsafe fn take_key(_: HWND, _: i32, _: HOT_KEY_MODIFIERS, _: u32) -> windows::core::Result<()> {
    Err(windows::Win32::Foundation::E_FAIL.into())
}
unsafe fn give_key(_: HWND, _: i32) -> windows::core::Result<()> {
    Err(windows::Win32::Foundation::E_FAIL.into())
}
`;
const calls = (file) => {
  let text = fs.readFileSync(file, 'utf8').replaceAll('\r\n', '\n');
  text = text.replace(/(?<![A-Za-z`])UnregisterHotKey\(/g, 'give_key(').replace(/(?<![A-Za-z`])RegisterHotKey\(/g, 'take_key(');
  const mods = text.includes('HOT_KEY_MODIFIERS') ? KEYS : KEYS.replace('HOT_KEY_MODIFIERS', 'windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS');
  fs.writeFileSync(file, text + mods);
};
const PARTS = {
  keys() {
    calls('src/bin/rewarp_recorder/hotkeys.rs');
    calls('src/bin/rewarp_recorder/snip/overlay.rs');
    change('src/bin/rewarp_recorder/talk_key.rs', [['unsafe { GetAsyncKeyState(vk as i32) < 0 }', 'vk == 0']]);
    change('src/win32/keys.rs', [['unsafe { GetAsyncKeyState(key) < 0 }', 'key == 0']]);
    change('src/game_finder.rs', [['    let _ = FRONT_CHANGED.set(wake);\n', '    let _ = FRONT_CHANGED.set(wake);\n    if true {\n        return None;\n    }\n']]);
  },
  processes() {
    change('src/game_finder/processes.rs', [
      ['        let program = OpenProcess(', '        if true {\n            return None;\n        }\n        let program = OpenProcess('],
      ['        let Ok(snap) = ', '        if true {\n            return all;\n        }\n        let Ok(snap) = '],
    ]);
    change('src/ipc/pipe/access.rs', [['    let mut token = HANDLE::default();\n    // SAFETY: the pseudo', '    if true {\n        return None;\n    }\n    let mut token = HANDLE::default();\n    // SAFETY: the pseudo']]);
    change('src/game_finder.rs', [
      ['    let mut visit = visit;\n    let data', '    if true {\n        return;\n    }\n    let mut visit = visit;\n    let data'],
      ['unsafe { (GetWindowTextW(hwnd, &mut title), GetClassNameW(hwnd, &mut class)) }', '(0, 0)'],
    ]);
  },
  capture() {
    change('src/capture/surface.rs', [['    if hdr {\n        let formats', '    if true {\n        return Err(Error::from(TURNED));\n    }\n    if hdr {\n        let formats']]);
    change('src/capture/window_source.rs', [['if !supported() || !window_exists(hwnd) {', 'if true || !supported() || !window_exists(hwnd) {'], ['if !supported() || !monitor_exists(monitor) {', 'if true || !supported() || !monitor_exists(monitor) {']]);
    change('src/screenshot.rs', [['    let screen = ScreenDc::get()?;\n    let mut canvas', '    if true {\n        return Err(CAPTURE_FAILED.into());\n    }\n    let screen = ScreenDc::get()?;\n    let mut canvas']]);
    change('src/audio/stream.rs', [['    with_enumerator(|e| Some(by_id(e, id)?.Activate(', '    if true {\n        return Err(E_FAIL.into());\n    }\n    with_enumerator(|e| Some(by_id(e, id)?.Activate(']]);
    change('src/audio/program.rs', [['    let done = Event::new()?;\n    // Windows hands', '    if true {\n        return Err(E_FAIL.into());\n    }\n    let done = Event::new()?;\n    // Windows hands']]);
  },
};
for (const part of process.argv.slice(2)) PARTS[part]();
