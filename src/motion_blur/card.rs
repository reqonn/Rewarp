//! What the motion blur needs of the graphics card: pictures that programs read
//! and write, and the programs.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM};

use crate::card_effects::program;
use crate::gpu::texture_desc;

/// Edge length of a thread group in the programs.
pub(super) const GROUP: u32 = 8;
/// As many programs are made at the same time.
const HANDS: usize = 4;

/// What the programs get told; `common.hlsl` has the same list and says what
/// each of them means.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Told {
    pub reach: [i32; 2],
    pub scale: i32,
    pub below: i32,
    pub from: f32,
    pub to: f32,
    pub share: f32,
    pub most: i32,
    pub before: i32,
    pub after: i32,
    pub pace: f32,
    pub wide: f32,
    pub at: f32,
    pub rates: [f32; 2],
    pub sure: f32,
}

/// The same with the sizes, as the programs see it.
#[repr(C)]
struct Everything {
    told: Told,
    source: [i32; 2],
    target: [i32; 2],
}

/// A picture, or any other table of values, on the card.
pub(super) struct Sheet {
    pub texture: ID3D11Texture2D,
    pub read: ID3D11ShaderResourceView,
    write: ID3D11UnorderedAccessView,
    pub size: (u32, u32),
}

fn told(e: windows::core::Error) -> String {
    format!("motion blur: {e}")
}

impl Sheet {
    pub fn new(device: &ID3D11Device, size: (u32, u32), format: DXGI_FORMAT) -> Result<Self, String> {
        // Also something to draw on: video processors only take such pictures.
        let bind = D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0 | D3D11_BIND_RENDER_TARGET.0;
        let desc = D3D11_TEXTURE2D_DESC { BindFlags: bind as u32, ..texture_desc((size.0.max(1), size.1.max(1)), format) };
        let (mut texture, mut read, mut write) = (None, None, None);
        // SAFETY: valid descriptions and places for the answers.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture)).map_err(told)?;
            let texture: &ID3D11Texture2D = texture.as_ref().ok_or("no texture")?;
            device.CreateShaderResourceView(texture, None, Some(&mut read)).map_err(told)?;
            device.CreateUnorderedAccessView(texture, None, Some(&mut write)).map_err(told)?;
        }
        Ok(Self { texture: texture.ok_or("no texture")?, read: read.ok_or("no view")?, write: write.ok_or("no view")?, size })
    }

    /// Exact numbers, also below 0.
    pub fn exact(device: &ID3D11Device, size: (u32, u32)) -> Result<Self, String> {
        Self::new(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT)
    }

    /// Four values from 0 to 1.
    pub fn small(device: &ID3D11Device, size: (u32, u32)) -> Result<Self, String> {
        Self::new(device, size, DXGI_FORMAT_R8G8B8A8_UNORM)
    }
}

/// The only value of a sheet of exact numbers, on its way to the processor.
pub(super) struct Answer(ID3D11Texture2D);

impl Answer {
    pub fn new(device: &ID3D11Device) -> Result<Self, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..texture_desc((1, 1), DXGI_FORMAT_R16G16B16A16_FLOAT)
        };
        let mut texture = None;
        // SAFETY: a valid description and a place for the answer.
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(told)?;
        Ok(Self(texture.ok_or("no texture")?))
    }

    /// The card hands it over as soon as it knows it.
    pub fn ask(&self, context: &ID3D11DeviceContext, sheet: &Sheet) {
        // SAFETY: both are of one card and have one value of 8 bytes.
        unsafe { context.CopyResource(&self.0, &sheet.texture) };
    }

    /// Waits for it, if it is not there yet.
    pub fn read(&self, context: &ID3D11DeviceContext) -> Result<[f32; 4], String> {
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the 8 bytes are read before the memory is let go of again.
        let halves = unsafe {
            context.Map(&self.0, 0, D3D11_MAP_READ, 0, Some(&mut map)).map_err(told)?;
            let halves = map.pData.cast::<[u16; 4]>().read();
            context.Unmap(&self.0, 0);
            halves
        };
        Ok(halves.map(number))
    }
}

