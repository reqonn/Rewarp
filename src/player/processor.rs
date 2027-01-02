//! The part of the graphics card that scales pictures and converts colours, set
//! up for one kind of picture.

use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::card::Card;
use super::pixels::Crop;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Blit {
    /// The visible part of the decoded picture.
    pub(super) see: Crop,
    pub(super) out_w: u32,
    pub(super) out_h: u32,
    pub(super) fps: u32,
    /// Colours are BT.601, else BT.709.
    pub(super) bt601: bool,
    /// Values go from 0 to 255, else TV range.
    pub(super) full_range: bool,
    /// For a card that is hardly in time: the quickest way, not the best one.
    pub(super) quick: bool,
}

pub(super) fn fits(blit: &Blit, desc: &D3D11_TEXTURE2D_DESC) -> bool {
    let within = |start: u32, len: u32, max: u32| {
        len > 0 && start.checked_add(len).is_some_and(|end| end <= max)
    };
    blit.out_w > 0
        && blit.out_h > 0
        && within(blit.see.x, blit.see.w, desc.Width)
        && within(blit.see.y, blit.see.h, desc.Height)
}

/// What the video processor makes when the effect does the final shrinking, or
/// `None` if the picture does not get smaller both ways. Processors shrink
/// brightness and colour separately, which gives thin lines wrong colours.
pub(super) fn size_before_shrinking(blit: &Blit) -> Option<(u32, u32)> {
    let Crop { w, h, .. } = blit.see;
    (blit.out_w < w && blit.out_h < h && !blit.quick)
        .then(|| (w.min(blit.out_w.saturating_mul(2)), h.min(blit.out_h.saturating_mul(2))))
}

pub(super) fn processor_kinds(
    card: &Card,
    blit: &Blit,
    desc: &D3D11_TEXTURE2D_DESC,
    size: (u32, u32),
) -> Option<ID3D11VideoProcessorEnumerator> {
    let rate = DXGI_RATIONAL { Numerator: blit.fps.max(1), Denominator: 1 };
    let same_size = size == (blit.see.w, blit.see.h);
    let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: desc.Width,
        InputHeight: desc.Height,
        OutputFrameRate: rate,
        OutputWidth: size.0,
        OutputHeight: size.1,
        Usage: if blit.fps > 90 || same_size || blit.quick {
            D3D11_VIDEO_USAGE_PLAYBACK_NORMAL
        } else {
            D3D11_VIDEO_USAGE_OPTIMAL_QUALITY
        },
    };
    // SAFETY: `content` is valid for the call.
    unsafe {
        let kinds = card.video.CreateVideoProcessorEnumerator(&content).ok()?;
        let support = kinds.CheckVideoProcessorFormat(desc.Format).ok()?;
        let input = D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32;
        (support & input != 0).then_some(kinds)
    }
}

/// The texture the video processor writes. Some drivers only offer BGRA.
pub(super) fn make_target(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    size: (u32, u32),
) -> Option<(DXGI_FORMAT, ID3D11Texture2D, ID3D11VideoProcessorOutputView)> {
    [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM].into_iter().find_map(|format| {
        // SAFETY: plain call on a live object.
        let support = unsafe { kinds.CheckVideoProcessorFormat(format).ok()? };
        if support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
            return None;
        }
        let texture = card.texture(size, format, false)?;
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        // SAFETY: all pointers are valid for the call.
        unsafe {
            card.video
                .CreateVideoProcessorOutputView(&texture, kinds, &desc, Some(&mut view))
                .ok()?;
        }
        Some((format, texture, view?))
    })
}

/// Sets what stays the same for every picture. The processor remembers it.
pub(super) fn set_up(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
    blit: &Blit,
    from: DXGI_FORMAT,
    to: DXGI_FORMAT,
    size: (u32, u32),
) {
    let Crop { x, y, w, h } = blit.see;
    let see = rect(x, y, w, h);
    let whole = rect(0, 0, size.0, size.1);
    let context = &card.video_context;
    let progressive = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
    let opaque = D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE;
    // SAFETY: the rectangles are valid for the calls; all objects are of one device.
    unsafe {
        context.VideoProcessorSetStreamFrameFormat(processor, 0, progressive);
        context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&see));
        context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&whole));
        context.VideoProcessorSetOutputTargetRect(processor, true, Some(&whole));
        context.VideoProcessorSetOutputAlphaFillMode(processor, opaque, 0);
    }
    switch_off_enhancements(card, kinds, processor);
    set_colours(card, kinds, processor, blit, from, to);
}

fn rect(x: u32, y: u32, w: u32, h: u32) -> RECT {
    RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
}

/// Otherwise the same clip looks different on every vendor's card.
fn switch_off_enhancements(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
) {
    let filters = [
        (
            D3D11_VIDEO_PROCESSOR_FILTER_NOISE_REDUCTION,
            D3D11_VIDEO_PROCESSOR_FILTER_CAPS_NOISE_REDUCTION,
        ),
        (
            D3D11_VIDEO_PROCESSOR_FILTER_EDGE_ENHANCEMENT,
            D3D11_VIDEO_PROCESSOR_FILTER_CAPS_EDGE_ENHANCEMENT,
        ),
        (
            D3D11_VIDEO_PROCESSOR_FILTER_ANAMORPHIC_SCALING,
            D3D11_VIDEO_PROCESSOR_FILTER_CAPS_ANAMORPHIC_SCALING,
        ),
    ];
    let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
    // SAFETY: `caps` is valid for the call; the rest are plain calls.
    unsafe {
        card.video_context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
        if kinds.GetVideoProcessorCaps(&mut caps).is_err() {
            return;
        }
        for (filter, cap) in filters {
            if caps.FilterCaps & cap.0 as u32 == 0 {
                continue;
            }
            let level = kinds.GetVideoProcessorFilterRange(filter).map_or(0, |r| r.Default);
            card.video_context.VideoProcessorSetStreamFilter(processor, 0, filter, false, level);
        }
    }
}

fn set_colours(
    card: &Card,
    kinds: &ID3D11VideoProcessorEnumerator,
    processor: &ID3D11VideoProcessor,
    blit: &Blit,
    from: DXGI_FORMAT,
    to: DXGI_FORMAT,
) {
    let input = match (blit.bt601, blit.full_range) {
        (true, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
        (true, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
        (false, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
        (false, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    };
    let output = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
    // SAFETY: plain calls on live objects.
    unsafe {
        let exact = kinds.cast::<ID3D11VideoProcessorEnumerator1>().is_ok_and(|k| {
            k.CheckVideoProcessorFormatConversion(from, input, to, output)
                .is_ok_and(|yes| yes.as_bool())
        });
        if let (true, Ok(context)) = (exact, card.video_context.cast::<ID3D11VideoContext1>()) {
            context.VideoProcessorSetStreamColorSpace1(processor, 0, input);
            context.VideoProcessorSetOutputColorSpace1(processor, output);
            return;
        }
        let input = old_input_colours(blit);
        let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
        card.video_context.VideoProcessorSetStreamColorSpace(processor, 0, &input);
        card.video_context.VideoProcessorSetOutputColorSpace(processor, &output);
    }
}

/// The older colour description, for drivers without the exact one. Bit 2 is
/// the BT.709 matrix; bits 4 and 5 are the range, 1 for TV and 2 for full.
fn old_input_colours(blit: &Blit) -> D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    let matrix = u32::from(!blit.bt601);
    let range = if blit.full_range { 2 } else { 1 };
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: matrix << 2 | range << 4 }
}
