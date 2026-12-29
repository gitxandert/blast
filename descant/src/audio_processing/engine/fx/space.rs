//! A recorded space (`reverb r from "hall"`): every sound is convolved with a
//! recording of how the space answers one click.
//!
//! The recording is cut in three (partitioned convolution: Gardner 1995,
//! Wefers 2015). Its first `HEAD` frames are applied directly, so there is no
//! delay; the rest in the frequency domain, in blocks of `SMALL` up to frame
//! `2 * LARGE` and in blocks of `LARGE` after that. A small block is worked
//! out on the frame it is due. A large one has a whole block's time, and its
//! products are spread over it, so no frame has much to do.
//!
//! `Kernel` is the prepared recording, made on the command thread and shared.
//! `Convolver` is what one reverb remembers. What it remembers of its input
//! doesn't depend on the kernel, so another one can take over at any time.
//! Nothing here allocates after `Convolver::new`, and `clear` walks nothing
//! long: blocks are counted from it, and an older one is silence.

use std::sync::Arc;

use ss_port::{Backend, SimpleFft};

use super::FxCtx;
use crate::audio_processing::engine::buffer::NoMemory;
use crate::audio_processing::engine::voice::MAX_VOICE_CHANNELS;

const SMALL: usize = 128;
const LARGE: usize = 4096;
const HEAD: usize = SMALL;
/// Where the large blocks start.
const FAR: usize = 2 * LARGE;
/// The small partitions: 1 to 63 (0 is the head).
const NEAR_PARTS: usize = FAR / SMALL - 1;
/// How many small input spectra are kept, a power of two.
const NEAR_KEPT: usize = 64;

/// The longest recording that is used, in seconds.
pub const LONGEST_S: f32 = 10.0;
/// The longest `pre`, in ms.
const PRE_MS: f32 = 250.0;
/// How long a change to another recording takes, with the moment it needs to
/// catch up, and the crossfade to another `pre`, in seconds.
const SWAP_S: f32 = 0.05;
const PRE_FADE_S: f32 = 0.03;
/// How fast `tone` is followed, in seconds.
const SMOOTH_S: f32 = 0.01;
/// What an input must reach to be worth another whole tail (-110 dBFS).
const HEARD: f32 = 3.162_277_7e-6;
// below this is silence: no denormals
const TINY: f32 = 1e-15;

/// The products a frame may do beyond its share, for one kernel: a new one
/// catches up in about a millisecond.
const CATCH_UP: usize = 8;
/// Where in a large block the products are spread, and the last place where a
/// new kernel may start to catch up.
const WORK_FROM: usize = 16;
const WORK_TO: usize = LARGE - 32;
const LAST_START: usize = LARGE - 512;

/// A spectrum of `n` real samples as `n / 2` bins: the bin at half the rate is
/// kept in the imaginary part of the first (both are real).
#[derive(Clone, Copy)]
struct Bins<'a> {
    re: &'a [f32],
    im: &'a [f32],
}

// `acc += x * h`, bin by bin
fn add_product(acc_re: &mut [f32], acc_im: &mut [f32], x: Bins, h: Bins) {
    let first = (acc_re[0] + x.re[0] * h.re[0], acc_im[0] + x.im[0] * h.im[0]);
    let xs = x.re.iter().zip(x.im);
    let hs = h.re.iter().zip(h.im);
    let acc = acc_re.iter_mut().zip(acc_im.iter_mut());
    for (((a, b), (xr, xi)), (hr, hi)) in acc.zip(xs).zip(hs) {
        *a += xr * hr - xi * hi;
        *b += xr * hi + xi * hr;
    }
    (acc_re[0], acc_im[0]) = first;
}

// two real signals went through one FFT of `2 * bins` as its real and
// imaginary part: takes their spectra apart
fn split(re: &[f32], im: &[f32], a: (&mut [f32], &mut [f32]), b: (&mut [f32], &mut [f32])) {
    let (n, half) = (re.len(), a.0.len());
    (a.0[0], a.1[0]) = (re[0], re[half]);
    (b.0[0], b.1[0]) = (im[0], im[half]);
    for k in 1..half {
        let (zr, zi, cr, ci) = (re[k], im[k], re[n - k], im[n - k]);
        (a.0[k], a.1[k]) = (0.5 * (zr + cr), 0.5 * (zi - ci));
        (b.0[k], b.1[k]) = (0.5 * (zi + ci), 0.5 * (cr - zr));
    }
}

