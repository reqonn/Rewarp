//! Picture effects that run as compute shaders on the graphics card.

use std::sync::{Arc, Mutex};

use crate::gpu::texture_desc;
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11ComputeShader, ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11UnorderedAccessView, D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS, D3D11_BUFFER_DESC, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
};

/// Edge length of a thread group; the shaders use the same number.
const GROUP: u32 = 8;

const COMMON: &str = r"
Texture2D<float4> Source : register(t0);
RWTexture2D<unorm float4> Target : register(u0);

float4 pixel(int2 at, int2 size) {
    return Source.Load(int3(clamp(at, int2(0, 0), size - 1), 0));
}

int2 source_size() {
    uint width, height;
    Source.GetDimensions(width, height);
    return int2(width, height);
}
";

const SHARPEN: &str = r"
float brightness(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }

[numthreads(GROUP, GROUP, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= OUTPUT)) return;
    int2 size = source_size();
    int2 at = int2(id.xy);
    float4 centre = pixel(at, size);
    float3 up = pixel(at + int2(0, -1), size).rgb;
    float3 down = pixel(at + int2(0, 1), size).rgb;
    float3 left = pixel(at + int2(-1, 0), size).rgb;
    float3 right = pixel(at + int2(1, 0), size).rgb;

    float c = brightness(centre.rgb);
    float4 around = float4(brightness(up), brightness(down), brightness(left), brightness(right));
    float dark = min(c, min(min(around.x, around.y), min(around.z, around.w)));
    float bright = max(c, max(max(around.x, around.y), max(around.z, around.w)));

    float amount = sqrt(saturate(min(dark, 1.0 - bright) / max(bright, 0.00001)));
    float weight = -amount / (8.0 - 3.0 * STRENGTH);
    float3 result = (centre.rgb + weight * (up + down + left + right)) / (1.0 + 4.0 * weight);
    Target[id.xy] = float4(saturate(result), centre.a);
}
";

/// Up to `Knee` everything keeps its exact colour. What is brighter gets what is
/// left up to 1, the less the brighter it is; with a knee of 1 it is cut off.
const TONE_MAP: &str = r"
cbuffer Light : register(b0) {
    float White;
    float Knee;
};

[numthreads(GROUP, GROUP, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= OUTPUT)) return;
    // No screen can show more than 125 times 80 nits.
    float3 x = clamp(pixel(int2(id.xy), source_size()).rgb, 0.0, 125.0) / White;
    float3 over = max(x - Knee, 0.0);
    float3 mapped = min(x, Knee) + (1.0 - Knee) * over / max(1.0 - Knee + over, 0.0001);
    float3 low = 12.92 * mapped;
    float3 high = 1.055 * pow(max(mapped, 0.0031308), 1.0 / 2.4) - 0.055;
    Target[id.xy] = float4(mapped <= 0.0031308 ? low : high, 1.0);
}
";

const SHRINK: &str = r"
float bicubic(float x) {
    const float a = -0.75;
    x = abs(x);
    if (x < 1.0) return ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0;
    if (x < 2.0) return a * (((x - 5.0) * x + 8.0) * x - 4.0);
    return 0.0;
}

[numthreads(GROUP, GROUP, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= OUTPUT)) return;
    int2 size = source_size();
    float2 ratio = float2(size) / float2(OUTPUT);
    float2 widen = max(ratio, 1.0);
    float2 centre = (float2(id.xy) + 0.5) * ratio - 0.5;
    int2 from = int2(ceil(centre - 2.0 * widen));
    int2 to = int2(floor(centre + 2.0 * widen));

    float3 sum = 0.0;
    float total = 0.0;
    [loop] for (int y = from.y; y <= to.y; y++) {
        float row = bicubic((y - centre.y) / widen.y);
        [loop] for (int x = from.x; x <= to.x; x++) {
            float weight = row * bicubic((x - centre.x) / widen.x);
            sum += weight * pixel(int2(x, y), size).rgb;
            total += weight;
        }
    }
    Target[id.xy] = float4(saturate(sum / total), 1.0);
}
";

/// Compiled code kept, for as many effects and sizes.
const PROGRAMS_KEPT: usize = 16;

/// A picture an effect can read. Keeps the texture alive, so only one of our
/// own should be held on to: Windows wants the pictures of a screen back.
pub struct Input(ID3D11ShaderResourceView);

