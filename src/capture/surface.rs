//! Copying a screen, and scaling pictures on the graphics card.

use crate::gpu::texture_desc;
use super::*;
use windows::core::{Error, Result, HRESULT};
use windows::Win32::Foundation::{BOOL, E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT,
    DXGI_FORMAT_NV12, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_IDENTITY,
    DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_RATIONAL,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutput5, IDXGIOutput6,
};

// ---- Screens ----

/// The output showing `monitor`, or the first one of the card if none is given.
///
/// A screen on another card is an error: showing a different screen instead
/// could record something the user never chose.
fn output_of(device: &ID3D11Device, monitor: Option<HMONITOR>) -> Result<IDXGIOutput> {
    output_on(&card_of(device)?, monitor)
}

fn card_of(device: &ID3D11Device) -> Result<IDXGIAdapter> {
    // SAFETY: a call on a live object; the result is owned.
    unsafe { device.cast::<IDXGIDevice>()?.GetAdapter() }
}

pub(super) fn output_on(card: &IDXGIAdapter, monitor: Option<HMONITOR>) -> Result<IDXGIOutput> {
    // SAFETY: calls on live objects; every result is owned. `EnumOutputs`
    // fails past the last output, which ends the loop.
    unsafe {
        for i in 0.. {
            let output = card.EnumOutputs(i)?;
            if monitor.is_none_or(|m| output.GetDesc().is_ok_and(|d| d.Monitor == m)) {
                return Ok(output);
            }
        }
    }
    Err(Error::from(E_INVALIDARG))
}

/// Whether the screen shows HDR now. Anything unclear counts as no.
pub(super) fn is_hdr(device: &ID3D11Device, monitor: Option<HMONITOR>) -> bool {
    output_of(device, monitor).is_ok_and(|output| shows_hdr(&output))
}

/// The same for a device made a while ago: its own list of screens still says
/// what was true then, a new `factory` knows better. `None` if the card or the
/// screen is not found.
pub(super) fn is_hdr_by(
    factory: &IDXGIFactory1,
    device: &ID3D11Device,
    monitor: Option<HMONITOR>,
) -> Option<bool> {
    // SAFETY: calls on live objects; every result is owned. `EnumAdapters`
    // fails past the last card, which ends the search.
    let card = unsafe {
        let ours = card_of(device).ok()?.GetDesc().ok()?.AdapterLuid;
        (0..)
            .map_while(|i| factory.EnumAdapters(i).ok())
            .find(|card| card.GetDesc().is_ok_and(|desc| desc.AdapterLuid == ours))?
    };
    output_on(&card, monitor).ok().map(|output| shows_hdr(&output))
}

fn shows_hdr(output: &IDXGIOutput) -> bool {
    // SAFETY: `output` is live.
    let read = || unsafe { output.cast::<IDXGIOutput6>()?.GetDesc1() };
    read().is_ok_and(|desc| {
        [DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709]
            .contains(&desc.ColorSpace)
    })
}

/// What `duplicate_monitor` says about a screen that is turned.
pub(super) const TURNED: HRESULT = E_NOTIMPL;

fn is_upright(rotation: DXGI_MODE_ROTATION) -> bool {
    rotation == DXGI_MODE_ROTATION_IDENTITY || rotation == DXGI_MODE_ROTATION_UNSPECIFIED
}

/// Starts copying a screen. With `hdr` the pictures come as float if possible.
///
/// The error is `TURNED` for a turned screen: its copies lie on their side.
/// Window capture gives them upright.
///
/// Safety: `device` must be a live device; all calls are plain COM calls.
pub(super) unsafe fn duplicate_monitor(
    device: &ID3D11Device,
    monitor: Option<HMONITOR>,
    hdr: bool,
) -> Result<IDXGIOutputDuplication> {
    let copy = start_copy(&output_of(device, monitor)?, device, hdr)?;
    if is_upright(copy.GetDesc().Rotation) {
        Ok(copy)
    } else {
        Err(Error::from(TURNED))
    }
}

/// Safety: as for `duplicate_monitor`.
unsafe fn start_copy(output: &IDXGIOutput, device: &ID3D11Device, hdr: bool) -> Result<IDXGIOutputDuplication> {
    if hdr {
        let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        let copy =
            output.cast::<IDXGIOutput5>().and_then(|output| output.DuplicateOutput1(device, 0, &formats));
        if copy.is_ok() {
            return copy;
        }
    }
    output.cast::<IDXGIOutput1>()?.DuplicateOutput(device)
}

