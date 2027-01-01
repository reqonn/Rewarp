//! How close a recording comes to the real picture, and how large it gets,
//! measured on real frames
//! (written by `dump_frames`):
//! `REWARP_FRAMES=<dir of 1080p png> cargo test --lib encoder_listens -- --ignored --nocapture`
//! `REWARP_LEVELS=10,14,20` compares these CQ levels instead of the modes, and
//! `REWARP_MAKER=intel` uses the card of that maker instead of the main one.

use super::worker::{EncodeJob, EncodeThread, Quality};
use super::*;
use crate::transcoder::source::{probe, Pixels, Source as Reader};
use windows::Win32::Graphics::Direct3D11::*;

#[test]
#[ignore]
fn encoder_listens() {
    let Ok(dir) = std::env::var("REWARP_FRAMES") else { return };
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        crate::mf::keep_running();
        let maker = std::env::var("REWARP_MAKER").unwrap_or_default();
        hardware::FORCE_CARD.set([("nvidia", gpu::NVIDIA), ("amd", gpu::AMD), ("intel", gpu::INTEL)].into_iter().find(|m| m.0 == maker).map(|m| m.1));
        let hw = detect_hardware("");
        let (device, context, card) = hardware::open_recording_device(&hw.gpu.name).unwrap();
        let manager = gpu::share_with_media_foundation(&device).unwrap();
        println!("on {card}, {:?}", hw.codecs);
        let scaling = Scaling { from: (1920, 1080), to: (1920, 1080), shown: (1920, 1080), fps: 60, nv12: true, full_range: false };
        let mut scalers: Vec<Scaler> = Vec::new();
        let mut pictures = Vec::new();
        let small: Vec<_> = files
            .iter()
            .map(|f| image::imageops::resize(&image::open(f).unwrap().to_rgba8(), 960, 540, image::imageops::FilterType::Triangle))
            .collect();
        let mut lumas: Vec<Vec<u8>> = Vec::new();
        for i in 0..small.len() {
            let mut img = image::RgbaImage::new(1920, 1080);
            for (n, (x, y)) in [(0, 0), (960, 0), (0, 540), (960, 540)].into_iter().enumerate() {
                image::imageops::replace(&mut img, &small[(i + n * 12) % small.len()], x, y);
            }
            lumas.push(img.pixels().map(|p| (16.5 + 0.1826 * f32::from(p[0]) + 0.6142 * f32::from(p[1]) + 0.062 * f32::from(p[2])) as u8).collect());
            let bgra: Vec<u8> = img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: 1920,
                Height: 1080,
                MipLevels: 1,
                ArraySize: 1,
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let data = D3D11_SUBRESOURCE_DATA {
                pSysMem: bgra.as_ptr().cast(),
                SysMemPitch: 1920 * 4,
                SysMemSlicePitch: 0,
            };
            let mut tex = None;
            device.CreateTexture2D(&desc, Some(&data), Some(&mut tex)).unwrap();
            let pool = scalers.last().map_or(1, |s| s.pool.len());
            if scalers.is_empty() || i % pool == 0 {
                scalers.push(Scaler::new(&device, &context, scaling).unwrap());
            }
            let s = scalers.last().unwrap();
            pictures.push(s.draw(&tex.unwrap(), i % s.pool.len()).unwrap());
        }
        context.Flush();
        println!("{} frames", pictures.len());

        let codecs = [("hevc", VideoCodec::Hevc), ("h264", VideoCodec::H264), ("av1", VideoCodec::Av1)];
        // The mode, its CQ level, its bitrate and its maximum.
        let mut modes = vec![
            (RateControl::Cqp, 20, 30, 60),
            (RateControl::Vbr, 20, 15, 30),
            (RateControl::Vbr, 20, 30, 60),
            (RateControl::Cbr, 20, 15, 15),
            (RateControl::Cbr, 20, 50, 50),
        ];
        if let Ok(levels) = std::env::var("REWARP_LEVELS") {
            modes = levels.split(',').map(|level| (RateControl::Cqp, level.parse().unwrap(), 30, 60)).collect();
        }
        let runs = codecs.into_iter().flat_map(|codec| modes.iter().map(move |mode| (codec, *mode)));
        for ((name, codec), (rate_control, quality, mbps, max_mbps)) in runs {
            if std::env::var("REWARP_MODE").is_ok_and(|only| rate_control.label() != only) {
                continue;
            }
            let name = match rate_control {
                RateControl::Cqp => format!("{name} CQ {quality}"),
                _ => format!("{name} {} {mbps}/{max_mbps}", rate_control.label()),
            };
            let cfg = AppConfig {
                video: crate::config::VideoSettings {
                    codec,
                    quality,
                    rate_control,
                    mbps,
                    max_mbps,
                    fps: crate::config::FrameRate::Fps60,
                    ..Default::default()
                },
                ..AppConfig::default()
            };
            let wanted = Wanted {
                width: 1920,
                height: 1080,
                cfg: &cfg,
                vendor_id: gpu::vendor_of(&device),
                card: gpu::card_of(&device),
                budget: 0,
                eco: false,
                colours: None,
            };
            let Some(enc) = HardwareEncoder::open(&wanted, &hw, &manager) else { continue };
            let api: ICodecAPI = enc.mft.cast().unwrap();
            let heard = api.GetValue(&CODECAPI_AVEncCommonQuality).map(|v| v.to_string());
            let start = qpc_now_100ns();
            let quality = Quality {
                constant: rate_control.by_quality(),
                qp: base_qp(&cfg),
                cap_bps: most_bps(&cfg, 1920, 1080),
                fps: 60,
            };
            let th = EncodeThread::start(enc, Arc::new(Slots::new(0)), 8, Arc::new(AtomicBool::new(false)), quality, start);
            let (mut key, mut rest, mut n, mut all) = (Vec::new(), 0usize, 0usize, Vec::new());
            let mut count = |th: &EncodeThread| {
                for p in th.finished() {
                    let p_key = p.is_idr_keyframe;
                    if p_key { key.push(p.data.len() / 1024) } else { rest += p.data.len(); n += 1 }
                    all.push(p);
                }
            };
            for (i, tex) in pictures.iter().cycle().take(pictures.len() * 4).enumerate() {
                let t = i as i64 * 166_667;
                let _ = th.send(EncodeJob {
                    tex: tex.clone(),
                    slot: None,
                    rel_pts: t,
                    abs_pts: start + t,
                    duration: 166_667,
                });
                std::thread::sleep(std::time::Duration::from_millis(16));
                count(&th);
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            count(&th);
            // Once it has settled.
            let last: usize = all.iter().rev().take(60).map(|p| p.data.len()).sum();
            println!("{name:20} last second {} Mbit/s", last * 8 / 1_000_000);
            if std::env::var_os("REWARP_MODE").is_some() {
                continue;
            }
            let path = std::env::temp_dir().join(format!("rewarp-quality-{}.mp4", std::process::id()));
            crate::remuxer::save_packets(&path, &all, crate::ring_buffer::StreamFormat {
                width: 1920,
                height: 1080,
                fps: 60,
                codec,
            }, crate::config::ContainerFormat::Mp4, None).unwrap();
            let info = probe(&path, 1.0).unwrap();
            let mut src = Reader::open(&path, &info, None, 0.0).unwrap();
            let mut psnr = Vec::new();
            while let Some(f) = src.next().unwrap() {
                let Pixels::Memory(px, w, h) = src.pixels(&f).unwrap() else { panic!("texture") };
                let at = (f.pts_100ns as f64 / 166_667.0).round() as usize;
                let Some(want) = lumas.get(at % lumas.len()) else { continue };
                let err: f64 = px[..(w * h) as usize].iter().zip(want).map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2)).sum();
                psnr.push(10.0 * (255.0 * 255.0 * f64::from(w * h) / err.max(1.0)).log10());
            }
            let _ = std::fs::remove_file(&path);
            let mean = psnr.iter().sum::<f64>() / psnr.len().max(1) as f64;
            let sizes: Vec<usize> = all.chunks(10).map(|c| c.iter().map(|p| p.data.len()).sum::<usize>() / 1024 / c.len()).collect();
            println!(
                "{name:20} key KB {key:?}  {:>3} Mbit/s  PSNR {mean:.2} worst {:.2} over {} ({:?}) KB per frame {sizes:?}",
                rest * 8 * 60 / n.max(1) / 1_000_000,
                psnr.iter().copied().fold(99.0, f64::min),
                psnr.len(),
                heard
            );
        }
    }
}
