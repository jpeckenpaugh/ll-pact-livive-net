//! no_std reader for the PACT binary pack family.
//!
//! Two container versions share the row/table encoding:
//!
//! * **PACT/0.1** (`magic = "PACT"`) — single flat table (`commit_event`).
//! * **PACT/0.2** (`magic = "PAMT"`) — multi-table (`{"tables": {table: rows[]}}`),
//!   used by the full-`grail.db` pipeline.
//!
//! All integers little-endian; `varint` = unsigned LEB128.
//!
//! ```text
//! PACT/0.1
//!   "PACT"
//!   u32 n_symbols, n_words, n_shas, n_combos, n_rows, n_cols
//!   columns[n_cols]:  u8 name_len, name.., u8 kind
//!   symbols[n_symbols]: u8 len, utf8..
//!   words[n_words]:     varint len, utf8..
//!   u8 hash_len, ascii_hex(sha256(sidecar))..
//!   combos[n_combos]:  u8 n(2|3), varint symbol_id * n
//!   rows[n_rows][n_cols]
//!
//! PACT/0.2
//!   "PAMT", u8 version=2
//!   u32 n_tables, n_shas, scratch_slots
//!   u8 hash_len, ascii_hex(sha256(sidecar))..
//!   table[n_tables]:
//!     u8 name_len, name..
//!     u32 n_rows, n_cols
//!     columns[n_cols]: u8 name_len, name.., u8 kind
//!     u32 n_symbols, symbols[n_symbols]
//!     u32 n_words,   words[n_words]
//!     u32 n_combos,  combos[n_combos]
//!     rows[n_rows][n_cols]
//!
//! row cell by column kind:
//!   kind 0 int:     u8 is_null; if 0: varint zigzag(i64)
//!   kind 1 string:  varint n_items; 0xFFFFFFFF -> null;
//!                   else item = varint((local_id << 2) | tag)
//!                     tag 0=symbol 1=word 2=sha(local sidecar id) 3=combo
//!   kind 2 float:   u8 is_null; if 0: varint len, ascii json-number bytes
//!                   (raw token so Python/Rust float formatting can't drift)
//!   kind 3 sha-str: same encoding as kind 1 (producer may emit sha-fast-path)
//! ```
//!
//! The emitter writes canonical JSON into any [`Sink`] and is allocation-free,
//! so the same code runs bare-metal and in wasm32.

use crate::sha256;
use core::convert::TryFrom;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PactError {
    Truncated,
    BadMagic,
    BadUtf8,
    BadIndex,
    UnsupportedKind,
    SidecarSizeMismatch,
    SidecarHashMismatch,
    OutputFull,
}

const MAGIC_V1: &[u8; 4] = b"PACT";
const MAGIC_V2: &[u8; 4] = b"PAMT";
const NULL_STRING: u64 = 0xFFFF_FFFF;

fn read_u32(b: &[u8], o: &mut usize) -> Result<usize, PactError> {
    if *o + 4 > b.len() {
        return Err(PactError::Truncated);
    }
    let v = u32::from_le_bytes([b[*o], b[*o + 1], b[*o + 2], b[*o + 3]]) as usize;
    *o += 4;
    Ok(v)
}

fn read_u8(b: &[u8], o: &mut usize) -> Result<u8, PactError> {
    if *o >= b.len() {
        return Err(PactError::Truncated);
    }
    let v = b[*o];
    *o += 1;
    Ok(v)
}

fn read_slice<'a>(b: &'a [u8], o: &mut usize, n: usize) -> Result<&'a [u8], PactError> {
    if *o + n > b.len() {
        return Err(PactError::Truncated);
    }
    let s = &b[*o..*o + n];
    *o += n;
    Ok(s)
}

fn read_varint(b: &[u8], o: &mut usize) -> Result<u64, PactError> {
    let mut shift = 0u32;
    let mut n = 0u64;
    loop {
        let byte = read_u8(b, o)?;
        n |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(n);
        }
        shift += 7;
        if shift >= 64 {
            return Err(PactError::Truncated);
        }
    }
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

struct Layout<'a> {
    n_symbols: usize,
    n_words: usize,
    n_rows: usize,
    n_cols: usize,
    cols_off: usize,
    rows_off: usize,
    #[allow(dead_code)]
    sidecar_hash: &'a [u8],
}

