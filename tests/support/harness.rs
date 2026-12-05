//! Shared rendering, test-signal and analysis helpers for the baseline tests.

#![allow(dead_code)]

use cabinet_dsp::audiounit::AudioUnit;
use cabinet_dsp::buffer::BufferVec;
use cabinet_dsp::MAX_BUFFER_SIZE;

/// Deterministic xorshift generator, so test signals never depend on a library.
pub struct XorShift(pub u64);

impl XorShift {
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// Uniform value in -1...1.
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32 / (1u64 << 23) as f32) - 1.0
    }
}

/// The test signals fed to nodes that have inputs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stimulus {
    Impulse,
    Noise,
    Sweep,
}

impl Stimulus {
    pub const ALL: [Stimulus; 3] = [Stimulus::Impulse, Stimulus::Noise, Stimulus::Sweep];

    pub fn name(self) -> &'static str {
        match self {
            Stimulus::Impulse => "impulse",
            Stimulus::Noise => "noise",
            Stimulus::Sweep => "sweep",
        }
    }
}

/// Build `channels` channels of `samples` samples of the stimulus.
/// Channels differ from each other so stereo handling is exercised.
pub fn stimulus(kind: Stimulus, channels: usize, samples: usize, sample_rate: f64) -> Vec<Vec<f32>> {
    let mut out = Vec::with_capacity(channels);
    for channel in 0..channels {
        let mut data = vec![0.0f32; samples];
        match kind {
            Stimulus::Impulse => {
                if let Some(first) = data.get_mut(channel.min(samples.saturating_sub(1))) {
                    *first = 1.0;
                }
            }
            Stimulus::Noise => {
                // Noise burst in the first half, silence after, so tails are captured.
                let mut rnd = XorShift(0x9E37_79B9_7F4A_7C15 ^ ((channel as u64 + 1) * 0x1000_0001));
                for value in data.iter_mut().take(samples / 2) {
                    *value = rnd.next_f32() * 0.5;
                }
            }
            Stimulus::Sweep => {
                // Logarithmic sine sweep 20 Hz to 20 kHz across the whole length.
                let f0 = 20.0f64;
                let f1 = 20_000.0f64.min(sample_rate * 0.45);
                let duration = samples as f64 / sample_rate;
                let k = (f1 / f0).ln();
                for (i, value) in data.iter_mut().enumerate() {
                    let t = i as f64 / sample_rate;
                    let phase = core::f64::consts::TAU * f0 * duration / k
                        * ((t / duration * k).exp() - 1.0)
                        + channel as f64 * 0.7;
                    *value = (phase.sin() * 0.5) as f32;
                }
            }
        }
        out.push(data);
    }
    out
}

/// Prepare a unit for a render: sample rate, reset, preallocation.
pub fn prepare(unit: &mut dyn AudioUnit, sample_rate: f64) {
    unit.set_sample_rate(sample_rate);
    unit.reset();
    unit.allocate();
}

/// Render `samples` samples through the block (`process`) path in blocks of `block` samples.
/// `input` must have one channel per unit input; it is zero-extended if shorter than `samples`.
pub fn render_block(
    unit: &mut dyn AudioUnit,
    input: &[Vec<f32>],
    samples: usize,
    block: usize,
) -> Vec<Vec<f32>> {
    assert_eq!(unit.inputs(), input.len());
    assert!(block >= 1 && block <= MAX_BUFFER_SIZE);
    let outputs = unit.outputs();
    let mut out: Vec<Vec<f32>> = (0..outputs).map(|_| Vec::with_capacity(samples)).collect();
    let mut input_buffer = BufferVec::new(input.len());
    let mut output_buffer = BufferVec::new(outputs);
    let mut i = 0;
    while i < samples {
        let n = (samples - i).min(block);
        for (channel, data) in input.iter().enumerate() {
            for j in 0..n {
                let value = data.get(i + j).copied().unwrap_or(0.0);
                input_buffer.set_f32(channel, j, value);
            }
        }
        unit.process(n, &input_buffer.buffer_ref(), &mut output_buffer.buffer_mut());
        for (channel, data) in out.iter_mut().enumerate() {
            data.extend_from_slice(&output_buffer.channel_f32(channel)[0..n]);
        }
        i += n;
    }
    out
}

/// Render `samples` samples through the sample-by-sample (`tick`) path.
pub fn render_tick(unit: &mut dyn AudioUnit, input: &[Vec<f32>], samples: usize) -> Vec<Vec<f32>> {
    assert_eq!(unit.inputs(), input.len());
    let outputs = unit.outputs();
    let mut out: Vec<Vec<f32>> = (0..outputs).map(|_| Vec::with_capacity(samples)).collect();
    let mut frame_in = vec![0.0f32; input.len()];
    let mut frame_out = vec![0.0f32; outputs];
    for i in 0..samples {
        for (channel, data) in input.iter().enumerate() {
            frame_in[channel] = data.get(i).copied().unwrap_or(0.0);
        }
        unit.tick(&frame_in, &mut frame_out);
        for (channel, data) in out.iter_mut().enumerate() {
            data.push(frame_out[channel]);
        }
    }
    out
}

