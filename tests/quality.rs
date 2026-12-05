//! Audio-quality probes. Each probe produces numbers, written to `quality.tsv`
//! in the measurement directory. Nothing here asserts a quality level at baseline;
//! later phases turn the recorded numbers into enforced targets.

#![allow(clippy::precedence, clippy::type_complexity)]

#[path = "support/harness.rs"]
mod harness;
#[path = "support/registry.rs"]
mod registry;

use cabinet_dsp::audiounit::AudioUnit;
use cabinet_dsp::prelude32::*;
use harness::*;
use std::fmt::Write as _;
use std::sync::Mutex;

/// Rows collected by all probes: (probe, case, metric, value, unit).
static ROWS: Mutex<Vec<(String, String, String, f64, &'static str)>> = Mutex::new(Vec::new());

fn record(probe: &str, case: &str, metric: &str, value: f64, unit: &'static str) {
    ROWS.lock()
        .expect("rows lock")
        .push((probe.to_string(), case.to_string(), metric.to_string(), value, unit));
}

fn flush(probe: &str) {
    let rows = ROWS.lock().expect("rows lock");
    let mut text = String::from("probe\tcase\tmetric\tvalue\tunit\n");
    for (p, case, metric, value, unit) in rows.iter().filter(|r| r.0 == probe) {
        let _ = writeln!(text, "{p}\t{case}\t{metric}\t{value:.4}\t{unit}");
        println!("{p:12} {case:44} {metric:22} {value:12.3} {unit}");
    }
    let path = measure_dir().join(format!("quality_{probe}.tsv"));
    std::fs::write(path, text).expect("quality table written");
}

const SR: f64 = 44_100.0;
const N: usize = 32_768;
const SKIP: usize = 8_192;
const BETA: f64 = 20.0;
const LOBE: usize = 12;

/// Render a generator and return `N` samples of channel 0 after discarding `SKIP` samples.
fn steady(unit: &mut dyn AudioUnit, sample_rate: f64, block: usize) -> Vec<f32> {
    prepare(unit, sample_rate);
    let out = render_block(unit, &[], SKIP + N, block);
    out[0][SKIP..].to_vec()
}

fn steady_tick(unit: &mut dyn AudioUnit, sample_rate: f64) -> Vec<f32> {
    prepare(unit, sample_rate);
    let out = render_tick(unit, &[], SKIP + N);
    out[0][SKIP..].to_vec()
}

/// Residual RMS after removing the best-fit sine at `frequency` plus DC.
/// Returns (fit amplitude, residual rms).
fn sine_fit(signal: &[f32], frequency: f64, sample_rate: f64) -> (f64, f64) {
    let w = core::f64::consts::TAU * frequency / sample_rate;
    // Normal equations for basis [sin, cos, 1].
    let mut ata = [[0.0f64; 3]; 3];
    let mut atb = [0.0f64; 3];
    for (i, value) in signal.iter().enumerate() {
        let (s, c) = (w * i as f64).sin_cos();
        let basis = [s, c, 1.0];
        for r in 0..3 {
            atb[r] += basis[r] * *value as f64;
            for k in 0..3 {
                ata[r][k] += basis[r] * basis[k];
            }
        }
    }
    // Gaussian elimination with partial pivoting.
    let mut m = [[0.0f64; 4]; 3];
    for r in 0..3 {
        m[r][..3].copy_from_slice(&ata[r]);
        m[r][3] = atb[r];
    }
    for col in 0..3 {
        let mut pivot = col;
        for r in col + 1..3 {
            if m[r][col].abs() > m[pivot][col].abs() {
                pivot = r;
            }
        }
        m.swap(col, pivot);
        if m[col][col].abs() < 1.0e-30 {
            return (0.0, f64::NAN);
        }
        for r in 0..3 {
            if r != col {
                let factor = m[r][col] / m[col][col];
                for k in col..4 {
                    m[r][k] -= factor * m[col][k];
                }
            }
        }
    }
    let a = m[0][3] / m[0][0];
    let b = m[1][3] / m[1][1];
    let c = m[2][3] / m[2][2];
    let mut residual = 0.0f64;
    for (i, value) in signal.iter().enumerate() {
        let (s, co) = (w * i as f64).sin_cos();
        let e = *value as f64 - (a * s + b * co + c);
        residual += e * e;
    }
    ((a * a + b * b).sqrt(), (residual / signal.len() as f64).sqrt())
}

/// Signal-to-noise-and-distortion ratio in dB of a nominal sine. The frequency is refined
/// around the nominal value because rate conversion ratios are not exact in `f32`.
fn sinad(signal: &[f32], nominal: f64, sample_rate: f64) -> f64 {
    let eval = |f: f64| {
        let (amplitude, residual) = sine_fit(signal, f, sample_rate);
        if residual <= 0.0 {
            f64::INFINITY
        } else {
            db(amplitude * core::f64::consts::FRAC_1_SQRT_2 / residual)
        }
    };
    let mut low = nominal - 0.5;
    let mut high = nominal + 0.5;
    for _ in 0..50 {
        let a = low + (high - low) / 3.0;
        let b = high - (high - low) / 3.0;
        if eval(a) < eval(b) {
            low = a;
        } else {
            high = b;
        }
    }
    eval((low + high) * 0.5).max(eval(nominal))
}

/// Level, relative to the fundamental, of the strongest spectral component that is neither
/// the fundamental nor one of its harmonics below Nyquist. This is the aliasing level for a
/// periodic oscillator. Also returns the strongest component other than the fundamental.
fn alias_level(signal: &[f32], f0: f64, sample_rate: f64) -> (f64, f64) {
    let spec = spectrum(signal, BETA);
    let bin_hz = sample_rate / signal.len() as f64;
    let bins = spec.len();
    let mut harmonic = vec![false; bins];
    let mut fundamental = vec![false; bins];
    for flag in harmonic.iter_mut().take(LOBE + 1) {
        *flag = true; // DC
    }
    let mut k = 1usize;
    loop {
        let f = f0 * k as f64;
        if f >= sample_rate * 0.5 {
            break;
        }
        let centre = (f / bin_hz).round() as isize;
        for b in centre - LOBE as isize..=centre + LOBE as isize {
            if b >= 0 && (b as usize) < bins {
                harmonic[b as usize] = true;
                if k == 1 {
                    fundamental[b as usize] = true;
                }
            }
        }
        k += 1;
    }
    let mut a1 = 0.0f64;
    let mut worst_alias = 0.0f64;
    let mut worst_other = 0.0f64;
    for (i, value) in spec.iter().enumerate() {
        if fundamental[i] {
            a1 = a1.max(*value);
        } else if i > LOBE {
            worst_other = worst_other.max(*value);
        }
        if !harmonic[i] {
            worst_alias = worst_alias.max(*value);
        }
    }
    (db(worst_alias / a1), db(worst_other / a1))
}

#[test]
fn probe_oscillators() {
    let oscillators: Vec<(&str, fn(f32) -> Box<dyn AudioUnit>)> = vec![
        ("sine_hz", |f| Box::new(sine_hz(f))),
        ("saw_hz", |f| Box::new(saw_hz(f))),
        ("square_hz", |f| Box::new(square_hz(f))),
        ("triangle_hz", |f| Box::new(triangle_hz(f))),
        ("organ_hz", |f| Box::new(organ_hz(f))),
        ("soft_saw_hz", |f| Box::new(soft_saw_hz(f))),
        ("hammond_hz", |f| Box::new(hammond_hz(f))),
        ("pulse(0.5)", |f| Box::new(dc((f, 0.5)) >> pulse())),
        ("poly_saw_hz", |f| Box::new(poly_saw_hz(f))),
        ("poly_square_hz", |f| Box::new(poly_square_hz(f))),
        ("poly_pulse_hz(0.3)", |f| Box::new(poly_pulse_hz(f, 0.3))),
        ("dsf_saw_r(0.5)", |f| Box::new(dc(f) >> dsf_saw_r(0.5))),
        ("dsf_square_r(0.5)", |f| Box::new(dc(f) >> dsf_square_r(0.5))),
    ];
    // Prime-valued fundamentals so aliased partials never land on a harmonic.
    for f0 in [997.0f32, 1999.0, 4999.0, 9973.0] {
        for (name, make) in &oscillators {
            let case = format!("{name} @ {f0} Hz");
            let mut unit = make(f0);
            let block = steady(unit.as_mut(), SR, 64);
            let (alias, _) = alias_level(&block, f0 as f64, SR);
            record("oscillator", &case, "alias_block", alias, "dBc");
            let tick = steady_tick(unit.as_mut(), SR);
            let (alias_tick, _) = alias_level(&tick, f0 as f64, SR);
            record("oscillator", &case, "alias_tick", alias_tick, "dBc");
        }
    }
    // Sine purity: everything that is not the fundamental.
    for f0 in [997.0f32, 9973.0, 19997.0] {
        let case = format!("sine_hz @ {f0} Hz");
        let mut unit = sine_hz(f0);
        let block = steady(&mut unit, SR, 64);
        record("oscillator", &case, "sinad_block", sinad(&block, f0 as f64, SR), "dB");
        let tick = steady_tick(&mut unit, SR);
        record("oscillator", &case, "sinad_tick", sinad(&tick, f0 as f64, SR), "dB");
    }
    flush("oscillator");
}

#[test]
fn probe_nonlinear_aliasing() {
    let cases: Vec<(&str, Box<dyn AudioUnit>)> = vec![
        ("tanh(4x)", Box::new(sine_hz(4999.0) >> shape(Tanh(4.0)))),
        (
            "oversample(tanh(4x))",
            Box::new(sine_hz(4999.0) >> oversample(shape(Tanh(4.0)))),
        ),
        ("clip(4x)", Box::new(sine_hz(4999.0) * 4.0 >> clip())),
        (
            "oversample(clip(4x))",
            Box::new(sine_hz(4999.0) * 4.0 >> oversample(clip())),
        ),
        ("crush(8)", Box::new(sine_hz(4999.0) >> shape(Crush(8.0)))),
    ];
    for (name, mut unit) in cases {
        let signal = steady(unit.as_mut(), SR, 64);
        let (alias, _) = alias_level(&signal, 4999.0, SR);
        record("nonlinear", name, "alias", alias, "dBc");
    }
    flush("nonlinear");
}

/// Impulse response of a one-input node, channel 0.
fn impulse_response(unit: &mut dyn AudioUnit, sample_rate: f64, length: usize) -> Vec<f32> {
    prepare(unit, sample_rate);
    let mut input = vec![0.0f32; length];
    input[0] = 1.0;
    let inputs = vec![input; unit.inputs()];
    render_block(unit, &inputs, length, 64).swap_remove(0)
}

#[test]
fn probe_filter_response() {
    let filters: Vec<(&str, Box<dyn AudioUnit>)> = vec![
        ("lowpass_hz(1000, 1)", Box::new(lowpass_hz(1000.0, 1.0))),
        ("lowpass_hz(10000, 0.707)", Box::new(lowpass_hz(10000.0, 0.707))),
        ("highpass_hz(1000, 1)", Box::new(highpass_hz(1000.0, 1.0))),
        ("bandpass_hz(1000, 1)", Box::new(bandpass_hz(1000.0, 1.0))),
        ("notch_hz(1000, 1)", Box::new(notch_hz(1000.0, 1.0))),
        ("peak_hz(1000, 1)", Box::new(peak_hz(1000.0, 1.0))),
        ("allpass_hz(1000, 1)", Box::new(allpass_hz(1000.0, 1.0))),
        ("bell_hz(1000, 1, 2)", Box::new(bell_hz(1000.0, 1.0, 2.0))),
        ("bell_hz(10000, 1, 4)", Box::new(bell_hz(10000.0, 1.0, 4.0))),
        ("lowshelf_hz(1000, 1, 2)", Box::new(lowshelf_hz(1000.0, 1.0, 2.0))),
        ("highshelf_hz(1000, 1, 2)", Box::new(highshelf_hz(1000.0, 1.0, 2.0))),
        ("butterpass_hz(1000)", Box::new(butterpass_hz(1000.0))),
        ("lowpole_hz(1000)", Box::new(lowpole_hz(1000.0))),
        ("highpole_hz(1000)", Box::new(highpole_hz(1000.0))),
        ("resonator_hz(1000, 100)", Box::new(resonator_hz(1000.0, 100.0))),
        ("biquad(custom)", Box::new(biquad(-1.6, 0.8, 0.05, 0.1, 0.05))),
        ("dcblock_hz(10)", Box::new(dcblock_hz(10.0))),
        ("pinkpass", Box::new(pinkpass())),
        ("fir3(0.5)", Box::new(fir3(0.5))),
        ("morph_hz(1000, 1, 0.2)", Box::new(morph_hz(1000.0, 1.0, 0.2))),
        ("lowrez_hz(1000, 0.5)", Box::new(lowrez_hz(1000.0, 0.5))),
        ("moog_hz(1000, 0.5)", Box::new(moog_hz(1000.0, 0.5))),
    ];
    for (name, mut unit) in filters {
        // A small impulse keeps nonlinear filters in their linear region.
        prepare(unit.as_mut(), SR);
        let mut input = vec![0.0f32; 65_536];
        input[0] = 1.0e-3;
        let ir: Vec<f32> = render_block(unit.as_mut(), &[input], 65_536, 64)
            .swap_remove(0)
            .iter()
            .map(|x| x * 1.0e3)
            .collect();
        let mut worst = 0.0f64;
        let mut reported = 0usize;
        for frequency in log_frequencies(20.0, SR * 0.4, 64) {
            let Some(analytic) = unit.response(0, frequency) else {
                continue;
            };
            let analytic_db = db(analytic.norm());
            if analytic_db < -80.0 {
                continue;
            }
            reported += 1;
            let (re, im) = dft_at(&ir, frequency, SR);
            let measured_db = db((re * re + im * im).sqrt());
            worst = worst.max((measured_db - analytic_db).abs());
        }
        if reported == 0 {
            record("filter", name, "analytic_response", f64::NAN, "none reported");
        } else {
            record("filter", name, "max_error_vs_analytic", worst, "dB");
        }
    }

    // Frequency warping near Nyquist: a +12 dB bell at 10 kHz, compared with the analog
    // (RBJ-style) prototype it is meant to model.
    let mut bell = bell_hz(10_000.0, 1.0, 4.0);
    let ir = impulse_response(&mut bell, SR, 8192);
    for frequency in [10_000.0f64, 15_000.0, 18_000.0, 20_000.0] {
        let (re, im) = dft_at(&ir, frequency, SR);
        let measured = db((re * re + im * im).sqrt());
        let a = 2.0f64; // sqrt of amplitude gain 4
        let q = 1.0f64;
        let w = frequency / 10_000.0;
        // H(s) = (s^2 + s A/Q + 1) / (s^2 + s/(A Q) + 1), s = j w
        let num = ((1.0 - w * w).powi(2) + (w * a / q).powi(2)).sqrt();
        let den = ((1.0 - w * w).powi(2) + (w / (a * q)).powi(2)).sqrt();
        let analog = db(num / den);
        let case = format!("bell_hz(10000, 1, 4) @ {frequency} Hz");
        record("filter", &case, "measured", measured, "dB");
        record("filter", &case, "minus_analog_prototype", measured - analog, "dB");
    }
    flush("filter");
}

#[test]
fn probe_filter_modulation_stability() {
    // White noise in, cutoff jumping to a new random value every sample, high resonance.
    let filters: Vec<(&str, Box<dyn AudioUnit>, f32)> = vec![
        ("lowpass (svf)", Box::new(lowpass()), 10.0),
        ("bandpass (svf)", Box::new(bandpass()), 10.0),
        ("moog", Box::new(moog()), 0.95),
        ("lowrez", Box::new(lowrez()), 0.95),
        ("bandrez", Box::new(bandrez()), 0.95),
        ("resonator", Box::new(resonator()), 50.0),
        ("dlowpass(tanh)", Box::new(dlowpass(Tanh(1.0))), 10.0),
        ("flowpass(tanh)", Box::new(flowpass(Tanh(1.0))), 10.0),
    ];
    let samples = 88_200;
    for (name, mut unit, q) in filters {
        let mut rnd = XorShift(0x1234_5678_9abc_def1);
        let audio: Vec<f32> = (0..samples).map(|_| rnd.next_f32() * 0.5).collect();
        let cutoff: Vec<f32> = (0..samples)
            .map(|_| 20.0 * 1000.0f32.powf(rnd.next_f32() * 0.5 + 0.5))
            .collect();
        let resonance = vec![q; samples];
        prepare(unit.as_mut(), SR);
        let out = render_block(unit.as_mut(), &[audio, cutoff, resonance], samples, 64);
        let s = stats(&out);
        record("modulation", name, "peak_out_for_-6dBFS_in", db(s.peak), "dBFS");
        record("modulation", name, "non_finite_samples", s.non_finite as f64, "samples");
    }
    flush("modulation");
}

#[test]
fn probe_oversampler() {
    let mut unit = oversample(pass());
    let ir = impulse_response(&mut unit, SR, 4096);
    let mut ripple = 0.0f64;
    for frequency in log_frequencies(20.0, 16_000.0, 200) {
        let (re, im) = dft_at(&ir, frequency, SR);
        ripple = ripple.max(db((re * re + im * im).sqrt()).abs());
    }
    record("oversample", "oversample(pass())", "max_deviation_20Hz-16kHz", ripple, "dB");
    for frequency in [18_000.0f64, 20_000.0, 21_000.0] {
        let (re, im) = dft_at(&ir, frequency, SR);
        record(
            "oversample",
            "oversample(pass())",
            &format!("gain_at_{frequency}Hz"),
            db((re * re + im * im).sqrt()),
            "dB",
        );
    }
    let peak_index = ir
        .iter()
        .enumerate()
        .fold((0usize, 0.0f32), |best, (i, v)| if v.abs() > best.1 { (i, v.abs()) } else { best })
        .0;
    record("oversample", "oversample(pass())", "impulse_peak_index", peak_index as f64, "samples");
    record(
        "oversample",
        "oversample(pass())",
        "reported_latency",
        unit.latency().unwrap_or(f64::NAN),
        "samples",
    );

    // Rejection on the way down: a tone generated inside the oversampled region above the
    // outer Nyquist frequency must not survive. Output level relative to the tone level.
    for frequency in [23_000.0f32, 24_000.0, 26_000.0, 30_000.0, 36_000.0, 42_000.0] {
        // Measured on the tick path: at baseline the block path of an oversampled
        // generator outputs silence (recorded below).
        let mut unit = oversample(sine_hz(frequency));
        let signal = steady_tick(&mut unit, SR);
        let s = stats(&[signal]);
        record(
            "oversample",
            &format!("inner tone at {frequency} Hz"),
            "level_after_decimation_tick",
            db(s.rms / core::f64::consts::FRAC_1_SQRT_2),
            "dB",
        );
    }
    let mut unit = oversample(sine_hz(1000.0));
    let block = stats(&[steady(&mut unit, SR, 64)]);
    let tick = stats(&[steady_tick(&mut unit, SR)]);
    record("oversample", "oversample(sine_hz(1000)) generator", "rms_block_path", block.rms, "linear");
    record("oversample", "oversample(sine_hz(1000)) generator", "rms_tick_path", tick.rms, "linear");
    flush("oversample");
}

#[test]
fn probe_resamplers() {
    let rates: [(f64, f64); 5] = [
        (44_100.0, 48_000.0),
        (48_000.0, 44_100.0),
        (44_100.0, 96_000.0),
        (96_000.0, 44_100.0),
        (44_100.0, 88_200.0),
    ];
    for (source, target) in rates {
        for (quality_name, quality) in [
            ("medium", Quality::Medium),
            ("high", Quality::High),
            ("best", Quality::Best),
        ] {
            let top = (source.min(target) * 0.45).floor() as f32;
            for frequency in [997.0f32, 9973.0, top] {
                let mut unit = resample_fir(source, target, quality.clone(), sine_hz(frequency));
                let signal = steady(&mut unit, target, 64);
                record(
                    "resample",
                    &format!("resample_fir {source}->{target} {quality_name} sine {frequency} Hz"),
                    "sinad",
                    sinad(&signal, frequency as f64, target),
                    "dB",
                );
            }
        }
    }
    // Rejection when downsampling: a 30 kHz tone at 96 kHz cannot exist at 44.1 kHz.
    for (quality_name, quality) in [
        ("medium", Quality::Medium),
        ("high", Quality::High),
        ("best", Quality::Best),
    ] {
        let mut unit = resample_fir(96_000.0, 44_100.0, quality, sine_hz(30_000.0));
        let signal = steady(&mut unit, 44_100.0, 64);
        let s = stats(&[signal]);
        record(
            "resample",
            &format!("resample_fir 96000->44100 {quality_name} tone 30000 Hz"),
            "level_after_resampling",
            db(s.rms / core::f64::consts::FRAC_1_SQRT_2),
            "dB",
        );
    }
    // Non-standard rates.
    let outcome = std::panic::catch_unwind(|| {
        let _ = resample_fir(44_100.0, 50_000.0, Quality::High, sine_hz(997.0));
    });
    record(
        "resample",
        "resample_fir 44100->50000 (non-standard rate)",
        "panics_on_construction",
        if outcome.is_err() { 1.0 } else { 0.0 },
        "bool",
    );
    // The variable-rate resampler.
    for ratio in [0.918_75f32, 1.088_435_4, 0.5, 2.0] {
        for frequency in [997.0f32, 9973.0] {
            if frequency * ratio > 20_000.0 || frequency > 22_050.0 * ratio.min(1.0) * 2.0 {
                continue;
            }
            let mut unit = dc(ratio) >> resample(sine_hz(frequency));
            let signal = steady(&mut unit, SR, 64);
            record(
                "resample",
                &format!("resample (variable) speed {ratio} sine {frequency} Hz"),
                "sinad",
                sinad(&signal, (frequency * ratio) as f64, SR),
                "dB",
            );
        }
    }
    flush("resample");
}

/// True peak estimate by 8x windowed-sinc interpolation.
fn true_peak(signal: &[f32]) -> f64 {
    const FACTOR: usize = 8;
    const HALF: isize = 48;
    let window = kaiser((2 * HALF as usize + 1) * FACTOR, 12.0);
    let mut peak = 0.0f64;
    for i in HALF as usize..signal.len() - HALF as usize {
        for phase in 0..FACTOR {
            let frac = phase as f64 / FACTOR as f64;
            let mut sum = 0.0f64;
            for k in -HALF + 1..=HALF {
                let x = k as f64 - frac;
                let sinc = if x.abs() < 1.0e-12 {
                    1.0
                } else {
                    (core::f64::consts::PI * x).sin() / (core::f64::consts::PI * x)
                };
                let w_index = ((x + HALF as f64) * FACTOR as f64).round() as usize;
                let w = window.get(w_index).copied().unwrap_or(0.0);
                sum += signal[(i as isize + k) as usize] as f64 * sinc * w;
            }
            peak = peak.max(sum.abs());
        }
    }
    peak
}

#[test]
fn probe_limiter() {
    let samples = 44_100;
    let mut rnd = XorShift(0x0bad_cafe_dead_beef);
    let noise: Vec<f32> = (0..samples).map(|_| rnd.next_f32() * 4.0).collect();
    // A quarter-rate sine sampled 45 degrees off its peaks: the samples sit 3 dB below the
    // true peak, which is the classic inter-sample overshoot case.
    let intersample: Vec<f32> = (0..samples)
        .map(|i| {
            (4.0 * (core::f64::consts::FRAC_PI_2 * i as f64 + core::f64::consts::FRAC_PI_4).sin())
                as f32
        })
        .collect();
    let mut rnd = XorShift(0x5555_aaaa_1234_4321);
    let bursts: Vec<f32> = (0..samples)
        .map(|i| {
            let t = (i % 4410) as f32 / 4410.0;
            rnd.next_f32() * 8.0 * (-t * 12.0).exp()
        })
        .collect();
    let step: Vec<f32> = (0..samples)
        .map(|i| if i < 2000 { 0.01 } else { 4.0 * if i % 2 == 0 { 1.0 } else { -1.0 } })
        .collect();
    for (name, signal) in [
        ("noise +12 dBFS", noise),
        ("quarter-rate sine +12 dBTP", intersample),
        ("noise bursts +18 dBFS", bursts),
        ("sudden full-rate +12 dBFS", step),
    ] {
        let mut unit = limiter(0.005, 0.1);
        prepare(&mut unit, SR);
        let out = render_block(&mut unit, &[signal], samples, 64).swap_remove(0);
        let s = stats(&[out.clone()]);
        record("limiter", name, "sample_peak", db(s.peak), "dBFS");
        record("limiter", name, "true_peak", db(true_peak(&out)), "dBTP");
    }
    flush("limiter");
}

#[test]
fn probe_delay_interpolation() {
    let delays: Vec<(&str, fn() -> Box<dyn AudioUnit>)> = vec![
        ("tap (cubic)", || Box::new(tap(0.0001, 0.01))),
        ("tap_linear", || Box::new(tap_linear(0.0001, 0.01))),
    ];
    for (name, make) in delays {
        for delay_samples in [10.0f64, 10.25, 10.5] {
            let mut unit = make();
            prepare(unit.as_mut(), SR);
            let length = 512;
            let mut input = vec![0.0f32; length];
            input[0] = 1.0;
            let time = vec![(delay_samples / SR) as f32; length];
            let ir = render_block(unit.as_mut(), &[input, time], length, 64).swap_remove(0);
            let case = format!("{name}, delay {delay_samples} samples");
            for frequency in [5_000.0f64, 10_000.0, 15_000.0, 18_000.0] {
                let (re, im) = dft_at(&ir, frequency, SR);
                record(
                    "delay",
                    &case,
                    &format!("gain_at_{frequency}Hz"),
                    db((re * re + im * im).sqrt()),
                    "dB",
                );
            }
            // Phase delay at 1 kHz, in samples.
            let (re, im) = dft_at(&ir, 1_000.0, SR);
            let phase = (-im).atan2(re);
            let measured = phase / (core::f64::consts::TAU * 1_000.0 / SR);
            record("delay", &case, "delay_error_at_1kHz", measured - delay_samples, "samples");
        }
    }
    // The fixed delay rounds to whole samples.
    let mut unit = delay((10.5 / SR) as f32);
    let ir = impulse_response(&mut unit, SR, 64);
    let index = ir.iter().position(|v| v.abs() > 0.5).map_or(f64::NAN, |i| i as f64);
    record("delay", "delay(10.5 samples)", "actual_delay", index, "samples");
    flush("delay");
}

/// Reverberation time to -60 dB estimated from the -5...-35 dB span of the Schroeder curve.
fn rt60(ir: &[f32], sample_rate: f64) -> f64 {
    let mut energy = vec![0.0f64; ir.len() + 1];
    for i in (0..ir.len()).rev() {
        energy[i] = energy[i + 1] + (ir[i] as f64) * (ir[i] as f64);
    }
    let total = energy[0];
    if total <= 0.0 {
        return f64::NAN;
    }
    let cross = |level_db: f64| {
        energy
            .iter()
            .position(|e| 10.0 * (e / total).log10() <= level_db)
            .map(|i| i as f64 / sample_rate)
    };
    match (cross(-5.0), cross(-35.0)) {
        (Some(a), Some(b)) => 2.0 * (b - a),
        _ => f64::NAN,
    }
}

#[test]
fn probe_reverb_time() {
    let reverbs: Vec<(&str, Box<dyn AudioUnit>)> = vec![
        ("reverb_stereo(10, 2.0, 0.5)", Box::new(reverb_stereo(10.0, 2.0, 0.5))),
        ("reverb_stereo(10, 2.0, 0.0)", Box::new(reverb_stereo(10.0, 2.0, 0.0))),
        (
            "reverb2_stereo(10, 2.0, 0.5, 1.0, pass)",
            Box::new(reverb2_stereo(10.0, 2.0, 0.5, 1.0, pass())),
        ),
        (
            "reverb3_stereo(2.0, 0.5, pass)",
            Box::new(reverb3_stereo(2.0, 0.5, pass())),
        ),
        ("reverb4_stereo(10, 2.0)", Box::new(reverb4_stereo(10.0, 2.0))),
    ];
    for (name, mut unit) in reverbs {
        prepare(unit.as_mut(), SR);
        let length = (SR * 6.0) as usize;
        let mut input = vec![0.0f32; length];
        input[0] = 1.0;
        let out = render_block(unit.as_mut(), &[input.clone(), input], length, 64);
        let measured = rt60(&out[0], SR);
        record("reverb", name, "rt60_measured", measured, "s");
        record("reverb", name, "rt60_error_vs_requested_2.0", measured - 2.0, "s");
    }
    flush("reverb");
}

#[test]
fn probe_latency() {
    // For every node with inputs that reports a latency, compare with where the impulse
    // response actually peaks. For zero-latency nodes the peak position is informational.
    for entry in registry::registry() {
        let mut unit = (entry.make)();
        if unit.inputs() == 0 || unit.outputs() == 0 {
            continue;
        }
        let Some(reported) = unit.latency() else {
            continue;
        };
        if reported == 0.0 {
            continue;
        }
        prepare(unit.as_mut(), SR);
        let length = 8192;
        let mut input = vec![0.0f32; length];
        input[0] = 1.0;
        let inputs = vec![input; unit.inputs()];
        let out = render_block(unit.as_mut(), &inputs, length, 64);
        let peak_index = out[0]
            .iter()
            .enumerate()
            .fold((0usize, 0.0f32), |best, (i, v)| if v.abs() > best.1 { (i, v.abs()) } else { best })
            .0;
        record("latency", entry.name, "reported", reported, "samples");
        record("latency", entry.name, "impulse_peak_index", peak_index as f64, "samples");
    }
    // Nodes that delay the signal but report no latency are the dangerous case.
    for (name, mut unit) in [
        ("oversample(pass())", Box::new(oversample(pass())) as Box<dyn AudioUnit>),
        ("resynth(1024, copy)", Box::new(resynth::<U1, U1, _>(1024, |fft| {
            for i in 0..fft.bins() {
                fft.set(0, i, fft.at(0, i));
            }
        }))),
        ("convolve(unit impulse)", Box::new(convolve(&Wave::from_samples(SR, &[1.0, 0.0, 0.0, 0.0]), 0))),
        ("limiter(0.005, 0.1)", Box::new(limiter(0.005, 0.1))),
    ] {
        let reported = unit.latency().unwrap_or(f64::NAN);
        prepare(unit.as_mut(), SR);
        let length = 8192;
        // A short burst rather than a single impulse, so windowed nodes respond.
        let mut input = vec![0.0f32; length];
        input[2000] = 1.0;
        let out = render_block(unit.as_mut(), &[input], length, 64);
        let peak_index = out[0]
            .iter()
            .enumerate()
            .fold((0usize, 0.0f32), |best, (i, v)| if v.abs() > best.1 { (i, v.abs()) } else { best })
            .0;
        record("latency", name, "reported", reported, "samples");
        record("latency", name, "measured", peak_index as f64 - 2000.0, "samples");
    }
    flush("latency");
}

/// The probes are only worth something if the measuring code is right.
/// These checks run the analysis helpers on synthetic signals with known answers.
#[test]
fn harness_self_check() {
    // Reverberation time of exponentially decaying noise with a 2 second T60.
    let mut rnd = XorShift(77);
    let decay: Vec<f32> = (0..(SR * 6.0) as usize)
        .map(|i| rnd.next_f32() * 10.0f64.powf(-3.0 * (i as f64 / SR) / 2.0) as f32)
        .collect();
    let measured = rt60(&decay, SR);
    assert!((measured - 2.0).abs() < 0.05, "rt60 self-check gave {measured}");

    // A sine with noise 60 dB below it.
    let mut rnd = XorShift(78);
    let noisy: Vec<f32> = (0..N)
        .map(|i| {
            let s = (core::f64::consts::TAU * 997.0 * i as f64 / SR).sin();
            // Uniform noise of amplitude a has rms a / sqrt(3).
            (s + rnd.next_f32() as f64 * 1.0e-3 * 3.0f64.sqrt() * core::f64::consts::FRAC_1_SQRT_2)
                as f32
        })
        .collect();
    let measured = sinad(&noisy, 997.0, SR);
    assert!((measured - 60.0).abs() < 0.5, "sinad self-check gave {measured}");

    // A naive sawtooth aliases heavily; a pure sine does not alias at all.
    let naive: Vec<f32> = (0..N)
        .map(|i| (2.0 * ((4999.0 * i as f64 / SR) % 1.0) - 1.0) as f32)
        .collect();
    let (alias, _) = alias_level(&naive, 4999.0, SR);
    assert!(alias > -30.0 && alias < 0.0, "naive saw alias self-check gave {alias}");
    let pure: Vec<f32> = (0..N)
        .map(|i| (core::f64::consts::TAU * 4999.0 * i as f64 / SR).sin() as f32)
        .collect();
    let (alias, _) = alias_level(&pure, 4999.0, SR);
    assert!(alias < -130.0, "pure sine alias self-check gave {alias}");

    // True peak of a quarter-rate sine of amplitude 4 sampled 45 degrees off its peaks.
    let sine: Vec<f32> = (0..4096)
        .map(|i| {
            (4.0 * (core::f64::consts::FRAC_PI_2 * i as f64 + core::f64::consts::FRAC_PI_4).sin())
                as f32
        })
        .collect();
    let measured = db(true_peak(&sine));
    assert!((measured - 12.04).abs() < 0.1, "true peak self-check gave {measured}");

    // Direct DFT of a two-tap average: gain cos(pi f / sr).
    let (re, im) = dft_at(&[0.5, 0.5], 11_025.0, SR);
    let gain = (re * re + im * im).sqrt();
    assert!((gain - core::f64::consts::FRAC_1_SQRT_2).abs() < 1.0e-9, "dft self-check gave {gain}");
}
