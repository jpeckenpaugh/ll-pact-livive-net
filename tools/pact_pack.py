#!/usr/bin/env python3
"""Build a 2-file PACT pack (main + SHA sidecar) from commit_event JSON, zip them, and compare to vanilla JSON ZIP.

Usage:
  python3 pact_pack.py pact-experiment/commit_event.min.json --out pact-experiment/pact_pack_out
"""
from __future__ import annotations
import argparse, json, os, re, struct, zipfile, hashlib
from collections import Counter

ALNUM_RE = re.compile(r'[A-Za-z0-9]+')
HEX40_RE = re.compile(r'^[0-9a-fA-F]{40}$')

def u32(n): return struct.pack('<I', n)

def encode_varint(n:int)->bytes:
    if n < 0: raise ValueError('neg')
    out=bytearray()
    while True:
        b=n&0x7F; n>>=7
        if n: out.append(b|0x80)
        else: out.append(b); break
    return bytes(out)

def decode_varint(b:memoryview,o:int):
    shift=0; n=0
    while True:
        byte=b[o]; o+=1
        n |= (byte&0x7F)<<shift
        if not (byte&0x80): return n,o
        shift+=7

def zigzag(n:int)->int: return (n<<1)^(n>>63) if n<0 else (n<<1)

def unzigzag(n:int)->int: return (n>>1)^-(n&1)

def tok_str(s):
    out=[]; i=0
    for m in ALNUM_RE.finditer(s):
        for ch in s[i:m.start()]: out.append(ch)
        out.append(m.group()); i=m.end()
    for ch in s[i:]: out.append(ch)
    return out

def build_dicts(rows,string_cols):
    sym_set=set(); word_set=set(); sha_set=set(); freq={}
    for row in rows:
        for col in string_cols:
            v=row.get(col)
            if not isinstance(v,str): continue
            for t in tok_str(v):
                freq[t]=freq.get(t,0)+1
                if ALNUM_RE.fullmatch(t):
                    if len(t)==40 and HEX40_RE.fullmatch(t): sha_set.add(t)
                    else: word_set.add(t)
                else: sym_set.add(t)
    symbols=sorted(sym_set,key=lambda t:(-freq.get(t,0),t))
    words=sorted(word_set,key=lambda t:(-freq.get(t,0),t))
    shas=sorted(sha_set,key=lambda t:(-freq.get(t,0),t)) # stable order (freq then alpha)
    sym_id={t:i for i,t in enumerate(symbols)}
    # punctuation combos
    combo2={}; combo3={}
    for row in rows:
        for col in string_cols:
            v=row.get(col)
            if not isinstance(v,str): continue
            toks=tok_str(v); n=len(toks); i=0
            while i<n:
                if i+2<n and toks[i] in sym_id and toks[i+1] in sym_id and toks[i+2] in sym_id:
                    g=(toks[i],toks[i+1],toks[i+2]); combo3[g]=combo3.get(g,0)+1
                if i+1<n and toks[i] in sym_id and toks[i+1] in sym_id:
                    g=(toks[i],toks[i+1]); combo2[g]=combo2.get(g,0)+1
                i+=1
    combos3=[g for g,c in sorted(combo3.items(),key=lambda x:(-x[1],x[0])) if c>=2]
    combos2=[g for g,c in sorted(combo2.items(),key=lambda x:(-x[1],x[0])) if c>=2]
    combos=[(3,g) for g in combos3]+[(2,g) for g in combos2]
    return symbols,words,shas,combos

