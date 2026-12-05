//! Baseline survey of every registry entry. Records, per node:
//! - heap allocations and frees while processing (block path and tick path),
//! - whether the block path and the tick path agree,
//! - whether output depends on block size,
//! - whether `reset` reproduces the first render.
//!
//! This test records data into `survey.tsv` in the measurement directory.
//! It does not fail on findings; later phases turn each column into an enforced test.

#[path = "support/harness.rs"]
mod harness;
#[path = "support/registry.rs"]
mod registry;

use harness::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fmt::Write as _;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    static FREES: Cell<u64> = const { Cell::new(0) };
}

/// Allocator that counts allocations and frees made on a thread while counting is switched on.
struct CountingAllocator;

// SAFETY: every method forwards to `System` with the arguments unchanged; the counters are
// plain thread-local cells that do not allocate.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCATIONS.try_with(|a| a.set(a.get() + 1));
            }
        });
        // SAFETY: forwarded unchanged.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = FREES.try_with(|f| f.set(f.get() + 1));
            }
        });
        // SAFETY: forwarded unchanged.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCATIONS.try_with(|a| a.set(a.get() + 1));
            }
        });
        // SAFETY: forwarded unchanged.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// Run `f` and return (allocations, frees) it made on this thread.
fn count<R>(f: impl FnOnce() -> R) -> (R, u64, u64) {
    ALLOCATIONS.with(|a| a.set(0));
    FREES.with(|f| f.set(0));
    COUNTING.with(|c| c.set(true));
    let result = f();
    COUNTING.with(|c| c.set(false));
    (result, ALLOCATIONS.with(Cell::get), FREES.with(Cell::get))
}

fn fmt_db(diff: Option<f64>) -> String {
    match diff {
        None => "shape".to_string(),
        Some(0.0) => "identical".to_string(),
        Some(d) if d.is_infinite() => "non-finite".to_string(),
        Some(d) => format!("{:.1}", db(d)),
    }
}

