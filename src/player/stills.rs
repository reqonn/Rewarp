//! Single still frames: the library thumbnail JPG and the sharp poster for large tiles. Both
//! block, so they must not be called from the UI thread.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::sync::Mutex;
use std::time::Duration;

use egui::ColorImage;
use image::imageops::FilterType;
use image::{ImageBuffer, Rgb, Rgba};

use super::frame_pool::FrameBufferPool;
use super::video_reader::VideoReader;

/// Makes the library's picture of a clip, from the key frame before `seek_secs`.
/// On the CPU, so it takes nothing from a game.
pub fn extract_mp4_thumbnail_jpg(clip: &Path, picture: &Path, seek_secs: f32) -> Result<(), String> {
    let mut reader = VideoReader::open_cpu(clip)?;
    // Half the size of a 1080p clip.
    reader.set_target_dims(960, 960);
    let frame = reader.key_frame(seek_secs, &FrameBufferPool::new());
    let Some((_, frame)) = frame else { return Err("Failed to decode frame for thumbnail".to_owned()) };
    let (w, h) = (frame.size[0] as u32, frame.size[1] as u32);
    let frame: ImageBuffer<Rgba<u8>, _> = ImageBuffer::from_raw(w, h, frame.as_raw()).ok_or("not a whole picture")?;

    // Tall, square and 16:10 clips keep their shape, on black.
    let (tw, th) = fit_16_9(w, h);
    let small = image::imageops::resize(&frame, tw, th, FilterType::CatmullRom);
    let (x0, y0) = ((THUMB.0 - tw) / 2, (THUMB.1 - th) / 2);
    let mut jpg = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(THUMB.0, THUMB.1);
    for (x, y, p) in small.enumerate_pixels() {
        jpg.put_pixel(x + x0, y + y0, Rgb([p[0], p[1], p[2]]));
    }
    if let Some(folder) = picture.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(picture).map_err(|e| format!("create jpg: {e}"))?);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 92);
    encoder.encode_image(&jpg).map_err(|e| format!("save jpg: {e}"))
}

const THUMB: (u32, u32) = (640, 360);

/// Size of a picture inside the thumbnail. Nearly 16:9 fills it.
fn fit_16_9(w: u32, h: u32) -> (u32, u32) {
    let shape = f64::from(w.max(1)) / f64::from(h.max(1));
    let own = f64::from(THUMB.0) / f64::from(THUMB.1);
    if (shape / own - 1.0).abs() < 0.02 {
        THUMB
    } else if shape > own {
        (THUMB.0, ((f64::from(THUMB.0) / shape).round() as u32).max(2))
    } else {
        (((f64::from(THUMB.1) * shape).round() as u32).max(2), THUMB.1)
    }
}

/// One sharp still frame of a clip (for large tiles, where the library
/// thumbnail would look blurry), decoded on the GPU at up to `max_w` wide,
/// taken `at_secs` into the clip. Blocking: call from a background thread.
pub fn decode_poster(path: &Path, max_w: u32, at_secs: f32) -> Option<ColorImage> {
    // One at a time: several hardware decoders at once (Home asks for three)
    // spike video memory, which the driver then keeps reserved.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut r = VideoReader::open(path).ok()?;
    r.set_target_dims(max_w, max_w);
    r.seek_and_land(at_secs, Duration::from_millis(450), &FrameBufferPool::new(), &AtomicBool::new(false), None).and_then(|landed| landed.picture)
}

/// Makes the graphics device for video in the background: 0.3-0.4 s that
/// the first picture would wait for.
pub fn prewarm_device() {
    thread::spawn(|| drop(super::blitter::Blitter::new()));
}

/// Loads the GPU video decoder in the background (device, hardware decoder,
/// first frame of `path`). The first open in a session costs ~0.4 s; after
/// this, clip previews and the viewer start in ~10-20 ms. Runs once.
pub fn prewarm_video(path: &Path) {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::AcqRel) {
        return;
    }
    let path = path.to_path_buf();
    thread::spawn(move || {
        if let Ok(mut r) = VideoReader::open(&path) {
            r.set_target_dims(480, 480);
            let _ = r.key_frame(0.0, &FrameBufferPool::new());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::fit_16_9;

    #[test]
    fn thumbnails_keep_the_shape() {
        assert_eq!(fit_16_9(1920, 1080), (640, 360));
        assert_eq!(fit_16_9(1920, 1088), (640, 360));
        assert_eq!(fit_16_9(1080, 1920), (203, 360));
        assert_eq!(fit_16_9(1000, 1000), (360, 360));
        assert_eq!(fit_16_9(2560, 1080), (640, 270));
    }
}
