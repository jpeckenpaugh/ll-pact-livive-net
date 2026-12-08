//! Golden round-trip tests against the checked-in PACT example.
//!
//! The `.pact` + sidecar are **not committed** (binary artifacts). These tests
//! load them at runtime from `examples/commit_event/` and are skipped when the
//! fixtures are absent, so the repository still builds and tests cleanly.

use std::fs;
use std::path::PathBuf;
use std::vec;
use std::vec::Vec;

fn example_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/commit_event")
}

fn load(name: &str) -> Option<Vec<u8>> {
    fs::read(example_dir().join(name)).ok()
}

/// Expected canonical JSON = fixture with the single trailing newline removed.
fn expected_canonical(input: &[u8]) -> &[u8] {
    let mut end = input.len();
    while end > 0 && matches!(input[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &input[..end]
}

struct Fixture {
    pack: Vec<u8>,
    sidecar: Vec<u8>,
    input: Vec<u8>,
}

fn fixture() -> Option<Fixture> {
    Some(Fixture {
        pack: load("commit_event.pact")?,
        sidecar: load("sha_sidecar.bin")?,
        input: load("commit_event.min.json")?,
    })
}

macro_rules! fixture_or_skip {
    () => {
        match fixture() {
            Some(f) => f,
            None => {
                eprintln!("skipping: examples/commit_event/* fixtures not present (binary artifacts are not committed)");
                return;
            }
        }
    };
}

#[test]
fn golden_roundtrip() {
    let f = fixture_or_skip!();
    let n_scratch = pact_core::scratch_len(&f.pack).expect("scratch_len");
    let mut scratch: Vec<u32> = vec![0u32; n_scratch];

    let n_out = pact_core::canonical_len(&f.pack, &f.sidecar, &mut scratch).expect("canonical_len");
    let mut out: Vec<u8> = vec![0u8; n_out];
    let n = pact_core::restore_pack(&f.pack, &f.sidecar, &mut scratch, &mut out).expect("restore_pack");

    assert_eq!(n, n_out);
    assert_eq!(&out[..n], expected_canonical(&f.input), "canonical JSON mismatch");
}

#[test]
fn rejects_tampered_sidecar() {
    let f = fixture_or_skip!();
    let mut bad = f.sidecar.clone();
    bad[0] ^= 0xff;
    let n_scratch = pact_core::scratch_len(&f.pack).unwrap();
    let mut scratch: Vec<u32> = vec![0u32; n_scratch];
    let mut out: Vec<u8> = vec![0u8; 1 << 20];
    let err = pact_core::restore_pack(&f.pack, &bad, &mut scratch, &mut out).unwrap_err();
    assert_eq!(err, pact_core::PactError::SidecarHashMismatch);
}

#[test]
fn output_full_is_reported() {
    let f = fixture_or_skip!();
    let n_scratch = pact_core::scratch_len(&f.pack).unwrap();
    let mut scratch: Vec<u32> = vec![0u32; n_scratch];
    let mut out: Vec<u8> = vec![0u8; 8];
    let err = pact_core::restore_pack(&f.pack, &f.sidecar, &mut scratch, &mut out).unwrap_err();
    assert_eq!(err, pact_core::PactError::OutputFull);
}

#[test]
fn restore_from_zip_bundle() {
    let f = fixture_or_skip!();
    use std::process::Command;

    let dir = std::env::temp_dir().join("pact_core_zip_test");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("commit_event.pact"), &f.pack).unwrap();
    fs::write(dir.join("sha_sidecar.bin"), &f.sidecar).unwrap();
    let zip_path = dir.join("bundle.zip");
    let st = Command::new("zip")
        .arg("-9")
        .arg("-j")
        .arg(&zip_path)
        .arg(dir.join("commit_event.pact"))
        .arg(dir.join("sha_sidecar.bin"))
        .status()
        .unwrap();
    assert!(st.success());
    let zip_bytes = fs::read(&zip_path).unwrap();

    let n_scratch = pact_core::scratch_len(&f.pack).unwrap();
    let mut scratch: Vec<u32> = vec![0u32; n_scratch];
    let mut pack_buf: Vec<u8> = vec![0u8; f.pack.len()];
    let mut side_buf: Vec<u8> = vec![0u8; f.sidecar.len()];
    let mut out: Vec<u8> = vec![0u8; 1 << 20];

    let (n, pack_len, side_len) = pact_core::restore_zip(
        &zip_bytes,
        &mut pack_buf,
        &mut side_buf,
        &mut scratch,
        &mut out,
    )
    .expect("restore_zip");

    assert_eq!(pack_len, f.pack.len());
    assert_eq!(side_len, f.sidecar.len());
    assert_eq!(&out[..n], expected_canonical(&f.input));
}