// the opposite: one spectrum whose signal is `a + i b`
fn join(a: Bins, b: Bins, re: &mut [f32], im: &mut [f32]) {
    let (n, half) = (re.len(), a.re.len());
    (re[0], im[0]) = (a.re[0], b.re[0]);
    (re[half], im[half]) = (a.im[0], b.im[0]);
    for k in 1..half {
        (re[k], im[k]) = (a.re[k] - b.im[k], a.im[k] + b.re[k]);
        (re[n - k], im[n - k]) = (a.re[k] + b.im[k], b.re[k] - a.im[k]);
    }
}

fn zeros(n: usize) -> Result<Vec<f32>, NoMemory> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| NoMemory {
        bytes: n as u128 * 4,
    })?;
    // written, so that the audio thread never meets an untouched page
    v.resize_with(n, || std::hint::black_box(0.0));
    Ok(v)
}

/// The partitions of one channel of a recording in blocks of `bins`.
struct Parts {
    bins: usize,
    count: usize,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Parts {
    // `taps` cut in pieces of `bins`, each transformed at twice its length
    fn new(taps: &[f32], bins: usize) -> Result<Self, NoMemory> {
        let count = taps.len().div_ceil(bins);
        let (mut re, mut im) = (zeros(count * bins)?, zeros(count * bins)?);
        let mut fft = SimpleFft::new(2 * bins, Backend::Scalar);
        let (mut x, none) = (vec![0.0; 2 * bins], vec![0.0; 2 * bins]);
        let (mut zr, mut zi) = (vec![0.0; 2 * bins], vec![0.0; 2 * bins]);
        let mut unused = (vec![0.0; bins], vec![0.0; bins]);
        // the inverse isn't scaled
        let scale = 1.0 / (2 * bins) as f32;
        for (i, piece) in taps.chunks(bins).enumerate() {
            x.fill(0.0);
            for (x, t) in x.iter_mut().zip(piece) {
                *x = t * scale;
            }
            fft.fft(&x, &none, &mut zr, &mut zi);
            let at = i * bins..(i + 1) * bins;
            split(
                &zr,
                &zi,
                (&mut re[at.clone()], &mut im[at]),
                (&mut unused.0, &mut unused.1),
            );
        }
        Ok(Self {
            bins,
            count,
            re,
            im,
        })
    }

    fn part(&self, i: usize) -> Bins<'_> {
        let at = i * self.bins..(i + 1) * self.bins;
        Bins {
            re: &self.re[at.clone()],
            im: &self.im[at],
        }
    }
}

struct KernelChannel {
    // the first frames, last one first
    head: [f32; HEAD],
    near: Parts,
    far: Parts,
}

/// A recording, prepared for a convolver.
pub struct Kernel {
    channels: Vec<KernelChannel>,
    frames: usize,
}

impl std::fmt::Debug for Kernel {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Kernel({} x {})", self.channels.len(), self.frames)
    }
}

impl Kernel {
    /// Prepares `channels` (at least one, all as long as the first), as they
    /// are.
    pub fn new(channels: &[Vec<f32>]) -> Result<Self, NoMemory> {
        let frames = channels.first().map_or(0, Vec::len);
        let mut out = Vec::with_capacity(channels.len());
        for taps in channels {
            let mut head = [0.0; HEAD];
            for (h, t) in head.iter_mut().rev().zip(taps) {
                *h = *t;
            }
            let from = |a: usize, b: usize| &taps[a.min(taps.len())..b.min(taps.len())];
            out.push(KernelChannel {
                head,
                near: Parts::new(from(HEAD, FAR), SMALL)?,
                far: Parts::new(from(FAR, taps.len()), LARGE)?,
            });
        }
        Ok(Self {
            channels: out,
            frames,
        })
    }

    /// Its length in frames.
    pub fn frames(&self) -> usize {
        self.frames
    }

