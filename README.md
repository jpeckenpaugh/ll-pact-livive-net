[![Livive](docs/assets/livive-banner.png)](https://www.livive.net/)

# ll-pact-livive-net (LodaLite PACT)

**PACT** = *Packed Ablation Contractual Transport* — the artifact, contract, and `no_std` codec/restorer side of the LodaLite packing paradigm (lossless dimensional reduction for structured data with verifiable manifests, deterministic canonicalization, and lazy `COLD_ID` sidecars).

PADR (the reduce/restore/verify process) lives in the companion repo `ll-padr-livive-net`.

## Repository Layout

- [`docs/OVERVIEW.md`](docs/OVERVIEW.md) — Core PACT ideas, `COLD_ID` sidecar rule, canonicalization, and quick checks.
- [`docs/SPEC.md`](docs/SPEC.md) — PACT/PADR spec and measured evidence.
- [`docs/WIRE-CONTRACT.md`](docs/WIRE-CONTRACT.md) — Pack/restore wire contract.
- [`docs/evals/codec-results.md`](docs/evals/codec-results.md) — NSC codec, ZIP interop, and config-matrix results.
- [`codec/nsc/`](codec/nsc/) — `no_std` NSC deflate/ZIP codec (`NSC0`–`NSC5`).
- [`codec/pact-core/`](codec/pact-core/) — `no_std` PACT/0.1 decoder, canonical JSON emitter, and SHA-256 sidecar verification.
- [`codec/pact-wasm/`](codec/pact-wasm/) — `wasm32` cdylib shim exporting the restorer to JS/browser clients.
- [`examples/commit_event/`](examples/commit_event/) — Golden PACT example.
- [`tools/`](tools/) — Reference producers (`pact_pack.py`, `grail_full_pact.py`).

## Quick Test

```bash
cargo test --manifest-path codec/nsc/Cargo.toml --locked
cargo test --manifest-path codec/pact-core/Cargo.toml --locked
```

-----

[![Mapped by AI-Atlas](https://getaiatlas.com/api/badge/jpeckenpaugh/ll-pact-livive-net)](https://getaiatlas.com/projects/jpeckenpaugh/ll-pact-livive-net)
