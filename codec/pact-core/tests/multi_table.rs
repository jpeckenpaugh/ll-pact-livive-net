//! Self-contained PACT/0.2 (multi-table) test. Builds a tiny pack in memory,
//! so it runs without any binary fixtures.

use std::vec::Vec;

fn u32le(n: usize) -> [u8; 4] {
    (n as u32).to_le_bytes()
}

fn varint(mut n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            return out;
        }
    }
}

fn build_pack() -> Vec<u8> {
    // sha256("") — the empty sidecar commitment.
    const EMPTY_SHA: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let mut p = Vec::new();
    p.extend_from_slice(b"PAMT");
    p.push(2); // version
    p.extend_from_slice(&u32le(1)); // n_tables
    p.extend_from_slice(&u32le(0)); // n_shas
    p.extend_from_slice(&u32le(1)); // scratch_slots
    p.push(64);
    p.extend_from_slice(EMPTY_SHA.as_bytes());

    // table "t": 2 rows, columns a(int), b(string), c(float)
    p.push(1);
    p.extend_from_slice(b"t");
    p.extend_from_slice(&u32le(2)); // n_rows
    p.extend_from_slice(&u32le(3)); // n_cols
    p.push(1);
    p.extend_from_slice(b"a");
    p.push(0);
    p.push(1);
    p.extend_from_slice(b"b");
    p.push(1);
    p.push(1);
    p.extend_from_slice(b"c");
    p.push(2);

    p.extend_from_slice(&u32le(0)); // n_symbols
    p.extend_from_slice(&u32le(1)); // n_words
    p.extend_from_slice(&varint(2));
    p.extend_from_slice(b"hi");
    p.extend_from_slice(&u32le(0)); // n_combos

    // row 1: a=1, b="hi" (word id 0), c=1.0
    p.push(0);
    p.extend_from_slice(&varint(2)); // zigzag(1)
    p.extend_from_slice(&varint(1)); // 1 item
    p.extend_from_slice(&varint((0 << 2) | 1)); // word 0
    p.push(0);
    p.extend_from_slice(&varint(3));
    p.extend_from_slice(b"1.0");

    // row 2: nulls
    p.push(1);
    p.extend_from_slice(&varint(0xFFFF_FFFF));
    p.push(1);

    p
}

#[test]
fn multi_table_roundtrip() {
    let pack = build_pack();
    let sidecar: &[u8] = &[];
    let expected = br#"{"tables":{"t":[{"a":1,"b":"hi","c":1.0},{"a":null,"b":null,"c":null}]}}"#;

    let n_scratch = pact_core::scratch_len(&pack).unwrap();
    assert_eq!(n_scratch, 1);
    let mut scratch = vec![0u32; n_scratch];
    let n = pact_core::canonical_len(&pack, sidecar, &mut scratch).unwrap();
    let mut out = vec![0u8; n];
    let got = pact_core::restore_pack(&pack, sidecar, &mut scratch, &mut out).unwrap();

    assert_eq!(&out[..got], expected);
}

#[test]
fn multi_table_rejects_bad_sidecar_commit() {
    let mut pack = build_pack();
    // Flip one byte of the embedded sidecar hash.
    let hash_start = 4 + 1 + 4 + 4 + 4 + 1;
    pack[hash_start] = b'0';
    let mut scratch = vec![0u32; pact_core::scratch_len(&pack).unwrap()];
    let mut out = vec![0u8; 4096];
    let err = pact_core::restore_pack(&pack, &[], &mut scratch, &mut out).unwrap_err();
    assert_eq!(err, pact_core::PactError::SidecarHashMismatch);
}
