//! Restore a PACT pack + sidecar to canonical JSON.
//!
//!   cargo run --example restore -- <pack> <sidecar> [--expect <canonical.json>] [--out <file>]
//!
//! Exits non-zero on failure. Uses a `std` harness around the no_std core.

use std::env;
use std::fs;
use std::process;

fn main() {
    let mut args = env::args().skip(1);
    let pack_path = match args.next() {
        Some(p) => p,
        None => {
            eprintln!("usage: restore <pack> <sidecar> [--expect <json>] [--out <file>]");
            process::exit(2);
        }
    };
    let side_path = args.next().expect("missing sidecar path");
    let mut expect_path = None;
    let mut out_path = None;
    let rest: Vec<String> = args.collect();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--expect" => {
                expect_path = Some(rest.get(i + 1).cloned().expect("--expect needs a path"));
                i += 2;
            }
            "--out" => {
                out_path = Some(rest.get(i + 1).cloned().expect("--out needs a path"));
                i += 2;
            }
            other => panic!("unknown arg {other}"),
        }
    }

    let pack = fs::read(&pack_path).expect("read pack");
    let sidecar = fs::read(&side_path).expect("read sidecar");

    let n_scratch = pact_core::scratch_len(&pack).expect("scratch_len");
    let mut scratch = vec![0u32; n_scratch];
    let n_out = pact_core::canonical_len(&pack, &sidecar, &mut scratch).expect("canonical_len");
    let mut out = vec![0u8; n_out];
    let n = pact_core::restore_pack(&pack, &sidecar, &mut scratch, &mut out).expect("restore_pack");
    assert_eq!(n, n_out);

    if let Some(p) = out_path {
        fs::write(&p, &out[..n]).expect("write out");
        println!("wrote {n} bytes -> {p}");
    }

    if let Some(p) = expect_path {
        let expect = fs::read(&p).expect("read expected");
        let ok = out[..n] == expect[..];
        println!("PACK={pack_path}");
        println!("SCRATCH_SLOTS={n_scratch}");
        println!("CANONICAL_BYTES={n}");
        println!("MATCH={ok}");
        if !ok {
            process::exit(1);
        }
    } else {
        println!("OK {n} bytes");
    }
}