    fn channel(&self, c: usize) -> &KernelChannel {
        &self.channels[c % self.channels.len()]
    }

    fn far_parts(&self) -> usize {
        self.channels.first().map_or(0, |c| c.far.count)
    }
}

/// What one kernel makes of the input: the blocks that are being heard and
/// the one in the works. Per channel, one after the other.
struct Run {
    near: Vec<f32>,
    // the large block that is heard, and the next
    far: Vec<f32>,
    far_next: Vec<f32>,
    acc_re: Vec<f32>,
    acc_im: Vec<f32>,
    done: usize,
}

impl Run {
    fn new(channels: usize) -> Result<Self, NoMemory> {
        // pairs of channels share a transform, so an odd one has a partner
        let even = channels.next_multiple_of(2);
        Ok(Self {
            near: zeros(even * SMALL)?,
            far: zeros(even * LARGE)?,
            far_next: zeros(even * LARGE)?,
            acc_re: zeros(even * LARGE)?,
            acc_im: zeros(even * LARGE)?,
            done: 0,
        })
    }
}

/// How far a kernel that takes over is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Swap {
    None,
    /// Waits for a place in the large block where there is time to catch up.
    Waits,
    /// Makes the large block that is heard now.
    Current,
    /// Waits for the start of a small block.
    Near,
    /// Fades in, from this many frames after it was asked for.
    Fades(usize),
}

/// One reverb's convolution: what it has heard, and what comes of it.
pub struct Convolver {
    channels: usize,
    sr: f32,
    kernel: Arc<Kernel>,
    // the one that takes over, and the one that came while it did
    next: Option<Arc<Kernel>>,
    after: Option<Arc<Kernel>>,
    swap: Swap,
    // frames since the next one was asked for
    age: usize,
    // of the kernel, and of the next
    runs: [Run; 2],
    // frames since the last clear
    t: usize,
    // the last `HEAD` frames of each channel, twice in a row
    recent: Vec<f32>,
    // the input of the last blocks: three small, three large, per channel
    near_in: Vec<f32>,
    far_in: Vec<f32>,
    // spectra of past blocks, per channel; a ring of `NEAR_KEPT`/`far_kept`
    near_re: Vec<f32>,
    near_im: Vec<f32>,
    far_re: Vec<f32>,
    far_im: Vec<f32>,
    far_kept: usize,
    near_fft: SimpleFft,
    far_fft: SimpleFft,
    // room for a transform: in and out
    work: [Vec<f32>; 4],
    // `pre`: a ring of frames, what is heard, what is coming, the crossfade
    gap: Vec<f32>,
    gap_mask: usize,
    pre: usize,
    pre_next: usize,
    fade: f32,
    // the lowpass: `tone`, its step now and where it goes, how much of it
    tone: f32,
    coef: f32,
    coef_to: f32,
    dull: f32,
    low: [f32; MAX_VOICE_CHANNELS],
    // frames until the last sound that went in is over; 0 is asleep
    left: usize,
    // frames since something was heard to come in
    since: usize,
}

impl std::fmt::Debug for Convolver {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Convolver({:?}, {} left)", self.kernel, self.left)
    }
}

// the step of a one-pole lowpass at `hz`
fn onepole(hz: f32, sr: f32) -> f32 {
    1.0 - (-std::f32::consts::TAU * hz / sr).exp()
}

// a sum of products, eight at a time
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for ((s, a), b) in sums.iter_mut().zip(a).zip(b) {
            *s += a * b;
        }
    }
    sums.iter().sum()
}

// the block before number `n` and block `n - 1` of a ring of three, for two
// channels that share a transform; what came before the clear is silence
fn gather(ring: &[f32], bins: usize, pair: usize, n: usize, work: &mut [Vec<f32>; 4]) {
    let [re, im, ..] = work;
    for (c, out) in [re, im].into_iter().enumerate() {
        let from = (2 * pair + c) * 3 * bins;
        let out = &mut out[..2 * bins];
        for (half, out) in out.chunks_exact_mut(bins).enumerate() {
            match (n + half).checked_sub(2) {
                Some(block) if from < ring.len() => {
                    let at = from + block % 3 * bins;
                    out.copy_from_slice(&ring[at..at + bins]);
                }
                _ => out.fill(0.0),
            }
        }
    }
}

