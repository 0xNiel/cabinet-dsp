//! Denormal probe. Feeds an impulse into recursive nodes, then silence, and follows the
//! tail down. Records how many subnormal samples each node emits and whether processing
//! slows down while its state sits in the subnormal range. Writes `denormal.tsv`.

#![allow(clippy::precedence, clippy::type_complexity)]

#[path = "support/harness.rs"]
mod harness;

use cabinet_dsp::audiounit::AudioUnit;
use cabinet_dsp::prelude32::*;
use harness::*;
use std::fmt::Write as _;
use std::time::Instant;

const SR: f64 = 44_100.0;
const CHUNK: usize = 44_100;
const MAX_CHUNKS: usize = 40;

/// Time one chunk of processing, in nanoseconds per sample. Returns the output too.
fn timed(unit: &mut dyn AudioUnit, input: &[Vec<f32>]) -> (f64, Vec<Vec<f32>>) {
    let start = Instant::now();
    let out = render_block(unit, input, CHUNK, 64);
    (start.elapsed().as_nanos() as f64 / CHUNK as f64, out)
}

#[test]
fn denormal_probe() {
    let nodes: Vec<(&str, fn() -> Box<dyn AudioUnit>)> = vec![
        ("lowpole_hz(1000)", || Box::new(lowpole_hz(1000.0))),
        ("lowpass_hz(1000, 1)", || Box::new(lowpass_hz(1000.0, 1.0))),
        ("butterpass_hz(1000)", || Box::new(butterpass_hz(1000.0))),
        ("biquad(custom)", || Box::new(biquad(-1.6, 0.8, 0.05, 0.1, 0.05))),
        ("resonator_hz(1000, 100)", || Box::new(resonator_hz(1000.0, 100.0))),
        ("moog_hz(1000, 0.5)", || Box::new(moog_hz(1000.0, 0.5))),
        ("lowrez_hz(1000, 0.5)", || Box::new(lowrez_hz(1000.0, 0.5))),
        ("feedback(delay(1 ms) * 0.5)", || Box::new(feedback(delay(0.001) * 0.5))),
        ("pipei 10 x bell_hz", || {
            Box::new(pipei::<U10, _, _>(|i| bell_hz(500.0 + 900.0 * i as f32, 1.0, 2.0)))
        }),
        ("reverb_stereo(10, 0.3, 0.5)", || {
            Box::new((pass() | pass()) >> reverb_stereo(10.0, 0.3, 0.5) >> join::<U2>())
        }),
    ];
    let mut table = String::from(
        "node\tns_per_sample_noise\tns_per_sample_worst_tail\tslowdown_ratio\tsubnormal_output_samples\tchunks_until_exact_zero\n",
    );
    println!(
        "{:32} {:>10} {:>12} {:>9} {:>12} {:>10}",
        "node", "noise ns", "worst tail", "ratio", "subnormals", "zero after"
    );
    for (name, make) in nodes {
        let mut best_noise = f64::INFINITY;
        let mut worst_tail = 0.0f64;
        let mut subnormals = 0usize;
        let mut zero_after = None;
        // Three repeats; keep the fastest time for each measurement to reject scheduling noise.
        let mut tail_times = vec![f64::INFINITY; MAX_CHUNKS];
        for _ in 0..3 {
            let mut unit = make();
            let inputs = unit.inputs();
            prepare(unit.as_mut(), SR);
            let noise = stimulus(Stimulus::Noise, inputs, CHUNK * 2, SR);
            let (t, _) = timed(unit.as_mut(), &noise);
            best_noise = best_noise.min(t);

            prepare(unit.as_mut(), SR);
            let impulse = stimulus(Stimulus::Impulse, inputs, CHUNK, SR);
            let silence = vec![vec![0.0f32; CHUNK]; inputs];
            subnormals = 0;
            zero_after = None;
            for (chunk, slot) in tail_times.iter_mut().enumerate() {
                let input = if chunk == 0 { &impulse } else { &silence };
                let (t, out) = timed(unit.as_mut(), input);
                *slot = slot.min(t);
                let s = stats(&out);
                subnormals += s.subnormal;
                if s.peak == 0.0 && s.subnormal == 0 && zero_after.is_none() && chunk > 0 {
                    zero_after = Some(chunk);
                }
            }
        }
        for t in &tail_times {
            worst_tail = worst_tail.max(*t);
        }
        let ratio = worst_tail / best_noise;
        let zero_text = zero_after.map_or("never".to_string(), |c| c.to_string());
        println!(
            "{name:32} {best_noise:10.2} {worst_tail:12.2} {ratio:9.2} {subnormals:12} {zero_text:>10}"
        );
        let _ = writeln!(
            table,
            "{name}\t{best_noise:.3}\t{worst_tail:.3}\t{ratio:.3}\t{subnormals}\t{zero_text}"
        );
    }
    std::fs::write(measure_dir().join("denormal.tsv"), table).expect("denormal table written");
}
