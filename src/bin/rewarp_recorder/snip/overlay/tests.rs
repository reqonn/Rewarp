use super::*;

const SIZE: (i32, i32) = (900, 320);
/// `color::PRIMARY`, blue first.
const EDGE: [u8; 3] = [239, 236, 236];

fn overlay() -> Overlay {
    let whole = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
    let frozen = RawFrame { width: SIZE.0 as u32, height: SIZE.1 as u32, bgra: vec![200; (SIZE.0 * SIZE.1 * 4) as usize] };
    let choice = Choice::new(whole, &[], vec![whole], POINT { x: 5, y: 5 });
    Overlay::new(&frozen, choice, 1.0).unwrap()
}

fn shade(o: &mut Overlay, x: i32, y: i32) -> [u8; 3] {
    let at = ((y * SIZE.0 + x) * 4) as usize;
    o.picture()[at..at + 3].try_into().unwrap()
}

#[test]
fn only_the_marked_area_is_bright() {
    let mut o = overlay();
    o.choice.press(POINT { x: 100, y: 100 });
    o.choice.point(POINT { x: 199, y: 179 });
    let whole = o.ready.whole();
    o.compose(whole);
    assert_eq!(shade(&mut o, 150, 140), [200; 3]);
    assert_eq!(shade(&mut o, 100, 100), EDGE);
    assert_eq!(shade(&mut o, 50, 50), [120; 3]);
}

#[test]
fn a_window_that_can_be_clicked_has_a_thin_frame() {
    let window = RECT { left: 100, top: 150, right: 300, bottom: 290 };
    let whole = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
    let mut o = overlay();
    o.choice = Choice::new(whole, &[window], vec![whole], POINT { x: 200, y: 200 });
    o.compose(whole);
    assert_eq!((shade(&mut o, 100, 200), shade(&mut o, 200, 200)), (EDGE, [120; 3]));
    assert_eq!(o.touched(), Some(window));
    // Not with the pointer on the bar, or while a menu is open.
    let photo = place_of(&o, Button::Photo);
    o.choice.point(POINT { x: photo.left + 3, y: photo.top + 3 });
    assert_eq!(o.touched(), None);
    o.choice.point(POINT { x: 200, y: 200 });
    o.toggle(Menu::Delay);
    assert_eq!(o.touched(), None);
}

const WINDOW: RECT = RECT { left: 100, top: 150, right: 300, bottom: 290 };

/// With a window to click on.
fn over_a_window() -> Overlay {
    let whole = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
    Overlay { choice: Choice::new(whole, &[WINDOW], vec![whole], POINT { x: 200, y: 200 }), ..overlay() }
}

#[test]
fn a_clicked_window_waits_for_a_second_click() {
    let there = POINT { x: 200, y: 200 };
    let click = |o: &mut Overlay, at: POINT| {
        o.choice.press(at);
        o.take(at)
    };
    let mut o = over_a_window();
    assert_eq!((click(&mut o, there), o.clicked_once()), (None, None));
    o.clicked.as_mut().unwrap().when = Instant::now().checked_sub(SECOND_CLICK).unwrap();
    assert_eq!(o.clicked_once(), Some(WINDOW));
    // Not while the button is down for the second time.
    o.clicked.as_mut().unwrap().twice = true;
    assert_eq!(o.clicked_once(), None);
    // A click somewhere else is not the second one: the window it is.
    for (at, twice) in [(there, true), (POINT { x: 190, y: 212 }, true), (POINT { x: 200, y: 260 }, false), (POINT { x: 20, y: 200 }, false)] {
        let mut o = over_a_window();
        click(&mut o, there);
        assert_eq!(o.press_again(at), (!twice).then_some(WINDOW));
        assert_eq!(o.clicked.unwrap().twice, twice);
    }
    // Nothing to wait for: the screen itself, a drawn area, and where windows or screens are chosen.
    let mut o = over_a_window();
    let whole = o.ready.whole();
    assert_eq!(click(&mut o, POINT { x: 20, y: 300 }), Some(whole));
    o.choice.press(there);
    assert_eq!(o.take(POINT { x: 249, y: 239 }), Some(RECT { left: 200, top: 200, right: 250, bottom: 240 }));
    for (shape, taken) in [(Shape::Window, WINDOW), (Shape::Screen, whole)] {
        o.choice.set_shape(shape);
        assert_eq!(click(&mut o, there), Some(taken));
    }
    assert!(o.clicked.is_none());
}