impl Convolver {
    /// One for frames of `channels` at `sr`, with room for the longest
    /// recording.
    pub fn new(kernel: Arc<Kernel>, channels: usize, sr: f32) -> Result<Self, NoMemory> {
        let channels = channels.clamp(1, MAX_VOICE_CHANNELS);
        let even = channels.next_multiple_of(2);
        let longest = ((LONGEST_S * sr) as usize).max(kernel.frames);
        // the parts of the longest, and the blocks between them and now
        let far_kept = longest.saturating_sub(FAR).div_ceil(LARGE) + 2;
        let gap = ((PRE_MS * sr / 1000.0).ceil() as usize + 2).next_power_of_two();
        let work = || zeros(2 * LARGE);
        Ok(Self {
            channels,
            sr,
            kernel,
            next: None,
            after: None,
            swap: Swap::None,
            age: 0,
            runs: [Run::new(channels)?, Run::new(channels)?],
            t: 0,
            recent: zeros(channels * 2 * HEAD)?,
            near_in: zeros(channels * 3 * SMALL)?,
            far_in: zeros(channels * 3 * LARGE)?,
            near_re: zeros(even * NEAR_KEPT * SMALL)?,
            near_im: zeros(even * NEAR_KEPT * SMALL)?,
            far_re: zeros(even * far_kept * LARGE)?,
            far_im: zeros(even * far_kept * LARGE)?,
            far_kept,
            near_fft: SimpleFft::new(2 * SMALL, Backend::Scalar),
            far_fft: SimpleFft::new(2 * LARGE, Backend::Scalar),
            work: [work()?, work()?, work()?, work()?],
            gap: zeros(channels * gap)?,
            gap_mask: gap - 1,
            pre: 0,
            pre_next: 0,
            fade: 1.0,
            tone: f32::NAN,
            coef: 1.0,
            coef_to: 1.0,
            dull: 0.0,
            low: [0.0; MAX_VOICE_CHANNELS],
            left: 0,
            since: 0,
        })
    }

    /// Whether what went in is still to be heard.
    pub fn ringing(&self) -> bool {
        self.left > 0
    }

    /// Forgets the sound; the next one starts on its settings.
    pub fn clear(&mut self) {
        // a kernel that was coming is there
        if let Some(k) = self.after.take().or(self.next.take()) {
            self.kernel = k;
        }
        self.next = None;
        self.swap = Swap::None;
        self.t = 0;
        self.recent.fill(0.0);
        for run in &mut self.runs {
            run.done = 0;
        }
        self.fade = 1.0;
        self.tone = f32::NAN;
        self.low = [0.0; MAX_VOICE_CHANNELS];
        self.left = 0;
        self.since = 0;
    }

    /// Another recording takes over, without a jump if something sounds. The
    /// ones it replaces are let go here: the command thread still holds every
    /// kernel that is in use, so nothing is freed.
    pub fn set_kernel(&mut self, kernel: Arc<Kernel>) {
        if !self.ringing() {
            (self.next, self.after) = (None, None);
            self.swap = Swap::None;
            self.kernel = kernel;
        } else if self.next.is_none() {
            self.next = Some(kernel);
            self.swap = Swap::Waits;
            self.age = 0;
        } else {
            self.after = Some(kernel);
        }
    }

