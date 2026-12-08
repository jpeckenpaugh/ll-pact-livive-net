# PACT / PADR

**PACT** — *Packed Ablation Contractual Transport*  
**PADR** — *Packed Ablation Dimensional Reducer/Restorer* (the zip/unzip-style process)

A paradigm for packing structured data into smaller, verifiable, lazily-rehydratable artifacts.

> Working tagline: *Lossless ablation with dimensional reduction and verifiable rehydration.*

## Why this exists

This repo contains `grail.db` (SQLite, 2,338,816 bytes) and `grail.zip` (759,730 bytes), a crawl/index snapshot of GitHub repository activity (89 repos, 2,690 commit events, 1,262 anchors, 1,223 edges). The JSON/ZIP packaging around this data is simple, but it leaves several seams unexplored: repeated structure, high-entropy IDs, weekly snapshot redundancy, and optional-vs-required fields for specific clients.

PACT/PADR names the approach explored in this repo: **reduce dimensions aggressively, but only under an explicit contract that preserves reconstruction and verification.**

## Supporting artifacts in this repo

- [commit-event-compression-experiment.md](./commit-event-compression-experiment.md) — detailed tokenization/index/ablation experiment log (source for most measurements below).
- [weekly-diff-experiment.md](./weekly-diff-experiment.md) — runnable weekly snapshot vs delta experiment.
- [grail.db](./grail.db) / [grail.zip](./grail.zip) — source dataset (SQLite) and zipped copy.
- [cde-full-repos-mapping.md](./cde-full-repos-mapping.md) — repo/domain mapping context for the corpus.
- [recent-github-projects.md](./recent-github-projects.md) — project inventory context.

Reproducible experiment files (copied into this working directory): [pact-experiment/](./pact-experiment/).

## Core concepts

### 1) PACT (the contract/format)

A PACT artifact is a packed representation plus the contract needed to trust it:

- **Packed:** compact encoding (typed dicts, binary packing, deltas, shards).
- **Ablated:** remove/replace low-value or reconstructable detail (lossless ablation = no semantic loss after restore).
- **Contractual:** signed manifest, content hashes, deterministic canonicalization, lineage, and verification rules.
- **Transport:** optimized for moving data between systems (initial pack + append deltas + lazy sidecars).

### 2) PADR (the reducer/restorer)

PADR is the process/tool role:

- **Reduce:** `source -> pack + manifest (+ sidecars/deltas)`
- **Restore:** `pack + sidecars/manifest -> canonical source`
- **Verify:** `restore(pack) == canonical source` (byte-for-byte) and hashes/signatures match

Analogy: zip/unzip, but with explicit provenance, deterministic rebuild, and selective rehydration.

### 3) COLD_ID (derived identity type)

For this use case, SHA1 commit hashes are often only needed for external interop (GitHub link, git verification). Many UI/graph operations only need a stable internal handle.

`COLD_ID` (a.k.a. `LOCAL_REDUCED_ID` / `RehydratableLocalID`):

```text
sha1: COLD_ID<SHA1>
  - local form: stable surrogate integer ID (hot path)
  - canonical form: original SHA1 (cold path)
  - scope: repo/shard/sidecar version
  - materialization: lazy (on demand)
  - provenance: sidecar commitment hash in signed manifest
  - reconstruction: deterministic from sidecar or pinned source recipe
  - verification: hash/byte equivalence
```

This is “packing a proprietary/local data type into the SHA1 column”: keep the local handle hot, keep the global identity cold but provable.

## Evidence: what we measured

All measurements below come from the `commit_event` table exported from `grail.db` (2,690 rows, 12 columns).

### Baseline sizes

| Artifact | Bytes | Notes |
|---|---:|---|
| `pact-experiment/commit_event.json` | 1,051,259 | pretty JSON export |
| `pact-experiment/commit_event.min.json` | 841,438 | minified JSON |
| minified JSON zipped (`zip -9`) | 243,118 | baseline transport |
| minified JSON zlib9 | 241,504 | baseline |
| minified JSON bz2 | 191,899 | baseline |
| minified JSON lzma | 199,676 | baseline |

Source: [commit-event-compression-experiment.md](./commit-event-compression-experiment.md).

### PACT prototype formats (PADR experiments)