fn place_of(o: &Overlay, which: Button) -> RECT {
    o.bar.buttons(o.choice.screen(), Some(Menu::Delay)).into_iter().find(|(b, _)| *b == which).unwrap().1
}

#[test]
fn the_buttons_are_found_unless_an_area_is_drawn() {
    let mut o = overlay();
    let whole = o.ready.whole();
    o.open = Some(Menu::Delay);
    for (button, place) in o.bar.buttons(whole, o.open) {
        o.choice.point(POINT { x: place.left + 3, y: place.top + 3 });
        assert_eq!(o.button(), Some(button));
        o.compose(whole);
    }
    o.open = None;
    let window = place_of(&o, Button::Window);
    o.choice.press(POINT { x: 10, y: 200 });
    o.choice.point(POINT { x: window.left + 3, y: window.top + 3 });
    assert_eq!((o.button(), o.on_bar()), (None, false));
}

#[test]
fn the_small_bar_has_the_same_choices_in_menus() {
    let mut o = overlay().in_style(true);
    let screen = o.choice.screen();
    let all = |o: &Overlay| o.bar.buttons(screen, o.open).into_iter().map(|(b, _)| b).collect::<Vec<_>>();
    assert_eq!(all(&o), [Button::Grip, Button::Kind, Button::Where, Button::Delay, Button::Close]);
    o.toggle(Menu::Where);
    assert_eq!(all(&o)[5..], [Button::Area, Button::Window, Button::Screen]);
    o.pick(Button::Screen);
    o.toggle(Menu::Kind);
    o.pick(Button::Video);
    assert_eq!(o.look(), Look { take: Take::Video, shape: Shape::Screen, open: None, wait: 0 });
    o.toggle(Menu::Delay);
    o.toggle(Menu::Delay);
    assert_eq!(o.open, None);
}

#[test]
fn the_bar_has_the_size_of_the_screen_it_is_on() {
    let (left, right) = (RECT { left: 0, top: 0, right: 1900, bottom: 300 }, RECT { left: 1900, top: 0, right: 3800, bottom: 300 });
    let whole = RECT { right: 3800, ..left };
    let frozen = RawFrame { width: 3800, height: 300, bgra: vec![200; 3800 * 300 * 4] };
    let choice = Choice::new(whole, &[], vec![left, right], POINT { x: 5, y: 250 });
    // Opened on the small one of the two.
    let mut o = Overlay::new(&frozen, choice, 2.0).unwrap().with_scales(vec![(left, 1.0), (right, 2.0)]);
    let wide = |o: &Overlay| { let p = o.bar.covers(o.choice.screen(), None)[0]; p.right - p.left };
    let small = wide(&o);
    o.choice.point(POINT { x: 2000, y: 250 });
    o.fit_screen();
    // Letters are fitted to whole pixels, so not to the point.
    assert!((wide(&o) - small * 2).abs() <= small / 12, "{} {small}", wide(&o));
    o.compose(whole);
    o.choice.point(POINT { x: 5, y: 250 });
    o.fit_screen();
    assert_eq!(wide(&o), small);
    // Moved over to the other screen, it is held at the same spot, and stays there.
    let grip = place_of(&o, Button::Grip);
    let from = POINT { x: grip.left + 5, y: grip.top + 10 };
    let inside = (from.x - o.bar.place(left).left, from.y - o.bar.place(left).top);
    o.point(from);
    o.hold(from);
    o.point(POINT { x: 2300, y: 100 });
    let there = o.bar.place(right);
    assert_eq!((there.left, there.top), (2300 - inside.0 * 2, 100 - inside.1 * 2));
    assert!((there.right - there.left - small * 2).abs() <= small / 12);
    o.let_go();
    o.point(POINT { x: 5, y: 250 });
    o.fit_screen();
    assert_eq!((wide(&o), o.bar.place(left).top), (small, 18));
    o.point(POINT { x: 2300, y: 250 });
    o.fit_screen();
    assert_eq!(o.bar.place(right), there);
}