/// A number in 16 bits, as the card has them.
fn number(half: u16) -> f32 {
    let (sign, most, rest) = (u32::from(half >> 15), u32::from(half >> 10 & 31), u32::from(half & 1023));
    let size = if most == 0 { rest as f32 / 16_777_216.0 } else { f32::from_bits((most + 112) << 23 | rest << 13) };
    if sign == 1 { -size } else { size }
}

/// The programs, in the order of [`CODE`].
#[derive(Clone, Copy)]
pub(super) enum Step {
    Prepare,
    Halve,
    Sweep,
    Choose,
    Vote,
    Camera,
    Search,
    Refine,
    Agree,
    Polish,
    Spread,
    Judge,
    Join,
    Calm,
    Alike,
    Fastest,
    Around,
    Place,
    Settle,
    Even,
    ExposeFirst,
    Expose,
    Add,
    Develop,
    /// Where there is only one exposure.
    DevelopAlone,
}

const COMMON: &str = include_str!("shaders/common.hlsl");
const COMPARE: &str = include_str!("shaders/compare.hlsl");
const TRUST: &str = include_str!("shaders/trust.hlsl");
const BEND: &str = include_str!("shaders/bend.hlsl");
const PASSES: &str = include_str!("shaders/passes.hlsl");
const EXPOSE: &str = include_str!("shaders/expose.hlsl");
const SOFTEN: &str = include_str!("shaders/soften.hlsl");
const DEVELOP: &str = include_str!("shaders/develop.hlsl");

/// What comes in front of each, and the program itself.
const CODE: [(&[&str], &str); 25] = [
    (&[], include_str!("shaders/prepare.hlsl")),
    (&[], include_str!("shaders/halve.hlsl")),
    (&[], include_str!("shaders/sweep.hlsl")),
    (&[], include_str!("shaders/choose.hlsl")),
    (&[], include_str!("shaders/vote.hlsl")),
    (&[BEND], include_str!("shaders/camera.hlsl")),
    (&[BEND], include_str!("shaders/search.hlsl")),
    (&[COMPARE, BEND], include_str!("shaders/refine.hlsl")),
    (&[COMPARE], include_str!("shaders/agree.hlsl")),
    (&[COMPARE], include_str!("shaders/polish.hlsl")),
    (&[BEND], include_str!("shaders/spread.hlsl")),
    (&[TRUST, BEND], include_str!("shaders/judge.hlsl")),
    (&[TRUST, BEND], include_str!("shaders/join.hlsl")),
    (&[], include_str!("shaders/calm.hlsl")),
    (&[], include_str!("shaders/alike.hlsl")),
    (&[BEND], include_str!("shaders/fastest.hlsl")),
    (&[], include_str!("shaders/around.hlsl")),
    (&[PASSES], include_str!("shaders/place.hlsl")),
    (&[PASSES], include_str!("shaders/settle.hlsl")),
    (&[PASSES], include_str!("shaders/even.hlsl")),
    (&["#define FIRST\n", PASSES], EXPOSE),
    (&[PASSES], EXPOSE),
    (&[SOFTEN], include_str!("shaders/add.hlsl")),
    (&[], DEVELOP),
    (&["#define ALONE\n", SOFTEN], DEVELOP),
];

type Compiled = Vec<Arc<[u8]>>;

static COMPILED: OnceLock<Result<Compiled, String>> = OnceLock::new();

/// Made once; it takes the processor a moment.
fn compiled() -> Result<&'static Compiled, String> {
    COMPILED.get_or_init(|| compile(false)).as_ref().map_err(Clone::clone)
}

/// Whether the programs are there. If not they are made in the background, for
/// whoever cannot wait for them.
pub fn ready() -> bool {
    static BEGUN: AtomicBool = AtomicBool::new(false);
    if COMPILED.get().is_none() && !BEGUN.swap(true, Ordering::AcqRel) {
        thread::spawn(|| COMPILED.get_or_init(|| compile(true)).is_ok());
    }
    COMPILED.get().is_some()
}

