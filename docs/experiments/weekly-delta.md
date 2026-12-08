# Weekly snapshot/diff experiment (commit_event)

## Goal

Measure the “first approach” for incremental updates:

1. Segment `commit_event` data by date added (`committer_ts`).
2. Produce weekly cumulative snapshots.
3. Diff one week to the next and compute size/transfer differences.

This tests the traditional “full snapshot JSON/ZIP each week” pattern against week-over-week deltas.

## Data source

- SQLite DB: `grail.db` (table: `commit_event`, 2,690 rows)
- Existing extracted JSON: `pact-experiment/commit_event.min.json`
- Key time field: `committer_ts` (Unix epoch seconds)
- Natural row identity: `(repo_id, sha)` (table primary key)

## Experiment A — Weekly full snapshots (baseline)

### Method

1. Choose a weekly boundary cadence (UTC), e.g. 7-day buckets ending at the dataset horizon.
2. For each week `Wn`, export cumulative rows where `committer_ts <= week_end_n`.
3. Write minified JSON snapshot: `commit_event.Wn.json`.
4. Zip each snapshot: `zip -9 commit_event.Wn.json.zip commit_event.Wn.json`.
5. Record metrics per week.

### Metrics

- rows
- minified JSON bytes
- zipped bytes
- new rows vs previous week
- cumulative transfer if downloading full ZIP each week
- cumulative storage if retaining all weekly ZIPs

### Commands (example)

```bash
mkdir -p pact-experiment/weekly
python3 - <<'PY'
import sqlite3, json, os, datetime
db='grail.db'
out='pact-experiment/weekly'
os.makedirs(out, exist_ok=True)
con=sqlite3.connect(db)
con.row_factory=sqlite3.Row
rows=con.execute('''
  select repo_id,sha,author_ts,committer_ts,parent_count,is_merge,is_bot,message,additions,deletions,files_changed,tree_sha
  from commit_event order by repo_id, committer_ts, sha
''').fetchall()
rows=[dict(r) for r in rows]
max_ts=max(r['committer_ts'] for r in rows)
# 4 weekly cutoffs ending at max_ts (inclusive)
cutoffs=[max_ts-21*86400, max_ts-14*86400, max_ts-7*86400, max_ts]
prev=set()
for i,cut in enumerate(cutoffs,1):
    snap=[r for r in rows if r['committer_ts'] <= cut]
    path=f'{out}/commit_event.W{i}.json'
    with open(path,'w') as f: json.dump(snap,f,separators=(',',':')); f.write('\n')
    ids=set((r['repo_id'],r['sha']) for r in snap)
    new=ids-prev
    print('W',i,'cutoff=',cut,'rows=',len(snap),'new_rows=',len(new),'bytes=',os.path.getsize(path))
    prev=ids
con.close()
PY
(cd pact-experiment/weekly && for f in commit_event.W*.json; do zip -9 "${f}.zip" "$f"; done)
ls -l pact-experiment/weekly
```

## Experiment B — Week-over-week deltas (same data, delta transfer)

### Method

1. Use the same weekly cumulative snapshots from Experiment A.
2. Compute a delta artifact from `W(n-1)` to `Wn`:
   - **Row append delta (JSONL/JSON):** rows present in `Wn` but not `W(n-1)` by `(repo_id, sha)`.
   - Optional: **patch/diff** between minified JSON files (`diff -u` or binary diff) for comparison.
3. Compress delta artifact (`zip -9`).
4. Record transfer cost for:
   - full ZIP each week (baseline)
   - `W1 full + delta(W1->W2) + delta(W2->W3) + delta(W3->W4)`

### Metrics

- delta row count
- delta JSON bytes
- delta ZIP bytes
- cumulative transfer: full snapshots vs initial+delta
- redundancy ratio: `(cumulative full ZIP - cumulative initial+delta) / cumulative full ZIP`

### Commands (example)

```bash
python3 - <<'PY'
import json, os
base='pact-experiment/weekly'
def load(n): return json.load(open(f'{base}/commit_event.W{n}.json'))
prev=load(1)
prev_ids={(r['repo_id'],r['sha']) for r in prev}
for n in [2,3,4]:
    cur=load(n)
    ids={(r['repo_id'],r['sha']) for r in cur}
    added=[r for r in cur if (r['repo_id'],r['sha']) not in prev_ids]
    path=f'{base}/delta.W{n-1}-W{n}.json'
    with open(path,'w') as f: json.dump(added,f,separators=(',',':')); f.write('\n')
    print('delta',n-1,'->',n,'added_rows=',len(added),'bytes=',os.path.getsize(path))
    prev,prev_ids=cur,ids
PY
(cd pact-experiment/weekly && for f in delta.*.json; do zip -9 "${f}.zip" "$f"; done)
```

## Expected shape (hypothesis)

- Full weekly ZIPs grow slowly and re-send most prior rows every week.
- Delta artifacts are much smaller (only new commits).
- Cumulative transfer over 4 weeks should favor `initial full + deltas` substantially.

(Preliminary model from this dataset: ~900 KB cumulative full ZIPs over 4 weekly snapshots vs ~318 KB cumulative for initial+delta-style transfer; to be confirmed by actual run.)

## Notes / follow-ons (out of scope for this run)

- **Per-repo hot-loading (deferred):** shard by `repo_id` so clients fetch only active repos (e.g. 3/89). Mentioned as next dimensional reduction after weekly deltas.
- SHA sidecar append-only IDs (avoid resorting IDs when appending).
- GRC/columnar compact format deltas.
- Verification mode: signed manifest + hash-chained append logs + byte-for-byte rebuild check.
- LTS-to-frontier handoff: incremental lineage and reindexed cumulative snapshot both rebuild identical canonical JSON.