#[test]
fn survey_every_node() {
    const SR: f64 = 44_100.0;
    const SAMPLES: usize = 12_800;
    let mut table = String::from(
        "entry\tfamily\tinputs\toutputs\tallocs_first_block\tallocs_block\tfrees_block\tallocs_tick\tfrees_tick\ttick_vs_block_db\tblock7_vs_block64_db\treset_repeat_db\n",
    );
    let mut allocating = Vec::new();
    let mut tick_mismatch = Vec::new();
    let mut block_dependent = Vec::new();
    let mut reset_broken = Vec::new();
    let entries = registry::registry();
    let total = entries.len();

    for entry in entries {
        let mut unit = (entry.make)();
        let inputs = unit.inputs();
        let outputs = unit.outputs();
        let input = stimulus(Stimulus::Noise, inputs, SAMPLES, SR);

        // Allocation in the very first block after `allocate`.
        prepare(unit.as_mut(), SR);
        let (_, first_allocs, _) = count(|| render_block_no_collect(unit.as_mut(), &input, 64, 64));

        // Steady state, block path: 4 warm-up blocks, then 200 counted blocks.
        prepare(unit.as_mut(), SR);
        render_block_no_collect(unit.as_mut(), &input, 256, 64);
        let (_, block_allocs, block_frees) =
            count(|| render_block_no_collect(unit.as_mut(), &input, SAMPLES, 64));

        // Steady state, tick path.
        prepare(unit.as_mut(), SR);
        let mut frame_in = vec![0.0f32; inputs];
        let mut frame_out = vec![0.0f32; outputs];
        for _ in 0..256 {
            unit.tick(&frame_in, &mut frame_out);
        }
        let (_, tick_allocs, tick_frees) = count(|| {
            for i in 0..SAMPLES {
                for (channel, data) in input.iter().enumerate() {
                    frame_in[channel] = data[i];
                }
                unit.tick(&frame_in, &mut frame_out);
            }
        });

        // Equivalence checks.
        prepare(unit.as_mut(), SR);
        let block64 = render_block(unit.as_mut(), &input, SAMPLES, 64);
        unit.reset();
        let after_reset = render_block(unit.as_mut(), &input, SAMPLES, 64);
        prepare(unit.as_mut(), SR);
        let block7 = render_block(unit.as_mut(), &input, SAMPLES, 7);
        prepare(unit.as_mut(), SR);
        let ticked = render_tick(unit.as_mut(), &input, SAMPLES);

        let tick_diff = max_abs_diff(&block64, &ticked);
        let block_diff = max_abs_diff(&block64, &block7);
        let reset_diff = max_abs_diff(&block64, &after_reset);

        if block_allocs + tick_allocs + block_frees + tick_frees > 0 {
            allocating.push(format!(
                "{} (block {}/{} tick {}/{})",
                entry.name, block_allocs, block_frees, tick_allocs, tick_frees
            ));
        }
        // -80 dBFS: the existing upstream tests use a 1e-4 tolerance for this comparison.
        if !matches!(tick_diff, Some(d) if d <= 1.0e-4) {
            tick_mismatch.push(format!("{} ({})", entry.name, fmt_db(tick_diff)));
        }
        if !matches!(block_diff, Some(d) if d <= 1.0e-4) {
            block_dependent.push(format!("{} ({})", entry.name, fmt_db(block_diff)));
        }
        if !matches!(reset_diff, Some(d) if d == 0.0) {
            reset_broken.push(format!("{} ({})", entry.name, fmt_db(reset_diff)));
        }

        let _ = writeln!(
            table,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            entry.name,
            entry.family,
            inputs,
            outputs,
            first_allocs,
            block_allocs,
            block_frees,
            tick_allocs,
            tick_frees,
            fmt_db(tick_diff),
            fmt_db(block_diff),
            fmt_db(reset_diff)
        );
    }

    let path = measure_dir().join("survey.tsv");
    std::fs::write(&path, table).expect("survey written");

    println!("survey: {total} entries -> {}", path.display());
    println!(
        "allocate or free while processing: {} of {total}",
        allocating.len()
    );
    for line in &allocating {
        println!("  {line}");
    }
    println!(
        "tick and block paths differ by more than -80 dBFS: {} of {total}",
        tick_mismatch.len()
    );
    for line in &tick_mismatch {
        println!("  {line}");
    }
    println!(
        "output depends on block size by more than -80 dBFS: {} of {total}",
        block_dependent.len()
    );
    for line in &block_dependent {
        println!("  {line}");
    }
    println!(
        "reset does not reproduce the first render exactly: {} of {total}",
        reset_broken.len()
    );
    for line in &reset_broken {
        println!("  {line}");
    }
}

/// Like `harness::render_block` but discards output, so the harness itself does not allocate
/// inside the counted region beyond its two fixed buffers (allocated before counting starts
/// is not possible here, so they are subtracted by construction: `BufferVec::new` is called
/// outside the counted closure).
fn render_block_no_collect(
    unit: &mut dyn cabinet_dsp::audiounit::AudioUnit,
    input: &[Vec<f32>],
    samples: usize,
    block: usize,
) {
    BUFFERS.with(|cell| {
        let mut slot = cell.borrow_mut();
        let needs_new = match slot.as_ref() {
            Some((i, o)) => i.channels() != input.len() || o.channels() != unit.outputs(),
            None => true,
        };
        if needs_new {
            let was = COUNTING.with(|c| c.replace(false));
            *slot = Some((
                cabinet_dsp::buffer::BufferVec::new(input.len()),
                cabinet_dsp::buffer::BufferVec::new(unit.outputs()),
            ));
            COUNTING.with(|c| c.set(was));
        }
        let (input_buffer, output_buffer) = slot.as_mut().expect("buffers exist");
        let mut i = 0;
        while i < samples {
            let n = (samples - i).min(block);
            for (channel, data) in input.iter().enumerate() {
                for j in 0..n {
                    input_buffer.set_f32(channel, j, data.get(i + j).copied().unwrap_or(0.0));
                }
            }
            unit.process(n, &input_buffer.buffer_ref(), &mut output_buffer.buffer_mut());
            i += n;
        }
    });
}

thread_local! {
    static BUFFERS: std::cell::RefCell<Option<(cabinet_dsp::buffer::BufferVec, cabinet_dsp::buffer::BufferVec)>> =
        const { std::cell::RefCell::new(None) };
}
