use std::path::{Path, PathBuf};

use loka_shared::contracts::{build_registry, render_fixture_json, render_typescript, verify_all};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn fixture_path() -> PathBuf {
    repo_root()
        .join("shared")
        .join("tests")
        .join("fixtures")
        .join("dto_parity.json")
}

fn ts_contracts_path() -> PathBuf {
    repo_root()
        .join("frontend")
        .join("lib")
        .join("generated")
        .join("world-contracts.ts")
}

fn should_update() -> bool {
    std::env::var("UPDATE_CONTRACTS").as_deref() == Ok("1")
        || std::env::var("UPDATE_DTO_PARITY").as_deref() == Ok("1")
}

fn assert_fresh(path: &Path, expected: &str, label: &str) {
    if should_update() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, expected).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(path).unwrap_or_else(|err| {
        panic!(
            "missing generated {label} at {}: {err}. Regenerate with `./scripts/gen-contracts.sh`.",
            path.display()
        )
    });
    let committed = committed.replace("\r\n", "\n");
    assert_eq!(
        committed,
        expected,
        "generated {label} at {} is stale. Regenerate with `./scripts/gen-contracts.sh`.",
        path.display()
    );
}

#[test]
fn canonical_dto_parity_fixture_matches_rust_wire_serialization() {
    let registry = build_registry();
    verify_all(&registry).expect("wire contract registry must match real Rust serde_json serialization");
    let fixture = render_fixture_json(&registry);
    assert_fresh(&fixture_path(), &fixture, "wire fixture");
}

#[test]
fn generated_typescript_contracts_are_fresh() {
    let registry = build_registry();
    verify_all(&registry).expect("wire contract registry must match real Rust serde_json serialization");
    let ts = render_typescript(&registry);
    assert_fresh(&ts_contracts_path(), &ts, "TypeScript contracts");
}
