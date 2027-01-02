use super::*;

const ROOM: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };

fn tool(scale: f32, small: bool) -> Tool {
    Tool::new((scale, ROOM), small, (Take::Photo, Shape::Area), "F7".into()).unwrap()
}

fn middle(tool: &Tool, button: Button) -> POINT {
    let place = tool.bar.buttons(tool.room, tool.open).into_iter().find(|(b, _)| *b == button).unwrap().1;
    POINT { x: (place.left + place.right) / 2, y: (place.top + place.bottom) / 2 }
}

/// Gives whether that asks for a new one.
fn click(tool: &mut Tool, button: Button) -> bool {
    let at = middle(tool, button);
    tool.point(at);
    tool.hold(at);
    tool.let_go(at)
}

#[test]
fn it_opens_where_the_bar_is() {
    for small in [false, true] {
        let (tool, bar) = (tool(1.0, small), Bar::new(1.0, small).place(ROOM));
        let place = tool.bar.place(ROOM);
        assert_eq!((place.top, place.bottom), (bar.top, bar.bottom));
        assert!((place.left + place.right - ROOM.right).abs() <= 1, "in the middle");
        assert!(place.right - place.left > bar.right - bar.left, "with New on it");
    }
    assert_eq!(fitting(1.5, RECT { right: 1080, ..ROOM }), 1080.0 / Bar::NEEDS);
}

#[test]
fn only_new_begins() {
    let _turn = last::turn();
    let mut full = tool(1.0, false);
    for button in [Button::Video, Button::Window, Button::Screen, Button::Text, Button::Area, Button::Delay] {
        assert!(!click(&mut full, button), "{button:?}");
    }
    assert_eq!((full.take, full.shape, full.open), (Take::Text, Shape::Area, Some(Menu::Delay)));
    assert!(!click(&mut full, Button::Wait(5)));
    assert_eq!((full.wait, full.open, full.asks), (5, None, None));
    assert!(click(&mut full, Button::New));
    // The delay can be taken back.
    click(&mut full, Button::Delay);
    click(&mut full, Button::Wait(0));
    assert_eq!(full.wait, 0);

    let mut small = tool(1.5, true);
    click(&mut small, Button::Kind);
    click(&mut small, Button::Video);
    click(&mut small, Button::Where);
    click(&mut small, Button::Screen);
    assert_eq!((small.take, small.shape, small.open), (Take::Video, Shape::Screen, None));
    assert_eq!(small.about(Button::New), "New recording (F7)");
    // A click beside the buttons closes a menu.
    click(&mut small, Button::Delay);
    click(&mut small, Button::Grip);
    small.key.clear();
    assert_eq!((small.wait, small.about(Button::New)), (0, "New recording".into()));
    click(&mut small, Button::Close);
    assert_eq!(small.asks, Some(Asks::Close));
}

#[test]
fn one_is_enough() {
    let mut tool = tool(1.0, false);
    // Nothing came of it, so it is there for another try.
    tool.busy = true;
    tool.finish(false);
    assert_eq!((tool.busy, tool.asks), (false, None));
    tool.finish(true);
    assert_eq!(tool.asks, Some(Asks::Close));
    // Unless the next one is wanted already.
    tool.asks = Some(Asks::New);
    tool.finish(true);
    assert_eq!(tool.asks, Some(Asks::New));
}

#[test]
fn it_can_be_moved() {
    let mut tool = tool(1.0, false);
    let before = tool.bar.place(ROOM);
    // Also by a button, which is then not clicked.
    let from = middle(&tool, Button::New);
    tool.hold(from);
    assert!(tool.point(POINT { x: from.x + 100, y: from.y + 300 }));
    assert!(!tool.let_go(POINT { x: from.x + 100, y: from.y + 300 }));
    let after = tool.bar.place(ROOM);
    assert_eq!((after.left - before.left, after.top - before.top), (100, 300));
    // The same picture will do, but not at the bottom, where the menus go up.
    tool.compose().unwrap();
    let corner = tool.corner;
    tool.bar.move_to(ROOM, POINT { x: after.left + 7, y: after.top + 5 });
    assert!(tool.slide(after) && (tool.corner.x, tool.corner.y) == (corner.x + 7, corner.y + 5));
    let from = tool.bar.place(ROOM);
    tool.bar.move_to(ROOM, POINT { x: after.left, y: ROOM.bottom });
    assert!(!tool.slide(from));
    tool.bar.move_to(ROOM, POINT { x: after.left, y: after.top });
    // In the other style its middle stays.
    let was = tool.middle();
    tool.fit((1.0, ROOM), true);
    stay_around(&mut tool, was.x);
    assert!((tool.middle().x - was.x).abs() <= 1 && tool.middle().y == was.y);
}

