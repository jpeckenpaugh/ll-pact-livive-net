# PACT × PADR wire contract

**Decision:** pack with **PADR + ZIP**; restore with **PACT (`no_std` Rust → wasm32)**.

This document pins the byte-level contract between those two halves so the
packer and the client decoder can evolve independently. It is the source of
truth for the restorer in `codec/pact-core/` and the wasm shim in
`codec/pact-wasm/`.

## 1. Layering

```
source (JSON / DB dump)
   │  PADR reduce
   ▼
┌──────────────────────────────────────────────┐
│ inner payload (PACT)                         │
│   commit_event.pact   binary PACT/0.1 pack   │
│   sha_sidecar.bin     cold SHA bytes         │
│   manifest.json       contract / hashes      │
└──────────────────────────────────────────────┘
   │  ZIP -9 (transport only)
   ▼
bundle.zip  ──►  store / ship
   │
   ▼  client
unzip (nsc::zip, no_std) → inflate (nsc::inflate, no_std)
   → decode PACT (pact-core, no_std) → canonical JSON
   → verify sidecar sha256 + byte-compare canonical JSON
```

Rules of thumb:

- **ZIP is transport, not format.** It may be replaced (HTTP, tar, raw) without
  touching the PACT contract.
- **PACT is the payload contract.** It carries its own sidecar commitment, so a
  client can verify even if `manifest.json` is missing.
- **The SHA sidecar is lazy.** Clients that only need local handles never
  download it; the pack still references sidecar IDs.

## 2. Pack side (PADR)

Produce, per dataset:

| Entry | Required | Notes |
|---|---|---|
| `commit_event.pact` | yes | binary container (§4) |
| `sha_sidecar.bin` | yes | `20 bytes × n_shas`, deterministic order |
| `manifest.json` | recommended | human/audit record (§3) |

Then:

```bash
zip -9 -q bundle.zip commit_event.pact sha_sidecar.bin manifest.json
```

`bundle.zip` entry order should keep the `.pact` first (the reference producer
does) so a streaming reader can start decoding before the sidecar lands.

### Manifest (informative)

```json
{
  "format": "PACT/0.1",
  "source_rows": 2690,
  "columns": ["repo_id", "sha", "..."],
  "main": "commit_event.pact",
  "sha_sidecar": "sha_sidecar.bin",
  "sha_sidecar_sha256": "fa26bb0d...b717b5",
  "sha_count": 5324,
  "symbol_count": 65,
  "word_count": 4299,
  "combo_count": 123
}
```

The pack embeds the same `sha256(sidecar)` hex, so the manifest is advisory for
the restorer but required for audit/handoff.

## 3. Canonicalization (pinned)

Byte-for-byte verification uses:

```python
json.dumps(obj, ensure_ascii=False, separators=(",", ":"))
```

- no insignificant whitespace, **no trailing newline**
- key order = original insertion order = PACT column order
- non-ASCII passed through as UTF-8 (no `\uXXXX` for printable text)
- escaping: `\" \\ \b \t \n \f \r`, other bytes `< 0x20` as `\u00xx` (lowercase)

The restorer emits exactly this form directly from the binary pack; it never
builds a JSON DOM.

Float cells are stored as the **raw Python `repr` token** (e.g. `1.0`, `0.4`)
so Python and Rust cannot disagree on float formatting. The decoder copies the
token verbatim.

## 4. PACT binary layouts

Two containers share the row/table encoding. All integers little-endian;
`varint` = LEB128 unsigned.

Cell kinds (per column):

| kind | meaning | encoding |
|---:|---|---|
| 0 | int | `u8 is_null`; if 0 `varint zigzag(i64)` |
| 1 | string | `varint n_items`; `0xFFFFFFFF` = null; else items |
| 2 | float | `u8 is_null`; if 0 `varint len` + ascii raw JSON number |
| 3 | SHA-string | same as kind 1; producer may use the SHA fast path |

String item = `varint((local_id << 2) | tag)` with
`tag 0=symbol 1=word 2=sha(local sidecar id) 3=combo`.

### 4a. PACT/0.1 — single table (`magic = "PACT"`)

Used by `commit_event`. Layout is the same table body described in 4b, but
flattened: header fields, then columns, symbols, words, the **sidecar commit**,
combos, rows. The sidecar commit sits between words and combos.

```text
"PACT"
u32 n_symbols, n_words, n_shas, n_combos, n_rows, n_cols
columns[n_cols]:  u8 name_len, name.., u8 kind
symbols[n_symbols]: u8 len, utf8..
words[n_words]:     varint len, utf8..
u8 hash_len, ascii_hex(sha256(sidecar))..
combos[n_combos]:  u8 n(2|3), varint symbol_id * n
rows[n_rows][n_cols]
```

### 4b. PACT/0.2 — multi-table (`magic = "PAMT"`, version 2)

Used by the full `grail.db` pipeline. Emits canonical JSON of the shape
`{"tables":{"<name>":[rows...], ...}}` with tables in pack order (the producer
uses sorted table names) and rows/columns in stored order.

```text
"PAMT", u8 version = 2
u32 n_tables
u32 n_shas
u32 scratch_slots                     # max over tables of sym+word+combo
u8 hash_len, ascii_hex(sha256(sidecar))..

table[n_tables]:
  u8 name_len, name[..]
  u32 n_rows
  u32 n_cols
  columns[n_cols]: u8 name_len, name.., u8 kind
  u32 n_symbols, symbols[n_symbols]: u8 len, utf8..
  u32 n_words,   words[n_words]:     varint len, utf8..
  u32 n_combos,  combos[n_combos]:   u8 n(2|3), varint symbol_id * n
  rows[n_rows][n_cols]                 # row-major
```