| Artifact | Raw bytes | Zipped | Notes |
|---|---:|---:|---|
| `pact-experiment/commit_event.grc1` | 281,061 | 208,605 | unified token IDs; typed dicts; 40-char SHA -> 20-byte binary; punct combos |
| `pact-experiment/commit_event.grc2` | 311,017 | 218,283 | dynamic n-gram/canonical-permutation prototype (encoding overhead) |
| `pact-experiment/commit_event.grc3` | 283,237 | 209,787 | bucketed refs (varint tag+local id) |
| `pact-experiment/commit_event.grc4` | 283,280 | 212,615 | bucketed bitpacked refs (explicit widths) |
| `pact-experiment/commit_event.grc5b` | 301,781 | 210,489 | template/columnar + per-column ablation + shared tokenized SHAs |

Also: GRC1 + zlib9 = 206,252 B; GRC1 + lzma = 193,512 B.

**Interpretation:** domain-aware packing (SHA binary packing, typed dicts, template folds) removes structural waste; generic compressors still matter on the final byte stream. The best result here was GRC1+lzma (~193.5 KB) vs minified JSON bz2 (~191.9 KB) / raw minified+zip (~243 KB).

### Dimensional reduction / lossless ablation findings

From [commit-event-compression-experiment.md](./commit-event-compression-experiment.md):

- **Token dictionary (reversible):** 9,623 unique case-sensitive `[A-Za-z0-9]+` tokens; round-trip exact.
- **n-gram sweet spot:** direct n-gram net savings peaked around n=2–3; larger n became near-singleton (97%+ singleton by n=8).
- **SHA split test:** splitting 40-char SHA into 2×20-char halves hurt (5,324 unique full -> 10,648 unique halves; no overlap), because hashes are high entropy.
- **Punctuation seam:** space/punctuation were high-reuse connectors (80.2% of bigrams touched space); small punctuation combo index helped.
- **Canonical+permutation fold:** ordered 2-grams 10,215 -> canonical 7,112 (30.4% collapse); 4-grams 24,288 -> 17,694 (27.2%). Useful when order variants recur.
- **Template/columnar ablation (GRC5):** `is_bot` const (2 B), `repo_id` RLE (298 B), timestamps delta (~8.3 KB), small ints dict/RLE; SHA/message strings dominated.

### Ablation strategy (proposed/validated shape)

The practical PACT ablation loop:

1. **Define objective:** minimize `total = dict_bytes + stream_bytes + structure_bytes + permutation/tag_bytes`.
2. **Overgenerate per layer:** ~2× candidate motifs/indexes per resolution (n=2,3,5,7, canonical-perm, template blocks).
3. **Score by marginal gain:** `gain(x) = freq(x) * delta_stream_bits(x) - dict_cost_bits(x) - extra_bits(x)`.
4. **Prune bottom-up:** drop low/negative-gain entries (singletons first), re-encode/recount after each pass.
5. **Stop at sweet spot:** when further pruning or larger-n layers increase total size.

Combo-layer ablation (measured rough model): overgenerated 340 combos -> pruned sweet spot ~44 combos (min_freq=5), better than “no combos” and better than “keep all”.

## Weekly delta experiment (actual numbers)

From [weekly-diff-experiment.md](./weekly-diff-experiment.md), run artifacts in [pact-experiment/weekly/](./pact-experiment/weekly/):

### Full snapshots (weekly)

| Week | Rows | New rows | Minified JSON (B) | ZIP (B) |
|---|---:|---:|---:|---:|
| W1 | 2,379 | 2,379 | 743,336 | 213,860 |
| W2 | 2,424 | 45 | 758,138 | 218,177 |
| W3 | 2,438 | 14 | 762,633 | 219,554 |
| W4 | 2,690 | 252 | 842,089 | 243,074 |

Cumulative full ZIP: **894,665 B**.

### Deltas

| Delta | Added rows | Delta JSON (B) | Delta ZIP (B) |
|---|---:|---:|---:|
| W1→W2 | 45 | 14,804 | 4,830 |
| W2→W3 | 14 | 4,497 | 1,757 |
| W3→W4 | 252 | 79,458 | 23,875 |

Cumulative delta ZIP: **30,462 B**.

### Transfer comparison

| Strategy | Bytes | Savings |
|---|---:|---:|
| Full ZIP each week | 894,665 | - |
| W1 full + deltas | 244,322 | 72.7% |

