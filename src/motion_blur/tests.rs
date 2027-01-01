//! Made-up scenes of which it is known how they look through an open shutter.
//! They run on Windows' software renderer, so the results do not need a card.

use windows::Win32::Graphics::Direct3D11::D3D11_BIND_SHADER_RESOURCE;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

use super::*;
use crate::test_card::{read_back, software_device, texture, wall};

const SIZE: (u32, u32) = (384, 216);
/// How far the wall moves from one picture to the next.
const STEP: (i32, i32) = (14, 4);

/// A sign that stays where it is, like the map or the score in a game. Its
/// pattern repeats, as the marks of a health bar do, so it looks as if it might
/// have moved along with the wall.
fn sign(x: i32, y: i32) -> bool {
    (30..130).contains(&x) && (20..70).contains(&y)
}

/// The brightness, from 0 to 1, when the wall has moved this far.
fn scene(x: i32, y: i32, moved: (i32, i32)) -> f32 {
    if sign(x, y) {
        return if (x / 4 + y / 7) % 2 == 0 { 0.95 } else { 0.05 };
    }
    wall(x + moved.0, y + moved.1)
}

fn all(at: impl Fn(i32, i32) -> f32) -> Vec<f32> {
    (0..SIZE.1 as i32).flat_map(|y| (0..SIZE.0 as i32).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect()
}

/// Picture `n` of a wall that begins somewhere.
fn sharp(n: i32, begin: i32) -> Vec<f32> {
    all(|x, y| scene(x, y, (begin + n * STEP.0, n * STEP.1)))
}

/// The same as a camera sees it whose shutter is open for `open` pictures.
fn truth(n: i32, begin: i32, open: f32) -> Vec<f32> {
    const PARTS: i32 = 56;
    let light = |v: f32| v * v;
    all(|x, y| {
        let sum: f32 = (0..PARTS)
            .map(|i| {
                let t = ((i as f32 + 0.5) / PARTS as f32 - 0.5) * open + n as f32;
                let (dx, dy) = (t * STEP.0 as f32, t * STEP.1 as f32);
                // Between four places of the wall.
                let (fx, fy) = (dx - dx.floor(), dy - dy.floor());
                let at = |ox: i32, oy: i32| scene(x, y, (begin + dx.floor() as i32 + ox, dy.floor() as i32 + oy));
                let row = |oy: i32| at(0, oy) * (1.0 - fx) + at(1, oy) * fx;
                light(row(0) * (1.0 - fy) + row(1) * fy)
            })
            .sum();
        (sum / PARTS as f32).sqrt()
    })
}

struct Lab {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    blur: MotionBlur,
}

impl Lab {
    fn new() -> Self {
        let (device, context) = software_device();
        let blur = MotionBlur::new(&device, SIZE, DXGI_FORMAT_R8G8B8A8_UNORM, Care::Full).unwrap();
        Self { device, context, blur }
    }

    fn take(&mut self, secs: f64, grey: &[f32]) {
        let pixels: Vec<[u8; 4]> = grey.iter().map(|v| (v * 255.0).round() as u8).map(|v| [v, v, v, 255]).collect();
        let picture = texture(&self.device, SIZE, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, &pixels);
        self.blur.take(&self.context, &picture, secs).unwrap();
    }

    fn picture(&mut self, secs: f64, open: f64) -> Vec<f32> {
        self.part(secs, Exposure::of(open))
    }

    fn part(&mut self, secs: f64, light: Exposure) -> Vec<f32> {
        let made = self.blur.picture(&self.context, secs, light).unwrap().clone();
        read_back(&self.device, &self.context, &made).into_iter().map(|p| f32::from(p[1]) / 255.0).collect()
    }
}

/// How far two pictures are apart on average, where the wall is and nothing
/// comes in from beyond the edge or from behind the sign.
fn off(a: &[f32], b: &[f32]) -> f32 {
    let (w, h) = (SIZE.0 as i32, SIZE.1 as i32);
    let counts = |i: i32| {
        let (x, y) = (i % w, i / w);
        (32..w - 32).contains(&x) && (16..h - 16).contains(&y) && !((0..170).contains(&x) && (0..90).contains(&y))
    };
    let all: Vec<f32> = (0..w * h).filter(|i| counts(*i)).map(|i| (a[i as usize] - b[i as usize]).abs()).collect();
    all.iter().sum::<f32>() / all.len() as f32
}

#[test]
fn what_moves_leaves_a_trace_and_the_rest_stays() {
    let mut lab = Lab::new();
    (0..3).for_each(|n| lab.take(f64::from(n), &sharp(n, 0)));
    for open in [0.5, 1.0] {
        let (made, before, right) = (lab.picture(1.0, open), sharp(1, 0), truth(1, 0, open as f32));
        let (now, then) = (off(&made, &right), off(&before, &right));
        assert!(now < then * 0.25, "open {open}: {now} off, {then} without");
        let w = SIZE.0 as i32;
        let worst = (0..before.len()).filter(|i| sign(*i as i32 % w, *i as i32 / w)).map(|i| (made[i] - before[i]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.02, "the sign changed by {worst}");
    }
}

/// A flash makes everything brighter and is no reason to look elsewhere. But black
/// is not white in another light.
#[test]
fn black_is_not_taken_for_white() {
    let mut lab = Lab::new();
    // How far inside the black box a pixel is, or outside when below 0.
    let inside = |x: i32, y: i32, n: i32| {
        let (x, y) = (x + n * STEP.0 - 150, y + n * STEP.1 - 70);
        x.min(y).min(99 - x).min(79 - y)
    };
    let picture = |n: i32| all(|x, y| if inside(x, y, n) >= 0 { 0.0 } else { 1.0 });
    (0..3).for_each(|n| lab.take(f64::from(n), &picture(n)));
    let (made, before, w) = (lab.picture(1.0, 1.0), picture(1), SIZE.0 as i32);
    let away_from_the_edge = |i: &usize| inside(*i as i32 % w, *i as i32 / w, 1).abs() > STEP.0;
    let wrong = (0..before.len()).filter(away_from_the_edge).filter(|i| (made[*i] - before[*i]).abs() > 0.05).count();
    let traces = (0..before.len()).filter(|i| (0.2..0.8).contains(&made[*i])).count();
    assert!(wrong == 0 && traces > 500, "{wrong} wrong, {traces} in between");
}

/// A bright block that goes another way than the wall behind it has soft, even
/// edges: no stray pixels of the one within the other.
#[test]
fn what_passes_has_clean_edges() {
    let block = |x: i32, y: i32, t: f32| {
        let (x, y) = (x - 150 + (t * 22.0).round() as i32, y - 60 - (t * 9.0).round() as i32);
        ((0..90).contains(&x) && (0..80).contains(&y)).then(|| 0.88 + 0.12 * wall(x, y))
    };
    let scene = |x: i32, y: i32, t: f32| {
        block(x, y, t).unwrap_or_else(|| 0.1 + 0.25 * wall(x + (t * STEP.0 as f32).round() as i32, y + (t * STEP.1 as f32).round() as i32))
    };
    let mut lab = Lab::new();
    (0..3).for_each(|n| lab.take(f64::from(n), &all(|x, y| scene(x, y, n as f32))));
    for (open, most) in [(0.5, 250), (1.0, 550)] {
        let made = lab.picture(1.0, f64::from(open));
        let right = all(|x, y| ((0..45).map(|i| scene(x, y, 1.0 + ((i as f32 + 0.5) / 45.0 - 0.5) * open).powi(2)).sum::<f32>() / 45.0).sqrt());
        let wrong = made.iter().zip(&right).filter(|(a, b)| (*a - *b).abs() > 0.1).count();
        assert!(wrong < most, "open {open}: {wrong} wrong");
    }
}

#[test]
fn several_pictures_make_one_when_it_goes_fast() {
    let mut lab = Lab::new();
    for n in 0..7 {
        assert_eq!(lab.blur.needs_more(3.0, 3.0), n < 6, "{n}");
        lab.take(f64::from(n), &sharp(n, 0));
    }
    let (made, right) = (lab.picture(3.0, 3.0), truth(3, 0, 3.0));
    let (now, then) = (off(&made, &right), off(&sharp(3, 0), &right));
    assert!(now < then * 0.25, "{now} off, {then} without");
}

#[test]
fn nothing_is_mixed_across_a_cut() {
    let mut lab = Lab::new();
    // Another place from the third picture on, and a third one for the last.
    let pictures = [sharp(0, 0), sharp(1, 0), sharp(2, 5_000), sharp(3, 5_000), sharp(4, 9_000), sharp(5, 20_000)];
    pictures.iter().zip(0..).for_each(|(p, n)| lab.take(f64::from(n), p));
    for (n, begin) in [(1, 0), (2, 5_000), (3, 5_000)] {
        let (made, right) = (lab.picture(f64::from(n), 0.5), truth(n, begin, 0.5));
        let (now, then) = (off(&made, &right), off(&pictures[n as usize], &right));
        assert!(now < then * 0.5, "picture {n}: {now} off, {then} without");
    }
    // There for one picture only: nobody knows how it moves.
    let (made, before) = (lab.picture(4.0, 0.5), &pictures[4]);
    assert!(off(&made, before) < 0.01, "{}", off(&made, before));
}

/// Sped up, where several pictures make one.
#[test]
fn nothing_comes_in_from_beyond_a_cut_or_the_part() {
    let mut lab = Lab::new();
    let white = vec![1.0; (SIZE.0 * SIZE.1) as usize];
    (0..4).for_each(|n| lab.take(f64::from(n), &sharp(n, 0)));
    (4..7).for_each(|n| lab.take(f64::from(n), &white));
    // As if the part ended there.
    let mut alone = Lab::new();
    (0..6).for_each(|n| alone.take(f64::from(n), &sharp(n, 0)));
    let (made, right) = (lab.picture(3.0, 3.0), alone.part(3.0, Exposure { to: 4.0, ..Exposure::of(3.0) }));
    assert!(off(&made, &right) < 0.02, "{}", off(&made, &right));

    // The part begins with the third picture: it takes those from there on.
    let mut whole = Lab::new();
    (0..7).for_each(|n| whole.take(f64::from(n), &if n < 2 { white.clone() } else { sharp(n, 0) }));
    let light = Exposure { from: 2.01, to: 6.0, ..Exposure::of(3.0) };
    let made = whole.part(2.0, light);
    let bright = |picture: &[f32]| picture.iter().sum::<f32>() / picture.len() as f32;
    assert!((bright(&made) - bright(&sharp(2, 0))).abs() < 0.03, "{} {}", bright(&made), bright(&sharp(2, 0)));
}

#[test]
fn a_picture_that_stands_still_stays_as_it_is() {
    let mut lab = Lab::new();
    (0..3).for_each(|n| lab.take(f64::from(n), &sharp(0, 0)));
    let (made, before) = (lab.picture(1.0, 1.0), sharp(0, 0));
    let worst = made.iter().zip(&before).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(worst < 0.01, "{worst}");
}

/// Paused and playing, in the preview and in the finished video.
#[test]
fn a_picture_looks_the_same_wherever_it_was_come_from() {
    let mut lab = Lab::new();
    let mut played = Vec::new();
    for n in 0..8 {
        lab.take(f64::from(n), &sharp(n, 0));
        if n > 0 {
            played.push(lab.picture(f64::from(n - 1), 0.5));
        }
    }
    lab.blur.forget();
    assert!(lab.blur.newest().is_none() && lab.blur.picture(&lab.context, 5.0, Exposure::of(0.5)).is_err());
    (4..7).for_each(|n| lab.take(f64::from(n), &sharp(n, 0)));
    assert!(lab.picture(5.0, 0.5) == played[5]);
}

#[test]
fn a_short_exposure_takes_one_picture() {
    let times = [0.0, 1.0, 2.0, 3.0];
    let pieces = |times: &[f64], middle, open| super::pieces(times, middle, Exposure::of(open));
    let one = pieces(&times, 1.0, 0.5);
    assert_eq!(one, [Piece { shot: 1, from: -0.25, to: 0.25, share: 1.0, pace: 1.0 }]);
    // At the ends there is only one side to go by.
    assert_eq!(pieces(&times, 0.0, 0.5), [Piece { shot: 0, from: -0.25, to: 0.25, share: 1.0, pace: 1.0 }]);
    assert_eq!(pieces(&times, 3.0, 1.0), [Piece { shot: 3, from: -0.5, to: 0.5, share: 1.0, pace: 1.0 }]);
    assert!(pieces(&[1.0], 1.0, 0.5).is_empty());
}

#[test]
fn a_long_exposure_takes_all_that_fall_into_it() {
    let times: Vec<f64> = (0..9).map(f64::from).collect();
    let pieces = |times: &[f64], middle, open| super::pieces(times, middle, Exposure::of(open));
    let many = pieces(&times, 4.0, 3.0);
    assert_eq!(many.iter().map(|p| p.shot).collect::<Vec<_>>(), [3, 4, 5]);
    assert!(many.iter().all(|p| (p.from, p.to) == (-0.5, 0.5) && (p.share - 1.0 / 3.0).abs() < 1e-6));
    let some = pieces(&times, 4.0, 2.0);
    assert_eq!(some.len(), 3);
    assert_eq!((some[0].from, some[0].to, some[0].share), (0.0, 0.5, 0.25));
    assert_eq!((some[2].from, some[2].to, some[2].share), (-0.5, 0.0, 0.25));
}

#[test]
fn what_was_cut_away_gives_no_light() {
    let times: Vec<f64> = (0..9).map(f64::from).collect();
    let shots = |middle: f64, from: f64, to: f64| {
        let all = pieces(&times, middle, Exposure { open: 3.0, from, to });
        assert!((all.iter().map(|p| p.share).sum::<f32>() - 1.0).abs() < 1e-5);
        all.iter().map(|p| p.shot).collect::<Vec<_>>()
    };
    assert_eq!(shots(4.0, 0.0, 9.0), [3, 4, 5]);
    // The part begins a little after a picture did, and then right with it.
    assert_eq!((shots(4.0, 4.3, 9.0), shots(4.0, 4.0, 9.0), shots(4.0, 3.9, 9.0)), (vec![4, 5], vec![4, 5], vec![3, 4, 5]));
    assert_eq!((shots(4.0, 0.0, 5.0), shots(4.0, 0.0, 5.1)), (vec![3, 4], vec![3, 4, 5]));
    // It is asked for itself: then it has to be there.
    assert_eq!(shots(4.0, 5.0, 9.0), [4, 5]);
    assert_eq!(shots(4.0, 0.0, 4.0), [3, 4]);
}

#[test]
fn a_gap_does_not_stretch_the_blur() {
    // Half a second is missing after the second picture.
    let uneven = pieces(&[0.0, 0.1, 0.6], 0.1, Exposure::of(0.05));
    assert_eq!(uneven.len(), 1);
    assert!((uneven[0].from + 0.25).abs() < 1e-6 && (uneven[0].to - 0.05).abs() < 1e-6);
    assert!((uneven[0].pace - 5.0).abs() < 1e-6);
}
