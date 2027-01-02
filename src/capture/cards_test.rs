//! Records every screen on every graphics card of this PC. Nothing is shown
//! and nothing takes the focus:
//! `cargo test --lib cards_test -- --ignored --nocapture`

use super::*;
use crate::pace::Pacer;

const TICKS: u32 = 120;

#[test]
#[ignore = "needs a screen and a graphics card with an encoder"]
fn every_card_records_every_screen() {
    let _timer = crate::win32::FineClock::one_ms();
    for name in std::iter::once(String::new()).chain(look_at_hardware("").choices) {
        let hw = look_at_hardware(&name);
        assert!(hw.is_the_chosen(&name));
        for screen in crate::win32::monitors() {
            let cfg = AppConfig {
                video: crate::config::VideoSettings { screen: screen.name.clone(), ..Default::default() },
                ..AppConfig::default()
            };
            let mut pipe = CardCapture::open(&cfg, &hw, Source::default()).expect("a pipeline");
            assert_eq!((gpu::vendor_of(&pipe.stage.device), &pipe.recorded_on), (hw.gpu.vendor, &hw.gpu.name));
            let mut pace = Pacer::new(pipe.fps);
            let (mut packets, mut longest) = (0, std::time::Duration::ZERO);
            for _ in 0..TICKS {
                let start = std::time::Instant::now();
                packets += pipe.next_packets().len();
                longest = longest.max(start.elapsed());
                pace.wait();
            }
            println!(
                "{name:?} on {}: {} gives {packets} of {TICKS} frames, {:?}, longest tick {longest:?}",
                hw.gpu.name, screen.name, pipe.codec_in_use
            );
            assert!(pipe.has_seen_picture(), "no picture of {}", screen.name);
            assert!(packets >= TICKS as usize * 8 / 10);
        }
    }
}