// ---- Textures ----

pub(super) fn desc_of(tex: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: only fills in `desc`.
    unsafe { tex.GetDesc(&mut desc) };
    desc
}

/// A plain picture on the card that shaders can read and draw into.
pub(super) fn picture_desc(size: (u32, u32), format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..texture_desc(size, format)
    }
}

pub(super) fn new_texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut tex = None;
    // SAFETY: `desc` and `tex` outlive the call; the result is owned.
    unsafe { device.CreateTexture2D(desc, None, Some(&mut tex))? };
    tex.ok_or_else(Error::empty)
}

/// A black picture, for the time before the first real one.
pub(super) fn black_picture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    size: (u32, u32),
) -> Result<ID3D11Texture2D> {
    let tex = new_texture(device, &picture_desc(size, DXGI_FORMAT_B8G8R8A8_UNORM))?;
    let mut view = None;
    // SAFETY: `tex` was made as a render target just above.
    unsafe {
        device.CreateRenderTargetView(&tex, None, Some(&mut view))?;
        context.ClearRenderTargetView(view.as_ref(), &[0.0, 0.0, 0.0, 1.0]);
    }
    Ok(tex)
}

/// Pictures between capturing and encoding. A fifth of a second of them gets over
/// most hiccups of the encoder, but at 4K they would eat the game's video memory.
fn pool_size((width, height): (u32, u32), fps: u32) -> usize {
    const MEMORY: u64 = 96 << 20;
    let picture = (u64::from(width) * u64::from(height) * 3 / 2).max(1);
    (MEMORY / picture).clamp(6, u64::from(fps / 5).clamp(12, 30)) as usize
}

// ---- Scaler ----

#[derive(Clone, Copy)]
pub(super) struct Scaling {
    pub from: (u32, u32),
    pub to: (u32, u32),
    /// Size of the source's picture in the video. Around it is black.
    pub shown: (u32, u32),
    pub fps: u32,
    pub nv12: bool,
    /// Colours 0-255 in the video instead of the usual 16-235.
    pub full_range: bool,
}

/// The part of the source that is read. If only an odd last row or column is
/// too much, it is left out: that keeps the picture sharp instead of
/// squeezing 1081 lines into 1080.
fn read_area(from: (u32, u32), to: (u32, u32)) -> (u32, u32) {
    if (from.0 & !1, from.1 & !1) == to {
        to
    } else {
        from
    }
}

/// Bits of `D3D11_VIDEO_PROCESSOR_COLOR_SPACE`: video processing, BT.709.
fn colour_bits(full_range: bool) -> u32 {
    const VIDEO_PROCESSING: u32 = 1;
    const BT709: u32 = 1 << 2;
    let nominal_range = if full_range { 2 } else { 1 };
    VIDEO_PROCESSING | BT709 | nominal_range << 4
}

/// Resizes and converts pictures with the card's video processor, into a
/// fixed set of numbered textures.
pub(super) struct Scaler {
    pub pool: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    processor: ID3D11VideoProcessor,
    shapes: ID3D11VideoProcessorEnumerator,
    video: ID3D11VideoDevice,
    commands: ID3D11VideoContext,
}

