//! Reads the text in a picture, in most writings of the world and with signs.
//! Nothing stays in memory afterwards.

pub mod built_in;
pub mod by_app;
mod models;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use image::{imageops, RgbImage};
use rten::{NodeId, RunOptions, ThreadPool};
use rten_tensor::prelude::*;
use rten_tensor::NdTensor;

pub use models::{get, remove, stand, Stand};
use models::{Model, MODELS};

type Threads = Arc<ThreadPool>;
type Failed = Box<dyn std::error::Error + Send + Sync>;

/// A line of text in the picture: left, top, right, bottom.
type Place = [f32; 4];

struct Net {
    model: rten::Model,
    input: NodeId,
    output: NodeId,
}

impl Net {
    fn load(file: &Path) -> Result<Self, Failed> {
        let model = rten::Model::load_file(file)?;
        let first = |ids: &[NodeId]| ids.first().copied().ok_or("a model without an end");
        let (input, output) = (first(model.input_ids())?, first(model.output_ids())?);
        Ok(Self { model, input, output })
    }

    fn run<const N: usize>(&self, picture: NdTensor<f32, 4>, threads: &Threads) -> Result<NdTensor<f32, N>, Failed> {
        let [out] = self.model.run_n(vec![(self.input, picture.into())], [self.output], Some(RunOptions::default().with_thread_pool(Some(threads.clone()))))?;
        Ok(out.try_into()?)
    }
}

/// Reads one kind of writing.
struct Script {
    net: Net,
    /// What the classes after the first mean. The first is "nothing".
    signs: Vec<String>,
    /// The letters come from right to left.
    backwards: bool,
}

struct Read {
    text: String,
    /// 0 to 1.
    sure: f32,
}

impl Read {
    fn letters(&self) -> usize {
        self.text.chars().filter(|c| !c.is_whitespace()).count()
    }
}

const HIGH: u32 = 48;

impl Script {
    fn load(folder: &Path, model: &Model) -> Result<Self, Failed> {
        let net = Net::load(&model.net_in(folder))?;
        let mut signs = signs_in(&std::fs::read_to_string(model.signs_in(folder))?);
        signs.push(" ".into());
        Ok(Self { net, signs, backwards: model.name == "arabic" })
    }

    fn read(&self, line: &RgbImage, threads: &Threads) -> Result<Read, Failed> {
        let wide = (line.width() as f32 * HIGH as f32 / line.height().max(1) as f32).ceil().clamp(8.0, 3200.0) as u32;
        let small = imageops::resize(line, wide, HIGH, imageops::FilterType::Triangle);
        let room = wide.max(320) as usize;
        let mut input = NdTensor::<f32, 4>::zeros([1, 3, HIGH as usize, room]);
        for (x, y, p) in small.enumerate_pixels() {
            for c in 0..3 {
                input[[0, c, y as usize, x as usize]] = f32::from(p.0[2 - c]) / 127.5 - 1.0;
            }
        }
        let out: NdTensor<f32, 3> = self.net.run(input, threads)?;
        let [_, steps, classes] = out.shape();
        let all = out.to_vec();
        let (mut text, mut sum, mut count, mut last) = (String::new(), 0.0, 0, 0);
        for t in 0..steps {
            let row = &all[t * classes..(t + 1) * classes];
            let (best, much) = row.iter().enumerate().fold((0, f32::MIN), |a, (c, v)| if *v > a.1 { (c, *v) } else { a });
            if best != 0 && best != last {
                text += self.signs.get(best - 1).map_or("", String::as_str);
                sum += much;
                count += 1;
            }
            last = best;
        }
        if self.backwards {
            text = turned(&text);
        }
        Ok(Read { text, sure: if count == 0 { 0.0 } else { sum / count as f32 } })
    }
}

/// The list of signs in the description of a model.
fn signs_in(yml: &str) -> Vec<String> {
    let list = yml.lines().skip_while(|l| l.trim() != "character_dict:").skip(1);
    list.map_while(|l| l.strip_prefix("  - ").or_else(|| (l == "  -").then_some(""))).map(plain).collect()
}