    // the spectra of the small blocks that just ended, and the small block
    // of every kernel that is heard
    fn near_blocks(&mut self, block: usize) {
        let fades = matches!(self.swap, Swap::Fades(_));
        let kernels = [Some(&self.kernel), self.next.as_ref().filter(|_| fades)];
        for pair in 0..self.channels.div_ceil(2) {
            gather(&self.near_in, SMALL, pair, block, &mut self.work);
            let [re, im, zr, zi] = &mut self.work;
            let n = 2 * SMALL;
            self.near_fft
                .fft(&re[..n], &im[..n], &mut zr[..n], &mut zi[..n]);
            if block > 0 {
                let ring = NEAR_KEPT * SMALL;
                let at = 2 * pair * ring + (block - 1) % NEAR_KEPT * SMALL;
                let (ar, br) = self.near_re[at..].split_at_mut(ring);
                let (ai, bi) = self.near_im[at..].split_at_mut(ring);
                split(
                    &zr[..n],
                    &zi[..n],
                    (&mut ar[..SMALL], &mut ai[..SMALL]),
                    (&mut br[..SMALL], &mut bi[..SMALL]),
                );
            }
            for (run, kernel) in self.runs.iter_mut().zip(kernels) {
                let Some(kernel) = kernel else {
                    continue;
                };
                let mut acc = [[0.0f32; SMALL]; 4];
                let [ar, ai, br, bi] = &mut acc;
                for (c, (ar, ai)) in [(ar, ai), (br, bi)].into_iter().enumerate() {
                    let c = 2 * pair + c;
                    if c >= self.channels {
                        continue;
                    }
                    let parts = &kernel.channel(c).near;
                    for p in 0..parts.count.min(NEAR_PARTS).min(block) {
                        let at = (c * NEAR_KEPT + (block - 1 - p) % NEAR_KEPT) * SMALL;
                        let x = Bins {
                            re: &self.near_re[at..at + SMALL],
                            im: &self.near_im[at..at + SMALL],
                        };
                        add_product(ar, ai, x, parts.part(p));
                    }
                }
                let [ar, ai, br, bi] = &acc;
                join(
                    Bins { re: ar, im: ai },
                    Bins { re: br, im: bi },
                    &mut re[..n],
                    &mut im[..n],
                );
                self.near_fft
                    .ifft(&re[..n], &im[..n], &mut zr[..n], &mut zi[..n]);
                let out = &mut run.near[2 * pair * SMALL..2 * (pair + 1) * SMALL];
                out[..SMALL].copy_from_slice(&zr[SMALL..n]);
                out[SMALL..].copy_from_slice(&zi[SMALL..n]);
            }
        }
    }

    // the spectrum of the large block that ended, for one pair of channels
    fn far_spectrum(&mut self, pair: usize, block: usize) {
        gather(&self.far_in, LARGE, pair, block, &mut self.work);
        let [re, im, zr, zi] = &mut self.work;
        self.far_fft.fft(re, im, zr, zi);
        let ring = self.far_kept * LARGE;
        let at = 2 * pair * ring + (block - 1) % self.far_kept * LARGE;
        let (ar, br) = self.far_re[at..].split_at_mut(ring);
        let (ai, bi) = self.far_im[at..].split_at_mut(ring);
        split(
            zr,
            zi,
            (&mut ar[..LARGE], &mut ai[..LARGE]),
            (&mut br[..LARGE], &mut bi[..LARGE]),
        );
    }

    // product number `run.done` of large block `target`
    fn far_product(&mut self, which: usize, target: usize) {
        let kernel = match (which, &self.next) {
            (1, Some(k)) => k,
            _ => &self.kernel,
        };
        let run = &mut self.runs[which];
        let (c, p) = (run.done % self.channels, run.done / self.channels);
        run.done += 1;
        let acc = c * LARGE..(c + 1) * LARGE;
        let (re, im) = (&mut run.acc_re[acc.clone()], &mut run.acc_im[acc]);
        if p == 0 {
            re.fill(0.0);
            im.fill(0.0);
        }
        // part `p` is `p + 2` blocks long ago
        let Some(from) = target.checked_sub(p + 2) else {
            return;
        };
        let at = (c * self.far_kept + from % self.far_kept) * LARGE;
        let x = Bins {
            re: &self.far_re[at..at + LARGE],
            im: &self.far_im[at..at + LARGE],
        };
        add_product(re, im, x, kernel.channel(c).far.part(p));
    }

    // the sound of the products, for one pair of channels
    fn far_sound(&mut self, which: usize, pair: usize) {
        let [re, im, zr, zi] = &mut self.work;
        let run = &mut self.runs[which];
        if 2 * pair + 1 >= self.channels {
            let odd = (2 * pair + 1) * LARGE..(2 * pair + 2) * LARGE;
            run.acc_re[odd.clone()].fill(0.0);
            run.acc_im[odd].fill(0.0);
        }
        let at = |c: usize| (2 * pair + c) * LARGE..(2 * pair + c + 1) * LARGE;
        let bins = |c: usize| Bins {
            re: &run.acc_re[at(c)],
            im: &run.acc_im[at(c)],
        };
        join(bins(0), bins(1), re, im);
        self.far_fft.ifft(re, im, zr, zi);
        run.far_next[at(0)].copy_from_slice(&zr[LARGE..]);
        run.far_next[at(1)].copy_from_slice(&zi[LARGE..]);
    }