impl Scaler {
    /// Safety: `context` must belong to `device`.
    pub(super) unsafe fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        scaling: Scaling,
    ) -> Result<Self> {
        let video: ID3D11VideoDevice = device.cast()?;
        let commands: ID3D11VideoContext = context.cast()?;
        let shapes = video.CreateVideoProcessorEnumerator(&content_desc(&scaling))?;
        let processor = video.CreateVideoProcessor(&shapes, 0)?;
        set_up(&commands, &processor, &scaling);

        let format = if scaling.nv12 { DXGI_FORMAT_NV12 } else { DXGI_FORMAT_B8G8R8A8_UNORM };
        let desc = D3D11_TEXTURE2D_DESC {
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..picture_desc(scaling.to, format)
        };
        let pool = (0..pool_size(scaling.to, scaling.fps))
            .map(|_| {
                let tex = new_texture(device, &desc)?;
                let view = output_view(&video, &shapes, &tex)?;
                Ok((tex, view))
            })
            .collect::<Result<_>>()?;
        let scaler = Self { pool, processor, shapes, video, commands };
        if scaling.shown != scaling.to {
            scaler.leave_black(device, context, &scaling)?;
        }
        Ok(scaler)
    }

    /// Makes all of the pool black and from then on draws only in the middle.
    /// The black goes through the scaler like a picture: what the drivers put
    /// around one by themselves is not the black of videos.
    ///
    /// Safety: as for `new`.
    unsafe fn leave_black(&self, device: &ID3D11Device, context: &ID3D11DeviceContext, scaling: &Scaling) -> Result<()> {
        let black = black_picture(device, context, scaling.from)?;
        for index in 0..self.pool.len() {
            self.draw(&black, index)?;
        }
        let shown = centred(scaling.shown, scaling.to);
        self.commands.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&shown));
        self.commands.VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&shown));
        Ok(())
    }

    /// Draws `src` into pool picture `index` and returns that picture.
    ///
    /// Safety: `src` must be on the scaler's device, and nothing else may use
    /// pool picture `index` now.
    pub(super) unsafe fn draw(&self, src: &ID3D11Texture2D, index: usize) -> Result<ID3D11Texture2D> {
        let (tex, target) = self.pool.get(index).ok_or_else(|| Error::from(E_INVALIDARG))?;
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        self.video.CreateVideoProcessorInputView(src, &self.shapes, &desc, Some(&mut view))?;

        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            pInputSurface: ManuallyDrop::new(view),
            ..Default::default()
        };
        let drawn =
            self.commands.VideoProcessorBlt(&self.processor, target, 0, std::slice::from_ref(&stream));
        // Windows' struct never releases the view itself.
        ManuallyDrop::drop(&mut stream.pInputSurface);
        drawn.map(|()| tex.clone())
    }
}

fn content_desc(scaling: &Scaling) -> D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
    let rate = DXGI_RATIONAL { Numerator: scaling.fps.max(1), Denominator: 1 };
    let same_size = read_area(scaling.from, scaling.to) == scaling.to;
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: scaling.from.0,
        InputHeight: scaling.from.1,
        OutputFrameRate: rate,
        OutputWidth: scaling.to.0,
        OutputHeight: scaling.to.1,
        Usage: if same_size { D3D11_VIDEO_USAGE_OPTIMAL_SPEED } else { D3D11_VIDEO_USAGE_OPTIMAL_QUALITY },
    }
}

/// Fixed settings of the processor: areas, colours, and no "improvements".
///
/// Safety: `processor` must belong to the device of `commands`.
unsafe fn set_up(commands: &ID3D11VideoContext, processor: &ID3D11VideoProcessor, scaling: &Scaling) {
    let source = whole(read_area(scaling.from, scaling.to));
    let target = whole(scaling.to);
    commands.VideoProcessorSetStreamFrameFormat(processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
    commands.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&source));
    commands.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&target));
    commands.VideoProcessorSetOutputTargetRect(processor, true, Some(&target));

    let screen = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: colour_bits(true) };
    let video = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: colour_bits(scaling.full_range) };
    commands.VideoProcessorSetStreamColorSpace(processor, 0, &screen);
    commands.VideoProcessorSetOutputColorSpace(processor, &video);

    // The driver's control panel must not change how recordings look.
    commands.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
    for filter in [
        D3D11_VIDEO_PROCESSOR_FILTER_NOISE_REDUCTION,
        D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT,
        D3D11_VIDEO_PROCESSOR_FILTER_ANAMORPHIC_SCALING,
    ] {
        commands.VideoProcessorSetStreamFilter(processor, 0, filter, false, 0);
    }
}

/// `size` in the middle of `of`, on even pixels as the colours need it.
fn centred(size: (u32, u32), of: (u32, u32)) -> RECT {
    let start = |size: u32, of: u32| ((of.saturating_sub(size) / 2) & !1) as i32;
    let (left, top) = (start(size.0, of.0), start(size.1, of.1));
    RECT { left, top, right: left + size.0.min(of.0) as i32, bottom: top + size.1.min(of.1) as i32 }
}

fn whole(size: (u32, u32)) -> RECT {
    RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }
}

