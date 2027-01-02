//! Made-up scenes as they are in games and on a desktop, next to the exact picture
//! that an open shutter gives of them. They run on Windows' software renderer.

use windows::Win32::Graphics::Direct3D11::D3D11_BIND_SHADER_RESOURCE;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

use super::*;
use crate::test_card::{read_back, software_device, texture, wall};

const SIZE: (u32, u32) = (960, 540);
/// How far the camera turns from one picture to the next.
const TURN: f32 = 0.14;
/// Every so many pixels are compared.
const EVERY: i32 = 3;

type Colour = [f32; 3];

fn grey(v: f32) -> Colour {
    [v; 3]
}

fn mix(a: Colour, b: Colour, t: f32) -> Colour {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn chance(x: i32, y: i32, seed: u32) -> u32 {
    let n = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    let n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
    n ^ (n >> 13)
}

/// Letters of 8 x 12 pixels in rows, some of them missing.
fn letter(x: i32, y: i32, seed: u32) -> bool {
    let (cx, cy, px, py) = (x.div_euclid(8), y.div_euclid(18), x.rem_euclid(8), y.rem_euclid(18));
    py < 12 && px < 6 && chance(cx, cy, seed) % 7 > 1 && chance(cx, cy, seed + 1) >> (px / 2 + 3 * (py / 2)) & 1 == 1
}

/// Rooms with large, nearly even walls, some rough ones, and dark gaps.
fn room(u: f32, v: f32) -> Colour {
    let (x, y) = (u.floor() as i32, v.floor() as i32);
    let (px, py) = (x.rem_euclid(210), y.rem_euclid(170));
    if px < 8 || py < 6 {
        return [0.08, 0.10, 0.09];
    }
    let n = chance(x.div_euclid(210), y.div_euclid(170), 7);
    let base = [0.22 + (n & 15) as f32 * 0.012, 0.30 + (n >> 4 & 15) as f32 * 0.012, 0.27 + (n >> 8 & 15) as f32 * 0.012];
    if n.is_multiple_of(3) {
        mix(base, [0.75, 0.85, 0.7], wall(x, y) * 0.8)
    } else {
        // A little brighter towards one corner.
        mix(base, grey(0.6), (px + py) as f32 * 0.0002)
    }
}

/// Where a camera that turned this far looks at.
fn turned(x: f32, y: f32, angle: f32) -> (f32, f32) {
    let (half, f) = (SIZE.0 as f32 / 2.0, 0.795_f32);
    let (x, y) = ((x - half) / half, (y - SIZE.1 as f32 / 2.0) / half);
    let side = (x / f).atan();
    ((side + angle) * f * half, y * side.cos() * half)
}

/// Something in the hand that swings: an even part, a striped one and a round one.
fn weapon(x: f32, y: f32, t: f32) -> Option<Colour> {
    let (sin, cos) = (-0.8 + t * 0.07_f32).sin_cos();
    let (x, y) = (x - 330.0 + t * 9.0, y - 400.0 - t * 6.0);
    let (along, across) = ((x * cos + y * sin).floor() as i32, (y * cos - x * sin).floor() as i32);
    if (along - 250).pow(2) + (across - 20).pow(2) < 45 * 45 {
        return Some(if (along - 262).pow(2) + (across - 8).pow(2) < 60 { grey(0.1) } else { [0.98, 0.42, 0.95] });
    }
    if !(-220..230).contains(&along) || !(-45..45).contains(&across) {
        return None;
    }
    Some(if along < 30 {
        mix([0.8, 0.82, 0.9], grey(0.95), (across + 45) as f32 / 90.0)
    } else if (along + across / 2).rem_euclid(34) < 7 {
        [0.25, 0.2, 0.28]
    } else {
        [0.95, 0.6, 0.85]
    })
}

/// A box with letters in it and some below, as games show them.
fn score(x: i32, y: i32) -> Option<Colour> {
    let (bx, by) = (x - 700, y - 90);
    if (0..150).contains(&bx) && (0..50).contains(&by) && !((2..148).contains(&bx) && (2..48).contains(&by)) {
        return Some(grey(1.0));
    }
    let text = (700..900).contains(&x) && (146..180).contains(&y)
        || (400..620).contains(&x) && (480..498).contains(&y)
        || (706..760).contains(&x) && (100..130).contains(&y);
    (text && letter(x, y, 3)).then(|| grey(0.97))
}

fn game(x: i32, y: i32, t: f32) -> Colour {
    let (fx, fy) = (x as f32, y as f32);
    score(x, y).or_else(|| weapon(fx, fy, t)).unwrap_or_else(|| {
        let (u, v) = turned(fx, fy, t * TURN);
        room(u, v)
    })
}

/// Beside a game that is not as wide as the screen.
fn beside(x: i32) -> bool {
    !(120..840).contains(&x)
}

/// The menus above and beside a page.
fn menu(x: i32, y: i32) -> Option<Colour> {
    if y < 70 {
        let text = (20..200).contains(&x) && (28..46).contains(&y) && letter(x, y + 8, 9);
        return Some(grey(if y == 69 { 0.7 } else if text { 0.25 } else { 0.93 }));
    }
    let text = (20..110).contains(&x) && (100..240).contains(&y) && letter(x, y, 11);
    (x < 160).then(|| grey(if text { 0.8 } else { 0.16 }))
}

fn page(x: i32, y: i32, t: f32) -> Colour {
    menu(x, y).unwrap_or_else(|| {
        let y = y + (t * 22.0).round() as i32;
        let (cy, py) = (y.div_euclid(260), y.rem_euclid(260));
        if (220..480).contains(&x) && (20..140).contains(&py) && cy % 2 == 0 {
            return mix([0.1, 0.2, 0.4], [0.9, 0.7, 0.3], wall(x, y));
        }
        let text = (220..800).contains(&x) && (150..240).contains(&py) || (520..860).contains(&x) && (20..130).contains(&py);
        grey(if text && letter(x, y, 13) { 0.12 } else { 1.0 })
    })
}

/// A dark arm with lighter plates on it, from its shoulder to its hand. `tilt`: how
/// far it is turned.
fn arm(x: f32, y: f32, shoulder: (f32, f32), tilt: f32, plates: Colour) -> Option<Colour> {
    let (sin, cos) = tilt.sin_cos();
    let (x, y) = (x - shoulder.0, y - shoulder.1);
    let (along, across) = (x * cos + y * sin, y * cos - x * sin);
    let wide = if along > 200.0 { 34.0 } else { 20.0 + along * 0.03 };
    if !(0.0..260.0).contains(&along) || across.abs() > wide {
        return None;
    }
    let (along, across) = (along as i32, across.floor() as i32);
    let plate = (168..192).contains(&along) || along > 206 && (along - 206) % 22 < 14 && across.rem_euclid(17) < 11;
    Some(if plate { plates } else { mix([0.02, 0.03, 0.08], [0.06, 0.09, 0.16], wall(along, across)) })
}

/// A figure that swings its arms past each other, in front of the sky and a fence.
/// The camera stands still, and so does a number.
fn swing(x: i32, y: i32, t: f32) -> Colour {
    if (440..520).contains(&x) && (470..500).contains(&y) && letter(x, y, 5) {
        return grey(1.0);
    }
    let (fx, fy) = (x as f32, y as f32);
    let front = arm(fx, fy, (560.0, 420.0), 3.9 - (t - 3.0) * 0.16, [0.85, 0.5, 0.15]);
    let behind = || arm(fx, fy, (640.0, 250.0 + t * 2.0), 3.1 + (t - 3.0) * 0.05, [0.75, 0.42, 0.12]);
    let body = || ((fx - 660.0).abs() < 70.0 && fy > 200.0).then(|| mix([0.1, 0.2, 0.55], [0.15, 0.3, 0.7], wall(x / 2, y / 2)));
    front.or_else(behind).or_else(body).unwrap_or_else(|| {
        if (430..450).contains(&y) || y > 440 && x.rem_euclid(90) < 12 {
            return mix([0.5, 0.52, 0.6], [0.6, 0.6, 0.66], wall(x, y));
        }
        // Clouds.
        let cloud = ((fx * 0.013).sin() + (fy * 0.021 + fx * 0.004).sin()) * 0.5;
        mix([0.25, 0.62, 0.9], [0.5, 0.88, 0.97], (cloud * 4.0).clamp(0.0, 1.0))
    })
}

/// How far some places are off on average, in thousandths, and how many in a
/// thousand are far off.
#[derive(Debug, Default)]
struct Off {
    mean: f32,
    far: f32,
    count: f32,
}

impl Off {
    fn add(&mut self, a: Colour, b: Colour) {
        let off = (0..3).map(|i| (a[i] - b[i]).abs()).sum::<f32>() / 3.0;
        let (one, count) = ([off, f32::from(u8::from(off > 0.08))], self.count + 1.0);
        self.mean += (one[0] * 1000.0 - self.mean) / count;
        self.far += (one[1] * 1000.0 - self.far) / count;
        self.count = count;
    }
}

/// The picture in the middle of seven through a shutter that is open for two of them:
/// how far what stands still is off, and then the rest. `REWARP_DUMP_DIR`: where the
/// picture goes to.
fn off(name: &str, care: Care, at: fn(i32, i32, f32) -> Colour, still: fn(i32, i32) -> bool) -> [Off; 2] {
    let (device, context) = software_device();
    let mut blur = MotionBlur::new(&device, SIZE, DXGI_FORMAT_R8G8B8A8_UNORM, care).unwrap();
    let places = |every: i32| (0..SIZE.1 as i32 / every).flat_map(move |y| (0..SIZE.0 as i32 / every).map(move |x| (x * every, y * every)));
    for n in 0..7 {
        let colour = |(x, y)| at(x, y, n as f32).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let pixels: Vec<[u8; 4]> = places(1).map(colour).map(|[r, g, b]| [r, g, b, 255]).collect();
        blur.take(&context, &texture(&device, SIZE, DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_SHADER_RESOURCE, &pixels), f64::from(n)).unwrap();
    }
    let made = blur.picture(&context, 3.0, Exposure::of(2.0)).unwrap().clone();
    let made = read_back(&device, &context, &made);
    if let Ok(dir) = std::env::var("REWARP_DUMP_DIR") {
        let pixels = made.iter().flatten().copied().collect();
        image::RgbaImage::from_raw(SIZE.0, SIZE.1, pixels).unwrap().save(format!("{dir}/scene_{name}.png")).unwrap();
    }

    const MOMENTS: i32 = 40;
    let right = |x: i32, y: i32| {
        let mut sum = [0.0_f32; 3];
        for m in 0..MOMENTS {
            let t = (m as f32 + 0.5) / MOMENTS as f32 - 0.5;
            let much = (1.0 + (t * std::f32::consts::TAU).cos()) / MOMENTS as f32;
            let c = at(x, y, 3.0 + t * 2.0);
            (0..3).for_each(|i| sum[i] += c[i] * c[i] * much);
        }
        sum.map(f32::sqrt)
    };
    if let Ok(dir) = std::env::var("REWARP_DUMP_DIR") {
        for (kind, t) in [("right", None), ("sharp", Some(3.0))] {
            let colour = |(x, y)| t.map_or_else(|| right(x, y), |t| at(x, y, t)).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            let pixels = places(1).map(colour).flat_map(|[r, g, b]| [r, g, b, 255]).collect();
            image::RgbaImage::from_raw(SIZE.0, SIZE.1, pixels).unwrap().save(format!("{dir}/scene_{name}_{kind}.png")).unwrap();
        }
    }
    let mut all = [Off::default(), Off::default()];
    for (x, y) in places(EVERY) {
        let [r, g, b, _] = made[(y * SIZE.0 as i32 + x) as usize];
        all[usize::from(!still(x, y))].add([r, g, b].map(|v| f32::from(v) / 255.0), right(x, y));
    }
    all
}

/// Sharp it is 25 off, and 63 in a thousand are far off.
#[test]
fn a_turn_leaves_soft_traces_and_the_score_stays() {
    let [still, moves] = off("game", Care::Full, game, |x, y| score(x, y).is_some());
    assert!(still.mean < 2.0 && still.far == 0.0, "{still:?}");
    assert!(moves.mean < 6.5 && moves.far < 10.0, "{moves:?}");
}

/// Sharp it is 6 off, and 21 in a thousand are far off.
#[test]
fn arms_that_swing_past_each_other_leave_soft_traces() {
    let [still, moves] = off("swing", Care::Quick, swing, |x, y| (440..520).contains(&x) && (470..500).contains(&y));
    assert!(still.mean < 1.5 && still.far == 0.0, "{still:?}");
    assert!(moves.mean < 3.2 && moves.far < 7.0, "{moves:?}");
}

#[test]
fn bars_beside_a_game_stay_black() {
    let at = |x, y, t| if beside(x) { grey(0.0) } else { game(x, y, t) };
    let [still, moves] = off("bars", Care::Full, at, |x, y| beside(x) || score(x, y).is_some());
    assert!(still.mean < 1.0 && still.far < 6.0, "{still:?}");
    assert!(moves.mean < 7.5 && moves.far < 12.0, "{moves:?}");
}

/// Sharp it is 67 off, and 186 in a thousand are far off.
#[test]
fn a_page_scrolls_under_its_menus() {
    let [still, moves] = off("page", Care::Full, page, |x, y| menu(x, y).is_some());
    assert!(still.mean < 1.0 && still.far == 0.0, "{still:?}");
    assert!(moves.mean < 8.5 && moves.far < 12.0, "{moves:?}");
}
