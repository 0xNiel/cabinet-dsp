//! Checks that the registry builds and covers the public constructors.

#[path = "support/registry.rs"]
mod registry;

use std::collections::BTreeSet;

#[test]
fn registry_builds_and_names_are_unique() {
    let mut names = BTreeSet::new();
    for entry in registry::registry() {
        let unit = (entry.make)();
        println!(
            "{:28} {:11} in {} out {}",
            entry.name,
            entry.family,
            unit.inputs(),
            unit.outputs()
        );
        assert!(names.insert(entry.name), "duplicate entry {}", entry.name);
    }
}

/// Every `pub fn` in the 32-bit prelude that returns a node must be covered
/// by a registry entry or be listed in `EXCLUDED` with a reason.
#[test]
fn registry_covers_every_public_constructor() {
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/prelude32.rs"))
        .expect("prelude32.rs is readable");
    let mut public = BTreeSet::new();
    for line in source.lines() {
        if let Some(rest) = line.strip_prefix("pub fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            public.insert(name);
        }
    }
    let mut covered = BTreeSet::new();
    for entry in registry::registry() {
        for name in entry.covers {
            covered.insert((*name).to_string());
        }
    }
    for (name, _reason) in registry::EXCLUDED {
        covered.insert((*name).to_string());
    }
    let missing: Vec<_> = public.difference(&covered).collect();
    let stale: Vec<_> = covered.difference(&public).collect();
    println!("public constructors: {}", public.len());
    println!("covered: {}", covered.len());
    assert!(missing.is_empty(), "constructors without an entry: {missing:?}");
    assert!(stale.is_empty(), "entries naming unknown constructors: {stale:?}");
}
