//! Golden tests: every registry entry is rendered with fixed inputs and compared
//! with a committed manifest (`tests/golden/manifest.tsv`).
//!
//! Environment:
//! - `GOLDEN_UPDATE=1` rewrites the manifest and the local reference renders
//!   in `__golden/reference/` (uncommitted).
//! - `GOLDEN_LEVEL=identical` (default) requires every sample to be bit-equal.
//! - `GOLDEN_LEVEL=transparent` accepts differences at or below -120 dBFS,
//!   measured against the local reference renders.
//! - `GOLDEN_LEVEL=none` renders everything but compares nothing. Used for coverage runs:
//!   the manifest is only valid for the release profile and the toolchain that produced it,
//!   because floating-point results differ between optimisation levels.

#[path = "support/harness.rs"]
mod harness;
#[path = "support/registry.rs"]
mod registry;

use harness::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

const SAMPLE_RATES: [f64; 2] = [44_100.0, 48_000.0];
const BLOCK: usize = 64;
const RESPONSE_POINTS: usize = 64;
const TRANSPARENT_DB: f64 = -120.0;

fn manifest_path() -> PathBuf {
    repo_root().join("tests").join("golden").join("manifest.tsv")
}

fn reference_dir() -> PathBuf {
    repo_root().join("__golden").join("reference")
}

fn file_key(key: &str) -> String {
    key.replace(['/', '\t', ' '], "_")
}