fn plain(word: &str) -> String {
    if let Some(inner) = word.strip_prefix('\'').and_then(|w| w.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    let Some(inner) = word.strip_prefix('"').and_then(|w| w.strip_suffix('"')) else { return word.to_owned() };
    let mut out = String::new();
    let mut letters = inner.chars();
    while let Some(c) = letters.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let kind = letters.next().unwrap_or('\\');
        let digits = match kind { 'x' => 2, 'u' => 4, 'U' => 8, _ => 0 };
        if digits == 0 {
            out.push(match kind { 't' => '\t', 'n' => '\n', '_' => '\u{a0}', other => other });
            continue;
        }
        let code: String = letters.by_ref().take(digits).collect();
        out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
    }
    out
}

/// Arabic is found from left to right. Numbers and Latin words in it are the
/// right way round already.
fn turned(text: &str) -> String {
    let ours = |c: char| c.is_ascii_alphanumeric();
    let mut out = String::with_capacity(text.len());
    let mut kept = Vec::new();
    for c in text.chars().rev() {
        if ours(c) {
            kept.push(c);
            continue;
        }
        out.extend(kept.drain(..).rev());
        out.push(match c { '(' => ')', ')' => '(', '[' => ']', ']' => '[', other => other });
    }
    out.extend(kept.drain(..).rev());
    out
}

struct Reader {
    find: Net,
    main: Script,
    others: Vec<Script>,
}

/// The longer side of the picture in which text is looked for.
const LONGEST: f32 = 2560.0;
/// How sure it has to be that a point belongs to text, and that a place does.
const POINT: f32 = 0.2;
const PLACE: f32 = 0.45;
/// The network marks a slimmer area than the letters take.
const WIDER: f32 = 1.4;

impl Reader {
    fn load(folder: &Path) -> Result<Self, Failed> {
        let others = MODELS[2..].iter().filter(|m| m.is_there(folder)).map(|m| Script::load(folder, m));
        Ok(Self {
            find: Net::load(&MODELS[0].net_in(folder))?,
            main: Script::load(folder, &MODELS[1])?,
            others: others.collect::<Result<_, _>>()?,
        })
    }