/// Safety: all three must belong to the same device.
unsafe fn output_view(
    video: &ID3D11VideoDevice,
    shapes: &ID3D11VideoProcessorEnumerator,
    tex: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorOutputView> {
    let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    let mut view = None;
    video.CreateVideoProcessorOutputView(tex, shapes, &desc, Some(&mut view))?;
    view.ok_or_else(Error::empty)
}

// ---- Pool ----

/// The numbered pictures the encoder reads, and the way to fill them.
pub(super) enum Pool {
    Scaled(Scaler),
    /// Encoder takes the source as it is: a plain copy is enough.
    Copied(Vec<ID3D11Texture2D>),
}

impl Pool {
    pub(super) fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        scaling: Scaling,
    ) -> Result<Self> {
        if scaling.nv12 || scaling.from != scaling.to {
            // SAFETY: the pipeline makes both from the same card.
            return unsafe { Scaler::new(device, context, scaling) }.map(Self::Scaled);
        }
        let desc = picture_desc(scaling.to, DXGI_FORMAT_B8G8R8A8_UNORM);
        (0..pool_size(scaling.to, scaling.fps))
            .map(|_| new_texture(device, &desc))
            .collect::<Result<_>>()
            .map(Self::Copied)
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Scaled(scaler) => scaler.pool.len(),
            Self::Copied(pool) => pool.len(),
        }
    }

    pub(super) fn picture(&self, index: usize) -> Option<&ID3D11Texture2D> {
        match self {
            Self::Scaled(scaler) => scaler.pool.get(index).map(|(tex, _)| tex),
            Self::Copied(pool) => pool.get(index),
        }
    }

    /// Puts `src` into picture `index`, which must be free.
    pub(super) fn fill(
        &self,
        context: &ID3D11DeviceContext,
        src: &ID3D11Texture2D,
        index: usize,
    ) -> Result<ID3D11Texture2D> {
        if let Self::Scaled(scaler) = self {
            // SAFETY: same device, and the caller holds the slot of `index`.
            return unsafe { scaler.draw(src, index) };
        }
        let target = self.picture(index).ok_or_else(|| Error::from(E_INVALIDARG))?;
        let (from, to) = (desc_of(src), desc_of(target));
        if from.Format != to.Format {
            return Err(Error::from(E_INVALIDARG));
        }
        let area = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: from.Width.min(to.Width),
            bottom: from.Height.min(to.Height),
            back: 1,
        };
        // SAFETY: same format, and `area` lies inside both pictures.
        unsafe { context.CopySubresourceRegion(target, 0, 0, 0, 0, src, 0, Some(&area)) };
        Ok(target.clone())
    }
}

// ---- Black pictures ----

const GRID: u32 = 5;
const POINTS: usize = (GRID * GRID) as usize;

/// Looks at a few points of a picture without ever waiting for the card.
#[derive(Default)]
pub(super) struct BlackCheck {
    points: Option<(ID3D11Texture2D, ID3D11DeviceContext)>,
    in_flight: bool,
}

impl BlackCheck {
    /// Safety: `tex` must be on `device`.
    pub(super) unsafe fn start(&mut self, device: &ID3D11Device, tex: &ID3D11Texture2D) {
        let desc = desc_of(tex);
        if self.in_flight || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return;
        }
        if self.points.is_none() {
            self.points = Self::prepare(device).ok();
        }
        let Some((points, context)) = &self.points else {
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
    unsafe fn prepare(device: &ID3D11Device) -> Result<(ID3D11Texture2D, ID3D11DeviceContext)> {
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..picture_desc((GRID, GRID), DXGI_FORMAT_B8G8R8A8_UNORM)
        };
        Ok((new_texture(device, &desc)?, device.GetImmediateContext()?))
    }

    /// Whether the checked picture was black; `None` while there is no answer.
    ///
    /// Safety: as for `start`.
    pub(super) unsafe fn result(&mut self) -> Option<bool> {
        if !self.in_flight {
            return None;
        }
        let (points, context) = self.points.as_ref()?;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        let no_wait = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        if let Err(error) = context.Map(points, 0, D3D11_MAP_READ, no_wait, Some(&mut map)) {
            // Anything but "not yet" will not get better by asking again.
            self.in_flight = error.code() == DXGI_ERROR_WAS_STILL_DRAWING;
            return None;
        }
        let mut colours = [[0u8; 4]; POINTS];
        for (row, line) in colours.as_chunks_mut::<{ GRID as usize }>().0.iter_mut().enumerate() {
            // The mapped picture has GRID rows of GRID pixels, RowPitch apart.
            let start = map.pData.cast::<u8>().add(row * map.RowPitch as usize);
            line.copy_from_slice(std::slice::from_raw_parts(start.cast::<[u8; 4]>(), GRID as usize));
        }
        context.Unmap(points, 0);
        self.in_flight = false;
        Some(is_black(&colours))
    }
}