## Verification / handoff model (“two paths up the mountain”)

A PACT release can be verified by deterministic reconstruction:

1. Verify signed manifest + artifact hashes/lineage.
2. Restore canonical JSON via PADR.
3. Byte-for-byte compare against canonical/provenance JSON hash.

Handoff (LTS -> frontier reindex):

- **Path A:** `week4 base + week5 delta` -> canonical JSON
- **Path B:** `week5 reindexed cumulative pack` -> canonical JSON
- Accept handoff only if both paths produce identical bytes and both manifests verify.

This allows compaction/reindexing (new dict order, bucket widths, ablation choices) without losing trust.

## Deferred seam (not measured here)

**Per-repo hot-loading / shard lazy loading:** partition by `repo_id` (89 repos; median 15 rows/repo, max 369). Clients querying 3 repos can fetch only those shards/indexes and lazy-hydrate COLD_ID SHA sidecars. This is the next dimensional reduction after weekly deltas.

## Reproducibility

Run from repo root (`/Users/jarad/git/dec-06`):

```bash
# GRC1 round-trip
python3 pact-experiment/grail_compact.py test pact-experiment/commit_event.min.json \
  --bin pact-experiment/commit_event.grc1 --rebuilt pact-experiment/commit_event.rebuilt.json

# GRC4 round-trip
python3 pact-experiment/grail_compact_v4_bitpack.py test pact-experiment/commit_event.min.json \
  --bin pact-experiment/commit_event.grc4 --rebuilt pact-experiment/commit_event.rebuilt4.json

# GRC5b ablation/round-trip
python3 pact-experiment/grail_compact_v5_template.py test pact-experiment/commit_event.min.json \
  --bin pact-experiment/commit_event.grc5b --rebuilt pact-experiment/commit_event.rebuilt5b.json

# Weekly diff experiment (uses grail.db)
# See weekly-diff-experiment.md for the full script.
```

Artifacts produced by this work are stored in [pact-experiment/](./pact-experiment/) for reproducibility (not `/tmp`).

## End-to-end 2-file PACT pack (implemented)

Script: [pact-experiment/pact_pack.py](./pact-experiment/pact_pack.py)

This script takes `commit_event` JSON, builds 2 PACT files + manifest, zips them, and compares against a vanilla JSON ZIP. It also performs a deterministic rebuild and byte-for-byte check.

**Canonicalization (pinned):** `json.dumps(obj, ensure_ascii=False, separators=(",",":"))`  
(no insignificant whitespace, no trailing newline; newlines inside JSON strings remain escaped as `\n` by JSON encoding).

Run:

```bash
python3 pact-experiment/pact_pack.py pact-experiment/commit_event.min.json --out pact-experiment/pact_pack_out
```

Measured (from `pact-experiment/commit_event.min.json`):

| Artifact | Bytes |
|---|---:|
| Input JSON (minified) | 841,438 |
| Vanilla JSON ZIP | 241,647 |
| PACT main (`commit_event.pact`) | 176,822 |
| PACT SHA sidecar (`sha_sidecar.bin`) | 106,480 |
| PACT manifest (`manifest.json`) | 514 |
| PACT ZIP (main + sidecar + manifest) | 207,266 |
| **COLD_ID-only ZIP (main + manifest, no sidecar)** | **100,645** |

Checks:
- `ROUND_TRIP_OK= True`
- `Byte-for-byte rebuilt == canonical input: True`
- Sidecar SHA-256 recorded in manifest: `fa26bb0d5f04c34cf9dbeb7459379b4f9e77fcede308bf3cc3a7729319b717b5`

Outputs: [pact-experiment/pact_pack_out/](./pact-experiment/pact_pack_out/)

## NSC no_std compressor (NSC0-NSC5) + ZIP interop

Implementation: [pact-experiment/nsc/](./pact-experiment/nsc/) (`src/lib.rs` is `#![no_std]` core; `main.rs` is std harness).