def build_pack(rows, out_dir):
    os.makedirs(out_dir, exist_ok=True)
    cols=list(rows[0].keys())
    kind={}
    for c in cols:
        kind[c]=1 if any(isinstance(r.get(c),str) for r in rows) else 0
    string_cols=[c for c in cols if kind[c]==1]
    symbols,words,shas,combos=build_dicts(rows,string_cols)
    sym_id={t:i for i,t in enumerate(symbols)}
    word_id={t:i for i,t in enumerate(words)}
    sha_id={t:i for i,t in enumerate(shas)} # local to SHA sidecar
    combo_base=len(symbols)+len(words) # NOTE: sha refs are separate bucket
    combo2_lookup={}; combo3_lookup={}
    for i,(n,g) in enumerate(combos):
        (combo3_lookup if n==3 else combo2_lookup)[g]=i

    def encode_string(s):
        toks=tok_str(s); out=[]; i=0; n=len(toks)
        while i<n:
            if i+2<n:
                g=(toks[i],toks[i+1],toks[i+2])
                if g in combo3_lookup: out.append(('combo',combo3_lookup[g])); i+=3; continue
            if i+1<n:
                g=(toks[i],toks[i+1])
                if g in combo2_lookup: out.append(('combo',combo2_lookup[g])); i+=2; continue
            t=toks[i]
            if t in sym_id: out.append(('sym',sym_id[t]))
            elif t in word_id: out.append(('word',word_id[t]))
            elif t in sha_id: out.append(('sha',sha_id[t]))
            else: raise KeyError(t)
            i+=1
        return out

    # sidecar: binary SHAs in this deterministic order
    sidecar = b''.join(bytes.fromhex(h) for h in shas)
    sidecar_path=os.path.join(out_dir,'sha_sidecar.bin')
    open(sidecar_path,'wb').write(sidecar)

    # main pack
    buf=bytearray(); buf+=b'PACT'
    buf+=u32(len(symbols)); buf+=u32(len(words)); buf+=u32(len(shas)); buf+=u32(len(combos)); buf+=u32(len(rows)); buf+=u32(len(cols))
    for c in cols:
        name=c.encode('utf-8'); buf+=struct.pack('<B',len(name)); buf+=name; buf+=struct.pack('<B',kind[c])
    for t in symbols:
        b=t.encode('utf-8'); buf+=struct.pack('<B',len(b)); buf+=b
    for t in words:
        b=t.encode('utf-8'); buf+=encode_varint(len(b)); buf+=b
    # SHA sidecar is external; store only count+hash for binding
    sidecar_hash=hashlib.sha256(sidecar).hexdigest()
    shash=sidecar_hash.encode(); buf+=struct.pack('<B',len(shash)); buf+=shash
    for n,g in combos:
        buf+=struct.pack('<B',n)
        for part in g: buf+=encode_varint(sym_id[part])
    # rows
    tag_map={'sym':0,'word':1,'sha':2,'combo':3}
    for row in rows:
        for c in cols:
            v=row.get(c)
            if kind[c]==0:
                if v is None: buf+=struct.pack('<B',1)
                else: buf+=struct.pack('<B',0); buf+=encode_varint(zigzag(int(v)))
            else:
                if v is None: buf+=encode_varint(0xFFFFFFFF)
                else:
                    items=encode_string(v)
                    buf+=encode_varint(len(items))
                    for tag,lid in items:
                        buf+=encode_varint((lid<<2)|tag_map[tag])
    main_path=os.path.join(out_dir,'commit_event.pact')
    open(main_path,'wb').write(buf)

    manifest={
        'format':'PACT/0.1',
        'source_rows':len(rows),
        'columns':cols,
        'main':'commit_event.pact',
        'sha_sidecar':'sha_sidecar.bin',
        'sha_sidecar_sha256':sidecar_hash,
        'sha_count':len(shas),
        'symbol_count':len(symbols),'word_count':len(words),'combo_count':len(combos),
    }
    manifest_path=os.path.join(out_dir,'manifest.json')
    open(manifest_path,'w').write(json.dumps(manifest,indent=2)+'\n')
    return main_path, sidecar_path, manifest_path, manifest

def rebuild(main_path, sidecar_path):
    b=memoryview(open(main_path,'rb').read()); o=0
    if bytes(b[o:o+4])!=b'PACT': raise ValueError('bad magic')
    o+=4
    def ru32(o): return struct.unpack_from('<I',b,o)[0], o+4
    n_symbols,o=ru32(o); n_words,o=ru32(o); n_shas,o=ru32(o); n_combos,o=ru32(o); n_rows,o=ru32(o); n_cols,o=ru32(o)
    cols=[]; kinds=[]
    for _ in range(n_cols):
        nl=b[o]; o+=1; name=bytes(b[o:o+nl]).decode('utf-8'); o+=nl; k=b[o]; o+=1; cols.append(name); kinds.append(k)
    symbols=[]
    for _ in range(n_symbols):
        l=b[o]; o+=1; symbols.append(bytes(b[o:o+l]).decode('utf-8')); o+=l
    words=[]
    for _ in range(n_words):
        l,o=decode_varint(b,o); words.append(bytes(b[o:o+l]).decode('utf-8')); o+=l
    hl=b[o]; o+=1; sidecar_hash=bytes(b[o:o+hl]).decode(); o+=hl
    combos=[]
    for _ in range(n_combos):
        n=b[o]; o+=1; parts=[]
        for _ in range(n): sid,o=decode_varint(b,o); parts.append(sid)
        combos.append(''.join(symbols[sid] for sid in parts))
    sidecar=open(sidecar_path,'rb').read()
    if hashlib.sha256(sidecar).hexdigest()!=sidecar_hash:
        raise ValueError('sidecar hash mismatch')
    shas=[sidecar[i:i+20].hex() for i in range(0,len(sidecar),20)]
    if len(shas)!=n_shas: raise ValueError('sha count mismatch')
    tables=[symbols,words,shas,combos]
    rows=[]
    for _ in range(n_rows):
        row={}
        for c,k in zip(cols,kinds):
            if k==0:
                is_null=b[o]; o+=1
                if is_null: row[c]=None
                else: v,o=decode_varint(b,o); row[c]=unzigzag(v)
            else:
                n,o=decode_varint(b,o)
                if n==0xFFFFFFFF: row[c]=None
                else:
                    parts=[]
                    for _ in range(n):
                        v,o=decode_varint(b,o); tag=v&3; lid=v>>2
                        parts.append(tables[tag][lid])
                    row[c]=''.join(parts)
        rows.append(row)
    return rows

