# PACT Overview & Quick Checks

## Core PACT ideas

- **Packed:** typed/binary/delta/sharded compact encoding.
- **Ablated:** remove/replace reconstructable detail with no semantic loss after restore.
- **Contractual:** manifest, hashes, deterministic canonicalization, provenance.
- **Transport:** initial pack + append deltas + lazy sidecars.

### COLD_ID (SHA sidecar rule)

For high-entropy IDs (e.g. 40-char SHA1), keep a local stable surrogate in the hot path and move canonical SHA bytes to a cold sidecar:

- hot: `$cold_sha` / local integer ID
- cold: canonical SHA in sidecar (20 bytes/SHA), lazy-hydrated
- verify: sidecar SHA-256 in manifest; restore is byte-for-byte against canonical source

## Canonicalization (golden rule)

For byte-for-byte checks:

```python
json.dumps(obj, ensure_ascii=False, separators=(",", ":"))
```

No insignificant whitespace, no trailing newline.

## Quick checks

```bash
# PACT example (reduce/pack + verify)
python3 tools/pact_pack.py examples/commit_event/commit_event.min.json --out /tmp/pact_out

# NSC codec (build/test)
cd codec/nsc
cargo test --lib
cargo build --release

# PACT restorer (no_std core, native tests)
cd codec/pact-core
cargo test

# full grail.db -> multi-table PACT/0.2 + sidecar (round-trip verified)
python3 tools/grail_full_pact.py /path/to/grail.db --out /tmp/grail_full_out

# restore in wasm32 (validated against golden + multi-table packs)
cd codec/pact-wasm
cargo build --release --target wasm32-unknown-unknown
node examples/verify.mjs --zip /tmp/bundle.zip
```