/// One effect for one output size.
pub struct GpuEffect {
    device: ID3D11Device,
    shader: ID3D11ComputeShader,
    output: ID3D11Texture2D,
    output_view: ID3D11UnorderedAccessView,
    size: (u32, u32),
    /// What may be another number for each picture.
    numbers: Option<ID3D11Buffer>,
}

impl GpuEffect {
    /// Sharpens soft edges and leaves sharp ones alone. Strength 0 to 1.
    pub fn sharpen(device: &ID3D11Device, size: (u32, u32), strength: f32) -> Option<Self> {
        if strength.is_nan() || strength <= 0.0 {
            return None;
        }
        let code = sharpen_code(size, strength);
        Self::new(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, &code)
    }

    /// Turns an HDR picture (linear light) into an ordinary one, as
    /// [`Self::set_light`] says.
    pub fn tone_map(device: &ID3D11Device, size: (u32, u32)) -> Option<Self> {
        let code = shader_code(size, TONE_MAP);
        let mut effect = Self::new(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, &code)?;
        let first = light_numbers(1.0, 1.0);
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of_val(&first) as u32,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: first.as_ptr().cast(), ..Default::default() };
        // SAFETY: the buffer is as large as the numbers it begins with.
        unsafe { device.CreateBuffer(&desc, Some(&data), Some(&mut effect.numbers)) }.ok()?;
        Some(effect)
    }

    /// `white`: how bright ordinary white is in the picture. Brighter light gets
    /// the colours above `knee`, or none of its own with a knee of 1.
    pub fn set_light(&self, context: &ID3D11DeviceContext, white: f32, knee: f32) {
        let Some(numbers) = &self.numbers else { return };
        let light = light_numbers(white, knee);
        // SAFETY: the buffer was made with as many numbers.
        unsafe { context.UpdateSubresource(numbers, 0, None, light.as_ptr().cast(), 0, 0) };
    }

    /// Scales a picture of any size to `to`.
    pub fn shrink(device: &ID3D11Device, to: (u32, u32)) -> Option<Self> {
        let code = shader_code(to, SHRINK);
        Self::new(device, to, DXGI_FORMAT_R8G8B8A8_UNORM, &code)
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.size
    }

    /// Runs the effect. The result stays valid until the next call; if `src`
    /// cannot be read by a shader it is returned as it is.
    pub fn apply<'a>(
        &'a self,
        context: &ID3D11DeviceContext,
        src: &'a ID3D11Texture2D,
    ) -> &'a ID3D11Texture2D {
        match self.input(src) {
            Some(input) => self.run(context, &input),
            None => src,
        }
    }

    /// The same with a picture that was made readable before.
    pub fn run(&self, context: &ID3D11DeviceContext, input: &Input) -> &ID3D11Texture2D {
        // SAFETY: all objects belong to `self.device`, and the arrays outlive
        // the calls that read them.
        unsafe {
            context.CSSetShader(&self.shader, None);
            context.CSSetShaderResources(0, Some(&[Some(input.0.clone())]));
            let output = Some(self.output_view.clone());
            context.CSSetUnorderedAccessViews(0, 1, Some(&output), None);
            context.CSSetConstantBuffers(0, Some(&[self.numbers.clone()]));
            context.Dispatch(self.size.0.div_ceil(GROUP), self.size.1.div_ceil(GROUP), 1);
            context.CSSetConstantBuffers(0, Some(&[None]));
            context.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            context.CSSetShaderResources(0, Some(&[None]));
            context.CSSetShader(None, None);
        }
        &self.output
    }

    fn new(
        device: &ID3D11Device,
        size: (u32, u32),
        format: DXGI_FORMAT,
        code: &str,
    ) -> Option<Self> {
        if size.0 < 2 || size.1 < 2 {
            return None;
        }
        match Self::build(device, size, format, code) {
            Ok(effect) => Some(effect),
            Err(e) => {
                crate::log::warn_once("capture", &format!("picture effect not available: {e}"));
                None
            }
        }
    }

    fn build(
        device: &ID3D11Device,
        size: (u32, u32),
        format: DXGI_FORMAT,
        code: &str,
    ) -> Result<Self, String> {
        let program = compiled(code)?;
        let bind = D3D11_BIND_SHADER_RESOURCE.0
            | D3D11_BIND_UNORDERED_ACCESS.0
            | D3D11_BIND_RENDER_TARGET.0;
        let desc = D3D11_TEXTURE2D_DESC { BindFlags: bind as u32, ..texture_desc(size, format) };
        let mut shader = None;
        let mut output = None;
        let mut output_view = None;
        // SAFETY: descriptions and out-pointers are valid during the calls.
        unsafe {
            device
                .CreateComputeShader(&program, None, Some(&mut shader))
                .map_err(|e| e.to_string())?;
            device
                .CreateTexture2D(&desc, None, Some(&mut output))
                .map_err(|e| e.to_string())?;
            let texture: &ID3D11Texture2D = output.as_ref().ok_or("no texture")?;
            device
                .CreateUnorderedAccessView(texture, None, Some(&mut output_view))
                .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            device: device.clone(),
            shader: shader.ok_or("no shader")?,
            output: output.ok_or("no texture")?,
            output_view: output_view.ok_or("no texture view")?,
            size,
            numbers: None,
        })
    }

    /// None if a shader cannot read `src` as one plain 2D picture.
    pub fn input(&self, src: &ID3D11Texture2D) -> Option<Input> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` is a valid place for the answer.
        unsafe { src.GetDesc(&mut desc) };
        let readable = desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0;
        if !readable || desc.SampleDesc.Count != 1 || desc.ArraySize != 1 {
            return None;
        }
        // Reading the effect's own output while writing it cannot work.
        if src.as_raw() == self.output.as_raw() {
            return None;
        }
        let mut view = None;
        // SAFETY: as above.
        unsafe {
            self.device
                .CreateShaderResourceView(src, None, Some(&mut view))
        }
        .ok()?;
        view.map(Input)
    }
}

/// Windows wants them in fours.
fn light_numbers(white: f32, knee: f32) -> [f32; 4] {
    [white.max(0.1), knee.clamp(0.0, 1.0), 0.0, 0.0]
}

fn shader_code(output: (u32, u32), body: &str) -> String {
    format!(
        "#define GROUP {GROUP}\nstatic const uint2 OUTPUT = uint2({}, {});\n{COMMON}{body}",
        output.0, output.1
    )
}

fn sharpen_code(output: (u32, u32), strength: f32) -> String {
    let strength = strength.clamp(0.0, 1.0);
    format!(
        "#define STRENGTH {strength:.4}\n{}",
        shader_code(output, SHARPEN)
    )
}

/// The program for this code. Compiling takes the processor a while, and every
/// clip and every window size asks for the same few again.
fn compiled(code: &str) -> Result<Arc<[u8]>, String> {
    static KEPT: Mutex<Vec<(String, Arc<[u8]>)>> = Mutex::new(Vec::new());
    let find = |kept: &Vec<(String, Arc<[u8]>)>| kept.iter().find(|(of, _)| of == code).map(|(_, program)| program.clone());
    if let Some(program) = KEPT.lock().ok().and_then(|kept| find(&kept)) {
        return Ok(program);
    }
    // Without the lock, as others may only want to look something up.
    let program: Arc<[u8]> = blob_bytes(&compile(code)?).into();
    if let Ok(mut kept) = KEPT.lock() {
        if kept.len() >= PROGRAMS_KEPT {
            kept.remove(0);
        }
        kept.push((code.to_owned(), program.clone()));
    }
    Ok(program)
}

fn compile(code: &str) -> Result<ID3DBlob, String> {
    let mut program = None;
    let mut messages = None;
    // SAFETY: the text and both out-pointers are valid during the call.
    let result = unsafe {
        D3DCompile(
            code.as_ptr().cast(),
            code.len(),
            PCSTR::null(),
            None,
            None,
            s!("main"),
            s!("cs_5_0"),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut program,
            Some(&mut messages),
        )
    };
    if let Err(e) = result {
        return Err(match &messages {
            Some(text) => String::from_utf8_lossy(blob_bytes(text))
                .trim_end_matches(['\0', '\n', '\r'])
                .to_owned(),
            None => e.to_string(),
        });
    }
    program.ok_or_else(|| "the compiler returned nothing".to_owned())
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob owns this many bytes at this place for its whole life.
    unsafe {
        let start = blob.GetBufferPointer().cast::<u8>();
        if start.is_null() {
            return &[];
        }
        std::slice::from_raw_parts(start, blob.GetBufferSize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT;

    #[test]
    fn all_shaders_compile() {
        for code in [
            sharpen_code((1920, 1080), 0.5),
            shader_code((1920, 1080), TONE_MAP),
            shader_code((320, 180), SHRINK),
        ] {
            if let Err(e) = compile(&code) {
                panic!("{e}");
            }
        }
        assert!(compile("nonsense").is_err());
    }

    #[test]
    fn code_is_compiled_once() {
        let code = shader_code((123, 45), SHRINK);
        let first = compiled(&code).unwrap();
        assert!(Arc::ptr_eq(&first, &compiled(&code).unwrap()));
        assert!(!Arc::ptr_eq(&first, &compiled(&shader_code((123, 46), SHRINK)).unwrap()));
        assert!(compiled("nonsense").is_err());
    }

    /// `cargo test --release --lib how_long_compiling_takes -- --ignored --nocapture`
    #[test]
    #[ignore = "only measures"]
    fn how_long_compiling_takes() {
        for (name, body) in [("sharpen", SHARPEN), ("tone map", TONE_MAP), ("shrink", SHRINK)] {
            let code = if name == "sharpen" { sharpen_code((1280, 720), 0.5) } else { shader_code((1280, 720), body) };
            let start = std::time::Instant::now();
            (0..10).for_each(|_| drop(compile(&code).unwrap()));
            println!("{name}: {:?}", start.elapsed() / 10);
        }
    }

    /// Windows' software renderer, so the results do not need a card.
    fn software_device() -> (ID3D11Device, ID3D11DeviceContext) {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .unwrap();
        (device.unwrap(), context.unwrap())
    }

    fn picture(
        device: &ID3D11Device,
        size: (u32, u32),
        bind: D3D11_BIND_FLAG,
        colour: impl Fn(u32, u32) -> [f32; 4],
    ) -> ID3D11Texture2D {
        let pixels: Vec<[f32; 4]> = (0..size.1)
            .flat_map(|y| (0..size.0).map(move |x| (x, y)))
            .map(|(x, y)| colour(x, y))
            .collect();
        let desc = D3D11_TEXTURE2D_DESC { BindFlags: bind.0 as u32, ..texture_desc(size, DXGI_FORMAT_R32G32B32A32_FLOAT) };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: size.0 * 16,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
        texture.unwrap()
    }

    /// The bytes of a texture with four bytes for each pixel, in its order.
    fn read_back(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
    ) -> Vec<[u8; 4]> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut copy = None;
            device
                .CreateTexture2D(&desc, None, Some(&mut copy))
                .unwrap();
            let copy = copy.unwrap();
            context.CopyResource(&copy, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .unwrap();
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

    fn near(a: u8, b: f32) -> bool {
        (f32::from(a) - b * 255.0).abs() <= 1.01
    }

    #[test]
    fn sharpen_follows_the_formula_up_to_the_last_pixel() {
        let (device, context) = software_device();
        let size = (13, 11);
        let level = |x: i32| 0.3 + 0.03 * x.clamp(0, 12) as f32;
        let src = picture(&device, size, D3D11_BIND_SHADER_RESOURCE, |x, _| {
            let v = level(x as i32);
            [v, v, v, 0.5]
        });
        let effect = GpuEffect::sharpen(&device, size, 1.0).unwrap();
        assert_eq!(effect.dimensions(), size);
        let out = read_back(&device, &context, effect.apply(&context, &src));
        for y in 0..11usize {
            for x in 0..13i32 {
                let (l, c, r) = (level(x - 1), level(x), level(x + 1));
                let a = (l.min(1.0 - r) / r).clamp(0.0, 1.0).sqrt();
                let w = -a / 5.0;
                let want = ((c + w * (l + r + 2.0 * c)) / (1.0 + 4.0 * w)).clamp(0.0, 1.0);
                let got = out[y * 13 + x as usize];
                assert!(near(got[0], want), "{x},{y}: {got:?}, want {want}");
                assert!(near(got[3], 0.5));
            }
        }
    }

    /// The light of an ordinary colour.
    fn light_of(level: u8) -> f32 {
        let c = f32::from(level) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    #[test]
    fn tone_map_keeps_channel_order_and_cuts_negative_light() {
        let (device, context) = software_device();
        let size = (3, 3);
        let src = picture(&device, size, D3D11_BIND_SHADER_RESOURCE, |_, _| [f32::INFINITY, 2.5 * light_of(77), -1.0, 0.0]);
        let effect = GpuEffect::tone_map(&device, size).unwrap();
        effect.set_light(&context, 2.5, 1.0);
        for [b, g, r, a] in read_back(&device, &context, effect.apply(&context, &src)) {
            assert_eq!((b, g, r, a), (0, 77, 255, 255));
        }
    }

    /// On an HDR screen an ordinary window is as it always was.
    #[test]
    fn ordinary_colours_come_through_exactly() {
        let (device, context) = software_device();
        let size = (256, 2);
        let effect = GpuEffect::tone_map(&device, size).unwrap();
        for white in [1.0, 2.0, 2.7, 6.0] {
            // Pictures of a screen have 11 bits of precision.
            let src = picture(&device, size, D3D11_BIND_SHADER_RESOURCE, |x, _| {
                let light = white * light_of(x as u8);
                let light = f32::from_bits(light.to_bits() & !0x1fff);
                [light, light, light, 1.0]
            });
            effect.set_light(&context, white, 1.0);
            let out = read_back(&device, &context, effect.apply(&context, &src));
            for (x, [b, g, r, _]) in out[..256].iter().enumerate() {
                assert_eq!([*b, *g, *r], [x as u8; 3], "white at {white}");
            }
        }
    }

    #[test]
    fn highlights_stay_apart_and_darker_colours_stay_the_same() {
        let (device, context) = software_device();
        let lights = [0.1, 0.3, 0.55, 0.7, 1.0, 1.5, 3.0, 8.0, 20.0];
        let size = (lights.len() as u32, 2);
        let src = picture(&device, size, D3D11_BIND_SHADER_RESOURCE, |x, _| [2.7 * lights[x as usize]; 4]);
        let effect = GpuEffect::tone_map(&device, size).unwrap();
        let levels = |knee: f32| -> Vec<u8> {
            effect.set_light(&context, 2.7, knee);
            read_back(&device, &context, effect.apply(&context, &src))[..lights.len()].iter().map(|p| p[1]).collect()
        };
        let (cut, pressed) = (levels(1.0), levels(0.6));
        assert_eq!(cut[4..], [255; 5]);
        assert_eq!(pressed[..3], cut[..3], "below the knee");
        assert!(pressed.windows(2).all(|two| two[0] < two[1]), "{pressed:?}");
        assert!((228..=234).contains(&pressed[4]), "ordinary white: {pressed:?}");
    }

    #[test]
    fn shrink_counts_every_source_pixel() {
        let (device, context) = software_device();
        // Lines one pixel wide become an even grey only if all of them count.
        let src = picture(&device, (160, 90), D3D11_BIND_SHADER_RESOURCE, |x, _| {
            let v = (x % 2) as f32;
            [v, 1.0, 0.0, 0.0]
        });
        let effect = GpuEffect::shrink(&device, (10, 6)).unwrap();
        let out = read_back(&device, &context, effect.apply(&context, &src));
        assert_eq!(out.len(), 60);
        for (i, [r, g, b, a]) in out.into_iter().enumerate() {
            assert_eq!((g, b, a), (255, 0, 255));
            if (2..8).contains(&(i % 10)) {
                assert!((126..=129).contains(&r), "{r}");
            }
        }
    }

    #[test]
    fn unreadable_source_is_passed_through() {
        let (device, context) = software_device();
        let src = picture(&device, (4, 4), D3D11_BIND_RENDER_TARGET, |_, _| [0.0; 4]);
        let effect = GpuEffect::tone_map(&device, (4, 4)).unwrap();
        assert_eq!(effect.apply(&context, &src).as_raw(), src.as_raw());
    }

    #[test]
    fn nothing_stays_bound() {
        let (device, context) = software_device();
        let src = picture(&device, (4, 4), D3D11_BIND_SHADER_RESOURCE, |_, _| [0.0; 4]);
        let effect = GpuEffect::tone_map(&device, (4, 4)).unwrap();
        effect.apply(&context, &src);
        unsafe {
            let mut inputs = [None];
            context.CSGetShaderResources(0, Some(&mut inputs));
            assert!(inputs[0].is_none());
            let mut outputs = [None];
            context.CSGetUnorderedAccessViews(0, Some(&mut outputs));
            assert!(outputs[0].is_none());
            let mut numbers = [None];
            context.CSGetConstantBuffers(0, Some(&mut numbers));
            assert!(numbers[0].is_none());
        }
    }

    #[test]
    fn useless_requests_give_nothing() {
        let (device, _) = software_device();
        assert!(GpuEffect::sharpen(&device, (64, 64), 0.0).is_none());
        assert!(GpuEffect::sharpen(&device, (64, 64), f32::NAN).is_none());
        assert!(GpuEffect::sharpen(&device, (1, 64), 1.0).is_none());
        assert!(GpuEffect::tone_map(&device, (64, 0)).is_none());
    }
}
