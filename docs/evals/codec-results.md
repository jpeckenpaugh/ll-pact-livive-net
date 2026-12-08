# NSC codec results (evidence snapshot)

Source implementation: `codec/nsc/` (`src/lib.rs` is `#![no_std]` core).

## NSC stages

- **NSC0-NSC2:** LZSS-style no_std compressor, 32 KiB window, hash-chain + lazy matching, block-mesh parallel harness. NSC2 round-trip byte-equal.
- **NSC3:** fixed-Huffman raw deflate (RFC 1951 type 1) + CRC32/ZIP writer. Forward interop: system `unzip -t/-p` accepts NSC ZIP.
- **NSC4:** raw deflate inflater (types 0/1/2) + minimal ZIP reader. Reverse interop: NSC reads system `zip -9` ZIP (method 8/0), CRC/size verified.
- **NSC5:** dynamic-Huffman deflate (RFC 1951 type 2), deterministic parse, configurable runtime.

## ZIP interop (NSC3/NSC5)

| Input | Size | NSC3 raw deflate | NSC3 ZIP | System `zip -9` | System unzip NSC3 | NSC read system zip |
|---|---:|---:|---:|---:|---:|---:|
| random_1024.txt | 1,024 | 890 | 1,018 | 876 | OK/byte-equal | OK |
| random_10240.txt | 10,240 | 6,124 | 6,254 | 5,278 | OK/byte-equal | OK |
| random_102400.txt | 102,400 | 54,091 | 54,223 | 46,311 | OK/byte-equal | OK |
| commit_event.min.json | 841,438 | 323,113 | 323,253 | 243,118 | OK/byte-equal | OK |

NSC5 also produced system-unzip-readable ZIPs and NSC-readable system ZIPs in the same harness runs.

## NSC5 configurable runtime (32 KiB window)

Knobs (`SearchConfig`): `chain_depth`, `search_targets`, `nice_len`, `parse_width`, `lazy_matching`, `block_split`/`block_size`, `cost_model_iters`.

Presets: `fast`, `balanced` (default), `wide`, `aggressive`; custom configs supported.

## Strategy matrix (raw deflate bytes; inflate + system unzip OK)

| Input | System `zip -9` | fast | +multi-search (t16/d64) | +iter2 | +fixed block 16k | +aggr width w16 (DP-lite) | +aggr width w64/t64 | max combined |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| random_1024 (1,024) | 876 | 695 | 695 (+0.00%) | 695 (+0.00%) | 695 (+0.00%) | 735 (+5.76%) | 735 (+5.76%) | 735 (+5.76%) |
| random_10240 (10,240) | 5,278 | 5,107 | 5,107 (+0.00%) | 5,107 (+0.00%) | 5,107 (+0.00%) | 5,288 (+3.54%) | 5,288 (+3.54%) | 5,274 (+3.27%) |
| random_102400 (102,400) | 46,311 | 46,352 | 46,351 (-0.00%) | 46,350 (-0.00%) | 49,778 (+7.39%) | 46,165 (-0.40%) | 46,163 (-0.41%) | 50,937 (+9.89%) |
| commit_event.min.json (841,438) | 243,118 | 252,950 | 251,384 (-0.62%) | 251,429 (-0.60%) | 264,941 (+4.74%) | 251,135 (-0.72%) | 250,410 (-1.00%) | 276,554 (+9.33%) |

## Readout

- Best measured on real JSON (841 KB): deeper search + bounded DP-lite (`w64/t64`) ~1.0% smaller than fast baseline.
- Low-entropy random fixtures can regress under DP-lite cost assumptions.
- Fixed 16 KB split is currently harmful (hash reset per block; no cross-block refs).
- NSC5 is ZIP-compatible and valid, but still behind `zip -9` on larger/structured streams.
- Configurability matters: max config regressed on some cases.

## Reproduce

```bash
cd codec/nsc
cargo test --lib
cargo build --release
./target/release/nsc ../../examples/commit_event/commit_event.min.json /tmp/nsc_out
```
