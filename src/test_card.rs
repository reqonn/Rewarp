//! Pictures and videos for tests of what the graphics card does.

use std::path::Path;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::config::VideoCodec;
use crate::gpu::texture_desc;
use crate::video_out::{Backend, MediaFoundation, Rate, Settings, VideoOut};

/// Windows' software renderer, so the results do not need a card.
pub fn software_device() -> (ID3D11Device, ID3D11DeviceContext) {
    let (mut device, mut context) = (None, None);
    // SAFETY: places for the answers that outlive the call.
    unsafe {
        let how = D3D11_CREATE_DEVICE_FLAG(0);
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), how, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))
    }
    .unwrap();
    (device.unwrap(), context.unwrap())
}

/// A texture of these values, one for each pixel, row by row.
pub fn texture<T: Copy>(device: &ID3D11Device, size: (u32, u32), format: DXGI_FORMAT, bind: D3D11_BIND_FLAG, pixels: &[T]) -> ID3D11Texture2D {
    assert_eq!(pixels.len(), size.0 as usize * size.1 as usize);
    let desc = D3D11_TEXTURE2D_DESC { BindFlags: bind.0 as u32, ..texture_desc(size, format) };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: size.0 * size_of::<T>() as u32, SysMemSlicePitch: 0 };
    let mut texture = None;
    // SAFETY: the values cover the whole picture, as checked above.
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
    texture.unwrap()
}

/// The bytes of a texture with four bytes for each pixel, in its order.
pub fn read_back(device: &ID3D11Device, context: &ID3D11DeviceContext, texture: &ID3D11Texture2D) -> Vec<[u8; 4]> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: rows are read up to the width and height that Windows tells.
    unsafe {
        texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut copy = None;
        device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
        let copy = copy.unwrap();
        context.CopyResource(&copy, texture);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
        let mut pixels = Vec::new();
        for y in 0..desc.Height as usize {
            let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
            let row = std::slice::from_raw_parts(row, desc.Width as usize * 4);
            pixels.extend(row.as_chunks::<4>().0);
        }
        context.Unmap(&copy, 0);
        pixels
    }
}

/// Writes a video of `frames` pictures, 30 a second. `None` where Windows has
/// no encoder. `grey` gives the brightness at a place in picture `n`.
pub fn film(path: &Path, size: (u32, u32), frames: u32, grey: impl Fn(u32, u32, u32) -> u8) -> Option<()> {
    write_film(path, size, frames, grey, false)
}

/// A grey video of 320x192 with a tone all the way.
pub fn film_with_tone(path: &Path, frames: u32) -> Option<()> {
    write_film(path, (320, 192), frames, |n, x, _| ((x + n * 4) % 200) as u8, true)
}

/// Turns the sound of a video into something nobody can decode.
pub fn spoil_sound(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let places: Vec<usize> = bytes.windows(4).enumerate().filter(|(_, name)| name == b"mp4a").map(|(at, _)| at).collect();
    assert_eq!(places.len(), 1, "the sound's entry in the index");
    bytes[places[0]..][..4].copy_from_slice(b"none");
    std::fs::write(path, bytes).unwrap();
}

fn write_film(path: &Path, (w, h): (u32, u32), frames: u32, grey: impl Fn(u32, u32, u32) -> u8, tone: bool) -> Option<()> {
    let _mf = MediaFoundation::start().ok()?;
    let settings = Settings {
        width: w,
        height: h,
        fps: 30.0,
        codec: VideoCodec::H264,
        rate: Rate::Quality(12),
        audio_bps: if tone { 128_000 } else { 0 },
        secs: f64::from(frames) / 30.0,
        tune: None,
    };
    let mut out = VideoOut::open(path, settings, Backend::Software, None).ok()?;
    for n in 0..frames {
        let places = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        let bgra: Vec<u8> = places.map(|(x, y)| grey(n, x, y)).flat_map(|v| [v, v, v, 255]).collect();
        out.push_bgra(&bgra, w as usize * 4, w, h, i64::from(n) * 333_333).unwrap();
        if tone {
            // 400 Hz.
            let wave = (0..1_600).map(|i| ((i as f32 / 120.0 * std::f32::consts::TAU).sin() * 9_000.0) as i16);
            let pcm: Vec<u8> = wave.flat_map(|v| [v, v]).flat_map(i16::to_le_bytes).collect();
            out.push_audio(&pcm).unwrap();
        }
    }
    out.finish().unwrap();
    Some(())
}

/// A rough pattern like a wall in a game: some of it at every size, and
/// different everywhere.
pub fn wall(x: i32, y: i32) -> f32 {
    let value = |x: i32, y: i32, seed: u32| {
        let n = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed;
        let n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
        let n = (n ^ (n >> 12)).wrapping_mul(0x297A_2D39);
        (n ^ (n >> 15)) as f32 / u32::MAX as f32
    };
    let smooth = |cell: i32, seed: u32| {
        let (cx, cy) = (x.div_euclid(cell), y.div_euclid(cell));
        let (fx, fy) = (x.rem_euclid(cell) as f32 / cell as f32, y.rem_euclid(cell) as f32 / cell as f32);
        let row = |cy: i32| value(cx, cy, seed) * (1.0 - fx) + value(cx + 1, cy, seed) * fx;
        row(cy) * (1.0 - fy) + row(cy + 1) * fy
    };
    0.1 + 0.8 * (0.5 * smooth(24, 1) + 0.3 * smooth(8, 2) + 0.2 * smooth(3, 3))
}

/// A small grey video whose pictures begin at these times, in seconds.
pub fn film_with_gaps(path: &Path, times: &[f64]) -> Option<()> {
    let _mf = MediaFoundation::start().ok()?;
    let settings = Settings {
        width: 64,
        height: 64,
        fps: 30.0,
        codec: VideoCodec::H264,
        rate: Rate::Quality(12),
        audio_bps: 0,
        secs: times.last()? + 0.1,
        tune: None,
    };
    let mut out = VideoOut::open(path, settings, Backend::Software, None).ok()?;
    for (n, at) in times.iter().enumerate() {
        let grey = 20 + (n % 20) as u8 * 10;
        out.push_bgra(&[grey, grey, grey, 255].repeat(64 * 64), 64 * 4, 64, 64, (at * 1e7).round() as i64).unwrap();
    }
    out.finish().unwrap();
    Some(())
}