/// The centres of the cells of an evenly spread grid.
fn grid_points(width: u32, height: u32) -> impl Iterator<Item = (u32, u32)> {
    let centre = |i: u32, size: u32| (2 * i + 1) * size / (2 * GRID);
    (0..GRID * GRID).map(move |i| (centre(i % GRID, width), centre(i / GRID, height)))
}

/// One lit point is allowed: it can be the mouse pointer.
fn is_black(colours: &[[u8; 4]]) -> bool {
    let lit = |colour: &&[u8; 4]| colour[..3].iter().any(|&c| c > 2);
    colours.iter().filter(lit).count() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_screens_are_not_copied() {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE90};
        assert!(is_upright(DXGI_MODE_ROTATION_IDENTITY) && is_upright(DXGI_MODE_ROTATION_UNSPECIFIED));
        assert!(!is_upright(DXGI_MODE_ROTATION_ROTATE90) && !is_upright(DXGI_MODE_ROTATION_ROTATE180));
    }

    #[test]
    #[ignore = "needs a graphics card with a screen"]
    fn a_new_factory_says_the_same_about_hdr() {
        let (device, _) = gpu::create_device(None).unwrap();
        // SAFETY: a plain factory call, the result is owned.
        let factory: IDXGIFactory1 =
            unsafe { windows::Win32::Graphics::Dxgi::CreateDXGIFactory1() }.unwrap();
        assert_eq!(is_hdr_by(&factory, &device, None), Some(is_hdr(&device, None)));
    }

    #[test]
    fn pool_sizes() {
        assert_eq!([30, 60, 120, 144, 240].map(|fps| pool_size((1920, 1080), fps)), [12, 12, 24, 28, 30]);
        assert_eq!([60, 120].map(|fps| pool_size((2560, 1440), fps)), [12, 18]);
        assert_eq!([60, 120].map(|fps| pool_size((3840, 2160), fps)), [8, 8]);
        assert_eq!(pool_size((7680, 4320), 120), 6);
        assert_eq!(pool_size((0, 0), 60), 12);
    }

    #[test]
    fn odd_sizes_are_cut_not_scaled() {
        assert_eq!(read_area((1921, 1081), (1920, 1080)), (1920, 1080));
        assert_eq!(read_area((1920, 1080), (1920, 1080)), (1920, 1080));
        assert_eq!(read_area((2561, 1441), (1920, 1080)), (2561, 1441));
    }

    #[test]
    fn colour_settings() {
        assert_eq!(colour_bits(true), 0b10_0101);
        assert_eq!(colour_bits(false), 0b01_0101);
    }

    /// One pixel of an NV12 or BGRA picture, read back.
    fn first_bytes(device: &ID3D11Device, context: &ID3D11DeviceContext, tex: &ID3D11Texture2D) -> [u8; 4] {
        let staging = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc_of(tex)
        };
        let copy = new_texture(device, &staging).unwrap();
        // SAFETY: test only; the mapped row holds at least four bytes.
        unsafe {
            context.CopyResource(&copy, tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let bytes = map.pData.cast::<[u8; 4]>().read();
            context.Unmap(&copy, 0);
            bytes
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn scaler_gives_the_right_colours() {
        let (device, context) = gpu::create_device(None).unwrap();
        let src = new_texture(&device, &picture_desc((2561, 1441), DXGI_FORMAT_B8G8R8A8_UNORM)).unwrap();
        let mut view = None;
        // SAFETY: test only, live objects.
        unsafe {
            device.CreateRenderTargetView(&src, None, Some(&mut view)).unwrap();
            context.ClearRenderTargetView(view.as_ref(), &[1.0; 4]);
        }
        let mut scaling =
            Scaling { from: (2561, 1441), to: (1280, 720), shown: (1280, 720), fps: 60, nv12: true, full_range: false };
        for (full_range, white) in [(false, 235), (true, 255)] {
            scaling.full_range = full_range;
            let pool = Pool::new(&device, &context, scaling).unwrap();
            let last = pool.len() - 1;
            let tex = pool.fill(&context, &src, last).unwrap();
            let y = first_bytes(&device, &context, &tex)[0];
            assert!(y.abs_diff(white) <= 1, "white became {y}, wanted {white}");
            assert!(pool.fill(&context, &src, last + 1).is_err());
        }
    }

    #[test]
    fn the_picture_is_in_the_middle() {
        let rect = |l, t, r, b| RECT { left: l, top: t, right: r, bottom: b };
        assert_eq!(centred((1920, 1080), (1920, 1080)), rect(0, 0, 1920, 1080));
        assert_eq!(centred((1440, 1080), (1920, 1080)), rect(240, 0, 1680, 1080));
        assert_eq!(centred((1920, 1034), (1920, 1080)), rect(0, 22, 1920, 1056));
    }

    /// Brightness and the two colours of a pixel of an NV12 picture.
    fn nv12_pixel(device: &ID3D11Device, context: &ID3D11DeviceContext, tex: &ID3D11Texture2D, (x, y): (usize, usize)) -> [u8; 3] {
        let desc = desc_of(tex);
        let staging = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc
        };
        let copy = new_texture(device, &staging).unwrap();
        // SAFETY: test only; the colours follow the rows of the brightness.
        unsafe {
            context.CopyResource(&copy, tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let (data, row) = (map.pData.cast::<u8>(), map.RowPitch as usize);
            let colour = data.add(row * (desc.Height as usize + y / 2) + (x & !1));
            let pixel = [*data.add(row * y + x), *colour, *colour.add(1)];
            context.Unmap(&copy, 0);
            pixel
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn another_shape_gets_black_sides() {
        let (device, context) = gpu::create_device(None).unwrap();
        let src = new_texture(&device, &picture_desc((640, 480), DXGI_FORMAT_B8G8R8A8_UNORM)).unwrap();
        let mut view = None;
        // SAFETY: test only, live objects.
        unsafe {
            device.CreateRenderTargetView(&src, None, Some(&mut view)).unwrap();
            context.ClearRenderTargetView(view.as_ref(), &[1.0; 4]);
        }
        let mut scaling =
            Scaling { from: (640, 480), to: (1280, 720), shown: (1280, 720), fps: 60, nv12: true, full_range: false };
        for (shown, side) in [((1280, 720), 235), ((960, 720), 16)] {
            scaling.shown = shown;
            let pool = Pool::new(&device, &context, scaling).unwrap();
            for index in [0, pool.len() - 1, 0] {
                let tex = pool.fill(&context, &src, index).unwrap();
                for (at, bright) in [((0, 0), side), ((150, 700), side), ((1279, 719), side), ((170, 5), 235), ((640, 360), 235)] {
                    let pixel = nv12_pixel(&device, &context, &tex, at);
                    let right = pixel.iter().zip([bright, 128, 128]).all(|(is, wanted)| is.abs_diff(wanted) <= 1);
                    assert!(right, "{shown:?} at {at:?}: {pixel:?}, wanted {bright}");
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn plain_copy_keeps_the_picture() {
        let (device, context) = gpu::create_device(None).unwrap();
        let scaling = Scaling { from: (640, 480), to: (640, 480), shown: (640, 480), fps: 60, nv12: false, full_range: true };
        let pool = Pool::new(&device, &context, scaling).unwrap();
        assert!(matches!(pool, Pool::Copied(_)));
        // Larger than the pool, as in the moment of a resize.
        let black = black_picture(&device, &context, (800, 600)).unwrap();
        let tex = pool.fill(&context, &black, 0).unwrap();
        assert_eq!(first_bytes(&device, &context, &tex), [0, 0, 0, 255]);
    }

    #[test]
    fn black_is_told_from_dark() {
        let mut colours = [[2, 2, 2, 255]; POINTS];
        assert!(is_black(&colours));
        colours[7] = [255, 255, 255, 255];
        assert!(is_black(&colours));
        colours[8] = [0, 3, 0, 255];
        assert!(!is_black(&colours));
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
    fn black_check_reads_the_card() {
        let (device, context) = gpu::create_device(None).unwrap();
        let tex = black_picture(&device, &context, (640, 480)).unwrap();
        let mut view = None;
        let mut check = BlackCheck::default();
        // SAFETY: test only, live objects.
        unsafe {
            device.CreateRenderTargetView(&tex, None, Some(&mut view)).unwrap();
            for (grey, black) in [(0.0, true), (0.5, false)] {
                context.ClearRenderTargetView(view.as_ref(), &[grey; 4]);
                check.start(&device, &tex);
                let answer = (0..500).find_map(|_| {
                    thread::sleep(std::time::Duration::from_millis(1));
                    check.result()
                });
                assert_eq!(answer, Some(black));
            }
        }
    }
}