/// FNV-1a hash over the bit patterns of all samples, channel after channel.
pub fn hash_channels(channels: &[Vec<f32>]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for channel in channels {
        for value in channel {
            for byte in value.to_bits().to_le_bytes() {
                hash ^= byte as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

/// Summary statistics of a render.
#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub peak: f64,
    pub rms: f64,
    pub non_finite: usize,
    pub subnormal: usize,
}

pub fn stats(channels: &[Vec<f32>]) -> Stats {
    let mut peak = 0.0f64;
    let mut sum = 0.0f64;
    let mut count = 0usize;
    let mut non_finite = 0usize;
    let mut subnormal = 0usize;
    for channel in channels {
        for &value in channel {
            if !value.is_finite() {
                non_finite += 1;
                continue;
            }
            if value.is_subnormal() {
                subnormal += 1;
            }
            let v = value as f64;
            peak = peak.max(v.abs());
            sum += v * v;
            count += 1;
        }
    }
    let rms = if count > 0 { (sum / count as f64).sqrt() } else { 0.0 };
    Stats {
        peak,
        rms,
        non_finite,
        subnormal,
    }
}

/// Largest absolute difference between two renders, or `None` if their shapes differ.
pub fn max_abs_diff(a: &[Vec<f32>], b: &[Vec<f32>]) -> Option<f64> {
    if a.len() != b.len() {
        return None;
    }
    let mut worst = 0.0f64;
    for (x, y) in a.iter().zip(b.iter()) {
        if x.len() != y.len() {
            return None;
        }
        for (p, q) in x.iter().zip(y.iter()) {
            if p.to_bits() == q.to_bits() {
                continue;
            }
            if !p.is_finite() || !q.is_finite() {
                return Some(f64::INFINITY);
            }
            worst = worst.max((*p as f64 - *q as f64).abs());
        }
    }
    Some(worst)
}

/// Convert an amplitude ratio to decibels. Zero maps to -infinity.
pub fn db(x: f64) -> f64 {
    if x <= 0.0 { f64::NEG_INFINITY } else { 20.0 * x.log10() }
}

/// Zeroth-order modified Bessel function of the first kind.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let half = x * 0.5;
    for k in 1..200 {
        term *= (half / k as f64) * (half / k as f64);
        sum += term;
        if term < sum * 1.0e-18 {
            break;
        }
    }
    sum
}

/// Kaiser window of the given length and beta.
pub fn kaiser(length: usize, beta: f64) -> Vec<f64> {
    let denominator = bessel_i0(beta);
    let m = (length - 1) as f64;
    (0..length)
        .map(|i| {
            let r = 2.0 * i as f64 / m - 1.0;
            bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / denominator
        })
        .collect()
}

/// In-place radix-2 complex FFT in f64. `re.len()` must be a power of two.
pub fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -core::f64::consts::TAU / len as f64;
        let (w_im, w_re) = angle.sin_cos();
        let mut start = 0;
        while start < n {
            let mut cur_re = 1.0;
            let mut cur_im = 0.0;
            for k in 0..len / 2 {
                let a = start + k;
                let b = a + len / 2;
                let t_re = re[b] * cur_re - im[b] * cur_im;
                let t_im = re[b] * cur_im + im[b] * cur_re;
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                let next_re = cur_re * w_re - cur_im * w_im;
                cur_im = cur_re * w_im + cur_im * w_re;
                cur_re = next_re;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Kaiser-windowed magnitude spectrum of `signal` (length must be a power of two).
/// Magnitudes are scaled so that a full-scale sine reads 1.0 at its peak bin.
/// With beta 20 the window sidelobes are below -150 dB and the main lobe is about
/// 7 bins wide on each side.
pub fn spectrum(signal: &[f32], beta: f64) -> Vec<f64> {
    let n = signal.len();
    let window = kaiser(n, beta);
    let gain: f64 = window.iter().sum::<f64>() * 0.5;
    let mut re: Vec<f64> = signal
        .iter()
        .zip(window.iter())
        .map(|(s, w)| *s as f64 * w)
        .collect();
    let mut im = vec![0.0f64; n];
    fft(&mut re, &mut im);
    (0..n / 2 + 1)
        .map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt() / gain)
        .collect()
}

/// Complex response of an impulse response at one frequency (direct DFT).
/// Returns (real, imaginary).
pub fn dft_at(impulse_response: &[f32], frequency: f64, sample_rate: f64) -> (f64, f64) {
    let w = core::f64::consts::TAU * frequency / sample_rate;
    let mut re = 0.0;
    let mut im = 0.0;
    for (i, value) in impulse_response.iter().enumerate() {
        let (s, c) = (w * i as f64).sin_cos();
        re += *value as f64 * c;
        im -= *value as f64 * s;
    }
    (re, im)
}

/// `count` logarithmically spaced frequencies from `low` to `high` inclusive.
pub fn log_frequencies(low: f64, high: f64, count: usize) -> Vec<f64> {
    (0..count)
        .map(|i| low * (high / low).powf(i as f64 / (count - 1) as f64))
        .collect()
}

/// Root of the repository.
pub fn repo_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Directory for uncommitted measurement output. `MEASURE_DIR` overrides the default.
pub fn measure_dir() -> std::path::PathBuf {
    let dir = match std::env::var("MEASURE_DIR") {
        Ok(dir) => std::path::PathBuf::from(dir),
        Err(_) => repo_root().join("__measure").join("adhoc"),
    };
    std::fs::create_dir_all(&dir).expect("measurement directory can be created");
    dir
}