/// Opens the real window, far away from every screen.
#[test]
fn it_opens_and_closes() {
    let _turn = last::turn();
    let core = super::super::super::testing::TestCore::new();
    let shared = core.arc();
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    let here = scale_at(at);
    let twin = |small: bool| Tool::new(here, small, (Take::Photo, Shape::Area), "F7".into()).unwrap();
    let shown = thread::spawn(move || run(&shared, "F7".into(), false).map(|film| film.is_none()));
    let until = std::time::Instant::now() + Duration::from_secs(30);
    let wait_for = |what: &str, is: &dyn Fn() -> bool| {
        while !is() {
            assert!(std::time::Instant::now() < until, "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for("the window", &|| find().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) }.as_bool()));
    let hwnd = find().unwrap();
    let place = || {
        let mut place = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut place) }.unwrap();
        (place.left, place.right - place.left, place.bottom - place.top)
    };
    let of = |tool: &Tool| {
        let all = tool.picture.as_ref().unwrap().whole();
        (apart(tool.corner).x, all.right, all.bottom)
    };
    assert_eq!(place(), of(&twin(false)));
    // Under the icon of Rewarp in the taskbar.
    let _com = rewarp::mf::Com::start();
    let known: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd) }.unwrap();
    let id = unsafe { known.GetValue(&PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 }) }.unwrap();
    let rewarp = std::env::current_exe().unwrap().with_file_name("rewarp.exe");
    assert_eq!(id.to_string(), rewarp.display().to_string());
    drop(known);
    // The style changes in the settings while it is open.
    restyle(SnipBar::Small);
    wait_for("the other style", &|| place().1 == of(&twin(true)).1);
    restyle(SnipBar::Full);
    wait_for("the first style", &|| place().1 == of(&twin(false)).1);
    let tool = twin(false);
    let there = middle(&tool, Button::Text);
    let at = LPARAM((((there.y - tool.corner.y) << 16) | (there.x - tool.corner.x)) as isize);
    for (message, at) in [(WM_MOUSEMOVE, at), (WM_LBUTTONDOWN, at), (WM_LBUTTONUP, at), (WM_CLOSE, LPARAM(0))] {
        unsafe { PostMessageW(hwnd, message, WPARAM(0), at) }.unwrap();
    }
    assert_eq!(shown.join().unwrap(), Ok(true));
    assert_eq!(last::chosen().0, Take::Text);
    assert!(!unsafe { IsWindow(hwnd) }.as_bool());
}

/// Out of the way for a picture, it comes back behind what was in front of it. Both windows are
/// of this thread: Windows lets a program in the background change the order of no others.
#[test]
fn it_comes_back_in_its_place() {
    let open = || {
        let style = WS_POPUP | WS_VISIBLE;
        unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, style, -9000, -9000, 9, 9, None, None, None, None) }.unwrap()
    };
    let (tool, other) = (open(), open());
    unsafe { SetWindowPos(tool, other, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }.unwrap();
    let is_behind = || std::iter::successors(Some(other), |above| unsafe { GetWindow(*above, GW_HWNDNEXT) }.ok()).any(|hwnd| hwnd == tool);
    assert!(is_behind());
    hide(tool);
    assert!(!unsafe { IsWindowVisible(tool) }.as_bool());
    show_in_its_place(tool);
    assert!(unsafe { IsWindowVisible(tool) }.as_bool() && is_behind());
    for window in [tool, other] {
        unsafe { DestroyWindow(window) }.unwrap();
    }
}

/// Dev aid: how it looks, in `REWARP_DUMP_DIR`.
#[test]
#[ignore = "needs REWARP_DUMP_DIR"]
fn tool_looks() {
    for (name, scale, small, wait, open, over) in [
        ("tool", 1.0, false, 0, None, None),
        ("tool_over", 1.5, false, 5, None, Some(Button::New)),
        ("tool_delay", 1.0, false, 5, Some(Menu::Delay), None),
        ("tool_small", 1.0, true, 0, None, None),
        ("tool_small_kind", 1.0, true, 0, Some(Menu::Kind), Some(Button::Video)),
    ] {
        let mut tool = tool(scale, small);
        (tool.wait, tool.open, tool.over) = (wait, open, over);
        tool.compose().unwrap();
        let mut picture = tool.picture.take().unwrap();
        let to = std::path::Path::new(&std::env::var("REWARP_DUMP_DIR").unwrap()).join(format!("{name}.png"));
        rewarp::screenshot::save_png(&to, super::super::tests::on_grey((picture.whole(), picture.pixels().to_vec()))).unwrap();
    }
}
