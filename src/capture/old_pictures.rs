//! Tells new pictures from old ones while a game has the screen to itself.
//!
//! Windows knows nothing of such a game. Each time a copy of the screen begins
//! or ends, it puts back what it had on the screen itself, and the copy gets
//! that too: black, or the game as it was minutes ago. Nothing marks such a
//! picture, but it is the same one each time.

use super::surface::{new_texture, picture_desc};
use super::*;
use windows::core::Result;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

const MS: i64 = SECOND / 1000;
/// So many lines of a picture are compared.
const LINES: u32 = 8;
/// If nothing else came for so long, the game itself shows the old picture, as
/// while it loads and all is black.
const BELIEVED_AFTER: i64 = 400 * MS;
/// An old picture is back sooner than this. What takes longer is a cursor that
/// blinks, or a wheel that turns in a menu.
const BACK_AFTER: i64 = 200 * MS;
/// If nothing else came for so long, the same mark is another picture: something
/// small can move between the lines, as in a menu.
const SAME_AGAIN_AFTER: i64 = 50 * MS;
/// So many pictures are remembered, and so many of those that come back.
const REMEMBERED: usize = 32;
const OLD_ONES: usize = 4;
/// Room for so many pictures: the one that is ready, and those that wait for an
/// answer.
const PLACES: std::ops::RangeInclusive<usize> = 3..=5;
/// But not more memory than this, if it can be.
const MEMORY: u64 = 96 << 20;
/// If no old one came for so long, there are none, and nobody waits for answers
/// any more.
const OLD_ONES_END: i64 = SECOND;

/// Stands for what is on some lines of a picture. The same picture has the same
/// one again.
pub(super) type Mark = u64;
const BLACK: Mark = 0;

/// Reads the marks of pictures on the graphics card.
#[derive(Default)]
pub(super) struct Marker {
    lines: Option<Lines>,
    in_flight: bool,
    last: i64,
}

struct Lines {
    tex: ID3D11Texture2D,
    width: u32,
    format: DXGI_FORMAT,
    context: ID3D11DeviceContext,
}

impl Marker {
    /// Starts reading the mark of `tex`, unless the last one was less than
    /// `every` ago.
    ///
    /// Safety: `tex` must be on `device`.
    pub(super) unsafe fn start_after(&mut self, every: i64, device: &ID3D11Device, tex: &ID3D11Texture2D) {
        let now = now_100ns();
        if now - self.last >= every && !self.in_flight {
            self.last = now;
            self.start(device, tex);
        }
    }

    /// Safety: as for `start_after`.
    unsafe fn start(&mut self, device: &ID3D11Device, tex: &ID3D11Texture2D) {
        let desc = desc_of(tex);
        if !self.lines.as_ref().is_some_and(|lines| (lines.width, lines.format) == (desc.Width, desc.Format)) {
            self.lines = Self::prepare(device, desc.Width, desc.Format).ok();
        }
        self.in_flight = self.lines.is_some();
        let Some(Lines { tex: lines, width, context, .. }) = &self.lines else { return };
        for i in 0..LINES {
            let y = (2 * i + 1) * desc.Height / (2 * LINES);
            let line = D3D11_BOX { left: 0, top: y, front: 0, right: *width, bottom: y + 1, back: 1 };
            context.CopySubresourceRegion(lines, 0, 0, i, 0, tex, 0, Some(&line));
        }
        context.Flush();
    }

    /// Safety: as for `start_after`.
    unsafe fn prepare(device: &ID3D11Device, width: u32, format: DXGI_FORMAT) -> Result<Lines> {
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..picture_desc((width, LINES), format)
        };
        Ok(Lines { tex: new_texture(device, &desc)?, width, format, context: device.GetImmediateContext()? })
    }

    /// The mark, once; `None` while there is no answer.
    ///
    /// Safety: as for `start_after`.
    pub(super) unsafe fn result(&mut self) -> Option<Mark> {
        if !self.in_flight {
            return None;
        }
        let Lines { tex, width, format, context } = self.lines.as_ref()?;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let no_wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        if let Err(error) = context.Map(tex, 0, D3D11_MAP_READ, no_wait, Some(&mut map)) {
            // Anything but "not yet" will not get better by asking again.
            self.in_flight = error.code() == DXGI_ERROR_WAS_STILL_DRAWING;
            return None;
        }
        let hdr = *format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let numbers = *width as usize * if hdr { 2 } else { 1 };
        // The mapped picture has LINES rows of that many numbers, RowPitch apart.
        let row = |y: usize| std::slice::from_raw_parts(map.pData.cast::<u8>().add(y * map.RowPitch as usize).cast::<u32>(), numbers);
        let mark = mark_of((0..LINES as usize).flat_map(row).copied(), hdr);
        context.Unmap(tex, 0);
        self.in_flight = false;
        Some(mark)
    }

    fn is_waiting(&self) -> bool {
        self.in_flight
    }
}