    // the large blocks' share of this frame
    fn far_work(&mut self, pos: usize, block: usize) {
        let pairs = self.channels.div_ceil(2);
        if pos < pairs && block > 0 {
            self.far_spectrum(pos, block);
        }
        for which in 0..2 {
            let kernel = match which {
                0 => Some(&self.kernel),
                _ => self.next.as_ref(),
            };
            let Some(all) = kernel.map(|k| k.far_parts() * self.channels) else {
                continue;
            };
            if which == 1 {
                match self.swap {
                    Swap::Waits if (WORK_FROM..LAST_START).contains(&pos) => {
                        self.swap = Swap::Current;
                        self.runs[1].done = 0;
                    }
                    Swap::Waits => continue,
                    _ => {}
                }
                if self.swap == Swap::Current {
                    for _ in 0..CATCH_UP {
                        if self.runs[1].done < all {
                            self.far_product(1, block);
                        }
                    }
                    // its transforms have frames of their own
                    if self.runs[1].done >= all {
                        let pair = self.runs[1].done - all;
                        if pair < pairs && all > 0 {
                            self.far_sound(1, pair);
                            self.runs[1].done += 1;
                        } else {
                            let run = &mut self.runs[1];
                            std::mem::swap(&mut run.far, &mut run.far_next);
                            run.done = 0;
                            self.swap = Swap::Near;
                        }
                    }
                    continue;
                }
            }
            if all == 0 {
                continue;
            }
            // the block after this one, evenly
            if (WORK_FROM..=WORK_TO).contains(&pos) {
                let due = (all * (pos - WORK_FROM + 1)).div_ceil(WORK_TO - WORK_FROM + 1);
                for _ in 0..CATCH_UP {
                    if self.runs[which].done < due {
                        self.far_product(which, block + 1);
                    }
                }
            } else if let Some(i) = pos.checked_sub(WORK_TO + 1)
                && i / 2 < pairs
                && i % 2 == which
            {
                self.far_sound(which, i / 2);
            }
        }
    }

    // one frame through the recordings, in place
    fn convolve(&mut self, frame: &mut [f32]) {
        let (t, channels) = (self.t, self.channels);
        let (near_at, near_block) = (t % SMALL, t / SMALL);
        let (far_at, far_block) = (t % LARGE, t / LARGE);
        if far_at == 0 {
            for run in &mut self.runs {
                std::mem::swap(&mut run.far, &mut run.far_next);
                run.done = 0;
            }
        }
        self.far_work(far_at, far_block);
        if near_at == 0 {
            if self.swap == Swap::Near {
                self.swap = Swap::Fades(self.age);
            }
            self.near_blocks(near_block);
        }

        // the frame joins what was heard
        let head_at = t % HEAD;
        for (c, x) in frame.iter().enumerate() {
            let at = c * 2 * HEAD + head_at;
            self.recent[at] = *x;
            self.recent[at + HEAD] = *x;
            self.near_in[(c * 3 + near_block % 3) * SMALL + near_at] = *x;
            self.far_in[(c * 3 + far_block % 3) * LARGE + far_at] = *x;
        }

        let share = match self.swap {
            Swap::Fades(from) => {
                let left = (SWAP_S * self.sr - from as f32).max(1.0);
                ((self.age - from + 1) as f32 / left).min(1.0)
            }
            _ => 0.0,
        };
        for (c, y) in frame.iter_mut().enumerate().take(channels) {
            let at = c * 2 * HEAD + head_at + 1;
            let recent = &self.recent[at..at + HEAD];
            let sound = |kernel: &Kernel, run: &Run| {
                let mut y = dot(&kernel.channel(c).head, recent) + run.near[c * SMALL + near_at];
                if kernel.far_parts() > 0 && far_block >= 2 {
                    y += run.far[c * LARGE + far_at];
                }
                y
            };
            *y = sound(&self.kernel, &self.runs[0]);
            if share > 0.0
                && let Some(next) = &self.next
            {
                *y += share * (sound(next, &self.runs[1]) - *y);
            }
        }
        self.age += 1;
        // not among the transforms at the end of a large block: a run's turn is
        // by its place, and here the two change places
        if share >= 1.0
            && far_at <= WORK_TO
            && let Some(next) = self.next.take()
        {
            self.kernel = next;
            self.runs.swap(0, 1);
            self.next = self.after.take();
            self.age = 0;
            self.swap = match self.next {
                Some(_) => Swap::Waits,
                None => Swap::None,
            };
        }
        self.t += 1;
    }