def zip_files(zip_path, files):
    with zipfile.ZipFile(zip_path,'w',compression=zipfile.ZIP_DEFLATED,compresslevel=9) as z:
        for p in files:
            z.write(p, arcname=os.path.basename(p))

def main():
    ap=argparse.ArgumentParser()
    ap.add_argument('input_json')
    ap.add_argument('--out', default='pact_pack_out')
    args=ap.parse_args()
    rows=json.load(open(args.input_json))
    main_path,sidecar_path,manifest_path,manifest=build_pack(rows,args.out)

    # deterministic canonical minification (pinned): separators=(',',':'), ensure_ascii=False, preserve key order
    def canonical(obj):
        # Pinned canonical minified JSON: no insignificant whitespace, no trailing newline.
        return json.dumps(obj, ensure_ascii=False, separators=(',',':')).encode('utf-8')

    original_obj=json.load(open(args.input_json))
    original_canonical=canonical(original_obj)
    rebuilt=rebuild(main_path,sidecar_path)
    rebuilt_canonical=canonical(rebuilt)
    ok = rebuilt_canonical == original_canonical
    rebuilt_path=os.path.join(args.out,'commit_event.rebuilt.json')
    open(rebuilt_path,'wb').write(rebuilt_canonical)

    # also write canonicalized input for reference
    canonical_input_path=os.path.join(args.out,'commit_event.canonical.json')
    open(canonical_input_path,'wb').write(original_canonical)

    # zips
    vanilla_zip=os.path.join(args.out,'commit_event.vanilla.json.zip')
    zip_files(vanilla_zip,[canonical_input_path])
    pact_zip=os.path.join(args.out,'commit_event.pact.zip')
    zip_files(pact_zip,[main_path,sidecar_path,manifest_path])
    cold_zip=os.path.join(args.out,'commit_event.cold_id_only.pact.zip')
    zip_files(cold_zip,[main_path,manifest_path])

    # report
    def sz(p): return os.path.getsize(p)
    print('ROUND_TRIP_OK=',ok)
    print()
    print('Input JSON:                 ', sz(args.input_json))
    print('Vanilla JSON ZIP:           ', sz(vanilla_zip))
    print('PACT main (commit_event.pact):', sz(main_path))
    print('PACT SHA sidecar (bin):     ', sz(sidecar_path))
    print('PACT manifest:              ', sz(manifest_path))
    print('PACT 2-file total (raw):    ', sz(main_path)+sz(sidecar_path))
    print('PACT 2-file total (+manifest raw):', sz(main_path)+sz(sidecar_path)+sz(manifest_path))
    print('PACT ZIP (main+sidecar+manifest):', sz(pact_zip))
    print('COLD_ID-only ZIP (main+manifest, no sidecar):', sz(cold_zip))
    print()
    print('Delta vs vanilla ZIP:', sz(pact_zip)-sz(vanilla_zip), f'({(sz(pact_zip)-sz(vanilla_zip))/sz(vanilla_zip)*100:.2f}%)')
    print('Delta COLD_ID-only ZIP vs vanilla ZIP:', sz(cold_zip)-sz(vanilla_zip), f'({(sz(cold_zip)-sz(vanilla_zip))/sz(vanilla_zip)*100:.2f}%)')
    print('Main only (no sidecar) raw:', sz(main_path), '(COLD_ID-style, sidecar external)')
    print('Manifest SHA256 sidecar:', manifest['sha_sidecar_sha256'])
    print('Canonical minifier: json.dumps(obj, ensure_ascii=False, separators=(",",":"))  [no trailing newline]')
    print('Byte-for-byte rebuilt == canonical input:', ok)

if __name__=='__main__':
    main()
