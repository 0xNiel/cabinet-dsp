//! Registry of every public node constructor, used by the golden tests,
//! the real-time survey, the block/tick comparison and the node benchmarks.
//!
//! Every entry builds a unit whose inputs (if any) are all audio inputs:
//! control inputs such as cutoff or Q are wired from constants inside the entry.
//! This lets one generic harness drive every node.

#![allow(dead_code, clippy::precedence, clippy::type_complexity)]

use cabinet_dsp::audiounit::*;
use cabinet_dsp::granular::Granular;
use cabinet_dsp::prelude32::*;
use cabinet_dsp::sequencer::{Fade, ReplayMode, Sequencer};
use cabinet_dsp::slot::Slot;

/// One registry entry.
pub struct Entry {
    /// Unique entry name. Used as the key in the golden manifest.
    pub name: &'static str,
    /// Names of the public constructors this entry exercises.
    pub covers: &'static [&'static str],
    /// Node family, used to group benchmarks and reports.
    pub family: &'static str,
    /// Builds a fresh unit.
    pub make: fn() -> Box<dyn AudioUnit>,
}

macro_rules! e {
    ($family:literal, $name:literal, [$($c:literal),* $(,)?], $make:expr) => {
        Entry {
            name: $name,
            covers: &[$($c),*],
            family: $family,
            make: || Box::new($make),
        }
    };
}

/// A short deterministic wave used by sample playback and convolution entries.
pub fn test_wave() -> Wave {
    Wave::render(
        44100.0,
        0.02,
        &mut (saw_hz(220.0) * envelope(|t| exp(-t * 200.0))),
    )
}

fn copy_fft(fft: &mut FftWindow) {
    for i in 0..fft.bins() {
        fft.set(0, i, fft.at(0, i));
    }
}

fn reverb4_delays() -> [f32; 32] {
    let mut delays = [0.0f32; 32];
    for (i, d) in delays.iter_mut().enumerate() {
        *d = 0.011 + 0.0017 * i as f32;
    }
    delays
}

fn make_net() -> Net {
    let mut net = Net::new(1, 2);
    let filter = net.push(Box::new(lowpass_hz(1500.0, 0.8)));
    let pan = net.push(Box::new(pan(0.25)));
    net.connect_input(0, filter, 0);
    net.connect(filter, 0, pan, 0);
    net.connect_output(pan, 0, 0);
    net.connect_output(pan, 1, 1);
    net
}

fn make_sequencer() -> Sequencer {
    let mut sequencer = Sequencer::new(0, 2, ReplayMode::All);
    sequencer.push(
        0.0,
        0.05,
        Fade::Smooth,
        0.005,
        0.005,
        Box::new(sine_hz(440.0) >> pan(-0.5)),
    );
    sequencer.push(
        0.02,
        0.08,
        Fade::Power,
        0.01,
        0.01,
        Box::new(saw_hz(220.0) * 0.5 >> pan(0.5)),
    );
    sequencer
}

fn make_granular() -> Box<dyn AudioUnit> {
    Box::new(Granular::new(
        2,
        8,
        0.02,
        4,
        1,
        0.1,
        0.2,
        0.0,
        |_t, _b, v, x, y, _z| {
            (
                0.03,
                0.015,
                Box::new(sine_hz(xerp11(200.0, 2000.0, x)) * xerp11(0.01, 0.1, y) >> pan(v * 0.5))
                    as Box<dyn AudioUnit>,
            )
        },
    ))
}

fn make_slot() -> Box<dyn AudioUnit> {
    let (_slot, backend) = Slot::new(Box::new(sine_hz(330.0) >> pan(0.0)));
    Box::new(backend)
}