    /// Where lines of text are.
    fn places(&self, picture: &RgbImage) -> Result<Vec<Place>, Failed> {
        let (w, h) = picture.dimensions();
        let long = w.max(h) as f32;
        // Small letters are found better when they are larger.
        let scale = if long < 1000.0 { 1.5 } else { (LONGEST / long).min(1.0) };
        let side = |v: u32| ((v as f32 * scale).round() as u32).max(1);
        let (sw, sh) = (side(w), side(h));
        let small = imageops::resize(picture, sw, sh, imageops::FilterType::Triangle);
        let up = |v: u32| v.div_ceil(32) as usize * 32;
        let mut input = NdTensor::<f32, 4>::zeros([1, 3, up(sh), up(sw)]);
        let (mean, spread) = ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        for (x, y, p) in small.enumerate_pixels() {
            for c in 0..3 {
                input[[0, c, y as usize, x as usize]] = (f32::from(p.0[2 - c]) / 255.0 - mean[c]) / spread[c];
            }
        }
        let map: NdTensor<f32, 4> = self.find.run(input, &Arc::new(ThreadPool::with_num_threads(workers())))?;
        let [_, _, high, wide] = map.shape();
        let (wide, high) = (wide.min(sw as usize), high.min(sh as usize));
        let points: Vec<f32> = (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))).map(|(x, y)| map[[0, 0, y, x]]).collect();
        let place = |[l, t, r, b]: Place| {
            let more = (r - l) * (b - t) * WIDER / (2.0 * (r - l + b - t));
            [(l - more).max(0.0) / scale, (t - more).max(0.0) / scale, ((r + more) / scale).min(w as f32), ((b + more) / scale).min(h as f32)]
        };
        Ok(islands(&points, wide).into_iter().map(place).collect())
    }

    fn lines(&self, picture: &RgbImage) -> Result<Vec<(Place, Read)>, Failed> {
        let cut = |[l, t, r, b]: Place| {
            let (l, t) = (l.floor(), t.floor());
            imageops::crop_imm(picture, l as u32, t as u32, ((r - l).ceil() as u32).max(1), ((b - t).ceil() as u32).max(1)).to_image()
        };
        let places = self.places(picture)?;
        let lines: Vec<RgbImage> = places.iter().map(|p| cut(*p)).collect();
        let mut reads = side_by_side(&lines, |line, threads| self.main.read(line, threads))?;

        // Where that one is unsure, the others try a piece of the line.
        // Something narrow is mostly an icon.
        let unsure = |n: &usize| lines[*n].width() > lines[*n].height() * 2 && is_doubtful(&reads[*n], lines[*n].dimensions());
        let unsure: Vec<usize> = (0..lines.len()).filter(unsure).collect();
        let pieces: Vec<RgbImage> = unsure.iter().map(|n| piece_of(&lines[*n])).collect();
        let tries: Vec<(usize, Option<usize>)> = (0..pieces.len()).flat_map(|p| std::iter::once(None).chain((0..self.others.len()).map(Some)).map(move |by| (p, by))).collect();
        let tried = side_by_side(&tries, |(p, by), threads| self.script(*by).read(&pieces[*p], threads))?;
        let each = self.others.len() + 1;
        let winners: Vec<(usize, usize)> = unsure.iter().zip(tried.chunks(each)).filter_map(|(n, of)| Some((*n, best_of(of).checked_sub(1)?))).collect();

        // The best one of them reads all of it.
        let whole = side_by_side(&winners, |(n, by), threads| self.others[*by].read(&lines[*n], threads))?;
        for ((n, _), read) in winners.into_iter().zip(whole) {
            reads[n] = read;
        }
        Ok(places.into_iter().zip(reads).collect())
    }

    fn script(&self, other: Option<usize>) -> &Script {
        other.map_or(&self.main, |i| &self.others[i])
    }
}

/// Enough of a line to tell which writing it is.
fn piece_of(line: &RgbImage) -> RgbImage {
    let wide = (line.height() * 9).min(line.width());
    imageops::crop_imm(line, 0, 0, wide, line.height()).to_image()
}

fn workers() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(1, 12)
}