/// Number of `u32` scratch slots needed to index a pack's table dictionaries.
/// Call this first, allocate that many `u32`s, then pass them to the restorer.
pub fn scratch_len(pack: &[u8]) -> Result<usize, PactError> {
    if pack.len() < 8 {
        return Err(PactError::BadMagic);
    }
    if &pack[0..4] == MAGIC_V1 {
        let mut o = 4;
        let n_symbols = read_u32(pack, &mut o)?;
        let n_words = read_u32(pack, &mut o)?;
        let _n_shas = read_u32(pack, &mut o)?;
        let n_combos = read_u32(pack, &mut o)?;
        Ok(n_symbols + n_words + n_combos)
    } else if &pack[0..4] == MAGIC_V2 {
        let mut o = 4;
        if read_u8(pack, &mut o)? != 2 {
            return Err(PactError::BadMagic);
        }
        let _n_tables = read_u32(pack, &mut o)?;
        let _n_shas = read_u32(pack, &mut o)?;
        let slots = read_u32(pack, &mut o)?;
        Ok(slots)
    } else {
        Err(PactError::BadMagic)
    }
}

fn verify_sidecar(sidecar: &[u8], n_shas: usize, commit: &[u8]) -> Result<(), PactError> {
    if sidecar.len() != n_shas.saturating_mul(20) {
        return Err(PactError::SidecarSizeMismatch);
    }
    let mut want = [0u8; 64];
    let got = sha256::digest(sidecar);
    sha256::hex(&mut want, &got);
    if commit.len() != 64 || &want[..] != commit {
        return Err(PactError::SidecarHashMismatch);
    }
    Ok(())
}

/// Parse the PACT/0.1 single-table layout (hash sits between words and combos),
/// filling the scratch index and verifying the sidecar commitment.
fn parse_v1<'a>(
    pack: &'a [u8],
    o: &mut usize,
    scratch: &mut [u32],
    sidecar: &[u8],
) -> Result<Layout<'a>, PactError> {
    *o = 4;
    let n_symbols = read_u32(pack, o)?;
    let n_words = read_u32(pack, o)?;
    let n_shas = read_u32(pack, o)?;
    let n_combos = read_u32(pack, o)?;
    let n_rows = read_u32(pack, o)?;
    let n_cols = read_u32(pack, o)?;

    if scratch.len() < n_symbols + n_words + n_combos {
        return Err(PactError::OutputFull);
    }

    let cols_off = *o;
    for _ in 0..n_cols {
        let nl = read_u8(pack, o)? as usize;
        read_slice(pack, o, nl)?;
        read_u8(pack, o)?; // kind
    }

    for i in 0..n_symbols {
        scratch[i] = *o as u32;
        let len = read_u8(pack, o)? as usize;
        let bytes = read_slice(pack, o, len)?;
        core::str::from_utf8(bytes).map_err(|_| PactError::BadUtf8)?;
    }
    for i in 0..n_words {
        scratch[n_symbols + i] = *o as u32;
        let len = read_varint(pack, o)? as usize;
        let bytes = read_slice(pack, o, len)?;
        core::str::from_utf8(bytes).map_err(|_| PactError::BadUtf8)?;
    }

    let hl = read_u8(pack, o)? as usize;
    let commit = read_slice(pack, o, hl)?;
    verify_sidecar(sidecar, n_shas, commit)?;

    for i in 0..n_combos {
        scratch[n_symbols + n_words + i] = *o as u32;
        let n = read_u8(pack, o)? as usize;
        for _ in 0..n {
            read_varint(pack, o)?;
        }
    }

    Ok(Layout { n_symbols, n_words, n_rows, n_cols, cols_off, rows_off: *o, sidecar_hash: &[] })
}

