//! How much of the PC Rewarp may use. Set from the settings, asked by whoever
//! is about to use a lot.

use crate::config::LimitSettings;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use windows::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessDefaultCpuSets};

const MB: usize = 1 << 20;

static CPU_PERCENT: AtomicU32 = AtomicU32::new(100);
/// 0 = goes by the PC.
static EDITING_MB: AtomicUsize = AtomicUsize::new(0);

/// Cores to share work between.
pub fn cores() -> usize {
    let all = std::thread::available_parallelism().map_or(4, usize::from);
    share_of(all, CPU_PERCENT.load(Ordering::Relaxed))
}

fn share_of(cores: usize, percent: u32) -> usize {
    (cores * percent as usize / 100).max(1)
}

/// Memory for pictures the editors keep ready. With less, they load again
/// more often; nothing is lost.
pub fn editing_bytes() -> usize {
    match EDITING_MB.load(Ordering::Relaxed) {
        0 => by_the_pc(crate::win_ffi::physical_memory_bytes()),
        mb => mb * MB,
    }
}

/// An eighth of the memory.
fn by_the_pc(ram: u64) -> usize {
    usize::try_from(ram / 8).unwrap_or(usize::MAX).clamp(512 * MB, 2048 * MB)
}

/// What the settings say, for this process. Costs nothing when nothing changed.
pub fn follow(limits: &LimitSettings) {
    EDITING_MB.store(limits.editing_mb as usize, Ordering::Relaxed);
    set_cpu_percent(limits.cpu_percent);
}

/// Keeps the whole process on a part of the cores. Programs started from here
/// are not held back by it, unlike with an affinity.
fn set_cpu_percent(percent: u32) {
    let percent = percent.clamp(1, 100);
    if CPU_PERCENT.swap(percent, Ordering::Relaxed) == percent {
        return;
    }
    let all = cpu_sets();
    // The last ones: on processors with two kinds of cores those are the
    // small ones, which games use least.
    let some = &all[all.len() - share_of(all.len(), percent).min(all.len())..];
    let chosen = (percent < 100 && !some.is_empty()).then_some(some);
    // SAFETY: the pseudo handle of our own process; the slice outlives the call.
    if !unsafe { SetProcessDefaultCpuSets(GetCurrentProcess(), chosen) }.as_bool() {
        crate::log::warn("limits", "Windows did not take the limit for the processor");
    }
}

/// Windows' numbers for the cores, in order.
fn cpu_sets() -> Vec<u32> {
    let mut size = 0;
    // SAFETY: without a buffer it only tells the size.
    let _ = unsafe { GetSystemCpuSetInformation(None, 0, &mut size, GetCurrentProcess(), 0) };
    let entry = std::mem::size_of::<SYSTEM_CPU_SET_INFORMATION>();
    let mut sets = vec![SYSTEM_CPU_SET_INFORMATION::default(); (size as usize).div_ceil(entry)];
    // SAFETY: the buffer is as large as told, and aligned for its entries.
    let ok = unsafe { GetSystemCpuSetInformation(Some(sets.as_mut_ptr()), (sets.len() * entry) as u32, &mut size, GetCurrentProcess(), 0) };
    if !ok.as_bool() || sets.first().is_some_and(|s| s.Size as usize != entry) {
        return Vec::new();
    }
    sets.truncate(size as usize / entry);
    // SAFETY: Windows only has this kind of entry so far.
    sets.iter().map(|s| unsafe { s.Anonymous.CpuSet.Id }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_always_a_core_left() {
        assert_eq!([(16, 100), (16, 50), (16, 25), (6, 25), (1, 25)].map(|(n, p)| share_of(n, p)), [16, 8, 4, 1, 1]);
    }

    #[test]
    fn memory_for_editing_goes_by_the_pc() {
        let gb = 1_u64 << 30;
        assert_eq!([0, 2, 8, 16, 64].map(|n| by_the_pc(n * gb) / MB), [512, 512, 1024, 2048, 2048]);
    }

    #[test]
    fn windows_tells_every_core() {
        assert!(cpu_sets().len() >= std::thread::available_parallelism().unwrap().get());
    }

    /// Alone, as it holds back every test: `cargo test --lib holds_back -- --ignored --nocapture`.
    #[test]
    #[ignore = "holds back the whole process"]
    fn a_limit_holds_back_this_process_but_not_its_children() {
        let used = || {
            let seen = std::sync::Mutex::new(std::collections::BTreeSet::new());
            std::thread::scope(|s| {
                (0..64).for_each(|_| drop(s.spawn(|| {
                    let start = std::time::Instant::now();
                    while start.elapsed().as_millis() < 300 {
                        // SAFETY: only asks.
                        let core = unsafe { windows::Win32::System::Threading::GetCurrentProcessorNumber() };
                        seen.lock().unwrap().insert(core);
                    }
                })));
            });
            seen.into_inner().unwrap().len()
        };
        if std::env::var_os("REWARP_TEST_CHILD").is_some() {
            println!("child {}", used());
            return;
        }
        let all = used();
        set_cpu_percent(25);
        let few = used();
        let me = std::env::current_exe().unwrap();
        let child = std::process::Command::new(me)
            .args(["limits::tests::a_limit_holds", "--ignored", "--nocapture"])
            .env("REWARP_TEST_CHILD", "1")
            .output()
            .unwrap();
        println!("all {all}, limited {few}, {}", String::from_utf8_lossy(&child.stdout));
        assert!(few <= share_of(cpu_sets().len(), 25));
        assert!(String::from_utf8_lossy(&child.stdout).contains(&format!("child {all}")));
    }
}
