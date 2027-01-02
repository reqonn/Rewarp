//! A look at a few points of a picture: is it black, and how bright is the
//! brightest of them. It never waits for the graphics card.

use super::surface::{new_texture, picture_desc};
use super::*;
use windows::core::Result;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};

const GRID: u32 = 5;
const POINTS: usize = (GRID * GRID) as usize;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Seen {
    pub black: bool,
    /// 1 is white in an ordinary picture, and 80 nits in one with HDR.
    pub brightest: f32,
}

#[derive(Default)]
pub(super) struct Glance {
    points: Option<Points>,
    in_flight: bool,
    last: i64,
}

struct Points {
    tex: ID3D11Texture2D,
    format: DXGI_FORMAT,
    context: ID3D11DeviceContext,
}

impl Glance {
    /// The same as `start`, unless the last one was less than `every` ago.
    ///
    /// Safety: as for `start`.
    pub(super) unsafe fn start_after(&mut self, every: i64, device: &ID3D11Device, tex: &ID3D11Texture2D) {
        let now = qpc_now_100ns();
        if now - self.last >= every {
            self.last = now;
            self.start(device, tex);
        }
    }

    /// Safety: `tex` must be on `device`.
    pub(super) unsafe fn start(&mut self, device: &ID3D11Device, tex: &ID3D11Texture2D) {
        let desc = desc_of(tex);
        if self.in_flight || ![DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT].contains(&desc.Format) {
            return;
        }
        if !self.points.as_ref().is_some_and(|points| points.format == desc.Format) {
            self.points = Self::prepare(device, desc.Format).ok();
        }
        let Some(Points { tex: points, context, .. }) = &self.points else {
            return;
        };
        for (i, (x, y)) in (0..).zip(grid_points(desc.Width, desc.Height)) {
            let point = D3D11_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 };
            context.CopySubresourceRegion(points, 0, i % GRID, i / GRID, 0, tex, 0, Some(&point));
        }
        // Without this the copies could sit in the queue and never be done.
        context.Flush();
        self.in_flight = true;
    }

    /// Safety: as for `start`.
    unsafe fn prepare(device: &ID3D11Device, format: DXGI_FORMAT) -> Result<Points> {
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..picture_desc((GRID, GRID), format)
        };
        Ok(Points { tex: new_texture(device, &desc)?, format, context: device.GetImmediateContext()? })
    }

    /// What was seen, once; `None` while there is no answer.
    ///
    /// Safety: as for `start`.
    pub(super) unsafe fn result(&mut self) -> Option<Seen> {
        if !self.in_flight {
            return None;
        }
        let Points { tex, format, context } = self.points.as_ref()?;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let no_wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        if let Err(error) = context.Map(tex, 0, D3D11_MAP_READ, no_wait, Some(&mut map)) {
            // Anything but "not yet" will not get better by asking again.
            self.in_flight = error.code() == DXGI_ERROR_WAS_STILL_DRAWING;
            return None;
        }
        // The mapped picture has GRID rows of GRID pixels, RowPitch apart.
        let row = |y: usize| map.pData.cast::<u8>().add(y * map.RowPitch as usize);
        let hdr = *format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let mut light = [0.0; POINTS];
        for (i, light) in light.iter_mut().enumerate() {
            let (x, row) = (i % GRID as usize, row(i / GRID as usize));
            *light = if hdr {
                brightest(row.cast::<[u16; 4]>().add(x).read().map(half))
            } else {
                brightest(row.cast::<[u8; 4]>().add(x).read().map(|c| f32::from(c) / 255.0))
            };
        }
        context.Unmap(tex, 0);
        self.in_flight = false;
        Some(seen_in(&light, hdr))
    }
}

/// Of the three colours; the fourth is how solid the point is.
fn brightest(colour: [f32; 4]) -> f32 {
    colour[..3].iter().copied().fold(0.0, f32::max)
}

/// One lit point is allowed in black: it can be the mouse pointer.
fn seen_in(light: &[f32], hdr: bool) -> Seen {
    let dark = if hdr { 0.002 } else { 2.0 / 255.0 };
    Seen {
        black: light.iter().filter(|light| **light > dark).count() <= 1,
        brightest: light.iter().copied().fold(0.0, f32::max),
    }
}

/// A number with 16 bits, as in the pictures of HDR screens.
fn half(bits: u16) -> f32 {
    let (exponent, rest) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023) / 1024.0);
    let size = match exponent {
        0 => rest * 2f32.powi(-14),
        31 if rest > 0.0 => f32::NAN,
        31 => f32::INFINITY,
        _ => (1.0 + rest) * 2f32.powi(exponent - 15),
    };
    if bits >> 15 == 1 { -size } else { size }
}

/// The centres of the cells of an evenly spread grid.
fn grid_points(width: u32, height: u32) -> impl Iterator<Item = (u32, u32)> {
    let centre = |i: u32, size: u32| (2 * i + 1) * size / (2 * GRID);
    (0..GRID * GRID).map(move |i| (centre(i % GRID, width), centre(i / GRID, height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_is_told_from_dark() {
        let level = |c: u8| f32::from(c) / 255.0;
        let mut light = [level(2); POINTS];
        assert!(seen_in(&light, false).black);
        light[7] = 1.0;
        assert_eq!(seen_in(&light, false), Seen { black: true, brightest: 1.0 });
        light[8] = level(3);
        assert!(!seen_in(&light, false).black);
        // The same dark grey as light, on a screen with white at 216 nits.
        assert!(seen_in(&[0.0016; POINTS], true).black && !seen_in(&[0.01; POINTS], true).black);
    }

    #[test]
    fn numbers_with_half_the_bits() {
        let bits = [0, 1, 0x3c00, 0x3800, 0x4166, 0x7bff, 0x7c00, 0xbc00];
        let numbers = [0.0, 2f32.powi(-24), 1.0, 0.5, 2.699_218_8, 65504.0, f32::INFINITY, -1.0];
        assert_eq!(bits.map(half), numbers);
        assert!(half(0x7e00).is_nan());
        assert_eq!(brightest([half(0x7e00), 0.5, -1.0, 9.0]), 0.5, "what is no number and the fourth do not count");
    }

    #[test]
    fn grid_lies_inside_the_picture() {
        let points: Vec<_> = grid_points(1920, 1080).collect();
        assert_eq!(points.len(), POINTS);
        assert_eq!((points[0], points[12], points[24]), ((192, 108), (960, 540), (1728, 972)));
        assert!(grid_points(1, 1).all(|p| p == (0, 0)));
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn it_reads_the_card() {
        let (device, context) = gpu::create_device(None).unwrap();
        let mut glance = Glance::default();
        for (format, white) in [(DXGI_FORMAT_B8G8R8A8_UNORM, 1.0), (DXGI_FORMAT_R16G16B16A16_FLOAT, 4.0)] {
            let tex = new_texture(&device, &picture_desc((640, 480), format)).unwrap();
            let mut view = None;
            // SAFETY: test only, live objects.
            unsafe {
                device.CreateRenderTargetView(&tex, None, Some(&mut view)).unwrap();
                for light in [0.0, white] {
                    context.ClearRenderTargetView(view.as_ref(), &[light; 4]);
                    glance.start(&device, &tex);
                    let seen = (0..500).find_map(|_| {
                        thread::sleep(std::time::Duration::from_millis(1));
                        glance.result()
                    });
                    assert_eq!(seen, Some(Seen { black: light == 0.0, brightest: light }));
                }
            }
        }
    }
}
