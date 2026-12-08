//! `pact-wasm` — thin C-ABI shim so JS/browser clients can call the no_std
//! PACT restorer.
//!
//! The decoder (`pact-core`) is `#![no_std]` and allocation-free. This shim is
//! a normal `std` crate (std is available on `wasm32-unknown-unknown`) and only
//! exists to manage wasm linear-memory buffers for the caller.
//!
//! ABI (all pointers are offsets into wasm memory):
//!
//! ```text
//! pact_alloc(len) -> ptr                      // zeroed buffer, free with pact_free
//! pact_free(ptr, len)
//! pact_scratch_len(pack_ptr, pack_len) -> n   // u32 slots needed (>=0) or -1
//! pact_canonical_len(zip_ptr, zip_len) -> n   // canonical JSON size (>=0) or <0
//! pact_restore_zip(zip_ptr, zip_len, out_ptr, out_cap) -> n (>0) or <0
//! pact_restore_pack(pack_ptr, pack_len, side_ptr, side_len, out_ptr, out_cap) -> n or <0
//! ```
//!
//! Workflow from JS:
//! 1. `n = pact_canonical_len(zipPtr, zipLen)`
//! 2. `outPtr = pact_alloc(n)`
//! 3. `w = pact_restore_zip(zipPtr, zipLen, outPtr, n)`
//! 4. read `w` bytes at `outPtr`; then `pact_free(outPtr, n)` (and free zipPtr).
//!
//! Error codes: -1 bad args, -2 ZIP error, -3 PACT error, -4 output too small.

use std::slice;
use std::vec;
use std::vec::Vec;

const ERR_ARGS: isize = -1;
const ERR_ZIP: isize = -2;
const ERR_PACT: isize = -3;
const ERR_OUTPUT: isize = -4;

/// Allocate a zeroed buffer of `len` bytes in wasm memory.
#[no_mangle]
pub extern "C" fn pact_alloc(len: usize) -> *mut u8 {
    let mut v = vec![0u8; len];
    let p = v.as_mut_ptr();
    core::mem::forget(v);
    p
}

/// Free a buffer previously returned by [`pact_alloc`] with the same length.
#[no_mangle]
pub unsafe extern "C" fn pact_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    drop(Vec::from_raw_parts(ptr, len, len));
}

/// Number of `u32` scratch slots required for a raw pack buffer.
#[no_mangle]
pub unsafe extern "C" fn pact_scratch_len(pack_ptr: *const u8, pack_len: usize) -> isize {
    if pack_ptr.is_null() {
        return ERR_ARGS;
    }
    let pack = slice::from_raw_parts(pack_ptr, pack_len);
    match pact_core::scratch_len(pack) {
        Ok(n) => n as isize,
        Err(_) => ERR_PACT,
    }
}

fn decompress_bundle(zip: &[u8]) -> Result<(Vec<u8>, Vec<u8>), isize> {
    // Entry names are not fixed: prefer exact PADR names, then fall back to
    // suffix matching (`.pact` payload, `.bin` sidecar) for other packs.
    let pack_entry = nsc::zip::find_entry(zip, b"commit_event.pact")
        .or_else(|_| nsc::zip::find_entry(zip, b"grail.full.pact"))
        .or_else(|_| nsc::zip::find_entry_suffix(zip, b".pact"))
        .map_err(|_| ERR_ZIP)?;
    let side_entry = nsc::zip::find_entry(zip, b"sha_sidecar.bin")
        .or_else(|_| nsc::zip::find_entry(zip, b"grail.full.sha_sidecar.bin"))
        .or_else(|_| nsc::zip::find_entry_suffix(zip, b".bin"))
        .map_err(|_| ERR_ZIP)?;
    let mut pack = vec![0u8; pack_entry.uncompressed_size as usize];
    let mut side = vec![0u8; side_entry.uncompressed_size as usize];
    let pl = nsc::zip::decompress_entry(&pack_entry, &mut pack).map_err(|_| ERR_ZIP)?;
    let sl = nsc::zip::decompress_entry(&side_entry, &mut side).map_err(|_| ERR_ZIP)?;
    pack.truncate(pl);
    side.truncate(sl);
    Ok((pack, side))
}

/// Return the exact canonical JSON byte length for a PADR ZIP bundle.
#[no_mangle]
pub unsafe extern "C" fn pact_canonical_len(zip_ptr: *const u8, zip_len: usize) -> isize {
    if zip_ptr.is_null() {
        return ERR_ARGS;
    }
    let zip = slice::from_raw_parts(zip_ptr, zip_len);
    let (pack, side) = match decompress_bundle(zip) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let n_scratch = match pact_core::scratch_len(&pack) {
        Ok(n) => n,
        Err(_) => return ERR_PACT,
    };
    let mut scratch: Vec<u32> = vec![0u32; n_scratch];
    match pact_core::canonical_len(&pack, &side, &mut scratch) {
        Ok(n) => n as isize,
        Err(_) => ERR_PACT,
    }
}

/// Restore canonical JSON from a PADR ZIP bundle into a caller-provided buffer.
#[no_mangle]
pub unsafe extern "C" fn pact_restore_zip(
    zip_ptr: *const u8,
    zip_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> isize {
    if zip_ptr.is_null() || out_ptr.is_null() {
        return ERR_ARGS;
    }
    let zip = slice::from_raw_parts(zip_ptr, zip_len);
    let (pack, side) = match decompress_bundle(zip) {
        Ok(v) => v,
        Err(e) => return e,
    };
    restore_into(&pack, &side, out_ptr, out_cap)
}

/// Restore canonical JSON from a raw pack + sidecar into a caller buffer.
#[no_mangle]
pub unsafe extern "C" fn pact_restore_pack(
    pack_ptr: *const u8,
    pack_len: usize,
    side_ptr: *const u8,
    side_len: usize,
    out_ptr: *mut u8,
    out_cap: usize,
) -> isize {
    if pack_ptr.is_null() || side_ptr.is_null() || out_ptr.is_null() {
        return ERR_ARGS;
    }
    let pack = slice::from_raw_parts(pack_ptr, pack_len);
    let side = slice::from_raw_parts(side_ptr, side_len);
    restore_into(pack, side, out_ptr, out_cap)
}

unsafe fn restore_into(pack: &[u8], side: &[u8], out_ptr: *mut u8, out_cap: usize) -> isize {
    let n_scratch = match pact_core::scratch_len(pack) {
        Ok(n) => n,
        Err(_) => return ERR_PACT,
    };
    let mut scratch: Vec<u32> = vec![0u32; n_scratch];
    let out = slice::from_raw_parts_mut(out_ptr, out_cap);
    match pact_core::restore_pack(pack, side, &mut scratch, out) {
        Ok(n) => n as isize,
        Err(pact_core::PactError::OutputFull) => ERR_OUTPUT,
        Err(_) => ERR_PACT,
    }
}
