//! One benchmark per registry entry: one second of audio at 44.1 kHz through the block path.
//! Run with `cargo bench --bench nodes -- --save-baseline <name>`.

#[path = "../tests/support/harness.rs"]
mod harness;
#[path = "../tests/support/registry.rs"]
mod registry;

use criterion::{Criterion, criterion_group, criterion_main};
use cabinet_dsp::buffer::BufferVec;
use std::time::Duration;

const SR: f64 = 44_100.0;
const SAMPLES: usize = 44_100;

fn node_benchmarks(c: &mut Criterion) {
    for entry in registry::registry() {
        let mut unit = (entry.make)();
        let inputs = unit.inputs();
        let outputs = unit.outputs();
        let input = harness::stimulus(harness::Stimulus::Noise, inputs, SAMPLES * 2, SR);
        let mut input_buffer = BufferVec::new(inputs);
        let mut output_buffer = BufferVec::new(outputs);
        harness::prepare(unit.as_mut(), SR);
        let id = format!("{}/{}", entry.family, entry.name.replace('/', "-"));
        c.bench_function(&id, |b| {
            b.iter(|| {
                let mut i = 0;
                while i < SAMPLES {
                    let n = (SAMPLES - i).min(64);
                    for (channel, data) in input.iter().enumerate() {
                        for j in 0..n {
                            input_buffer.set_f32(channel, j, data[i + j]);
                        }
                    }
                    unit.process(n, &input_buffer.buffer_ref(), &mut output_buffer.buffer_mut());
                    i += n;
                }
                if outputs > 0 {
                    core::hint::black_box(output_buffer.at_f32(0, 0));
                }
            })
        });
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_millis(1200))
        .sample_size(20);
    targets = node_benchmarks
}
criterion_main!(benches);
