//! Records every screen on every graphics card of this PC. Nothing is shown
//! and nothing takes the focus:
//! `cargo test --lib cards_test -- --ignored --nocapture`

use super::*;
use crate::pace::Pacer;

const TICKS: u32 = 120;

#[test]
#[ignore = "needs a screen and a graphics card with an encoder"]
fn every_card_records_every_screen() {
    let _timer = crate::win_ffi::TimerPeriodGuard::acquire_1ms();
    for name in std::iter::once(String::new()).chain(detect_hardware("").choices) {
        let hw = detect_hardware(&name);
        assert!(hw.is_the_chosen(&name));
        for screen in crate::win_ffi::monitors() {
            let cfg = AppConfig {
                video: crate::config::VideoSettings { screen: screen.name.clone(), ..Default::default() },
                ..AppConfig::default()
            };
            let mut pipe = GpuCapturePipeline::open(&cfg, &hw, Source::default()).expect("a pipeline");
            assert_eq!((gpu::vendor_of(&pipe.stage.device), &pipe.recorded_on), (hw.gpu.vendor, &hw.gpu.name));
            let mut pace = Pacer::new(pipe.fps);
            let (mut packets, mut longest) = (0, std::time::Duration::ZERO);
            for _ in 0..TICKS {
                let start = std::time::Instant::now();
                packets += pipe.capture_and_encode_frame().len();
                longest = longest.max(start.elapsed());
                pace.wait();
            }
            println!(
                "{name:?} on {}: {} gives {packets} of {TICKS} frames, {:?}, longest tick {longest:?}",
                hw.gpu.name, screen.name, pipe.active_codec
            );
            assert!(pipe.has_seen_picture(), "no picture of {}", screen.name);
            assert!(packets >= TICKS as usize * 8 / 10);
        }
    }
}
