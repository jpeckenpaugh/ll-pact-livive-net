#!/usr/bin/env python3
"""Full grail.db -> multi-table PACT/0.2 pack + COLD_ID SHA sidecar + verification.

Emits:
  grail.full.origin.json          canonical origin (SHAs inline)
  grail.full.cold.json            canonical cold JSON ($cold_sha objects)
  grail.full.pact                 binary multi-table PACT/0.2 ("PAMT") pack
  grail.full.sha_sidecar.bin      20 bytes per unique SHA
  manifest.json                   contract / hashes / table counts
  grail.full.rebuilt.json         cold-JSON restore (origin check)

Usage:
  python3 tools/grail_full_pact.py path/to/grail.db --out /tmp/grail_full_out
"""
import argparse, hashlib, json, os, re, sqlite3, struct

SHA_COLS = {'sha', 'tree_sha', 'src_sha', 'first_sha', 'last_sha'}
HEX = set('0123456789abcdef')
ORDER_BY = {
    'commit_event': 'repo_id, committer_ts, sha',
    'repo': 'id',
    'anchor': 'repo_id, sha, resolution_s',
    'anchor_metric': 'anchor_id, key',
    'anchor_language': 'anchor_id, language',
    'burst': 'repo_id, resolution_s, t_start',
    'edge': 'id',
    'edge_span': 'repo_id, dst_url, edge_type, span_days, dst_repo_id',
    'repo_category': 'repo_id, category_id',
    'repo_tag_span': 'repo_id, tag_id, span_days',
    'category': 'id',
    'tag': 'id',
    'crawl_run': 'id',
    'crawl_item': 'id',
    'meta': 'key',
}

# Row/table cell kinds (see docs/WIRE-CONTRACT.md §4).
K_INT, K_STR, K_FLOAT, K_SHA_STR = 0, 1, 2, 3
ALNUM_RE = re.compile(r'[A-Za-z0-9]+')
HEX40_RE = re.compile(r'^[0-9a-fA-F]{40}$')

MAGIC = b'PAMT'
VERSION = 2


def canon(obj):
    return json.dumps(obj, ensure_ascii=False, separators=(',', ':'))


def is_sha(v):
    return isinstance(v, str) and len(v) == 40 and all(c in HEX for c in v.lower())


def u32(n):
    return struct.pack('<I', n)


def u8(n):
    return struct.pack('<B', n)


def varint(n):
    if n < 0:
        raise ValueError('negative varint')
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def read_varint(buf, o):
    shift = 0
    n = 0
    while True:
        b = buf[o]
        o += 1
        n |= (b & 0x7F) << shift
        if not (b & 0x80):
            return n, o
        shift += 7


def read_u32(buf, o):
    return struct.unpack_from('<I', buf, o)[0], o + 4


def tok_str(s):
    out = []
    i = 0
    for m in ALNUM_RE.finditer(s):
        for ch in s[i:m.start()]:
            out.append(ch)
        out.append(m.group())
        i = m.end()
    for ch in s[i:]:
        out.append(ch)
    return out


def zigzag(n):
    return (n << 1) ^ (n >> 63) if n < 0 else (n << 1)


def unzigzag(n):
    return (n >> 1) ^ -(n & 1)