    /// Turns a dry frame into the wet one. `tone` is in Hz, `pre` in ms.
    pub fn run(&mut self, tone: f32, pre: f32, frame: &mut [f32], ctx: &FxCtx) {
        let n = frame.len().min(self.channels);
        if n < self.channels || ctx.sr != self.sr {
            return frame.fill(0.0);
        }
        let mut level = 0.0f32;
        for x in frame.iter_mut() {
            if !x.is_finite() || x.abs() < TINY {
                *x = 0.0;
            }
            level = level.max(x.abs());
        }
        if self.left == 0 && level == 0.0 {
            return;
        }
        let pre = ((pre * self.sr / 1000.0).round() as usize).min(self.gap_mask);
        let dull = if tone >= 20_000.0 { 0.0 } else { 1.0 };
        if self.tone.is_nan() {
            // a new (or silent) space starts on its settings
            (self.pre, self.pre_next) = (pre, pre);
            (self.tone, self.dull) = (tone, dull);
            self.coef_to = onepole(tone, self.sr);
            self.coef = self.coef_to;
        }
        if level >= HEARD || self.left == 0 {
            self.since = 0;
        }
        // on every frame: a longer recording or gap may come while it rings
        let longest = |k: &Option<Arc<Kernel>>| k.as_ref().map_or(0, |k| k.frames);
        let rings = 1
            + self.pre.max(self.pre_next).max(pre)
            + self
                .kernel
                .frames
                .max(longest(&self.next))
                .max(longest(&self.after));
        self.left = self.left.max(rings.saturating_sub(self.since));
        self.since += 1;

        // the gap
        if self.fade >= 1.0 && pre != self.pre {
            (self.pre_next, self.fade) = (pre, 0.0);
        }
        if self.fade < 1.0 {
            self.fade = (self.fade + 1.0 / (PRE_FADE_S * self.sr)).min(1.0);
        }
        let (t, mask, channels) = (self.t, self.gap_mask, self.channels);
        for (c, x) in frame[..n].iter_mut().enumerate() {
            self.gap[(t & mask) * channels + c] = *x;
            let gap = &self.gap;
            let back = |k: usize| match k <= t {
                true => gap[((t - k) & mask) * channels + c],
                false => 0.0,
            };
            *x = back(self.pre);
            if self.pre != self.pre_next {
                *x += self.fade * (back(self.pre_next) - *x);
            }
        }
        if self.fade >= 1.0 {
            self.pre = self.pre_next;
        }

        self.convolve(&mut frame[..n]);

        // the highs
        let step = 1.0 / (SMOOTH_S * self.sr);
        let toward = |now: f32, to: f32| match (to - now).abs() <= 1e-4 {
            true => to,
            false => now + step * (to - now),
        };
        if tone != self.tone {
            self.tone = tone;
            self.coef_to = onepole(tone, self.sr);
        }
        self.coef = toward(self.coef, self.coef_to);
        self.dull = toward(self.dull, dull);
        for (x, low) in frame[..n].iter_mut().zip(&mut self.low) {
            *low += self.coef * (*x - *low);
            if low.abs() < TINY {
                *low = 0.0;
            }
            *x += self.dull * (*low - *x);
        }
        frame[n..].fill(0.0);

        self.left -= 1;
        if self.left == 0 {
            self.clear();
        }
    }
}
