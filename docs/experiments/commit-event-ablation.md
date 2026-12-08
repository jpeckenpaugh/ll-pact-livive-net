# commit_event compression experiment

Date: 2026-12-07 (workspace: `/Users/jarad/git/dec-06`)

## Goal

Explore a hybrid token-dictionary / n-gram style compaction of `commit_event` data from `grail.db`, measure where bytes come from, and test whether a custom compact representation can preserve data fidelity.

## Source data

- DB: `grail.db` (SQLite 3, 2,338,816 bytes)
- Zip copy: `grail.zip` (759,730 bytes; contains `grail.db`, deflate)
- Table used: `commit_event` (2,690 rows, 12 columns)

`commit_event` schema:

```sql
CREATE TABLE commit_event (
  repo_id       INTEGER NOT NULL REFERENCES repo(id) ON DELETE CASCADE,
  sha           TEXT    NOT NULL,
  author_ts     INTEGER,
  committer_ts  INTEGER NOT NULL,
  parent_count  INTEGER NOT NULL DEFAULT 0,
  is_merge      INTEGER NOT NULL DEFAULT 0,
  is_bot        INTEGER NOT NULL DEFAULT 0,
  message       TEXT,
  additions     INTEGER,
  deletions     INTEGER,
  files_changed INTEGER,
  tree_sha      TEXT,
  PRIMARY KEY (repo_id, sha)
);
```

DB context (for reference): `grail.db` also contains `repo`, `anchor`, `anchor_metric`, `anchor_language`, `burst`, `edge`, `edge_span`, category/tag tables, etc. (89 repos, 2,690 commits, 1,262 anchors, 1,223 edges).

## Step 1 — Dump table to JSON

Command/script approach: Python `sqlite3` dump of all `commit_event` rows ordered by `(repo_id, committer_ts, sha)`.

Artifact:

- `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/commit_event.json` (1,051,259 bytes, 2,690 rows)

## Step 2 — Baseline tokenization (unique "words")

Tokenization (baseline count): regex `[A-Za-z0-9]+`, lowercased, across all string values in the JSON (`message`, `sha`, `tree_sha`).

- Total tokens: 24,400
- Unique tokens: 9,130
- Bits needed for unique index: 14 (`2^13=8192 < 9130 <= 16384=2^14`)

Breakdown by field (same tokenization):

- `message`: 3,806 unique tokens
- `sha`: 2,690 unique tokens
- `tree_sha`: 2,634 unique tokens
- `sha + tree_sha`: 5,324 unique (no overlap with message tokens)

Observation: SHA/tree SHA values behave like high-entropy opaque tokens and dominate unique-token count.

## Step 3 — n-grams (2..8)

Same tokenization, consecutive tokens within each string field (no cross-field/row boundary bigrams).

| n | Total n-grams | Unique n-grams | Unique/total | Bits for index |
|--:|-------------:|---------------:|-------------:|---------------:|
| 1 | 24,400 | 9,130 | 0.374 | 14 |
| 2 | 16,331 | 12,318 | 0.754 | 14 |
| 3 | 14,237 | 12,753 | 0.896 | 14 |
| 4 | 12,360 | 11,534 | 0.933 | 14 |
| 5 | 10,552 | 10,001 | 0.948 | 14 |
| 6 | 8,795 | 8,429 | 0.958 | 14 |
| 7 | 7,131 | 6,899 | 0.968 | 13 |
| 8 | 5,616 | 5,470 | 0.974 | 13 |

Observation: unique combinations peak around n=3; by larger n, most n-grams are near-unique (low reuse).

## Step 4 — Token byte size

For `[A-Za-z0-9]+` lowercased tokens:

| Token source | Occurrences | Unique | Avg bytes/occurrence | Avg bytes/unique | Median (occurrence) |
|---|---:|---:|---:|---:|---:|
| `message` | 19,020 | 3,806 | 5.10 | 6.25 | 5 |
| `sha + tree_sha` | 5,380 | 5,324 | 40.00 | 40.00 | 40 |
| All combined | 24,400 | 9,130 | 12.80 | 25.93 | 6 |

## Step 5 — Reversible token-index + tokenized JSON

Built a reversible representation:

- Tokenize string fields by splitting on `([A-Za-z0-9]+)` (alnum tokens + separator literals preserved).
- Index = array of unique case-sensitive alnum tokens (ID = position).
- Tokenized JSON = same structure, string fields replaced by mixed lists of `[tokenId, "separator", ...]`.
- Non-string fields unchanged.

Artifacts:

- `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/commit_event.token_index.json` (277,890 bytes)
- `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/commit_event.tokenized.json` (779,936 bytes)

Stats:

- Unique tokens (case-sensitive alnum): 9,623
- Combined: 1,057,826 bytes (vs original 1,051,259 bytes)
- Round-trip: OK (exact)

## Step 6 — SHA split experiment

Hypothesis: split 40-char SHA/tree_sha into two 20-char halves to improve reuse.

Result (case-sensitive tokenization):

| Scheme | n=1 total | n=1 unique | n=2 total | n=2 unique | n=3 unique | n=4 unique |
|---|---:|---:|---:|---:|---:|---:|
| Full SHAs | 24,400 | 9,623 | 16,331 | 12,522 | 12,792 | 11,545 |
| SHAs split into halves | 29,780 | 14,947 | 21,711 | 17,846 | 12,792 | 11,545 |

SHA-only view:

- Full 40-char: 5,380 total / 5,324 unique
- Halves (20+20): 10,760 total / 10,648 unique
- Left/right half overlap: 0

Conclusion: splitting high-entropy SHAs increases token count and unique dictionary size; n=2 recombines them but gives no net win.

## Step 7 — Token length distribution

From the case-sensitive token index (9,623 unique tokens):

- Shortest: 1 char
- Longest: 40 chars
- Bimodal distribution: 5,324 tokens are length 40 (55.33%); most others are 1-10 chars (peak 5-7)
- Excluding 40-char tokens: 4,299 tokens, avg length 6.15 chars, max 19

## Step 8 — Split index by token class

Split unique tokens into `len==40` and `len!=40`:

- Long (==40): 5,324
- Short (!=40): 4,299

JSON index sizes (split): 234,256 + 43,633 = 277,889 bytes (same as single JSON index).

Compact representations:

- Long SHA index: 212,960 bytes raw hex concat; **106,480 bytes** as 20-byte binary packed
- Short index: 30,736 bytes length-prefixed (or newline-delimited)
- Best compact combo: **137,216 bytes** (binary-packed SHAs + length-prefixed short tokens)

## Step 9 — Single-char formatting tokens + punctuation n-grams

Alternative reversible tokenization: alnum runs + single non-alnum chars as tokens (spaces/punctuation become token IDs; no literal separator strings).

Artifacts:

- `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/commit_event.token_index_allchars.json` (278,289 bytes)
- `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/commit_event.tokenized_allchars.json` (768,221 bytes)
- Round-trip: OK

Counts:

- Total token occurrences: 44,122
- Unique tokens: 9,688 (9,623 ASCII alnum; 45 single-char formatting/symbol tokens; 20 single-char non-ASCII letters observed)

Punctuation-only n-grams (all tokens in gram non-alnum):

| n | Total | Unique | Unique/total | Bits/index |
|--:|------:|-------:|-------------:|-----------:|
| 1 | 19,623 | 45 | 0.0023 | 6 |
| 2 | 3,045 | 75 | 0.0246 | 7 |
| 3 | 495 | 38 | 0.0768 | 6 |
| 4 | 20 | 9 | 0.4500 | 4 |
| 5 | 1 | 1 | 1.0000 | 0 |
| 6+ | 0 | 0 | - | - |

Top punctuation combos: `": "` (1000), `", "` (931), `"):"` (226), `" ("` (174), `" +"` (121), `"+ "` (119), `"): "` (226), `" + "` (119), `" & "` (45), `" — "` (30).

Conclusion: small-n punctuation combos are highly reusable; useful compacting layer.

## Step 10 — Compact binary container (GRC1)

Script: `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/grail_compact.py`

What it does:

- `compact`: builds typed dictionaries (symbols, words, 40-char SHA binary, punctuation 2/3-gram combos), encodes rows with LEB128 varints, writes `.grc1` binary.
- `rebuild`: decodes `.grc1` back to JSON.
- `test`: compact + rebuild + exact comparison.

Format details (GRC1):