/// Parse one PACT/0.2 table header + dictionaries. `o` must point at the
/// table name. Returns the layout (rows oversized by `o` position) and name.
fn parse_v2_table<'a>(
    pack: &'a [u8],
    o: &mut usize,
    scratch: &mut [u32],
) -> Result<(Layout<'a>, &'a [u8]), PactError> {
    let nl = read_u8(pack, o)? as usize;
    let name = read_slice(pack, o, nl)?;
    core::str::from_utf8(name).map_err(|_| PactError::BadUtf8)?;

    let n_rows = read_u32(pack, o)?;
    let n_cols = read_u32(pack, o)?;

    let cols_off = *o;
    for _ in 0..n_cols {
        let nl = read_u8(pack, o)? as usize;
        read_slice(pack, o, nl)?;
        read_u8(pack, o)?; // kind
    }

    let n_symbols = read_u32(pack, o)?;
    if scratch.len() < n_symbols {
        return Err(PactError::OutputFull);
    }
    for i in 0..n_symbols {
        scratch[i] = *o as u32;
        let len = read_u8(pack, o)? as usize;
        let bytes = read_slice(pack, o, len)?;
        core::str::from_utf8(bytes).map_err(|_| PactError::BadUtf8)?;
    }

    let n_words = read_u32(pack, o)?;
    if scratch.len() < n_symbols + n_words {
        return Err(PactError::OutputFull);
    }
    for i in 0..n_words {
        scratch[n_symbols + i] = *o as u32;
        let len = read_varint(pack, o)? as usize;
        let bytes = read_slice(pack, o, len)?;
        core::str::from_utf8(bytes).map_err(|_| PactError::BadUtf8)?;
    }

    let n_combos = read_u32(pack, o)?;
    if scratch.len() < n_symbols + n_words + n_combos {
        return Err(PactError::OutputFull);
    }
    for i in 0..n_combos {
        scratch[n_symbols + n_words + i] = *o as u32;
        let n = read_u8(pack, o)? as usize;
        for _ in 0..n {
            read_varint(pack, o)?;
        }
    }

    Ok((
        Layout { n_symbols, n_words, n_rows, n_cols, cols_off, rows_off: *o, sidecar_hash: &[] },
        name,
    ))
}

fn symbol<'a>(pack: &'a [u8], scratch: &[u32], id: usize) -> Result<&'a [u8], PactError> {
    let off = *scratch.get(id).ok_or(PactError::BadIndex)? as usize;
    if off >= pack.len() {
        return Err(PactError::Truncated);
    }
    let len = pack[off] as usize;
    if off + 1 + len > pack.len() {
        return Err(PactError::Truncated);
    }
    Ok(&pack[off + 1..off + 1 + len])
}

fn word<'a>(pack: &'a [u8], layout: &Layout, scratch: &[u32], id: usize) -> Result<&'a [u8], PactError> {
    let off = *scratch.get(layout.n_symbols + id).ok_or(PactError::BadIndex)? as usize;
    if off >= pack.len() {
        return Err(PactError::Truncated);
    }
    let mut p = off;
    let len = read_varint(pack, &mut p)? as usize;
    if p + len > pack.len() {
        return Err(PactError::Truncated);
    }
    Ok(&pack[p..p + len])
}

/// Byte region holding the `n` symbol-id varints of a combo.
fn combo<'a>(pack: &'a [u8], layout: &Layout, scratch: &[u32], id: usize) -> Result<&'a [u8], PactError> {
    let off = *scratch.get(layout.n_symbols + layout.n_words + id).ok_or(PactError::BadIndex)? as usize;
    if off >= pack.len() {
        return Err(PactError::Truncated);
    }
    let n = pack[off] as usize;
    let mut p = off + 1;
    for _ in 0..n {
        read_varint(pack, &mut p)?;
    }
    Ok(&pack[off + 1..p])
}

// -- Sinks -----------------------------------------------------------------

pub trait Sink {
    fn push(&mut self, b: u8) -> Result<(), PactError>;
    fn put(&mut self, s: &[u8]) -> Result<(), PactError> {
        for &b in s {
            self.push(b)?;
        }
        Ok(())
    }
}

struct SliceSink<'a> {
    buf: &'a mut [u8],
    n: usize,
}
impl<'a> Sink for SliceSink<'a> {
    fn push(&mut self, b: u8) -> Result<(), PactError> {
        if self.n >= self.buf.len() {
            return Err(PactError::OutputFull);
        }
        self.buf[self.n] = b;
        self.n += 1;
        Ok(())
    }
}