/// Build the registry.
pub fn registry() -> Vec<Entry> {
    let mut v = vec![
        // ---- constants and plumbing
        e!("plumbing", "constant", ["constant"], constant(0.5)),
        e!("plumbing", "dc", ["dc"], dc((0.25, -0.5))),
        e!("plumbing", "zero", ["zero"], zero()),
        e!("plumbing", "multizero", ["multizero"], multizero::<U2>()),
        e!("plumbing", "pass", ["pass"], pass()),
        e!("plumbing", "multipass", ["multipass"], multipass::<U2>()),
        e!("plumbing", "sink", ["sink"], sink()),
        e!("plumbing", "multisink", ["multisink"], multisink::<U2>()),
        e!("plumbing", "reverse", ["reverse"], reverse::<U2>()),
        e!("plumbing", "add", ["add"], add((1.0, 2.0))),
        e!("plumbing", "sub", ["sub"], sub((1.0, 2.0))),
        e!("plumbing", "mul", ["mul"], mul((0.5, 2.0))),
        e!("plumbing", "split", ["split"], split::<U3>()),
        e!("plumbing", "multisplit", ["multisplit"], multisplit::<U2, U2>()),
        e!("plumbing", "join", ["join"], join::<U2>()),
        e!("plumbing", "multijoin", ["multijoin"], multijoin::<U2, U2>()),
        e!("plumbing", "impulse", ["impulse"], impulse::<U2>()),
        e!("plumbing", "rotate", ["rotate"], rotate(0.5, 1.0)),
        e!("plumbing", "map", ["map"], map(|i: &Frame<f32, U1>| i[0] * 0.5)),
        e!("plumbing", "tick", ["tick"], tick()),
        e!("plumbing", "multitick", ["multitick"], multitick::<U2>()),
        e!(
            "plumbing",
            "unit",
            ["unit"],
            unit::<U1, U1>(Box::new(lowpass_hz(1000.0, 1.0)))
        ),
        e!(
            "plumbing",
            "update",
            ["update"],
            update(sine_hz(440.0), 0.01, |_t, _dt, _x| {})
        ),
        // ---- combinators
        e!(
            "combinator",
            "bus",
            ["bus"],
            bus(lowpass_hz(500.0, 1.0), highpass_hz(2000.0, 1.0))
        ),
        e!(
            "combinator",
            "busi",
            ["busi"],
            busi::<U4, _, _>(|i| sine_hz(110.0 * (i + 1) as f32))
        ),
        e!(
            "combinator",
            "busf",
            ["busf"],
            busf::<U4, _, _>(|f| sine_hz(110.0 + 440.0 * f))
        ),
        e!(
            "combinator",
            "stack",
            ["stack"],
            stack(sine_hz(440.0), saw_hz(220.0))
        ),
        e!(
            "combinator",
            "stacki",
            ["stacki"],
            stacki::<U3, _, _>(|i| sine_hz(110.0 * (i + 1) as f32))
        ),
        e!(
            "combinator",
            "stackf",
            ["stackf"],
            stackf::<U3, _, _>(|f| sine_hz(110.0 + 440.0 * f))
        ),
        e!(
            "combinator",
            "branch",
            ["branch"],
            branch(lowpass_hz(500.0, 1.0), highpass_hz(2000.0, 1.0))
        ),
        e!(
            "combinator",
            "branchi",
            ["branchi"],
            branchi::<U3, _, _>(|i| lowpole_hz(500.0 * (i + 1) as f32))
        ),
        e!(
            "combinator",
            "branchf",
            ["branchf"],
            branchf::<U3, _, _>(|f| lowpole_hz(500.0 + 4000.0 * f))
        ),
        e!(
            "combinator",
            "thru",
            ["thru"],
            (pass() | dc((1000.0, 1.0))) >> thru(lowpass())
        ),
        e!(
            "combinator",
            "product",
            ["product"],
            product(sine_hz(440.0), sine_hz(3.0))
        ),
        e!(
            "combinator",
            "sum",
            ["sum"],
            sum(sine_hz(440.0), saw_hz(110.0))
        ),
        e!(
            "combinator",
            "sumi",
            ["sumi"],
            sumi::<U4, _, _>(|i| sine_hz(110.0 * (i + 1) as f32))
        ),
        e!(
            "combinator",
            "sumf",
            ["sumf"],
            sumf::<U4, _, _>(|f| sine_hz(110.0 + 440.0 * f))
        ),
        e!(
            "combinator",
            "pipe",
            ["pipe"],
            pipe(lowpass_hz(4000.0, 1.0), highpass_hz(200.0, 1.0))
        ),
        e!(
            "combinator",
            "pipei",
            ["pipei"],
            pipei::<U3, _, _>(|i| bell_hz(1000.0 + 1000.0 * i as f32, 1.0, 2.0))
        ),
        e!(
            "combinator",
            "pipef",
            ["pipef"],
            pipef::<U3, _, _>(|f| lowpole_hz(1000.0 + 5000.0 * f))
        ),
        e!(
            "combinator",
            "feedback",
            ["feedback"],
            feedback(delay(0.003) * 0.5)
        ),
        e!(
            "combinator",
            "feedback2",
            ["feedback2"],
            feedback2(delay(0.003), lowpole_hz(2000.0) * 0.5)
        ),
        e!(
            "combinator",
            "fdn",
            ["fdn"],
            fdn::<U4, _>(stacki::<U4, _, _>(|i| {
                delay(0.002 + 0.001 * i as f32) >> lowpole_hz(3000.0) * 0.4
            }))
        ),
        e!(
            "combinator",
            "fdn2",
            ["fdn2"],
            fdn2::<U4, _, _>(
                stacki::<U4, _, _>(|i| delay(0.002 + 0.001 * i as f32)),
                stacki::<U4, _, _>(|_| lowpole_hz(3000.0) * 0.4)
            )
        ),
        e!(
            "combinator",
            "allnest_c",
            ["allnest_c"],
            allnest_c(0.5, delay(0.003))
        ),
        e!(
            "combinator",
            "allnest",
            ["allnest"],
            (pass() | dc(0.5)) >> allnest(delay(0.003))
        ),
        // ---- oscillators and generators
        e!("oscillator", "sine", ["sine"], dc(440.0) >> sine()),
        e!("oscillator", "sine_hz", ["sine_hz"], sine_hz(440.0)),
        e!("oscillator", "ramp", ["ramp"], dc(110.0) >> ramp()),
        e!("oscillator", "ramp_hz", ["ramp_hz"], ramp_hz(110.0)),
        e!("oscillator", "saw", ["saw"], dc(220.0) >> saw()),
        e!("oscillator", "square", ["square"], dc(220.0) >> square()),
        e!("oscillator", "triangle", ["triangle"], dc(220.0) >> triangle()),
        e!("oscillator", "organ", ["organ"], dc(220.0) >> organ()),
        e!("oscillator", "soft_saw", ["soft_saw"], dc(220.0) >> soft_saw()),
        e!("oscillator", "hammond", ["hammond"], dc(220.0) >> hammond()),
        e!("oscillator", "saw_hz", ["saw_hz"], saw_hz(220.0)),
        e!("oscillator", "square_hz", ["square_hz"], square_hz(220.0)),
        e!("oscillator", "triangle_hz", ["triangle_hz"], triangle_hz(220.0)),
        e!("oscillator", "organ_hz", ["organ_hz"], organ_hz(220.0)),
        e!("oscillator", "soft_saw_hz", ["soft_saw_hz"], soft_saw_hz(220.0)),
        e!("oscillator", "hammond_hz", ["hammond_hz"], hammond_hz(220.0)),
        e!("oscillator", "pulse", ["pulse"], dc((220.0, 0.3)) >> pulse()),
        e!("oscillator", "dsf_saw", ["dsf_saw"], dc((220.0, 0.5)) >> dsf_saw()),
        e!("oscillator", "dsf_saw_r", ["dsf_saw_r"], dc(220.0) >> dsf_saw_r(0.5)),
        e!(
            "oscillator",
            "dsf_square",
            ["dsf_square"],
            dc((220.0, 0.5)) >> dsf_square()
        ),
        e!(
            "oscillator",
            "dsf_square_r",
            ["dsf_square_r"],
            dc(220.0) >> dsf_square_r(0.5)
        ),
        e!("oscillator", "poly_saw", ["poly_saw"], dc(220.0) >> poly_saw()),
        e!("oscillator", "poly_saw_hz", ["poly_saw_hz"], poly_saw_hz(220.0)),
        e!(
            "oscillator",
            "poly_square",
            ["poly_square"],
            dc(220.0) >> poly_square()
        ),
        e!(
            "oscillator",
            "poly_square_hz",
            ["poly_square_hz"],
            poly_square_hz(220.0)
        ),
        e!(
            "oscillator",
            "poly_pulse",
            ["poly_pulse"],
            dc((220.0, 0.3)) >> poly_pulse()
        ),
        e!(
            "oscillator",
            "poly_pulse_hz",
            ["poly_pulse_hz"],
            poly_pulse_hz(220.0, 0.3)
        ),
        e!("oscillator", "rossler", ["rossler"], dc(440.0) >> rossler()),
        e!("oscillator", "lorenz", ["lorenz"], dc(440.0) >> lorenz()),
        e!(
            "oscillator",
            "pluck",
            ["pluck"],
            pluck(220.0, 0.5, 0.5)
        ),
        e!(
            "oscillator",
            "saw/sweep",
            ["saw"],
            lfo(|t| xerp(110.0, 7040.0, t * 10.0)) >> saw()
        ),
        e!(
            "oscillator",
            "poly_saw/sweep",
            ["poly_saw"],
            lfo(|t| xerp(110.0, 7040.0, t * 10.0)) >> poly_saw()
        ),
        // ---- noise
        e!("noise", "mls_bits", ["mls_bits"], mls_bits(10)),
        e!("noise", "mls", ["mls"], mls()),
        e!("noise", "noise", ["noise"], noise()),
        e!("noise", "white", ["white"], white()),
        e!("noise", "pink", ["pink"], pink()),
        e!("noise", "brown", ["brown"], brown()),
        e!("noise", "pinkpass", ["pinkpass"], pinkpass()),
        e!(
            "noise",
            "hold",
            ["hold"],
            (pass() | dc(1000.0)) >> hold(0.5)
        ),
        e!("noise", "hold_hz", ["hold_hz"], hold_hz(1000.0, 0.5)),
        // ---- envelopes and control
        e!("envelope", "envelope", ["envelope"], envelope(|t| exp(-t * 20.0))),
        e!("envelope", "lfo", ["lfo"], lfo(|t| sin_hz(20.0, t))),
        e!(
            "envelope",
            "envelope2",
            ["envelope2"],
            envelope2(|t, x| x * exp(-t * 20.0))
        ),
        e!("envelope", "lfo2", ["lfo2"], lfo2(|t, x| x * sin_hz(20.0, t))),
        e!(
            "envelope",
            "envelope3",
            ["envelope3"],
            envelope3(|t, x, y| (x + y) * exp(-t * 20.0))
        ),
        e!(
            "envelope",
            "lfo3",
            ["lfo3"],
            lfo3(|t, x, y| (x - y) * sin_hz(20.0, t))
        ),
        e!(
            "envelope",
            "envelope_in",
            ["envelope_in"],
            envelope_in(|t, i: &Frame<f32, U1>| i[0] * exp(-t * 20.0))
        ),
        e!(
            "envelope",
            "lfo_in",
            ["lfo_in"],
            lfo_in(|t, i: &Frame<f32, U1>| i[0] * sin_hz(20.0, t))
        ),
        e!(
            "envelope",
            "adsr_live",
            ["adsr_live"],
            envelope(|t| if t > 0.01 && t < 0.05 { 1.0 } else { 0.0 }) >> adsr_live(0.01, 0.02, 0.5, 0.03)
        ),
        e!("envelope", "var", ["var", "shared"], var(&shared(0.5))),
        e!(
            "envelope",
            "var_fn",
            ["var_fn"],
            var_fn(&shared(0.5), |x| x * 2.0)
        ),
        e!("envelope", "timer", ["timer"], timer(&shared(0.0))),
        e!(
            "envelope",
            "monitor",
            ["monitor"],
            monitor(&shared(0.0), Meter::Peak(0.1))
        ),
        e!("envelope", "meter", ["meter"], meter(Meter::Rms(0.1))),
        e!("envelope", "snoop", ["snoop"], snoop(1024).1),
        e!("envelope", "follow", ["follow"], follow(0.01)),
        e!("envelope", "afollow", ["afollow"], afollow(0.01, 0.1)),
        // ---- one-pole, biquad and misc filters
        e!(
            "filter",
            "butterpass",
            ["butterpass"],
            (pass() | dc(1000.0)) >> butterpass()
        ),
        e!("filter", "butterpass_hz", ["butterpass_hz"], butterpass_hz(1000.0)),
        e!(
            "filter",
            "lowpole",
            ["lowpole"],
            (pass() | dc(1000.0)) >> lowpole()
        ),
        e!("filter", "lowpole_hz", ["lowpole_hz"], lowpole_hz(1000.0)),
        e!(
            "filter",
            "allpole",
            ["allpole"],
            (pass() | dc(1.5)) >> allpole()
        ),
        e!("filter", "allpole_delay", ["allpole_delay"], allpole_delay(1.5)),
        e!(
            "filter",
            "highpole",
            ["highpole"],
            (pass() | dc(1000.0)) >> highpole()
        ),
        e!("filter", "highpole_hz", ["highpole_hz"], highpole_hz(1000.0)),
        e!(
            "filter",
            "resonator",
            ["resonator"],
            (pass() | dc((1000.0, 100.0))) >> resonator()
        ),
        e!(
            "filter",
            "resonator_hz",
            ["resonator_hz"],
            resonator_hz(1000.0, 100.0)
        ),
        e!(
            "filter",
            "biquad",
            ["biquad"],
            biquad(-1.6, 0.8, 0.05, 0.1, 0.05)
        ),
        e!("filter", "biquad_bank", ["biquad_bank"], biquad_bank()),
        e!(
            "filter",
            "biquad_bank/coefs",
            ["biquad_bank"],
            An(cabinet_dsp::biquad_bank::BiquadBank::with_coefs(
                cabinet_dsp::biquad::BiquadCoefs::arbitrary(
                    cabinet_dsp::wide::f32x8::splat(-1.6),
                    cabinet_dsp::wide::f32x8::splat(0.8),
                    cabinet_dsp::wide::f32x8::splat(0.05),
                    cabinet_dsp::wide::f32x8::splat(0.1),
                    cabinet_dsp::wide::f32x8::splat(0.05)
                )
            ))
        ),
        e!("filter", "fir", ["fir"], fir((0.5, 0.5))),
        e!("filter", "fir3", ["fir3"], fir3(0.5)),
        e!("filter", "dcblock_hz", ["dcblock_hz"], dcblock_hz(10.0)),
        e!("filter", "dcblock", ["dcblock"], dcblock()),
        e!(
            "filter",
            "morph",
            ["morph"],
            (pass() | dc((1000.0, 1.0, 0.2))) >> morph()
        ),
        e!("filter", "morph_hz", ["morph_hz"], morph_hz(1000.0, 1.0, 0.2)),
        // ---- Moog and rez
        e!(
            "filter",
            "moog",
            ["moog"],
            (pass() | dc((1000.0, 0.5))) >> moog()
        ),
        e!(
            "filter",
            "moog_q",
            ["moog_q"],
            (pass() | dc(1000.0)) >> moog_q(0.5)
        ),
        e!("filter", "moog_hz", ["moog_hz"], moog_hz(1000.0, 0.5)),
        e!(
            "filter",
            "moog/mod",
            ["moog"],
            (pass() | lfo(|t| (xerp11(200.0, 8000.0, sin_hz(13.0, t)), 0.7))) >> moog()
        ),
        e!(
            "filter",
            "lowrez",
            ["lowrez"],
            (pass() | dc((1000.0, 0.5))) >> lowrez()
        ),
        e!("filter", "lowrez_hz", ["lowrez_hz"], lowrez_hz(1000.0, 0.5)),
        e!(
            "filter",
            "lowrez_q",
            ["lowrez_q"],
            (pass() | dc(1000.0)) >> lowrez_q(0.5)
        ),
        e!(
            "filter",
            "bandrez",
            ["bandrez"],
            (pass() | dc((1000.0, 0.5))) >> bandrez()
        ),
        e!("filter", "bandrez_hz", ["bandrez_hz"], bandrez_hz(1000.0, 0.5)),
        e!(
            "filter",
            "bandrez_q",
            ["bandrez_q"],
            (pass() | dc(1000.0)) >> bandrez_q(0.5)
        ),
        // ---- state variable filters
        e!(
            "svf",
            "lowpass",
            ["lowpass"],
            (pass() | dc((1000.0, 1.0))) >> lowpass()
        ),
        e!("svf", "lowpass_hz", ["lowpass_hz"], lowpass_hz(1000.0, 1.0)),
        e!(
            "svf",
            "lowpass_q",
            ["lowpass_q"],
            (pass() | dc(1000.0)) >> lowpass_q(1.0)
        ),
        e!(
            "svf",
            "lowpass/mod",
            ["lowpass"],
            (pass() | lfo(|t| (xerp11(200.0, 8000.0, sin_hz(13.0, t)), 2.0))) >> lowpass()
        ),
        e!(
            "svf",
            "highpass",
            ["highpass"],
            (pass() | dc((1000.0, 1.0))) >> highpass()
        ),
        e!("svf", "highpass_hz", ["highpass_hz"], highpass_hz(1000.0, 1.0)),
        e!(
            "svf",
            "highpass_q",
            ["highpass_q"],
            (pass() | dc(1000.0)) >> highpass_q(1.0)
        ),
        e!(
            "svf",
            "bandpass",
            ["bandpass"],
            (pass() | dc((1000.0, 1.0))) >> bandpass()
        ),
        e!("svf", "bandpass_hz", ["bandpass_hz"], bandpass_hz(1000.0, 1.0)),
        e!(
            "svf",
            "bandpass_q",
            ["bandpass_q"],
            (pass() | dc(1000.0)) >> bandpass_q(1.0)
        ),
        e!(
            "svf",
            "notch",
            ["notch"],
            (pass() | dc((1000.0, 1.0))) >> notch()
        ),
        e!("svf", "notch_hz", ["notch_hz"], notch_hz(1000.0, 1.0)),
        e!(
            "svf",
            "notch_q",
            ["notch_q"],
            (pass() | dc(1000.0)) >> notch_q(1.0)
        ),
        e!(
            "svf",
            "peak",
            ["peak"],
            (pass() | dc((1000.0, 1.0))) >> peak()
        ),
        e!("svf", "peak_hz", ["peak_hz"], peak_hz(1000.0, 1.0)),
        e!(
            "svf",
            "peak_q",
            ["peak_q"],
            (pass() | dc(1000.0)) >> peak_q(1.0)
        ),
        e!(
            "svf",
            "allpass",
            ["allpass"],
            (pass() | dc((1000.0, 1.0))) >> allpass()
        ),
        e!("svf", "allpass_hz", ["allpass_hz"], allpass_hz(1000.0, 1.0)),
        e!(
            "svf",
            "allpass_q",
            ["allpass_q"],
            (pass() | dc(1000.0)) >> allpass_q(1.0)
        ),
        e!(
            "svf",
            "bell",
            ["bell"],
            (pass() | dc((1000.0, 1.0, 2.0))) >> bell()
        ),
        e!("svf", "bell_hz", ["bell_hz"], bell_hz(1000.0, 1.0, 2.0)),
        e!(
            "svf",
            "bell_q",
            ["bell_q"],
            (pass() | dc(1000.0)) >> bell_q(1.0, 2.0)
        ),
        e!(
            "svf",
            "lowshelf",
            ["lowshelf"],
            (pass() | dc((1000.0, 1.0, 2.0))) >> lowshelf()
        ),
        e!("svf", "lowshelf_hz", ["lowshelf_hz"], lowshelf_hz(1000.0, 1.0, 2.0)),
        e!(
            "svf",
            "lowshelf_q",
            ["lowshelf_q"],
            (pass() | dc(1000.0)) >> lowshelf_q(1.0, 2.0)
        ),
        e!(
            "svf",
            "highshelf",
            ["highshelf"],
            (pass() | dc((1000.0, 1.0, 2.0))) >> highshelf()
        ),
        e!(
            "svf",
            "highshelf_hz",
            ["highshelf_hz"],
            highshelf_hz(1000.0, 1.0, 2.0)
        ),
        e!(
            "svf",
            "highshelf_q",
            ["highshelf_q"],
            (pass() | dc(1000.0)) >> highshelf_q(1.0, 2.0)
        ),
        // ---- nonlinear biquads
        e!(
            "dirty",
            "dbell",
            ["dbell"],
            (pass() | dc((1000.0, 1.0, 2.0))) >> dbell(Tanh(1.0))
        ),
        e!(
            "dirty",
            "dbell_hz",
            ["dbell_hz"],
            dbell_hz(Tanh(1.0), 1000.0, 1.0, 2.0)
        ),
        e!(
            "dirty",
            "fbell",
            ["fbell"],
            (pass() | dc((1000.0, 1.0, 2.0))) >> fbell(Tanh(1.0))
        ),
        e!(
            "dirty",
            "fbell_hz",
            ["fbell_hz"],
            fbell_hz(Tanh(1.0), 1000.0, 1.0, 2.0)
        ),
        e!(
            "dirty",
            "dhighpass",
            ["dhighpass"],
            (pass() | dc((1000.0, 1.0))) >> dhighpass(Tanh(1.0))
        ),
        e!(
            "dirty",
            "dhighpass_hz",
            ["dhighpass_hz"],
            dhighpass_hz(Tanh(1.0), 1000.0, 1.0)
        ),
        e!(
            "dirty",
            "fhighpass",
            ["fhighpass"],
            (pass() | dc((1000.0, 1.0))) >> fhighpass(Tanh(1.0))
        ),
        e!(
            "dirty",
            "fhighpass_hz",
            ["fhighpass_hz"],
            fhighpass_hz(Tanh(1.0), 1000.0, 1.0)
        ),
        e!(
            "dirty",
            "dlowpass",
            ["dlowpass"],
            (pass() | dc((1000.0, 1.0))) >> dlowpass(Tanh(1.0))
        ),
        e!(
            "dirty",
            "dlowpass_hz",
            ["dlowpass_hz"],
            dlowpass_hz(Tanh(1.0), 1000.0, 1.0)
        ),
        e!(
            "dirty",
            "flowpass",
            ["flowpass"],
            (pass() | dc((1000.0, 1.0))) >> flowpass(Tanh(1.0))
        ),
        e!(
            "dirty",
            "flowpass_hz",
            ["flowpass_hz"],
            flowpass_hz(Tanh(1.0), 1000.0, 1.0)
        ),
        e!(
            "dirty",
            "dresonator",
            ["dresonator"],
            (pass() | dc((1000.0, 1.0))) >> dresonator(Tanh(1.0))
        ),
        e!(
            "dirty",
            "dresonator_hz",
            ["dresonator_hz"],
            dresonator_hz(Tanh(1.0), 1000.0, 1.0)
        ),
        e!(
            "dirty",
            "fresonator",
            ["fresonator"],
            (pass() | dc((1000.0, 1.0))) >> fresonator(Tanh(1.0))
        ),
        e!(
            "dirty",
            "fresonator_hz",
            ["fresonator_hz"],
            fresonator_hz(Tanh(1.0), 1000.0, 1.0)
        ),
        // ---- shaping
        e!("shape", "shape_fn", ["shape_fn"], shape_fn(|x| x * x * x)),
        e!("shape", "shape/tanh", ["shape"], shape(Tanh(2.0))),
        e!("shape", "shape/atan", ["shape"], shape(Atan(2.0))),
        e!("shape", "shape/softsign", ["shape"], shape(Softsign(2.0))),
        e!("shape", "shape/crush", ["shape"], shape(Crush(8.0))),
        e!("shape", "shape/softcrush", ["shape"], shape(SoftCrush(8.0))),
        e!(
            "shape",
            "shape/adaptive",
            ["shape"],
            shape(Adaptive::new(0.1, Tanh(2.0)))
        ),
        e!("shape", "clip", ["clip"], clip()),
        e!("shape", "clip_to", ["clip_to"], clip_to(-0.5, 0.5)),
        // ---- delay
        e!("delay", "delay", ["delay"], delay(0.005)),
        e!(
            "delay",
            "tap",
            ["tap"],
            (pass() | dc(0.00523)) >> tap(0.001, 0.01)
        ),
        e!(
            "delay",
            "tap/mod",
            ["tap"],
            (pass() | lfo(|t| lerp11(0.002, 0.009, sin_hz(7.0, t)))) >> tap(0.001, 0.01)
        ),
        e!(
            "delay",
            "multitap",
            ["multitap"],
            (pass() | dc((0.00523, 0.0031))) >> multitap::<U2>(0.001, 0.01)
        ),
        e!(
            "delay",
            "tap_linear",
            ["tap_linear"],
            (pass() | dc(0.00523)) >> tap_linear(0.001, 0.01)
        ),
        e!(
            "delay",
            "multitap_linear",
            ["multitap_linear"],
            (pass() | dc((0.00523, 0.0031))) >> multitap_linear::<U2>(0.001, 0.01)
        ),
        // ---- rate conversion
        e!(
            "rate",
            "oversample",
            ["oversample"],
            oversample(shape(Tanh(2.0)))
        ),
        e!(
            "rate",
            "resample_fir",
            ["resample_fir"],
            resample_fir(44100.0, 48000.0, Quality::High, sine_hz(1000.0))
        ),
        e!(
            "rate",
            "resample",
            ["resample"],
            dc(0.9) >> resample(saw_hz(220.0))
        ),
        // ---- dynamics, panning
        e!("dynamics", "declick", ["declick"], declick()),
        e!("dynamics", "declick_s", ["declick_s"], declick_s(0.01)),
        e!("dynamics", "limiter", ["limiter"], limiter(0.005, 0.1)),
        e!(
            "dynamics",
            "limiter_stereo",
            ["limiter_stereo"],
            limiter_stereo(0.005, 0.1)
        ),
        e!(
            "dynamics",
            "panner",
            ["panner"],
            (pass() | dc(0.3)) >> panner()
        ),
        e!("dynamics", "pan", ["pan"], pan(0.3)),
        // ---- time and space effects
        e!(
            "effect",
            "reverb_stereo",
            ["reverb_stereo"],
            reverb_stereo(10.0, 1.0, 0.5)
        ),
        e!(
            "effect",
            "reverb2_stereo",
            ["reverb2_stereo"],
            reverb2_stereo(10.0, 1.0, 0.5, 1.0, lowpole_hz(8000.0))
        ),
        e!(
            "effect",
            "reverb3_stereo",
            ["reverb3_stereo"],
            reverb3_stereo(1.0, 0.5, lowpole_hz(8000.0))
        ),
        e!(
            "effect",
            "reverb4_stereo",
            ["reverb4_stereo"],
            reverb4_stereo(10.0, 1.0)
        ),
        e!(
            "effect",
            "reverb4_stereo_delays",
            ["reverb4_stereo_delays"],
            reverb4_stereo_delays(reverb4_delays(), 1.0)
        ),
        e!("effect", "chorus", ["chorus"], chorus(0, 0.015, 0.005, 0.5)),
        e!(
            "effect",
            "flanger",
            ["flanger"],
            flanger(0.5, 0.005, 0.010, |t| lerp11(0.005, 0.010, sin_hz(0.5, t)))
        ),
        e!(
            "effect",
            "phaser",
            ["phaser"],
            phaser(0.5, |t| sin_hz(0.5, t) * 0.5 + 0.5)
        ),
        e!(
            "effect",
            "resynth",
            ["resynth"],
            resynth::<U1, U1, _>(1024, copy_fft)
        ),
        // ---- sample playback and convolution
        e!(
            "sample",
            "playwave",
            ["playwave"],
            playwave(&Arc::new(test_wave()), 0, Some(0))
        ),
        e!(
            "sample",
            "playwave_at",
            ["playwave_at"],
            playwave_at(&Arc::new(test_wave()), 0, 10, 500, Some(100))
        ),
        e!("sample", "convolve", ["convolve"], convolve(&test_wave(), 0)),
        // ---- ready-made sounds
        e!(
            "sound",
            "sound/bassdrum",
            [],
            cabinet_dsp::sound::bassdrum(0.2, 180.0, 60.0)
        ),
        e!("sound", "sound/snaredrum", [], cabinet_dsp::sound::snaredrum(1, 0.3)),
        e!("sound", "sound/cymbal", [], cabinet_dsp::sound::cymbal(1)),
        e!(
            "sound",
            "sound/risset_glissando",
            [],
            cabinet_dsp::sound::risset_glissando(true)
        ),
        e!("sound", "sound/pebbles", [], cabinet_dsp::sound::pebbles(10.0, 1)),
        // ---- dynamic graphs
        e!("dynamic", "net", [], make_net()),
        e!(
            "dynamic",
            "net/wrap",
            [],
            Net::wrap(Box::new(lowpass_hz(1000.0, 1.0)))
        ),
        e!("dynamic", "sequencer", [], make_sequencer()),
    ];
    v.push(Entry {
        name: "granular",
        covers: &[],
        family: "dynamic",
        make: make_granular,
    });
    v.push(Entry {
        name: "slot",
        covers: &[],
        family: "dynamic",
        make: make_slot,
    });
    v
}

/// Public constructors in the prelude that are deliberately not in the registry,
/// with the reason.
pub const EXCLUDED: &[(&str, &str)] = &[];