Notes:

- `zigzag`: `(n << 1) ^ (n >> 63)` for signed; inverse on decode.
- SHA strings are never stored inline: tag `2` + `local_id` indexes the shared,
  global sidecar entry at `sidecar[local_id*20 .. +20]`, hex-encoded on emit.
  Only SHA-capable columns (kind 3) use the fast path.
- Combos hold only **symbol** ids (punctuation), joined with no separator.
- `scratch_slots` is an advisory sizing hint; the decoder still bounds-checks.

## 5. Restore side (PACT)

`codec/pact-core` exposes allocation-free entry points (v1/v2 auto-detected):

```rust
pact_core::scratch_len(pack) -> usize            // u32 slots to index tables
pact_core::canonical_len(pack, sidecar, &mut scratch) -> usize
pact_core::restore_pack(pack, sidecar, &mut scratch, &mut out) -> usize
pact_core::restore_zip(zip, pack_buf, side_buf, &mut scratch, &mut out)
```

Steps:

1. Read the `.pact` entry → inflate (`nsc::zip::find_entry` /
   `find_entry_suffix(b".pact")` + `decompress_entry`).
2. Read the sidecar entry (`*.bin`) → inflate.
3. `scratch_len` → allocate `u32` scratch.
4. `canonical_len` → allocate exact output buffer.
5. `restore_pack` → canonical JSON bytes.
6. Contract checks (in `restore_pack`, before any output):
   - `sidecar.len() == n_shas * 20` → else `SidecarSizeMismatch`
   - `sha256(sidecar)` hex == embedded commit → else `SidecarHashMismatch`
7. Optional: byte-compare output against the reference canonical JSON hash.

The decoder validates the sidecar **before** emitting a single byte, so a
tampered sidecar fails closed.

## 6. no_std / wasm interface

`pact-core` is `#![no_std]`, has no allocator, no dependencies beyond the
`nsc` codec, and builds for `wasm32-unknown-unknown`.

`codec/pact-wasm` is a thin `std` `cdylib` that only manages wasm linear-memory
buffers (std is available on `wasm32-unknown-unknown`):

```text
pact_alloc(len) -> ptr
pact_free(ptr, len)
pact_scratch_len(pack_ptr, pack_len) -> n
pact_canonical_len(zip_ptr, zip_len) -> n
pact_restore_zip(zip_ptr, zip_len, out_ptr, out_cap) -> n
pact_restore_pack(pack_ptr, pack_len, side_ptr, side_len, out_ptr, out_cap) -> n
```

Errors: `-1` bad args, `-2` ZIP, `-3` PACT, `-4` output too small.

`pact_restore_zip` locates the payload by known PADR names first, then falls
back to the first `*.pact` / `*.bin` entries, so it works for both the
`commit_event` bundle and `grail.full.pact` bundles.

Build & verify:

```bash
cd codec/pact-wasm
cargo build --release --target wasm32-unknown-unknown
node examples/verify.mjs                       # golden commit_event
node examples/verify.mjs --pack ... --sidecar ... --expected ... --zip ...
```

Memory sizing: buffer sizes are driven by the pack (compressed) and the
canonical JSON (uncompressed). For the full `grail.db` bundle that is ~0.6 MB
pack + ~0.1 MB sidecar in, ~3.4 MB out — size wasm memory accordingly.

## 7. Status & open items

- ✅ `pact-core` decodes the golden `commit_event.pact` (PACT/0.1) to canonical
  JSON byte-for-byte.
- ✅ `pact-core` decodes the full 15-table `grail.full.pact` (PACT/0.2) to the
  3,367,699-byte canonical origin JSON byte-for-byte.
- ✅ `pact-wasm` restores both raw packs and ZIP bundles under Node, for both
  single-table and multi-table packs.
- ⏳ Shards: per-repo `.pact` shards + per-shard sidecars are the next
  dimensional reduction; the format already supports it (one pack per shard).
- ⏳ If a bundle contains multiple `*.pact` entries, the wasm suffix fallback
  picks the first — a shard-aware bundle should pass explicit entry names.

## 8. Reproduce

```bash
# single-table pack (commit_event example)
python3 tools/pact_pack.py examples/commit_event/commit_event.min.json --out /tmp/pact_out
zip -9 -q /tmp/bundle.zip /tmp/pact_out/commit_event.pact \
    /tmp/pact_out/sha_sidecar.bin /tmp/pact_out/manifest.json

# multi-table pack (full grail.db)
python3 tools/grail_full_pact.py /path/to/grail.db --out /tmp/grail_full_out
zip -9 -q /tmp/grail.full.zip /tmp/grail_full_out/grail.full.pact \
    /tmp/grail_full_out/grail.full.sha_sidecar.bin

# restore + byte-compare in Rust
cd codec/pact-core && cargo test
cargo run --example restore -- /tmp/grail_full_out/grail.full.pact \
    /tmp/grail_full_out/grail.full.sha_sidecar.bin \
    --expect /tmp/grail_full_out/grail.full.origin.json

# restore in wasm
cd codec/pact-wasm && cargo build --release --target wasm32-unknown-unknown
node examples/verify.mjs --pack /tmp/grail_full_out/grail.full.pact \
    --sidecar /tmp/grail_full_out/grail.full.sha_sidecar.bin \
    --expected /tmp/grail_full_out/grail.full.origin.json --zip /tmp/grail.full.zip
```