- Magic `GRC1`, counts, column metadata
- Symbol table (1-byte length + UTF-8)
- Word table (varint length + UTF-8)
- SHA table (fixed 20-byte binary per 40-char hex token)
- Combo table (symbol-ID sequences; 2/3-gram punctuation combos)
- Row payload: typed column values; string fields encoded as varint token-ID sequences

Build result:

- `/private/var/folders/_x/sxrc5jfs0jj6m_vw61z5q2jc0000gn/T/opencode/commit_event.grc1` (281,061 bytes)
- Dictionaries: 65 symbols, 4,299 words, 5,324 SHAs, 123 combos
- Round-trip: `ROUND_TRIP_OK=True` (2,690 rows, exact match)

## Size summary

| Artifact | Bytes |
|---|---:|
| `commit_event.json` (original dump) | 1,051,259 |
| `commit_event.json.zip` (`zip -9`) | 247,297 |
| `commit_event.token_index.json` + `commit_event.tokenized.json` (reversible JSON) | 1,057,826 |
| `commit_event.grc1` (custom compact binary) | 281,061 |
| `commit_event.grc1.zip` (`zip -9`) | 208,605 |

Notes:

- The ~208 KB estimate assumed bit-packed 14-bit IDs; the implemented GRC1 uses LEB128 varints for simplicity (281 KB). Zipping GRC1 reaches 208,605 bytes.
- Plain ZIP on the original JSON (247 KB) still beats uncompressed GRC1 (281 KB); GRC1+ZIP (209 KB) is smaller.
- Biggest structural win was separating high-entropy 40-char SHAs into fixed-width 20-byte binary entries.
- Punctuation/formatting tokens are highly reusable; SHA/hex tokens are not.

## Step 11 — Combinatory n-gram / permutation-fold analysis

Motivation: instead of treating ordered n-grams as the only fold, test whether canonical token multisets (same components, different internal ordering) create another compression seam. This is especially plausible because space/punctuation tokens are high-degree connectors.

### Space as a hub token (all-char token stream)

Using the all-char tokenization (alnum runs + single-char non-alnum tokens):

- Total bigrams: 36,052 (10,215 unique)
- Bigrams containing space: 28,910 occurrences (80.2% of all bigram occurrences)
- Unique bigrams containing space: 6,913
- Space adjacent to ~4,052 unique token types

This means space participates in many combinable motifs (`␠word`, `word␠`, `:␠`, `,␠`, etc.), creating reusable boundary components.

### Ordered n-grams vs canonical multiset + permutation code

Measured on the same within-field all-char token stream:

| n | Ordered unique | Canonical unique | Collapse | Canonical combos seen in >1 order | Direct ID bits | Canonical ID + avg perm bits |
|--:|---------------:|-----------------:|---------:|----------------------------------:|---------------:|-----------------------------:|
| 2 | 10,215 | 7,112 | 3,103 (30.4%) | 3,103 (43.6%) | 14 | 13 + 0.436 = 13.44 |
| 3 | 19,012 | 17,698 | 1,314 (6.9%) | 1,114 (6.3%) | 15 | 15 + 0.070 = 15.07 |
| 4 | 24,288 | 17,694 | 6,594 (27.2%) | 6,391 (36.1%) | 15 | 15 + 0.367 = 15.37 |
| 5 | 25,296 | 23,369 | 1,927 (7.6%) | 1,731 (7.4%) | 15 | 15 + 0.079 = 15.08 |

Interpretation:

- Canonical multiset + permutation is a real fold for this data, strongest at n=2 and n=4.
- For n=2, 30.4% of ordered bigrams collapse into shared canonical combos; average permutation cost is small (0.436 bits) because most combos appear in only one observed order.
- For n=4, dictionary collapses 27.2% (24,288 -> 17,694) with small average permutation cost (0.367 bits).
- Odd window sizes (n=3,5) showed much smaller collapse (~7-8%).
- The fold is helped by high-degree connector tokens (especially space), which create order-variant forms around shared components.
- Lossless reconstruction still requires storing permutation/order, but measured average permutation cost was small.

### Practical read

- Ordered composition (BPE-like / frequent pair merges) remains the main safe compression mechanism.
- Canonical-multiset + permutation is an additional fold opportunity, especially for space/punctuation-adjacent 2-grams and 4-grams.
- A hybrid could store: typed token IDs + frequent ordered combos + canonical combos with permutation codes where observed reuse justifies it.