/// `quietly`: nobody waits for it, so games come first.
fn compile(quietly: bool) -> Result<Compiled, String> {
    let next = AtomicUsize::new(0);
    let work = || {
        if quietly {
            crate::win32::lower_thread_priority();
        }
        let mut made = Vec::new();
        loop {
            let n = next.fetch_add(1, Ordering::Relaxed);
            let Some((front, body)) = CODE.get(n) else { return made };
            made.push((n, program(&format!("{COMMON}{}{body}", front.concat()))));
        }
    };
    let mut made: Vec<_> = thread::scope(|s| {
        let hands: Vec<_> = (0..HANDS).map(|_| s.spawn(work)).collect();
        hands.into_iter().flat_map(|hand| hand.join().unwrap_or_default()).collect()
    });
    made.sort_by_key(|(n, _)| *n);
    if made.len() != CODE.len() {
        return Err("motion blur: not all programs were made".to_owned());
    }
    made.into_iter().map(|(_, program)| program).collect()
}

/// The programs on one card.
pub(super) struct Programs {
    all: Vec<ID3D11ComputeShader>,
    told: ID3D11Buffer,
    between: ID3D11SamplerState,
}

impl Programs {
    pub fn new(device: &ID3D11Device) -> Result<Self, String> {
        let size = std::mem::size_of::<Everything>() as u32;
        let buffer = D3D11_BUFFER_DESC { ByteWidth: size, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            ..Default::default()
        };
        let all = compiled()?.iter().map(|code| {
            let mut made = None;
            // SAFETY: the code and the place for the answer are valid.
            unsafe { device.CreateComputeShader(code, None, Some(&mut made)) }.map_err(told)?;
            made.ok_or_else(|| "no program".to_owned())
        });
        let all = all.collect::<Result<_, String>>()?;
        let (mut told_buffer, mut between) = (None, None);
        // SAFETY: as above.
        unsafe {
            device.CreateBuffer(&buffer, None, Some(&mut told_buffer)).map_err(told)?;
            device.CreateSamplerState(&sampler, Some(&mut between)).map_err(told)?;
        }
        Ok(Self { all, told: told_buffer.ok_or("no buffer")?, between: between.ok_or("no sampler")? })
    }

    /// Sets all values of a sheet to 0.
    pub fn clear(&self, context: &ID3D11DeviceContext, sheet: &Sheet) {
        // SAFETY: the view is valid, and so are four numbers.
        unsafe { context.ClearUnorderedAccessViewFloat(&sheet.write, &[0.0; 4]) };
    }

    /// Runs one of them for every value of the first sheet it writes.
    pub fn run(&self, context: &ID3D11DeviceContext, step: Step, told: &Told, read: &[Option<&Sheet>], write: &[&Sheet]) {
        let Some(size) = write.first().map(|w| w.size) else { return };
        let source = read.first().copied().flatten().map_or((0, 0), |r| r.size);
        let sides = |s: (u32, u32)| [s.0 as i32, s.1 as i32];
        let told = Everything { told: *told, source: sides(source), target: sides(size) };
        let views: Vec<Option<ID3D11ShaderResourceView>> = read.iter().map(|s| s.map(|s| s.read.clone())).collect();
        let outputs: Vec<Option<ID3D11UnorderedAccessView>> = write.iter().map(|s| Some(s.write.clone())).collect();
        let groups = match step {
            Step::Choose | Step::Vote | Step::Camera | Step::Judge => (1, 1),
            // One group for each.
            Step::Search => size,
            _ => (size.0.div_ceil(GROUP), size.1.div_ceil(GROUP)),
        };
        // SAFETY: everything belongs to one card and outlives the calls. What
        // was bound is let go of again, so nothing is read while it is written.
        unsafe {
            context.UpdateSubresource(&self.told, 0, None, std::ptr::from_ref(&told).cast(), 0, 0);
            context.CSSetShader(&self.all[step as usize], None);
            context.CSSetConstantBuffers(0, Some(&[Some(self.told.clone())]));
            context.CSSetSamplers(0, Some(&[Some(self.between.clone())]));
            context.CSSetShaderResources(0, Some(&views));
            context.CSSetUnorderedAccessViews(0, outputs.len() as u32, Some(outputs.as_ptr()), None);
            context.Dispatch(groups.0, groups.1, 1);
            let none: Vec<Option<ID3D11UnorderedAccessView>> = vec![None; outputs.len()];
            context.CSSetUnorderedAccessViews(0, none.len() as u32, Some(none.as_ptr()), None);
            context.CSSetShaderResources(0, Some(&vec![None; views.len()]));
            context.CSSetConstantBuffers(0, Some(&[None]));
            context.CSSetSamplers(0, Some(&[None]));
            context.CSSetShader(None, None);
        }
    }
}