- **NSC0-NSC2:** LZSS-style no_std state-machine compressor, 32 KiB window, hash-chain + lazy matching, block-mesh parallel harness (lodolite-style deterministic cores). NSC2 container round-trips byte-equal.
- **NSC3:** fixed-Huffman raw DEFLATE encoder (RFC 1951 block type 1) + CRC32/ZIP writer (`zip.rs`). Produces ZIPs accepted by system `unzip -t/-p` (forward interop).
- **NSC4:** no_std raw-DEFLATE inflater (`inflate.rs`, block types 0/1/2) + minimal ZIP reader. Reads system `zip -9` output and NSC ZIPs (reverse interop), with CRC/size verification.
- **NSC5:** dynamic-Huffman DEFLATE encoder (RFC 1951 type 2), deterministic 2-pass parse, canonical Huffman (15-bit limit + repair). Configurable parallel multi-search.

### Configurable parallel search (32 KiB, deflate-compatible)

`SearchConfig` (`deflate.rs`) exposes deterministic knobs:

| Config | chain_depth | search_targets (parallel hash targets) | parse_width | Intended use |
|---|---:|---:|---:|---|
| `fast()` | 32 | 1 | 1 | constrained/single-path |
| `balanced()` (default NSC5) | 64 | 16 | 16 | default |
| `wide()` | 128 | 64 | 16 | more resources / deeper search |

Notes: window stays **32 KiB** for ZIP/deflate compatibility. `search_targets` probes multiple deterministic hash-variant starting positions (parallel candidate sources, same memory layout). `parse_width` controls lightweight lookahead/parse-choice scoring.

### Runtime config (configurable)

`SearchConfig` (`deflate.rs`) is deterministic/no_std and can be switched per runtime constraints:

- `chain_depth` (u16), `search_targets` (u8, parallel deterministic hash targets), `nice_len` (u16)
- `parse_width` (u8): `1` = greedy/lazy, `>=2` = bounded DP-lite parse
- `lazy_matching` (bool)
- `block_split` (`Off | FixedBytes`) + `block_size` (u32)
- `cost_model_iters` (1|2) (iter2 reparses with actual Huffman bit lengths)
- Presets: `fast()`, `balanced()` (default), `wide()`, `aggressive()`; custom configs supported.

### Strategy quantification (before/after)

Measured by `pact-experiment/nsc/target/release/nsc` (raw deflate bytes; 32 KiB window; all listed configs: our inflate round-trip OK, system `unzip -t/-p` OK, NSC4 reads system zip OK).

| Input | System `zip -9` | fast baseline | +multi-search (t16/d64) | +iter2 | +fixed block 16k | +aggr width w16 (DP-lite) | +aggr width w64/t64 | max combined |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| random_1024.txt (1,024) | 876 | 695 | 695 (+0.00%) | 695 (+0.00%) | 695 (+0.00%) | 735 (+5.76%) | 735 (+5.76%) | 735 (+5.76%) |
| random_10240.txt (10,240) | 5,278 | 5,107 | 5,107 (+0.00%) | 5,107 (+0.00%) | 5,107 (+0.00%) | 5,288 (+3.54%) | 5,288 (+3.54%) | 5,274 (+3.27%) |
| random_102400.txt (102,400) | 46,311 | 46,352 | 46,351 (-0.00%) | 46,350 (-0.00%) | 49,778 (+7.39%) | 46,165 (-0.40%) | 46,163 (-0.41%) | 50,937 (+9.89%) |
| commit_event.min.json (841,438) | 243,118 | 252,950 | 251,384 (-0.62%) | 251,429 (-0.60%) | 264,941 (+4.74%) | 251,135 (-0.72%) | 250,410 (-1.00%) | 276,554 (+9.33%) |

Readout:
- Real JSON (841 KB): deeper search + bounded DP-lite width gives ~1.0% improvement vs fast (best shown: w64/t64).
- Low-entropy random fixtures: DP-lite can regress (cost-model/candidate bias).
- Fixed 16 KB splitting is deflate-compatible but currently worse because hash resets per block (no cross-block matches).
- Iter2 is mixed/near-zero on these inputs.

### Limitations (current NSC5 strategies)
- DP-lite is bounded/local (1024-byte windows, capped candidate count), not whole-stream optimal parse.
- Fixed splitting is not cost-based and resets hash per block.
- Iter2 is one reparse pass (no convergence loop).
- 32 KiB window retained for ZIP/deflate compatibility.

Reproduce:

```bash
cd pact-experiment/nsc
cargo test --lib
cargo build --release
./target/release/nsc ../commit_event.min.json ../nsc_out
```
