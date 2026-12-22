//! Splits the work on a picture between the processor's cores.

use std::sync::{Mutex, PoisonError};

pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from)
}

/// Works on `all`, which consists of rows `wide` long, some rows at a time.
/// `work` gets the number of the first row and the rows. `steps`: about how much
/// there is to do in all; little is done right here, as threads take a moment to
/// start.
pub fn on_rows<T: Send>(all: &mut [T], wide: usize, steps: usize, work: impl Fn(usize, &mut [T]) + Sync) {
    /// Steps for which one more thread is worth it.
    const WORTH: usize = 60_000;
    let rows = all.len() / wide.max(1);
    let threads = cores().min(rows).min(steps / WORTH);
    if threads < 2 {
        if rows > 0 {
            work(0, all);
        }
        return;
    }
    // Some are done sooner than others, so there are more pieces than threads.
    let each = rows.div_ceil(threads * 4);
    let waiting = Mutex::new(all.chunks_mut(each * wide).enumerate());
    let next = || waiting.lock().unwrap_or_else(PoisonError::into_inner).next();
    let help = || {
        while let Some((n, rows)) = next() {
            work(n * each, rows);
        }
    };
    std::thread::scope(|s| {
        (1..threads).for_each(|_| drop(s.spawn(help)));
        help();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_worked_on_once() {
        for (rows, steps) in [(0, 0), (1, usize::MAX), (7, 0), (1000, usize::MAX), (13, 200_000)] {
            let mut all = vec![0_usize; rows * 5];
            on_rows(&mut all, 5, steps, |first, some| {
                some.chunks_mut(5).enumerate().for_each(|(n, row)| row.iter_mut().for_each(|v| *v += first + n + 1));
            });
            assert!(all.chunks(5).enumerate().all(|(n, row)| row.iter().all(|v| *v == n + 1)), "{rows}");
        }
    }
}