def export_rows(db, replace_sha):
    con = sqlite3.connect(db)
    con.row_factory = sqlite3.Row
    tables = [r[0] for r in con.execute(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")]
    raw = {}
    sha_list = []
    sha_index = {}
    for t in tables:
        ob = ORDER_BY.get(t)
        q = f"SELECT * FROM {t}" + (f" ORDER BY {ob}" if ob else "")
        try:
            cur = con.execute(q)
        except Exception:
            cur = con.execute(f"SELECT * FROM {t}")
        rows = []
        for row in cur:
            d = {}
            for k in row.keys():
                v = row[k]
                if replace_sha and k in SHA_COLS and is_sha(v):
                    if v not in sha_index:
                        sha_index[v] = len(sha_list)
                        sha_list.append(v)
                    d[k] = {'$cold_sha': sha_index[v]}
                else:
                    d[k] = v
            rows.append(d)
        raw[t] = rows
    con.close()
    return tables, {'tables': raw}, sha_list


def rebuild(cold_obj, sha_list):
    obj = json.loads(canon(cold_obj))
    for rows in obj['tables'].values():
        for d in rows:
            for k, v in list(d.items()):
                if isinstance(v, dict) and '$cold_sha' in v:
                    d[k] = sha_list[v['$cold_sha']]
    return obj


def classify_col(name, values):
    nonnull = [v for v in values if v is not None]
    if name in SHA_COLS and any(isinstance(v, str) and is_sha(v) for v in nonnull):
        return K_SHA_STR
    if not nonnull:
        return K_STR  # all-null column: emit null
    if all(isinstance(v, int) and not isinstance(v, bool) for v in nonnull):
        return K_INT
    if all(isinstance(v, float) for v in nonnull):
        return K_FLOAT
    if all(isinstance(v, str) for v in nonnull):
        return K_STR
    raise SystemExit(f'unsupported mixed column {name}: {set(type(v).__name__ for v in nonnull)}')


def build_table(name, rows, cols, sha_index, scratch_out):
    kinds = [classify_col(c, [r.get(c) for r in rows]) for c in cols]

    sym_set, word_set, freq = set(), set(), {}
    for row in rows:
        for c, kind in zip(cols, kinds):
            if kind not in (K_STR, K_SHA_STR):
                continue
            v = row.get(c)
            if not isinstance(v, str):
                continue
            if kind == K_SHA_STR and is_sha(v):
                continue  # cold SHA, handled by the sidecar
            for tok in tok_str(v):
                freq[tok] = freq.get(tok, 0) + 1
                (word_set if ALNUM_RE.fullmatch(tok) else sym_set).add(tok)

    symbols = sorted(sym_set, key=lambda t: (-freq.get(t, 0), t))
    words = sorted(word_set, key=lambda t: (-freq.get(t, 0), t))
    sym_id = {t: i for i, t in enumerate(symbols)}
    word_id = {t: i for i, t in enumerate(words)}

    combo2, combo3 = {}, {}
    for row in rows:
        for c, kind in zip(cols, kinds):
            if kind not in (K_STR, K_SHA_STR):
                continue
            v = row.get(c)
            if not isinstance(v, str) or (kind == K_SHA_STR and is_sha(v)):
                continue
            toks = tok_str(v)
            for i in range(len(toks)):
                if i + 2 < len(toks) and toks[i] in sym_id and toks[i+1] in sym_id and toks[i+2] in sym_id:
                    g = (toks[i], toks[i+1], toks[i+2])
                    combo3[g] = combo3.get(g, 0) + 1
                if i + 1 < len(toks) and toks[i] in sym_id and toks[i+1] in sym_id:
                    g = (toks[i], toks[i+1])
                    combo2[g] = combo2.get(g, 0) + 1
    combos3 = [g for g, c in sorted(combo3.items(), key=lambda x: (-x[1], x[0])) if c >= 2]
    combos2 = [g for g, c in sorted(combo2.items(), key=lambda x: (-x[1], x[0])) if c >= 2]
    combos = [(3, g) for g in combos3] + [(2, g) for g in combos2]
    combo2_lookup = {g: i for i, (n, g) in enumerate(combos) if n == 2}
    combo3_lookup = {g: i for i, (n, g) in enumerate(combos) if n == 3}

    def encode_string(s):
        toks = tok_str(s)
        items = []
        i, n = 0, len(toks)
        while i < n:
            if i + 2 < n:
                g = (toks[i], toks[i+1], toks[i+2])
                if g in combo3_lookup:
                    items.append(('combo', combo3_lookup[g]))
                    i += 3
                    continue
            if i + 1 < n:
                g = (toks[i], toks[i+1])
                if g in combo2_lookup:
                    items.append(('combo', combo2_lookup[g]))
                    i += 2
                    continue
            t = toks[i]
            if t in sym_id:
                items.append(('sym', sym_id[t]))
            elif t in word_id:
                items.append(('word', word_id[t]))
            else:
                raise KeyError(t)
            i += 1
        return items

    buf = bytearray()
    nb = name.encode('utf-8')
    buf += u8(len(nb)) + nb
    buf += u32(len(rows)) + u32(len(cols))
    for c, kind in zip(cols, kinds):
        cb = c.encode('utf-8')
        buf += u8(len(cb)) + cb + u8(kind)
    buf += u32(len(symbols))
    for t in symbols:
        b = t.encode('utf-8')
        buf += u8(len(b)) + b
    buf += u32(len(words))
    for t in words:
        b = t.encode('utf-8')
        buf += varint(len(b)) + b
    buf += u32(len(combos))
    for n, g in combos:
        buf += u8(n)
        for part in g:
            buf += varint(sym_id[part])

    tag = {'sym': 0, 'word': 1, 'sha': 2, 'combo': 3}
    for row in rows:
        for c, kind in zip(cols, kinds):
            v = row.get(c)
            if kind == K_INT:
                if v is None:
                    buf += u8(1)
                else:
                    buf += u8(0) + varint(zigzag(int(v)))
            elif kind == K_FLOAT:
                if v is None:
                    buf += u8(1)
                else:
                    raw = json.dumps(v).encode('utf-8')  # pinned Python repr, emitted verbatim
                    buf += u8(0) + varint(len(raw)) + raw
            else:  # K_STR or K_SHA_STR
                if v is None:
                    buf += varint(0xFFFFFFFF)
                elif kind == K_SHA_STR and is_sha(v):
                    sid = sha_index[v]
                    buf += varint(1) + varint((sid << 2) | tag['sha'])
                else:
                    items = encode_string(v)
                    buf += varint(len(items))
                    for kind_name, lid in items:
                        buf += varint((lid << 2) | tag[kind_name])

    scratch_out.append(len(symbols) + len(words) + len(combos))
    return bytes(buf), len(rows), len(cols)


def build_pack(tables_obj, sha_list, sha_index):
    table_blobs = []
    scratch_slots = 0
    counts = {}
    for name, rows in tables_obj.items():
        cols = list(rows[0].keys()) if rows else []
        blob, n_rows, n_cols = build_table(name, rows, cols, sha_index, [])
        # scratch_out was discarded; recompute cheaply from the blob header counts
        table_blobs.append(blob)
        counts[name] = (n_rows, n_cols)
    # scratch_slots is the max table dictionary size; read it back from blobs.
    for blob in table_blobs:
        scratch_slots = max(scratch_slots, _scratch_slots_of(blob))

    sidecar = b''.join(bytes.fromhex(s) for s in sha_list)
    commit = hashlib.sha256(sidecar).hexdigest().encode()
    header = bytearray()
    header += MAGIC + u8(VERSION)
    header += u32(len(table_blobs))
    header += u32(len(sha_list))
    header += u32(scratch_slots)
    header += u8(len(commit)) + commit
    return bytes(header) + b''.join(table_blobs), sidecar, counts


def _scratch_slots_of(blob):
    o = 0
    nl = blob[o]; o += 1 + nl          # table name
    _, o = read_u32(blob, o)           # n_rows
    n_cols, o = read_u32(blob, o)
    for _ in range(n_cols):
        nl = blob[o]; o += 1 + nl + 1  # name + kind
    n_symbols, o = read_u32(blob, o)
    for _ in range(n_symbols):
        l = blob[o]; o += 1 + l
    n_words, o = read_u32(blob, o)
    for _ in range(n_words):
        l, o = read_varint(blob, o); o += l
    n_combos, o = read_u32(blob, o)
    return n_symbols + n_words + n_combos


def rebuild_pack(pack, sidecar):
    if pack[0:4] != MAGIC:
        raise ValueError('bad magic')
    o = 4
    ver = pack[o]; o += 1
    if ver != VERSION:
        raise ValueError('bad version')
    n_tables, o = read_u32(pack, o)
    n_shas, o = read_u32(pack, o)
    _slots, o = read_u32(pack, o)
    hl = pack[o]; o += 1
    commit = bytes(pack[o:o+hl]); o += hl
    if len(sidecar) != n_shas * 20:
        raise ValueError('sidecar size mismatch')
    if hashlib.sha256(sidecar).hexdigest().encode() != commit:
        raise ValueError('sidecar hash mismatch')
    shas = [sidecar[i:i+20].hex() for i in range(0, len(sidecar), 20)]

    tables = {}
    for _ in range(n_tables):
        nl = pack[o]; o += 1
        name = bytes(pack[o:o+nl]).decode('utf-8'); o += nl
        n_rows, o = read_u32(pack, o)
        n_cols, o = read_u32(pack, o)
        cols = []
        for _ in range(n_cols):
            nl = pack[o]; o += 1
            cname = bytes(pack[o:o+nl]).decode('utf-8'); o += nl
            kind = pack[o]; o += 1
            cols.append((cname, kind))
        n_symbols, o = read_u32(pack, o)
        symbols = []
        for _ in range(n_symbols):
            l = pack[o]; o += 1
            symbols.append(bytes(pack[o:o+l]).decode('utf-8')); o += l
        n_words, o = read_u32(pack, o)
        words = []
        for _ in range(n_words):
            l, o = read_varint(pack, o)
            words.append(bytes(pack[o:o+l]).decode('utf-8')); o += l
        n_combos, o = read_u32(pack, o)
        combos = []
        for _ in range(n_combos):
            n = pack[o]; o += 1
            parts = []
            for _ in range(n):
                sid, o = read_varint(pack, o)
                parts.append(symbols[sid])
            combos.append(''.join(parts))

        rows = []
        for _ in range(n_rows):
            row = {}
            for cname, kind in cols:
                if kind == K_INT:
                    isnull = pack[o]; o += 1
                    if isnull:
                        row[cname] = None
                    else:
                        v, o = read_varint(pack, o)
                        row[cname] = unzigzag(v)
                elif kind == K_FLOAT:
                    isnull = pack[o]; o += 1
                    if isnull:
                        row[cname] = None
                    else:
                        l, o = read_varint(pack, o)
                        row[cname] = float(bytes(pack[o:o+l]).decode('ascii')); o += l
                else:  # K_STR / K_SHA_STR
                    n_items, o = read_varint(pack, o)
                    if n_items == 0xFFFFFFFF:
                        row[cname] = None
                    else:
                        parts = []
                        for _ in range(n_items):
                            v, o = read_varint(pack, o)
                            tag = v & 3
                            lid = v >> 2
                            if tag == 0:
                                parts.append(symbols[lid])
                            elif tag == 1:
                                parts.append(words[lid])
                            elif tag == 2:
                                parts.append(shas[lid])
                            else:
                                parts.append(combos[lid])
                        row[cname] = ''.join(parts)
            rows.append(row)
        tables[name] = rows
    return {'tables': tables}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('db')
    ap.add_argument('--out', required=True)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)

    tables, origin_obj, _ = export_rows(args.db, replace_sha=False)
    _, cold_obj, sha_list = export_rows(args.db, replace_sha=True)
    sha_index = {s: i for i, s in enumerate(sha_list)}

    origin_json = canon(origin_obj)
    cold_json = canon(cold_obj)
    rebuilt_json = canon(rebuild(cold_obj, sha_list))

    pack, sidecar, counts = build_pack(origin_obj['tables'], sha_list, sha_index)
    pack_obj = rebuild_pack(pack, sidecar)
    pack_json = canon(pack_obj)
    pact_ok = pack_json == origin_json

    manifest = {
        'format': 'PACT/0.2',
        'magic': 'PAMT',
        'version': VERSION,
        'scope': 'grail.db.full',
        'canonicalization': 'json.dumps(obj, ensure_ascii=False, separators=(",",":"))',
        'main': 'grail.full.pact',
        'sha_sidecar': 'grail.full.sha_sidecar.bin',
        'sha_count': len(sha_list),
        'sha_sidecar_sha256': hashlib.sha256(sidecar).hexdigest(),
        'tables': {name: {'rows': r, 'cols': c} for name, (r, c) in counts.items()},
        'origin_sha256': hashlib.sha256(origin_json.encode()).hexdigest(),
        'cold_sha256': hashlib.sha256(cold_json.encode()).hexdigest(),
        'pact_sha256': hashlib.sha256(pack).hexdigest(),
        'pact_bytes': len(pack),
    }

    open(os.path.join(args.out, 'grail.full.origin.json'), 'w').write(origin_json)
    open(os.path.join(args.out, 'grail.full.cold.json'), 'w').write(cold_json)
    open(os.path.join(args.out, 'grail.full.rebuilt.json'), 'w').write(rebuilt_json)
    open(os.path.join(args.out, 'grail.full.pact'), 'wb').write(pack)
    open(os.path.join(args.out, 'grail.full.sha_sidecar.bin'), 'wb').write(sidecar)
    open(os.path.join(args.out, 'manifest.json'), 'w').write(json.dumps(manifest, indent=2) + '\n')

    print('TABLES', len(tables))
    print('SHA_COUNT', len(sha_list))
    print('ORIGIN_JSON_BYTES', len(origin_json.encode()))
    print('COLD_JSON_BYTES', len(cold_json.encode()))
    print('SIDECAR_BYTES', len(sidecar))
    print('PACT_BYTES', len(pack))
    print('COLD_ROUND_TRIP_OK', rebuilt_json == origin_json)
    print('PACT_ROUND_TRIP_OK', pact_ok)


if __name__ == '__main__':
    main()