/// Opens the real window, far away from every screen, and clicks in it.
fn after(messages: &[(u32, i32, i32)]) -> Answer {
    after_on(overlay, messages)
}

fn after_on(overlay: fn() -> Overlay, messages: &[(u32, i32, i32)]) -> Answer {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
    let _turn = super::super::last::turn();
    std::thread::scope(|s| {
        let asked = s.spawn(|| ask(overlay(), POINT { x: -9000, y: -9000 }).unwrap());
        let hwnd = loop {
            if let Ok(hwnd) = unsafe { FindWindowW(w!("RewarpSnip"), None) } {
                break hwnd;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        for (message, x, y) in messages {
            unsafe { PostMessageW(hwnd, *message, WPARAM(*x as usize), LPARAM(((y << 16) | x) as isize)) }.unwrap();
        }
        asked.join().unwrap()
    })
}

#[test]
fn the_window_gives_what_was_marked() {
    let drawn = [(WM_LBUTTONDOWN, 50, 160), (WM_MOUSEMOVE, 90, 200), (WM_LBUTTONUP, 149, 259)];
    let area = RECT { left: 50, top: 160, right: 150, bottom: 260 };
    assert_eq!(after(&drawn), Answer::Taken(Taken { area, take: Take::Photo }));
    let whole = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
    let photo = |area| Answer::Taken(Taken { area, take: Take::Photo });
    // There is no window here, so a click takes the screen.
    assert_eq!(after(&[(WM_LBUTTONDOWN, 60, 200), (WM_LBUTTONUP, 60, 200)]), photo(whole));
    assert_eq!(after(&[(WM_KEYDOWN, i32::from(VK_RETURN.0), 0)]), photo(whole));
    assert_eq!(after(&[(WM_KEYDOWN, i32::from(VK_ESCAPE.0), 0)]), Answer::Nothing);
    assert_eq!(after(&[(WM_RBUTTONUP, 9, 9)]), Answer::Nothing);
    let click = |x, y| [(WM_LBUTTONDOWN, x, y), (WM_LBUTTONUP, x, y)];
    let on = |button| {
        let place = place_of(&overlay(), button);
        click(place.left + 4, place.top + 4)
    };
    assert_eq!(after(&on(Button::Close)), Answer::Nothing);
    // The delay is chosen first, and what was chosen before stays.
    let later = after(&[on(Button::Video), on(Button::Delay), on(Button::Wait(10))].concat());
    assert_eq!(later, Answer::Later(10, (Take::Video, Shape::Area)));
    // A click beside the menu closes it, no more.
    let closed = after(&[on(Button::Delay), click(20, 300), [(WM_LBUTTONDOWN, 50, 160), (WM_LBUTTONUP, 149, 259)]].concat());
    assert_eq!(closed, photo(area));
    // The button alone takes nothing yet.
    assert_eq!(after(&[&on(Button::Screen)[..], &[(WM_KEYDOWN, i32::from(VK_ESCAPE.0), 0)]].concat()), Answer::Nothing);
    let video = after(&[on(Button::Video), on(Button::Screen), click(60, 300)].concat());
    assert_eq!(video, Answer::Taken(Taken { area: whole, take: Take::Video }));
    let window = after(&[on(Button::Window), click(60, 200)].concat());
    assert_eq!(window, photo(whole));
    // On a window: one click takes it, two take the screen, and Esc takes it back.
    let [down, up] = click(200, 200);
    let clicks = |messages: &[(u32, i32, i32)]| after_on(over_a_window, messages);
    assert_eq!((clicks(&[down, up]), clicks(&[down, up, down, up])), (photo(WINDOW), photo(whole)));
    assert_eq!(clicks(&[down, up, (WM_KEYDOWN, i32::from(VK_ESCAPE.0), 0)]), Answer::Nothing);
    assert_eq!(clicks(&[down, up, (WM_DISPLAYCHANGE, 0, 0)]), photo(WINDOW));
    // Moved away by its way out, the bar stays open, and what is below it can be marked.
    let [close, _] = on(Button::Close);
    let away = [close, (WM_MOUSEMOVE, close.1, close.2 + 150), (WM_LBUTTONUP, close.1, close.2 + 150)];
    let below = [(WM_LBUTTONDOWN, 400, 20), (WM_LBUTTONUP, 499, 119)];
    assert_eq!(after(&[&away[..], &below].concat()), photo(RECT { left: 400, top: 20, right: 500, bottom: 120 }));
}

#[test]
fn the_bar_goes_where_it_is_moved() {
    let mut o = overlay();
    let screen = o.choice.screen();
    let first = o.bar.place(screen);
    let on = |o: &Overlay, button| {
        let place = place_of(o, button);
        POINT { x: place.left + 3, y: place.top + 3 }
    };
    // From any place on it, also from a button, which is not clicked by that.
    for (button, by) in [(Button::Grip, (-40, 60)), (Button::Close, (55, 20)), (Button::Photo, (-9, 45))] {
        let (was, from) = (o.bar.place(screen), on(&o, button));
        o.point(from);
        o.hold(from);
        // A shaky hand moves nothing.
        o.point(POINT { x: from.x + 3, y: from.y - 3 });
        assert_eq!((o.bar.place(screen), o.button()), (was, Some(button)));
        let to = POINT { x: from.x + by.0, y: from.y + by.1 };
        o.point(to);
        let now = o.bar.place(screen);
        assert_eq!((now.left - was.left, now.top - was.top, now.right - now.left), (by.0, by.1, was.right - was.left));
        assert!(o.cursor() == IDC_SIZEALL && o.button().is_none() && o.touched().is_none());
        assert_eq!(o.let_go(), None);
        // Its buttons went with it.
        assert_eq!(o.button(), Some(button));
    }
    // Not beyond the edges, and from there it follows at once.
    let from = on(&o, Button::Grip);
    o.point(from);
    o.hold(from);
    o.point(POINT { x: -500, y: 2000 });
    let corner = o.bar.place(screen);
    assert_eq!((corner.left, corner.bottom), (8, SIZE.1 - 8));
    o.let_go();
    o.compose(screen);
    let from = on(&o, Button::Grip);
    o.point(from);
    o.hold(from);
    o.point(POINT { x: from.x + 30, y: from.y });
    assert_eq!(o.bar.place(screen).left, corner.left + 30);
    o.let_go();
    // A click is still one, and the next time it is at the top again.
    let video = on(&o, Button::Video);
    o.point(video);
    o.hold(video);
    assert_eq!((o.let_go(), overlay().bar.place(screen)), (Some(Button::Video), first));
}

#[test]
fn a_menu_is_no_handle() {
    let mut o = overlay();
    o.toggle(Menu::Delay);
    let (screen, row) = (o.choice.screen(), place_of(&o, Button::Wait(5)));
    let (was, from) = (o.bar.place(screen), POINT { x: row.left + 9, y: row.top + 9 });
    o.point(from);
    o.hold(from);
    o.point(POINT { x: from.x + 300, y: from.y });
    // Let go somewhere else, nothing is chosen.
    assert_eq!((o.bar.place(screen), o.open, o.let_go()), (was, Some(Menu::Delay), None));
}

#[test]
fn what_changes_is_inside_what_is_painted_anew() {
    let mut o = overlay();
    o.choice.press(POINT { x: 150, y: 100 });
    o.choice.point(POINT { x: 180, y: 130 });
    let whole = o.ready.whole();
    o.compose(whole);
    let touched = o.touched().unwrap();
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let inside = (touched.left..touched.right).contains(&x) && (touched.top..touched.bottom).contains(&y);
            assert!(inside || shade(&mut o, x, y) == [120; 3], "{x} {y}");
        }
    }
}