struct CountSink {
    n: usize,
}
impl Sink for CountSink {
    fn push(&mut self, _b: u8) -> Result<(), PactError> {
        self.n += 1;
        Ok(())
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn escape<S: Sink>(sink: &mut S, s: &[u8]) -> Result<(), PactError> {
    for &b in s {
        match b {
            b'"' => sink.put(b"\\\"")?,
            b'\\' => sink.put(b"\\\\")?,
            0x08 => sink.put(b"\\b")?,
            0x09 => sink.put(b"\\t")?,
            0x0a => sink.put(b"\\n")?,
            0x0c => sink.put(b"\\f")?,
            0x0d => sink.put(b"\\r")?,
            b if b < 0x20 => {
                sink.put(b"\\u00")?;
                sink.push(HEX[(b >> 4) as usize])?;
                sink.push(HEX[(b & 0x0f) as usize])?;
            }
            _ => sink.push(b)?,
        }
    }
    Ok(())
}

fn put_i64<S: Sink>(sink: &mut S, v: i64) -> Result<(), PactError> {
    let mut x = v as i128;
    if x < 0 {
        sink.push(b'-')?;
        x = -x;
    }
    let mut tmp = [0u8; 20];
    let mut i = tmp.len();
    loop {
        i -= 1;
        tmp[i] = b'0' + (x % 10) as u8;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    sink.put(&tmp[i..])
}

fn put_hex20<S: Sink>(sink: &mut S, bytes: &[u8]) -> Result<(), PactError> {
    for b in bytes {
        sink.push(HEX[(b >> 4) as usize])?;
        sink.push(HEX[(b & 0x0f) as usize])?;
    }
    Ok(())
}

// -- Row emitter -----------------------------------------------------------

/// Emit `[ ... ]` for one table, advancing `o` past its rows.
fn emit_rows<S: Sink>(
    layout: &Layout,
    pack: &[u8],
    sidecar: &[u8],
    scratch: &[u32],
    sink: &mut S,
    o: &mut usize,
) -> Result<(), PactError> {
    sink.put(b"[")?;
    for r in 0..layout.n_rows {
        if r > 0 {
            sink.put(b",")?;
        }
        sink.put(b"{")?;
        let mut co = layout.cols_off;
        for c in 0..layout.n_cols {
            let nl = read_u8(pack, &mut co)? as usize;
            let name = read_slice(pack, &mut co, nl)?;
            let kind = read_u8(pack, &mut co)?;

            if c > 0 {
                sink.put(b",")?;
            }
            sink.push(b'"')?;
            escape(sink, name)?;
            sink.put(b"\":")?;

            match kind {
                0 => {
                    if read_u8(pack, o)? != 0 {
                        sink.put(b"null")?;
                    } else {
                        let v = read_varint(pack, o)?;
                        put_i64(sink, unzigzag(v))?;
                    }
                }
                1 | 3 => {
                    let n_items = read_varint(pack, o)?;
                    if n_items == NULL_STRING {
                        sink.put(b"null")?;
                    } else {
                        sink.push(b'"')?;
                        for _ in 0..n_items {
                            let v = read_varint(pack, o)?;
                            let tag = (v & 3) as u8;
                            let lid = usize::try_from(v >> 2).map_err(|_| PactError::BadIndex)?;
                            match tag {
                                0 => escape(sink, symbol(pack, scratch, lid)?)?,
                                1 => escape(sink, word(pack, layout, scratch, lid)?)?,
                                2 => {
                                    let start = lid.checked_mul(20).ok_or(PactError::BadIndex)?;
                                    let bytes =
                                        sidecar.get(start..start + 20).ok_or(PactError::BadIndex)?;
                                    put_hex20(sink, bytes)?;
                                }
                                3 => {
                                    let ids = combo(pack, layout, scratch, lid)?;
                                    let mut p = 0usize;
                                    while p < ids.len() {
                                        let mut q = p;
                                        let sid = read_varint(ids, &mut q)? as usize;
                                        p = q;
                                        escape(sink, symbol(pack, scratch, sid)?)?;
                                    }
                                }
                                _ => return Err(PactError::BadIndex),
                            }
                        }
                        sink.push(b'"')?;
                    }
                }
                2 => {
                    if read_u8(pack, o)? != 0 {
                        sink.put(b"null")?;
                    } else {
                        let len = read_varint(pack, o)? as usize;
                        let raw = read_slice(pack, o, len)?;
                        sink.put(raw)?;
                    }
                }
                _ => return Err(PactError::UnsupportedKind),
            }
        }
        sink.put(b"}")?;
    }
    sink.put(b"]")?;
    Ok(())
}

fn emit_v1<S: Sink>(
    pack: &[u8],
    sidecar: &[u8],
    scratch: &mut [u32],
    sink: &mut S,
) -> Result<(), PactError> {
    let mut o = 0usize;
    let layout = parse_v1(pack, &mut o, scratch, sidecar)?;
    let mut ro = layout.rows_off;
    emit_rows(&layout, pack, sidecar, scratch, sink, &mut ro)
}

fn emit_v2<S: Sink>(
    pack: &[u8],
    sidecar: &[u8],
    scratch: &mut [u32],
    sink: &mut S,
) -> Result<(), PactError> {
    let mut o = 4usize;
    if read_u8(pack, &mut o)? != 2 {
        return Err(PactError::BadMagic);
    }
    let n_tables = read_u32(pack, &mut o)?;
    let n_shas = read_u32(pack, &mut o)?;
    let _scratch_slots = read_u32(pack, &mut o)?;
    let hl = read_u8(pack, &mut o)? as usize;
    let commit = read_slice(pack, &mut o, hl)?;
    verify_sidecar(sidecar, n_shas, commit)?;

    sink.put(b"{\"tables\":{")?;
    for t in 0..n_tables {
        if t > 0 {
            sink.put(b",")?;
        }
        let (layout, name) = parse_v2_table(pack, &mut o, scratch)?;
        sink.push(b'"')?;
        escape(sink, name)?;
        sink.put(b"\":")?;
        emit_rows(&layout, pack, sidecar, scratch, sink, &mut o)?;
    }
    sink.put(b"}}")?;
    Ok(())
}

/// Exact byte length of the canonical JSON for `pack`.
pub fn canonical_len(pack: &[u8], sidecar: &[u8], scratch: &mut [u32]) -> Result<usize, PactError> {
    if pack.len() < 8 {
        return Err(PactError::BadMagic);
    }
    let magic = &pack[0..4];
    let mut sink = CountSink { n: 0 };
    if magic == MAGIC_V1 {
        emit_v1(pack, sidecar, scratch, &mut sink)?;
    } else if magic == MAGIC_V2 {
        emit_v2(pack, sidecar, scratch, &mut sink)?;
    } else {
        return Err(PactError::BadMagic);
    }
    Ok(sink.n)
}

/// Decode a PACT pack + cold SHA sidecar, emitting canonical JSON.
///
/// Canonical form matches the PADR pin:
/// `json.dumps(obj, ensure_ascii=False, separators=(",", ":"))` (no trailing newline).
pub fn restore_pack(
    pack: &[u8],
    sidecar: &[u8],
    scratch: &mut [u32],
    out: &mut [u8],
) -> Result<usize, PactError> {
    if pack.len() < 8 {
        return Err(PactError::BadMagic);
    }
    let magic = &pack[0..4];
    let mut sink = SliceSink { buf: out, n: 0 };
    if magic == MAGIC_V1 {
        emit_v1(pack, sidecar, scratch, &mut sink)?;
    } else if magic == MAGIC_V2 {
        emit_v2(pack, sidecar, scratch, &mut sink)?;
    } else {
        return Err(PactError::BadMagic);
    }
    Ok(sink.n)
}

// -- ZIP convenience -------------------------------------------------------
//
// ZIP is transport only; the pack and sidecar travel as separate entries.

use nsc::zip;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipRestoreError {
    Zip(zip::ZipError),
    Pact(PactError),
}

impl From<zip::ZipError> for ZipRestoreError {
    fn from(e: zip::ZipError) -> Self {
        ZipRestoreError::Zip(e)
    }
}
impl From<PactError> for ZipRestoreError {
    fn from(e: PactError) -> Self {
        ZipRestoreError::Pact(e)
    }
}

/// Restore from a ZIP bundle given entry names, using caller-provided scratch
/// buffers for the decompressed pack and sidecar.
///
/// Returns `(canonical_json_len, pack_len, sidecar_len)`.
pub fn restore_zip_named(
    zip_bytes: &[u8],
    pack_name: &[u8],
    sidecar_name: &[u8],
    pack_buf: &mut [u8],
    sidecar_buf: &mut [u8],
    scratch: &mut [u32],
    out: &mut [u8],
) -> Result<(usize, usize, usize), ZipRestoreError> {
    let pack_entry = zip::find_entry(zip_bytes, pack_name)?;
    let side_entry = zip::find_entry(zip_bytes, sidecar_name)?;
    let pack_len = zip::decompress_entry(&pack_entry, pack_buf)?;
    let side_len = zip::decompress_entry(&side_entry, sidecar_buf)?;
    let n = restore_pack(&pack_buf[..pack_len], &sidecar_buf[..side_len], scratch, out)?;
    Ok((n, pack_len, side_len))
}

/// Convenience wrapper for the standard PADR entry names.
pub fn restore_zip(
    zip_bytes: &[u8],
    pack_buf: &mut [u8],
    sidecar_buf: &mut [u8],
    scratch: &mut [u32],
    out: &mut [u8],
) -> Result<(usize, usize, usize), ZipRestoreError> {
    restore_zip_named(
        zip_bytes,
        b"commit_event.pact",
        b"sha_sidecar.bin",
        pack_buf,
        sidecar_buf,
        scratch,
        out,
    )
}