/// Does something to each of these on several threads. The order stays.
fn side_by_side<T: Sync, R: Send>(all: &[T], how: impl Fn(&T, &Threads) -> Result<R, Failed> + Sync) -> Result<Vec<R>, Failed> {
    let next = AtomicUsize::new(0);
    let work = || {
        let threads = Arc::new(ThreadPool::with_num_threads(1));
        let mut done = Vec::new();
        while let Some((n, one)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|n| Some((n, all.get(n)?))) {
            done.push((n, how(one, &threads)));
        }
        done
    };
    let mut done: Vec<(usize, Result<R, Failed>)> = std::thread::scope(|scope| {
        let hands: Vec<_> = (0..workers().min(all.len())).map(|_| scope.spawn(work)).collect();
        hands.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    done.sort_by_key(|d| d.0);
    if done.len() < all.len() {
        return Err("reading stopped".into());
    }
    done.into_iter().map(|d| d.1).collect()
}

/// Unsure, or fewer letters than there is room for: it leaves out what it does
/// not know.
fn is_doubtful(read: &Read, (w, h): (u32, u32)) -> bool {
    read.sure < 0.93 || (read.letters() as f32) < 0.7 * w as f32 / h.max(1) as f32
}

/// The one that is surest and leaves out least. The first counts a bit more, so
/// it does not go back and forth between equals.
fn best_of(all: &[Read]) -> usize {
    let most = all.iter().filter(|r| r.sure > 0.6).map(Read::letters).max().unwrap_or(0).max(1) as f32;
    let score = |n: usize, r: &Read| r.sure * (0.5 + 0.5 * (r.letters() as f32 / most).min(1.0)) + if n == 0 { 0.02 } else { 0.0 };
    let scores = all.iter().enumerate().map(|(n, r)| (n, score(n, r)));
    scores.fold((0, f32::MIN), |a, b| if b.1 > a.1 { b } else { a }).0
}

/// Areas of points that belong together.
fn islands(points: &[f32], wide: usize) -> Vec<Place> {
    let mut seen = vec![false; points.len()];
    let mut found = Vec::new();
    let mut todo = Vec::new();
    for start in 0..points.len() {
        if seen[start] || points[start] < POINT {
            continue;
        }
        let (mut l, mut t, mut r, mut b) = (wide, usize::MAX, 0, 0);
        let (mut sum, mut count) = (0.0, 0);
        seen[start] = true;
        todo.push(start);
        while let Some(at) = todo.pop() {
            let (x, y) = (at % wide, at / wide);
            (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
            sum += points[at];
            count += 1;
            let beside = [(x > 0).then(|| at - 1), (x + 1 < wide).then_some(at + 1), at.checked_sub(wide), Some(at + wide).filter(|n| *n < points.len())];
            for next in beside.into_iter().flatten() {
                if !seen[next] && points[next] >= POINT {
                    seen[next] = true;
                    todo.push(next);
                }
            }
        }
        if count >= 8 && sum / count as f32 >= PLACE {
            found.push([l as f32, t as f32, r as f32, b as f32]);
        }
    }
    found
}

fn is_chinese(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}

/// Icons are taken for single letters or Chinese signs.
fn is_icon(read: &Read, chinese_page: bool) -> bool {
    let mut letters = read.text.chars().filter(|c| !c.is_whitespace());
    let Some(first) = letters.next() else { return true };
    let alone = letters.next().is_none();
    read.sure < 0.5 || alone && (read.sure < 0.85 || is_chinese(first) && !chinese_page)
}

/// Row after row, each from left to right.
fn put_together(mut lines: Vec<(Place, Read)>) -> String {
    let chinese = lines.iter().filter(|(_, r)| r.sure > 0.85 && r.letters() > 1).flat_map(|(_, r)| r.text.chars()).filter(|c| is_chinese(*c)).count();
    lines.retain(|(_, read)| !is_icon(read, chinese > 1));
    lines.sort_by(|a, b| (a.0[1] + a.0[3]).total_cmp(&(b.0[1] + b.0[3])));
    let mut rows: Vec<Vec<(Place, Read)>> = Vec::new();
    for line in lines {
        let same = rows.last().and_then(|row| row.first()).is_some_and(|(p, _)| {
            let both = p[3].min(line.0[3]) - p[1].max(line.0[1]);
            both > 0.6 * (p[3] - p[1]).min(line.0[3] - line.0[1])
        });
        match rows.last_mut().filter(|_| same) {
            Some(row) => row.push(line),
            None => rows.push(vec![line]),
        }
    }
    let row = |mut row: Vec<(Place, Read)>| {
        row.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        row.iter().map(|(_, r)| r.text.trim()).collect::<Vec<_>>().join("  ")
    };
    rows.into_iter().map(row).collect::<Vec<_>>().join("\r\n")
}

/// All text in a picture. The outer `None`: the models are not there yet.
pub fn all_in(picture: &RgbImage) -> Option<Option<String>> {
    in_folder(&models::folder(), picture)
}

fn in_folder(folder: &Path, picture: &RgbImage) -> Option<Option<String>> {
    if !models::are_ready(folder) {
        return None;
    }
    let read = Reader::load(folder).and_then(|r| r.lines(picture));
    match read {
        Ok(lines) => Some(Some(put_together(lines)).filter(|t| !t.is_empty())),
        Err(e) => {
            crate::log::warn("text", &format!("the text could not be read: {e}"));
            None
        }
    }
}

#[cfg(test)]
mod tests;