fn write_raw(key: &str, channels: &[Vec<f32>]) {
    let dir = reference_dir();
    std::fs::create_dir_all(&dir).expect("reference directory can be created");
    let mut bytes = Vec::new();
    for channel in channels {
        for value in channel {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    std::fs::write(dir.join(format!("{}.f32", file_key(key))), bytes).expect("reference written");
}

fn read_raw(key: &str, shape: &[Vec<f32>]) -> Option<Vec<Vec<f32>>> {
    let bytes = std::fs::read(reference_dir().join(format!("{}.f32", file_key(key)))).ok()?;
    let total: usize = shape.iter().map(Vec::len).sum();
    if bytes.len() != total * 4 {
        return None;
    }
    let mut values = bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    let mut out = Vec::new();
    for channel in shape {
        out.push(values.by_ref().take(channel.len()).collect());
    }
    Some(out)
}

/// One rendered case: manifest key, manifest value, and the samples.
struct Case {
    key: String,
    value: String,
    samples: Vec<Vec<f32>>,
}

fn render_all() -> Vec<Case> {
    let mut cases = Vec::new();
    for entry in registry::registry() {
        for sample_rate in SAMPLE_RATES {
            let samples = (sample_rate / 10.0) as usize;
            let mut unit = (entry.make)();
            let inputs = unit.inputs();
            let stimuli: &[Stimulus] = if inputs == 0 {
                &[Stimulus::Impulse]
            } else {
                &Stimulus::ALL
            };
            for &kind in stimuli {
                prepare(unit.as_mut(), sample_rate);
                let input = stimulus(kind, inputs, samples, sample_rate);
                let output = render_block(unit.as_mut(), &input, samples, BLOCK);
                let s = stats(&output);
                let signal = if inputs == 0 { "generator" } else { kind.name() };
                let key = format!("{}\t{}\t{}", entry.name, sample_rate as u32, signal);
                let value = format!(
                    "{}\t{}\t{:016x}\t{:.9e}\t{:.9e}\t{}\t{}",
                    output.len(),
                    samples,
                    hash_channels(&output),
                    s.peak,
                    s.rms,
                    s.non_finite,
                    s.subnormal
                );
                cases.push(Case {
                    key,
                    value,
                    samples: output,
                });
            }
            // Analytic frequency response and latency, where the node reports them.
            prepare(unit.as_mut(), sample_rate);
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let mut reported = 0usize;
            for output in 0..unit.outputs() {
                for frequency in log_frequencies(20.0, sample_rate * 0.45, RESPONSE_POINTS) {
                    if let Some(response) = unit.response(output, frequency) {
                        reported += 1;
                        for part in [response.re, response.im] {
                            for byte in part.to_bits().to_le_bytes() {
                                hash ^= byte as u64;
                                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                            }
                        }
                    }
                }
            }
            let latency = match unit.latency() {
                Some(latency) => format!("{latency:.6}"),
                None => "none".to_string(),
            };
            cases.push(Case {
                key: format!("{}\t{}\tresponse", entry.name, sample_rate as u32),
                value: format!("{reported}\t{hash:016x}\tlatency={latency}"),
                samples: Vec::new(),
            });
        }
    }
    cases
}

fn manifest_text(cases: &[Case]) -> String {
    let mut text = String::from(
        "# entry\tsample_rate\tsignal\tchannels\tsamples\thash\tpeak\trms\tnon_finite\tsubnormal\n\
         # entry\tsample_rate\tresponse\tpoints_reported\thash\tlatency\n",
    );
    for case in cases {
        let _ = writeln!(text, "{}\t{}", case.key, case.value);
    }
    text
}

fn parse_manifest(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(4, '\t');
        let (Some(a), Some(b), Some(c), Some(rest)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            panic!("malformed manifest line: {line}");
        };
        map.insert(format!("{a}\t{b}\t{c}"), rest.to_string());
    }
    map
}

#[test]
fn golden_renders_match_manifest() {
    let cases = render_all();

    // Rendering twice in one process must give the same result, or the golden is meaningless.
    let again = render_all();
    for (a, b) in cases.iter().zip(again.iter()) {
        assert_eq!(a.key, b.key);
        assert_eq!(a.value, b.value, "render of {} is not repeatable", a.key);
    }

    if std::env::var("GOLDEN_UPDATE").is_ok() {
        let path = manifest_path();
        std::fs::create_dir_all(path.parent().expect("manifest has a parent"))
            .expect("golden directory can be created");
        std::fs::write(&path, manifest_text(&cases)).expect("manifest written");
        for case in &cases {
            if !case.samples.is_empty() {
                write_raw(&case.key, &case.samples);
            }
        }
        println!("golden manifest updated: {} cases", cases.len());
        return;
    }

    if matches!(std::env::var("GOLDEN_LEVEL").as_deref(), Ok("none")) {
        println!("golden: {} cases rendered, comparison skipped (GOLDEN_LEVEL=none)", cases.len());
        return;
    }
    let transparent = matches!(std::env::var("GOLDEN_LEVEL").as_deref(), Ok("transparent"));
    let text = std::fs::read_to_string(manifest_path())
        .expect("tests/golden/manifest.tsv exists; run with GOLDEN_UPDATE=1 to create it");
    let expected = parse_manifest(&text);

    let mut failures = Vec::new();
    let mut tolerated = 0usize;
    let mut seen = 0usize;
    for case in &cases {
        seen += 1;
        let Some(want) = expected.get(&case.key) else {
            failures.push(format!("{}: not in manifest", case.key.replace('\t', " ")));
            continue;
        };
        if *want == case.value {
            continue;
        }
        let diff = read_raw(&case.key, &case.samples)
            .and_then(|reference| max_abs_diff(&reference, &case.samples));
        let diff_db = diff.map(db);
        if transparent && matches!(diff_db, Some(d) if d <= TRANSPARENT_DB) {
            tolerated += 1;
            continue;
        }
        let detail = match diff_db {
            Some(d) => format!("largest difference {d:.1} dBFS"),
            None => "no local reference render to measure against".to_string(),
        };
        failures.push(format!(
            "{}: {}\n    want {}\n    got  {}",
            case.key.replace('\t', " "),
            detail,
            want.replace('\t', " "),
            case.value.replace('\t', " ")
        ));
    }
    if expected.len() != seen {
        failures.push(format!(
            "manifest has {} cases, harness produced {}",
            expected.len(),
            seen
        ));
    }
    println!(
        "golden: {} cases, {} tolerated at transparent level, {} failed",
        seen,
        tolerated,
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} golden mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
