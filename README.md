<p align="center">
  <a href="https://www.livive.net/">
    <img src="docs/assets/livive-banner.png" alt="Livive — interactive portfolio of games, AI/ML, vision, language, and dev tools" width="100%">
  </a>
</p>

# ll-pact-livive-net

**PACT** (*Packed Ablation Contractual Transport*) is the artifact, contract, and
`no_std` codec/restorer side of the LodaLite packing paradigm: lossless
dimensional reduction for structured data with verifiable manifests,
deterministic canonicalization, and lazy `COLD_ID` sidecars.

[![CI](https://github.com/jpeckenpaugh/ll-pact-livive-net/actions/workflows/ci.yml/badge.svg)](https://github.com/jpeckenpaugh/ll-pact-livive-net/actions/workflows/ci.yml)
[![Docs](https://img.shields.io/badge/docs-ll--pact.livive.net-blue.svg)](https://ll-pact.livive.net/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](#license)

## What it is

- **PACT artifact + contract.** Binary packs carry their own sidecar
  commitment, so clients can verify provenance and restore canonical JSON
  byte-for-byte — with or without an advisory `manifest.json`.
- **Allocation-free `no_std` restorer.** `pact-core` decodes single-table
  PACT/0.1 and multi-table PACT/0.2 packs straight to canonical JSON, with no
  allocator and no JSON parser; tampered sidecars fail closed before output.
- **Lazy `COLD_ID` sidecars.** Keep stable local handles in the hot path and
  hydrate 20-byte SHA bytes on demand. In the golden example the COLD_ID-only
  bundle is **58% smaller** than a vanilla JSON ZIP.
- **NSC compression codec.** A `no_std` LZSS compressor plus RFC 1951 DEFLATE
  encoder/decoder and ZIP reader/writer (`NSC0`–`NSC5`) that interoperates with
  system `zip` and `unzip`.
- **Browser-ready restore.** `pact-wasm` exports a small C-ABI for JS/Wasm
  clients to restore raw packs or ZIP bundles in memory.

## Quick start

```sh
cargo test --manifest-path codec/nsc/Cargo.toml --locked
cargo test --manifest-path codec/pact-core/Cargo.toml --locked
cargo test --manifest-path codec/pact-wasm/Cargo.toml --locked
```

Pack and verify the golden `commit_event` example:

```sh
python3 tools/pact_pack.py examples/commit_event/commit_event.min.json --out /tmp/pact_out
```

Reproducible container run:

```sh
docker build -f docker/Dockerfile -t ll-pact .
docker run --rm ll-pact
```

## Documentation

| Doc | Contents |
| --- | --- |
| [Overview](docs/OVERVIEW.md) | Core PACT ideas, `COLD_ID` sidecar rule, canonicalization, quick checks |
| [Spec & evidence](docs/SPEC.md) | PACT/PADR spec, measured compression results, weekly-delta experiment |
| [Wire contract](docs/WIRE-CONTRACT.md) | Byte-level pack/restore contract, binary layouts, wasm ABI |
| [Codec results](docs/evals/codec-results.md) | NSC stages, ZIP interop matrix, configurable search benchmarks |
| [Commit-event ablation](docs/experiments/commit-event-ablation.md) | Tokenization, n-gram, SHA-split, and template ablation log |
| [Weekly delta](docs/experiments/weekly-delta.md) | Full-snapshot vs incremental transfer measurements |

## Project layout

```text
codec/nsc/        no_std LZSS + DEFLATE/ZIP codec (NSC0–NSC5)
codec/pact-core/  no_std PACT/0.1 + PACT/0.2 restorer, canonical JSON, SHA-256 verify
codec/pact-wasm/  wasm32 cdylib shim for JS/browser restore
tools/            reference producers (pact_pack.py, grail_full_pact.py)
examples/         golden commit_event PACT example and manifest
fixtures/         deterministic compression fixtures
config/           default runtime configuration
docker/           reproducibility image and compose file
docs/             overview, spec, wire contract, evals, experiments
```

## License

MIT — see [LICENSE](LICENSE).

-----

[![Mapped by AI-Atlas](https://getaiatlas.com/api/badge/jpeckenpaugh/ll-pact-livive-net)](https://getaiatlas.com/projects/jpeckenpaugh/ll-pact-livive-net)