/// `pixels`: four bytes each, the last of them how solid it is. With `hdr` two
/// for each one, with 16 bits for a colour.
fn mark_of(pixels: impl Iterator<Item = u32>, hdr: bool) -> Mark {
    let (mut mark, mut lit) = (0xcbf2_9ce4_8422_2325_u64, false);
    for (i, pixel) in pixels.enumerate() {
        let colours = match (hdr, i % 2) {
            (false, _) => pixel & 0x00ff_ffff,
            (true, 0) => pixel,
            (true, _) => pixel & 0xffff,
        };
        lit |= if hdr {
            // 0.002 as such a number.
            [colours & 0x7fff, colours >> 16 & 0x7fff].into_iter().any(|light| light > 0x1800)
        } else {
            colours.to_le_bytes().into_iter().any(|light| light > 2)
        };
        mark = (mark ^ u64::from(colours)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    if lit { mark.max(1) } else { BLACK }
}

/// Knows which pictures are old ones.
#[derive(Default)]
struct Old {
    /// Those that come back again and again.
    marks: VecDeque<Mark>,
    /// The newest picture of the game, when it was new, and those before it with
    /// their times.
    newest: Option<Mark>,
    new_at: i64,
    before: VecDeque<(Mark, i64)>,
    /// When something else than the old one came.
    other_at: Option<i64>,
    /// When a mark could be read.
    read_at: Option<i64>,
    /// When an old one came.
    seen_at: Option<i64>,
    /// One that is not just black came, so what differs from it is new.
    sure: bool,
}

impl Old {
    /// Whether the game shows a picture with this mark now, and did not before.
    fn is_new(&mut self, now: i64, mark: Option<Mark>) -> bool {
        let read_at = *self.read_at.get_or_insert(now);
        let Some(mark) = mark else {
            // The card has no time for it. An old picture is better than none.
            return now - read_at >= BELIEVED_AFTER;
        };
        self.read_at = Some(now);
        let other_at = *self.other_at.get_or_insert(now);
        if self.newest == Some(mark) {
            self.other_at = Some(now);
            let again = now - self.new_at >= SAME_AGAIN_AFTER;
            self.new_at = if again { now } else { self.new_at };
            return again;
        }
        let mut known = mark == BLACK || self.marks.contains(&mark);
        if !known && self.before.iter().any(|(other, at)| *other == mark && now - at < BACK_AFTER) {
            remember(&mut self.marks, mark, OLD_ONES);
            known = true;
        }
        if known && now - other_at < BELIEVED_AFTER {
            self.seen_at = Some(now);
            self.sure |= mark != BLACK;
            return false;
        }
        let first = !self.sure && self.newest.is_none() && self.before.is_empty() && now - other_at < BELIEVED_AFTER;
        self.other_at = Some(now);
        if first {
            // Nobody knows yet whether it is old.
            self.seen_at = Some(now);
            remember(&mut self.before, (mark, now), REMEMBERED);
            return false;
        }
        self.new_at = now;
        if let Some(newest) = self.newest.replace(mark) {
            remember(&mut self.before, (newest, now), REMEMBERED);
        }
        true
    }
}

/// Keeps the newest `most` of them.
fn remember<T>(these: &mut VecDeque<T>, one: T, most: usize) {
    these.push_back(one);
    if these.len() > most {
        these.pop_front();
    }
}

/// What the next copy is taken for, after one picture of the last: `number` and
/// `new` say which one it was, and whether the game's own.
fn old_ones_before(before: u32, number: u32, new: bool) -> u32 {
    match new {
        true => before.min(number - 1),
        // Not so many that no copy lasts that long.
        false if number == before + 1 => number.min(3),
        false => before,
    }
}

/// Takes all pictures and hands out the newest one that is not old. The answer of
/// the graphics card can take most of a round, so several wait for theirs.
#[derive(Default)]
pub(super) struct Sorter {
    old: Old,
    places: Vec<Place>,
    /// Those that wait for their mark, in the order they came.
    waiting: VecDeque<usize>,
    /// The newest one of the game.
    ready: Option<usize>,
    /// When the last one came that was handed out.
    taken: i64,
    /// So many old ones come before the game's own, each time.
    before: u32,
}

struct Place {
    tex: ID3D11Texture2D,
    marker: Marker,
    came: i64,
    /// It was the first, second, … picture of its screen copy.
    number: u32,
}

impl Sorter {
    /// `old`: what Windows itself has on the screen, if that is known.
    pub(super) fn knowing(old: Option<Mark>) -> Self {
        Self { old: Old { marks: old.into_iter().collect(), ..Old::default() }, ..Self::default() }
    }

    /// Takes in `tex`, if there is room for one more. `number`: as in `Place`.
    ///
    /// Safety: `tex` must be on `device`, always the same one.
    pub(super) unsafe fn put(&mut self, device: &ID3D11Device, tex: &ID3D11Texture2D, number: u32) {
        let taken = |place: &usize| self.waiting.contains(place) || self.ready == Some(*place);
        let like = desc_of(tex);
        let Some(free) = (0..self.most()).find(|place| !taken(place)) else { return };
        let Ok(context) = device.GetImmediateContext() else { return };
        let suits = |place: &Place| {
            let own = desc_of(&place.tex);
            (own.Width, own.Height, own.Format) == (like.Width, like.Height, like.Format)
        };
        if !self.places.get(free).is_some_and(suits) {
            let Ok(tex) = new_texture(device, &picture_desc((like.Width, like.Height), like.Format)) else { return };
            let place = Place { tex, marker: Marker::default(), came: 0, number };
            match self.places.get_mut(free) {
                Some(old) => *old = place,
                None => self.places.push(place),
            }
        }
        let place = &mut self.places[free];
        (place.came, place.number) = (now_100ns(), number);
        context.CopyResource(&place.tex, tex);
        place.marker.start(device, &place.tex);
        self.waiting.push_back(free);
    }

    /// Looks for answers of the graphics card.
    ///
    /// Safety: as for `put`.
    pub(super) unsafe fn sort(&mut self) {
        while let Some(&first) = self.waiting.front() {
            let place = &mut self.places[first];
            let mark = place.marker.result();
            if mark.is_none() && place.marker.is_waiting() {
                return;
            }
            self.waiting.pop_front();
            let new = self.old.is_new(now_100ns(), mark);
            let Place { came, number, .. } = self.places[first];
            if new && came > self.taken {
                self.ready = Some(first);
            }
            self.before = old_ones_before(self.before, number, new);
        }
    }

    /// Waits for a picture of the game, but not longer than until then. False if
    /// there is none and none that could become one.
    ///
    /// Safety: as for `put`.
    pub(super) unsafe fn wait_until(&mut self, until: i64) -> bool {
        loop {
            self.sort();
            if self.newest().is_some() || !self.has_any() {
                return self.has_any();
            }
            if now_100ns() >= until {
                return true;
            }
            thread::sleep(std::time::Duration::from_micros(300));
        }
    }

    /// So many pictures fit in.
    fn most(&self) -> usize {
        let bytes = self.places.first().map_or(0, |place| {
            let desc = desc_of(&place.tex);
            u64::from(desc.Width) * u64::from(desc.Height) * if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT { 8 } else { 4 }
        });
        ((MEMORY / bytes.max(1)) as usize).clamp(*PLACES.start(), *PLACES.end())
    }

    pub(super) fn has_room(&self) -> bool {
        self.waiting.len() + usize::from(self.ready.is_some()) < self.most()
    }

    pub(super) fn has_any(&self) -> bool {
        self.ready.is_some() || !self.waiting.is_empty()
    }

    /// Whether there are old pictures among the others at the moment.
    fn has_old_ones(&self) -> bool {
        self.old.seen_at.is_none_or(|at| now_100ns() - at < OLD_ONES_END)
    }

    /// The one to hand out. Without old ones between them it needs no answer.
    fn newest(&self) -> Option<usize> {
        let unasked = self.waiting.back().copied().filter(|place| !self.has_old_ones() && self.places[*place].came > self.taken);
        unasked.or(self.ready)
    }

    /// Whether the newest picture of the game came after `since`.
    pub(super) fn has_one_since(&self, since: i64) -> bool {
        self.newest().is_some_and(|place| self.places[place].came >= since)
    }

    /// Whether a copy that gave so many pictures only has old ones left. They come
    /// before and after the first one of the game.
    pub(super) fn is_done_with(&self, pictures: u32) -> bool {
        pictures > self.before && self.has_old_ones()
    }

    /// The newest picture of the game, once. It stays as it is until the next `put`.
    pub(super) fn take(&mut self) -> Option<ID3D11Texture2D> {
        let place = &self.places[self.newest()?];
        self.taken = place.came;
        self.ready = None;
        Some(place.tex.clone())
    }

    /// What was gathered is not wanted any more.
    pub(super) fn forget(&mut self) {
        self.ready = None;
        self.waiting.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows it pictures 8 ms apart and gives those that are new.
    fn taken(old: &mut Old, shown: impl IntoIterator<Item = Mark>) -> Vec<Mark> {
        let start = old.read_at.unwrap_or(9 * SECOND) + 8 * MS;
        (0..).zip(shown).filter(|(n, mark)| old.is_new(start + n * 8 * MS, Some(*mark))).map(|(_, mark)| mark).collect()
    }

    fn knowing(mark: Mark) -> Old {
        Old { marks: [mark].into(), ..Old::default() }
    }

    #[test]
    fn what_comes_back_is_old() {
        const OLD: Mark = 7;
        // Two old ones, one of the game, one old one.
        let shown = (100..160).flat_map(|n| [OLD, OLD, n, OLD]);
        assert_eq!(taken(&mut Old::default(), shown.clone()), (100..160).collect::<Vec<_>>());
        assert_eq!(taken(&mut knowing(OLD), shown), (100..160).collect::<Vec<_>>());
        // It is the second one: seen once, and never again.
        let late = taken(&mut Old::default(), (100..160).flat_map(|n| [n, OLD]));
        assert_eq!(late[..3], [OLD, 101, 102]);
        assert!(!late[1..].contains(&OLD));
    }

    #[test]
    fn a_game_that_loads_is_black() {
        let mut old = Old::default();
        assert_eq!(taken(&mut old, (100..140).flat_map(|n| [BLACK, n])), (101..140).collect::<Vec<_>>());
        // 400 ms of nothing else.
        let loads = taken(&mut old, [BLACK; 60]);
        assert_eq!(loads, [BLACK; 2]);
        assert_eq!(taken(&mut old, [BLACK, 200, BLACK, 201, BLACK, 202]), [200, 201, 202]);
    }

    #[test]
    fn a_menu_stands_still() {
        const OLD: Mark = 7;
        let mut old = knowing(OLD);
        // The very first one is not trusted, whatever it is.
        assert_eq!(taken(&mut old, [48, OLD, 49, OLD, 50]), [49, 50]);
        // A small thing may move where no line is, so it is not left out for long.
        assert!(taken(&mut old, [OLD, 50].repeat(3)).is_empty());
        let still = taken(&mut old, [OLD, 50].repeat(100));
        assert!(!still.contains(&OLD) && still.len() == 25, "{still:?}");
        assert_eq!(taken(&mut old, [OLD, 51, OLD, 52]), [51, 52]);
        // From the start, and nothing old in between.
        assert_eq!(taken(&mut Old::default(), [60; 57]), [60]);
    }

    #[test]
    fn a_wheel_turns_in_a_menu() {
        const OLD: Mark = 7;
        // Ten pictures of 32 ms each, again and again.
        let shown = (0..400).flat_map(|n| [OLD, 50 + n / 2 % 10]);
        let wheel = taken(&mut knowing(OLD), shown);
        assert!(!wheel.contains(&OLD) && wheel.len() == 200, "{wheel:?}");
        // Two that take turns look like an old one, but the real one stays known.
        let flicker = taken(&mut knowing(OLD), (0..400).flat_map(|n| [OLD, 50 + n % 2]));
        assert!(!flicker.contains(&OLD) && flicker.len() > 1, "{flicker:?}");
    }

    #[test]
    fn a_card_without_time_still_gives_pictures() {
        let mut old = Old::default();
        assert!(!old.is_new(SECOND, None) && !old.is_new(SECOND + 399 * MS, None));
        assert!(old.is_new(SECOND + 400 * MS, None) && old.is_new(SECOND + 408 * MS, None));
        old.is_new(SECOND + 416 * MS, Some(5));
        assert!(!old.is_new(SECOND + 424 * MS, None));
    }

    #[test]
    fn the_games_own_picture_is_found_in_each_copy() {
        // Without waiting for the screen two old ones come first, with it none.
        for first in 1..=4 {
            let mut before = 0;
            for _ in 0..4 {
                // The copy is closed after that one, whether it was good or not.
                before = (1..=before + 1).fold(before, |before, number| old_ones_before(before, number, number == first));
            }
            assert_eq!(before, first - 1);
            // Once it was another one: soon it is as before.
            before = old_ones_before(before, 1, true);
            (0..4).for_each(|_| before = old_ones_before(before, before + 1, before + 1 == first));
            assert_eq!(before, first - 1);
        }
    }

    #[test]
    fn marks_of_black_and_others() {
        // How solid a pixel is does not matter.
        assert_eq!(mark_of([0xff00_0000, 0x0002_0102].into_iter(), false), BLACK);
        let grey = |solid: u32| mark_of([0x0040_4040 | solid, 0].into_iter(), false);
        assert!(grey(0) == grey(0xff00_0000) && grey(0) != BLACK);
        assert_ne!(mark_of([1 << 8, 9].into_iter(), false), mark_of([9, 1 << 8].into_iter(), false));
        // Two numbers for each pixel: red and green, blue and solid.
        assert_eq!(mark_of([0, 0x3c00_0000].into_iter(), true), BLACK);
        assert_ne!(mark_of([0, 0x3c00_3800].into_iter(), true), BLACK);
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn marks_are_read_from_the_card() {
        let (device, context) = gpu::create_device(None).unwrap();
        let mut marker = Marker::default();
        for format in [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT] {
            let tex = new_texture(&device, &picture_desc((1923, 1080), format)).unwrap();
            let mut view = None;
            // SAFETY: test only, live objects.
            let marks = unsafe {
                device.CreateRenderTargetView(&tex, None, Some(&mut view)).unwrap();
                [0.0, 0.5, 0.25, 0.5].map(|light| {
                    context.ClearRenderTargetView(view.as_ref(), &[light; 4]);
                    marker.start(&device, &tex);
                    answer(|| marker.result())
                })
            };
            assert!(marks[0] == BLACK && marks[1] == marks[3] && marks[1] != marks[2] && marks[2] != BLACK, "{marks:?}");
        }
    }

    /// Asks the card until it answers.
    fn answer<T>(mut ask: impl FnMut() -> Option<T>) -> T {
        let pause = || thread::sleep(std::time::Duration::from_millis(1));
        (0..1000).find_map(|_| ask().or_else(|| { pause(); None })).expect("no answer")
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn the_newest_one_is_handed_out() {
        let (device, context) = gpu::create_device(None).unwrap();
        let tex = new_texture(&device, &picture_desc((640, 480), DXGI_FORMAT_B8G8R8A8_UNORM)).unwrap();
        let mut view = None;
        let mut sorter = Sorter::default();
        // SAFETY: test only, live objects.
        unsafe {
            device.CreateRenderTargetView(&tex, None, Some(&mut view)).unwrap();
            let show = |sorter: &mut Sorter, light: f32| {
                context.ClearRenderTargetView(view.as_ref(), &[light; 4]);
                assert!(sorter.has_room());
                sorter.put(&device, &tex, 1);
            };
            for light in [0.1, 0.2] {
                show(&mut sorter, light);
            }
            let until = || now_100ns() + SECOND;
            assert!(sorter.wait_until(until()));
            answer(|| { sorter.sort(); sorter.waiting.is_empty().then_some(()) });
            // The one that is ready keeps its place until a newer one is.
            let first = sorter.ready.unwrap();
            show(&mut sorter, 0.1);
            show(&mut sorter, 0.3);
            assert!(!sorter.waiting.contains(&first) && sorter.places.len() == 3);
            answer(|| { sorter.sort(); sorter.waiting.is_empty().then_some(()) });
            assert_ne!(sorter.ready.unwrap(), first);
            assert!(sorter.take().is_some() && sorter.take().is_none() && !sorter.wait_until(until()));
        }
    }
}
